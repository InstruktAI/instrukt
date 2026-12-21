//! Operator-side Cloudflare Tunnel provisioning and revocation for isolated
//! company guests (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Subcommand};
use instrukt_runner::tunnel::{ConnectorRoute, ProvisionRequest, RevokeRequest, provision, revoke};

use crate::context::Ctx;

#[derive(Debug, Args)]
pub struct IngressArgs {
    #[command(subcommand)]
    pub command: IngressCommand,
}

#[derive(Debug, Subcommand)]
pub enum IngressCommand {
    /// Provision or idempotently reconcile a company's remotely managed
    /// Cloudflare Tunnel, fail-closed loopback ingress rules, and proxied CNAME.
    Provision(ProvisionArgs),
    /// Revoke a company's Cloudflare Tunnel and matching proxied CNAME without
    /// affecting any other company.
    Revoke(RevokeArgs),
}

#[derive(Debug, Args)]
pub struct ProvisionArgs {
    /// Lowercase DNS-safe company short name (e.g. `acme`).
    #[arg(long, value_name = "NAME")]
    pub company: String,
    /// Cloudflare-managed DNS zone (e.g. `instrukt.ai` or a graduated company domain).
    #[arg(long, value_name = "DOMAIN")]
    pub zone: String,
    /// Optional public hostname inside `--zone` (defaults to `in-<company>.<zone>`).
    #[arg(long, value_name = "HOST")]
    pub hostname: Option<String>,
    /// Guest loopback port serving `/hooks/inbound/*`.
    #[arg(long, default_value_t = 8787, value_name = "PORT")]
    pub receiver_port: u16,
    /// Declared public connector route as `<prefix>=<port>` (for example `/chat=8790`). Repeatable.
    #[arg(long = "route", value_name = "PREFIX=PORT")]
    pub routes: Vec<String>,
    /// Write the scoped per-company tunnel token exclusively to a new `0600` file (never printed).
    #[arg(long, value_name = "PATH")]
    pub token_out: Option<PathBuf>,
    /// Emit a machine-readable JSON summary (never includes the tunnel token).
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct RevokeArgs {
    /// Lowercase DNS-safe company short name (e.g. `acme`).
    #[arg(long, value_name = "NAME")]
    pub company: String,
    /// Cloudflare-managed DNS zone.
    #[arg(long, value_name = "DOMAIN")]
    pub zone: String,
    /// Optional public hostname inside `--zone` (defaults to `in-<company>.<zone>`).
    #[arg(long, value_name = "HOST")]
    pub hostname: Option<String>,
    /// Emit a machine-readable JSON summary.
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: IngressArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let env = crate::wiring::environment(ctx)?;
    match args.command {
        IngressCommand::Provision(provision_args) => {
            let mut routes = Vec::with_capacity(provision_args.routes.len());
            for raw in &provision_args.routes {
                routes.push(ConnectorRoute::parse_spec(raw)?);
            }
            let result = provision(
                &ProvisionRequest {
                    company: provision_args.company,
                    zone: provision_args.zone,
                    hostname: provision_args.hostname,
                    receiver_port: provision_args.receiver_port,
                    routes,
                    token_out: provision_args.token_out,
                },
                &env,
                &ctx.meter,
            )?;
            if provision_args.json {
                ctx.out.json(&result)?;
            } else {
                let tunnel_state = if result.tunnel_created {
                    "created"
                } else {
                    "reused"
                };
                let config_state = if result.config_updated {
                    "updated"
                } else {
                    "unchanged"
                };
                let dns_state = match result.dns_action {
                    instrukt_runner::tunnel::DnsAction::Created => "created",
                    instrukt_runner::tunnel::DnsAction::Updated => "updated",
                    instrukt_runner::tunnel::DnsAction::Unchanged => "unchanged",
                };
                ctx.out.line(&format!(
                    "provisioned https://{} (tunnel {} [{}], rules {}, dns {}, receiver 127.0.0.1:{}, connector routes: {})",
                    result.hostname,
                    result.tunnel_name,
                    tunnel_state,
                    config_state,
                    dns_state,
                    result.receiver_port,
                    result.routes.len()
                ))?;
                if let Some(path) = &result.token_written_to {
                    ctx.out.line(&format!(
                        "wrote scoped tunnel token (mode 0600) to {}; import inside guest with `instrukt secrets set CLOUDFLARE_TUNNEL_TOKEN --from-file <path>` and remove staging file",
                        path.display()
                    ))?;
                }
            }
        }
        IngressCommand::Revoke(revoke_args) => {
            let result = revoke(
                &RevokeRequest {
                    company: revoke_args.company,
                    zone: revoke_args.zone,
                    hostname: revoke_args.hostname,
                },
                &env,
                &ctx.meter,
            )?;
            if revoke_args.json {
                ctx.out.json(&result)?;
            } else {
                ctx.out.line(&format!(
                    "revoked https://{} (tunnel {}: deleted={}, connections_cleared={}, dns_deleted={})",
                    result.hostname,
                    result.tunnel_name,
                    result.tunnel_deleted,
                    result.connections_cleared,
                    result.dns_deleted
                ))?;
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}
