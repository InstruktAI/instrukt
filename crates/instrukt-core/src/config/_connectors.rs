//! The connector kinds this binary supports, as data its composition root
//! installs once before any configuration is read (`connectors` architecture,
//! decision 4). Core validates a company's `connectors` map against them and
//! names no kind itself.

use std::sync::OnceLock;

use instrukt_connector::Declaration;
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;

use crate::ids::{RoleName, SnippetId};

/// The installed declarations: immutable data describing the build, set
/// once and never replaced.
static DECLARATIONS: OnceLock<&'static [&'static Declaration]> = OnceLock::new();

/// Install the connector kinds this binary supports. The first installation
/// holds for the life of the process; a later one changes nothing.
pub fn install_connector_declarations(declarations: &'static [&'static Declaration]) {
    let _ = DECLARATIONS.set(declarations);
}

/// The installed declarations; none before installation, so a declared
/// connector is then unsupported.
pub(super) fn declarations() -> &'static [&'static Declaration] {
    DECLARATIONS.get().copied().unwrap_or(&[])
}

/// The installed declaration of the kind `key`.
pub fn connector_declaration(key: &str) -> Option<&'static Declaration> {
    declarations()
        .iter()
        .copied()
        .find(|declaration| declaration.key == key)
}

pub(super) fn declaration(key: &str) -> Option<&'static Declaration> {
    connector_declaration(key)
}

/// Who is admitted to address a company connector.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorAdmit {
    #[default]
    Members,
    AdminsOnly,
    PublicVisitors,
}

impl ConnectorAdmit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Members => "members",
            Self::AdminsOnly => "admins_only",
            Self::PublicVisitors => "public_visitors",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "members" => Some(Self::Members),
            "admins_only" => Some(Self::AdminsOnly),
            "public_visitors" => Some(Self::PublicVisitors),
            _ => None,
        }
    }
}

/// Whether `finding` withholds public visitor assistance on a connector while
/// keeping sibling capabilities and the connector transport admitted.
pub fn withholds_visitor_admission(finding: &super::Finding) -> bool {
    finding.key.starts_with("connectors.") && finding.key.ends_with(".visitor_prerequisites")
}

/// How sessions are scoped for a company connector.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SessionScope {
    #[default]
    Conversation,
    Company,
}

impl SessionScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::Company => "company",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "conversation" => Some(Self::Conversation),
            "company" => Some(Self::Company),
            _ => None,
        }
    }
}

/// One named connector a company home declares: its declared name (`key`),
/// channel handle (`handle`), optional plain-language purpose (`purpose`),
/// registered kind (`kind`), generic conversation settings (`role`, `admit`,
/// `session_scope`), and its entry as the document declares it, references
/// unresolved.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredConnector {
    pub key: String,
    pub handle: String,
    pub purpose: Option<String>,
    pub kind: String,
    pub role: RoleName,
    pub admit: ConnectorAdmit,
    pub session_scope: SessionScope,
    /// Optional jailed procedure override (valid only when `admit == PublicVisitors`).
    pub procedure: Option<SnippetId>,
    pub entry: Value,
}

/// Test declarations: Slack (outbound connection) and a synthetic push kind
/// (`push_fixture`) with identifier and identifier-set rules so core's own
/// units exercise both transports without naming any unshipped provider.
#[cfg(test)]
pub(crate) fn install_fixture() {
    use instrukt_connector::{Field, IdentifierFormat, Rule, Transport};
    static SLACK_FIXTURE: Declaration = Declaration {
        key: "slack",
        transport: Transport::Connection,
        message_chars: 12_000,
        setup: "Create the app from the manifest below; its tokens' references go into `app_token` and `bot_token`.",
        manifest: Some("display_information:\n  name: office\n"),
        fields: &[
            Field {
                name: "app_token",
                rule: Rule::SecretReference {
                    required: true,
                    source: "the app-level token with the scope `connections:write`, generated in the Slack app's settings",
                },
            },
            Field {
                name: "bot_token",
                rule: Rule::SecretReference {
                    required: true,
                    source: "the bot token Slack issues when the app is installed to the workspace",
                },
            },
            Field {
                name: "context_messages",
                rule: Rule::PositiveCount {
                    default: instrukt_connector::DEFAULT_CONTEXT_MESSAGES,
                    meaning: "the largest number of earlier messages that accompany an addressed message: a positive whole number; 10 when omitted",
                },
            },
        ],
    };
    static PUSH_FIXTURE: Declaration = Declaration {
        key: "push_fixture",
        transport: Transport::Push {
            registration_fields: &["tenant_id", "app_id"],
            supports_handshake: false,
            verification_secrets: &[],
        },
        message_chars: 4_000,
        setup: "Register a push app and route its endpoint.",
        manifest: None,
        fields: &[
            Field {
                name: "tenant_id",
                rule: Rule::Identifier {
                    required: true,
                    default: None,
                    format: IdentifierFormat::Plain,
                    meaning: "tenant identifier",
                },
            },
            Field {
                name: "app_id",
                rule: Rule::Identifier {
                    required: true,
                    default: None,
                    format: IdentifierFormat::Plain,
                    meaning: "application identifier",
                },
            },
            Field {
                name: "app_secret",
                rule: Rule::SecretReference {
                    required: true,
                    source: "the application client secret",
                },
            },
            Field {
                name: "admin_group_ids",
                rule: Rule::IdentifierSet {
                    required: false,
                    format: IdentifierFormat::Plain,
                    meaning: "security group object IDs designating company administrators",
                },
            },
            Field {
                name: "admin_role_scope",
                rule: Rule::Identifier {
                    required: false,
                    default: Some("/"),
                    format: IdentifierFormat::DirectoryScope,
                    meaning: "directory scope for active role assignments; `/` when omitted",
                },
            },
            Field {
                name: "context_messages",
                rule: Rule::PositiveCount {
                    default: instrukt_connector::DEFAULT_CONTEXT_MESSAGES,
                    meaning: "the largest number of earlier messages that accompany an addressed message: a positive whole number; 10 when omitted",
                },
            },
        ],
    };
    static INSTALLED: [&Declaration; 2] = [&SLACK_FIXTURE, &PUSH_FIXTURE];
    install_connector_declarations(&INSTALLED);
}
