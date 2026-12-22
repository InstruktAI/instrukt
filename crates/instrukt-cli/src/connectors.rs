//! The connector kinds this binary is built with: each kind's declaration,
//! installed into configuration before anything reads it, and how the kind
//! is built for a process from its environment and clock.
use std::sync::LazyLock;

use instrukt_company::website_chat::{WEBSITE_DECLARATION, WebsiteKind};
use instrukt_company::{BuildKind, KindBuildContext, RegisteredKind};
use instrukt_connector::{ConnectorError, Declaration, Kind};
use instrukt_connector_slack::{SLACK_DECLARATION, SlackKind};
use instrukt_connector_teams::{TEAMS_DECLARATION, TeamsKind};
use instrukt_connector_telegram::{TELEGRAM_DECLARATION, TelegramKind};
use instrukt_connector_whatsapp::{WHATSAPP_DECLARATION, WhatsAppKind};

fn build_slack(ctx: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
    SlackKind::build(ctx.env, ctx.gate, ctx.meter, ctx.caller, ctx.mode)
}

fn build_teams(ctx: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
    TeamsKind::build(ctx.env, ctx.gate, ctx.meter, ctx.caller, ctx.mode)
}

fn build_telegram(ctx: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
    TelegramKind::build(ctx.env, ctx.gate, ctx.meter, ctx.caller, ctx.mode)
}

fn build_whatsapp(ctx: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
    WhatsAppKind::build(ctx.env, ctx.gate, ctx.meter, ctx.caller, ctx.mode)
}

/// Every connector kind of this build.
pub static REGISTRY: [(&Declaration, BuildKind); 5] = [
    (&SLACK_DECLARATION, build_slack),
    (&TEAMS_DECLARATION, build_teams),
    (&TELEGRAM_DECLARATION, build_telegram),
    (&WHATSAPP_DECLARATION, build_whatsapp),
    (&WEBSITE_DECLARATION, WebsiteKind::build),
];

/// The declarations of [`REGISTRY`], as configuration takes them.
pub static DECLARATIONS: LazyLock<Vec<&'static Declaration>> = LazyLock::new(|| {
    REGISTRY
        .iter()
        .map(|(declaration, _)| *declaration)
        .collect()
});

/// Every registered connector kind of [`REGISTRY`], as the runner and outbound
/// commands take them.
pub fn builders() -> Vec<RegisteredKind> {
    REGISTRY
        .iter()
        .map(|(declaration, build)| RegisteredKind {
            declaration,
            build: *build,
        })
        .collect()
}
