//! Internal ingress process; no installation side effects.
use crate::context::Ctx;
use std::process::ExitCode;

#[derive(Debug, clap::Args)]
pub struct WebhooksArgs {
    #[command(subcommand)]
    command: WebhooksCommand,
}

#[derive(Debug, clap::Subcommand)]
enum WebhooksCommand {
    /// Store webhook deliveries for the computer that verifies them, and serve
    /// sign-in returns and push conversation intake routes
    /// (`/hooks/inbound/conversations/<route>`) on ingress.port at 127.0.0.1.
    /// Requires this computer's stable ID to equal global ingress.computer.
    Serve {
        /// Take the service-manager-owned named loopback socket instead of binding one.
        #[arg(long)]
        socket_activation: bool,
    },
}

impl WebhooksArgs {
    pub fn managed(&self) -> bool {
        matches!(
            &self.command,
            WebhooksCommand::Serve {
                socket_activation: true
            }
        )
    }
}
pub fn run(args: WebhooksArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    match args.command {
        WebhooksCommand::Serve { socket_activation } => {
            let intake = crate::wiring::conversation_intake(ctx);
            instrukt_runner::webhooks::serve_prepared(instrukt_runner::webhooks::ServeRequest {
                home: &ctx.home,
                clock: ctx.clock.shared(),
                socket_activation,
                prepared: ctx.receiver.take(),
                conversation_intake: intake,
                meter: ctx.meter.clone(),
                shutdown: None,
            })?
        }
    }
    Ok(ExitCode::SUCCESS)
}
