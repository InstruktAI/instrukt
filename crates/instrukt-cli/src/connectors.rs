//! The connector kinds this binary is built with: each kind's declaration,
//! installed into configuration before anything reads it, and how the kind
//! is built for a process from its environment and clock.
use std::sync::LazyLock;

use instrukt_company::{BuildKind, RegisteredKind};
use instrukt_connector::Declaration;
use instrukt_connector_slack::{SLACK_DECLARATION, SlackKind};
use instrukt_connector_teams::{TEAMS_DECLARATION, TeamsKind};

/// Every connector kind of this build.
pub static REGISTRY: [(&Declaration, BuildKind); 2] = [
    (&SLACK_DECLARATION, SlackKind::build),
    (&TEAMS_DECLARATION, TeamsKind::build),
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
