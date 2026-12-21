//! Operator-side Cloudflare Tunnel provisioning and revocation for isolated
//! company guests (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).
//!
//! All route and hostname inputs are validated strictly before any Cloudflare
//! API call. Origins are always constructed internally as `http://127.0.0.1:<port>`
//! and closed with `http_status:404`. Secret tunnel tokens are written solely to
//! an exclusively created `0600` file when requested and never serialized or
//! logged.

mod _api;
mod _routes;

use std::path::PathBuf;

use serde::Serialize;

pub use _api::{
    CLOUDFLARE_ACCOUNT_ID_ENV, CLOUDFLARE_API_TOKEN_ENV, CLOUDFLARE_API_URL_ENV, provision, revoke,
};
pub use _routes::{
    CATCH_ALL_404_SERVICE, ConnectorRoute, INBOUND_WEBHOOK_PATH_REGEX, IngressRule,
    loopback_service_url, merge_ingress_rules, resolve_hostname, tunnel_name_for_company,
    validate_company_label, validate_connector_route, validate_connector_routes, validate_port,
    validate_zone_name,
};

/// Operator request to create or idempotently reconcile a company's outbound
/// Cloudflare Tunnel and its proxied DNS record.
#[derive(Debug, Clone)]
pub struct ProvisionRequest {
    pub company: String,
    pub zone: String,
    pub hostname: Option<String>,
    pub receiver_port: u16,
    pub routes: Vec<ConnectorRoute>,
    pub token_out: Option<PathBuf>,
}

/// Operator request to revoke a company's Cloudflare Tunnel and matching DNS
/// record without affecting any other company.
#[derive(Debug, Clone)]
pub struct RevokeRequest {
    pub company: String,
    pub zone: String,
    pub hostname: Option<String>,
}

/// Outcome of DNS CNAME reconciliation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsAction {
    Created,
    Updated,
    Unchanged,
}

/// Structured, secret-free summary of `instrukt ingress provision`.
#[derive(Debug, Clone, Serialize)]
pub struct ProvisionResult {
    pub company: String,
    pub zone: String,
    pub hostname: String,
    pub tunnel_id: String,
    pub tunnel_name: String,
    pub tunnel_created: bool,
    pub config_updated: bool,
    pub dns_action: DnsAction,
    pub receiver_port: u16,
    pub routes: Vec<ConnectorRoute>,
    pub token_written_to: Option<PathBuf>,
}

/// Structured summary of `instrukt ingress revoke`.
#[derive(Debug, Clone, Serialize)]
pub struct RevokeResult {
    pub company: String,
    pub zone: String,
    pub hostname: String,
    pub tunnel_name: String,
    pub tunnel_id: Option<String>,
    pub dns_deleted: bool,
    pub connections_cleared: bool,
    pub tunnel_deleted: bool,
}

/// Failure during operator tunnel provisioning or revocation. Never includes
/// secret tokens or raw provider response bodies.
#[derive(Debug, thiserror::Error)]
pub enum TunnelError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    InvalidEndpoint(String),
    #[error("{0}")]
    MissingCredential(String),
    #[error("{0}")]
    ResourceConflict(String),
    #[error("{0}")]
    UnexpectedRemoteRule(String),
    #[error("Cloudflare API error (HTTP {status}): {detail}")]
    Api { status: u16, detail: String },
    #[error("{0}")]
    Transport(String),
    #[error("failed to write tunnel token to {}: {detail}", path.display())]
    TokenWrite { path: PathBuf, detail: String },
}
