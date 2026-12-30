//! The company context (`docs/project/spec/domain/company.md`): the connector
//! host and the conversations a company's people have with its agent. The
//! runner hosts it through `CompanyPorts` and resolves a conversation's
//! session through `conversation_assignment`; the CLI wires both, and calls
//! `speaker` for `instrukt mcp`.
pub mod connector_host;
pub mod conversations;
pub mod email_responder;
pub mod mail;
pub mod mail_inbox;
pub mod proposals;
pub mod website_chat;

use std::sync::Arc;

/// Explicit context supplied when building one registered connector kind for a
/// process. Carries the resolved [`instrukt_core::home::Home`] explicitly so
/// connector kinds never re-derive `INSTRUKT_HOME` (`deployment-authority`).
pub struct KindBuildContext<'a> {
    pub home: Option<&'a instrukt_core::home::Home>,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub gate: instrukt_outside::Gate,
    pub meter: instrukt_outside::CallMeter,
    pub caller: &'a str,
    pub mode: instrukt_connector::CallMode,
    pub clock: instrukt_connector::Clock,
    pub website_hub: Option<Arc<website_chat::WebsiteChatHub>>,
    pub visitor_verification: Option<Arc<dyn website_chat::VisitorVerification>>,
}

/// How a connector kind is built once for a process, from [`KindBuildContext`];
/// a setting the kind refuses stops the runner at its start.
pub type BuildKind =
    fn(
        KindBuildContext<'_>,
    ) -> Result<Box<dyn instrukt_connector::Kind>, instrukt_connector::ConnectorError>;

/// One connector kind registered in a binary: its static declaration paired
/// with its constructor so callers can match kind keys and derive meter caller
/// names (`connector.<key>`) without constructing unrelated kinds.
#[derive(Clone, Copy)]
pub struct RegisteredKind {
    pub declaration: &'static instrukt_connector::Declaration,
    pub build: BuildKind,
}

#[cfg(test)]
pub(crate) fn install_test_connectors() {
    use instrukt_connector::{Declaration, Field, IdentifierFormat, Rule, Transport};

    const PUSH_FIELDS: &[Field] = &[
        Field {
            name: "tenant_id",
            rule: Rule::Identifier {
                required: true,
                default: None,
                format: IdentifierFormat::Plain,
                meaning: "tenant id",
            },
        },
        Field {
            name: "app_id",
            rule: Rule::Identifier {
                required: true,
                default: None,
                format: IdentifierFormat::Plain,
                meaning: "app id",
            },
        },
    ];
    const PUSH_REG_FIELDS: &[&str] = &["tenant_id", "app_id"];
    static SLACK_DECL: Declaration = Declaration {
        key: "slack",
        transport: Transport::Connection,
        message_chars: 12_000,
        fields: &[],
        setup: "",
        manifest: None,
    };
    static TEAMS_TEST_DECL: Declaration = Declaration {
        key: "teams_test",
        transport: Transport::Push {
            registration_fields: PUSH_REG_FIELDS,
            supports_handshake: false,
            verification_secrets: &[],
        },
        message_chars: 3_500,
        fields: PUSH_FIELDS,
        setup: "",
        manifest: None,
    };
    static TEST_CONNECTORS: [&Declaration; 2] = [&SLACK_DECL, &TEAMS_TEST_DECL];
    instrukt_core::config::install_connector_declarations(&TEST_CONNECTORS);
}
