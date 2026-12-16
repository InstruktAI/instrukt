//! Microsoft Teams connector declaration (`TEAMS_DECLARATION`): fields,
//! registration identity, message split budget, and initial setup guidance.

use instrukt_connector::{Declaration, Field, Rule, Transport};

/// The connector kind key under `connectors.<name>.kind` and
/// `ingress.conversations.<route>.kind`.
pub const TEAMS: &str = "teams";

/// Default maximum number of earlier discussion messages accompanying an
/// addressed Teams message when `context_messages` is omitted.
pub const DEFAULT_CONTEXT_MESSAGES: u64 = 25;

/// Conservative per-piece character limit for Teams replies.
///
/// Shared spaces wrap each piece in an Adaptive Card `TextBlock` whose JSON
/// body must stay well below Bot Connector's 28 KB activity limit even under
/// worst-case JSON escaping (6 bytes per char for `\uXXXX`, plus card wrapper
/// and opaque `TextBlock.id` origin marker overhead). `3_500 * 6 = 21_000`
/// bytes leaves ample room for the card envelope and metadata.
pub const TEAMS_MESSAGE_LIMIT: usize = 3_500;

/// Default Entra directory scope for active administrator role assignments
/// (tenant-wide root scope `/`).
pub const DEFAULT_ADMIN_ROLE_SCOPE: &str = "/";

/// Registration fields that identify one Teams bot registration on an ingress
/// conversation route.
pub const TEAMS_REGISTRATION_FIELDS: &[&str] = &["tenant_id", "app_id"];

const CONTEXT_MESSAGES_MEANING: &str = "the largest number of earlier discussion messages that accompany an addressed message (0 to 100; 25 when omitted)";

/// Static declaration for the `teams` push connector kind.
pub static TEAMS_DECLARATION: Declaration = Declaration {
    key: TEAMS,
    transport: Transport::Push {
        registration_fields: TEAMS_REGISTRATION_FIELDS,
    },
    message_chars: TEAMS_MESSAGE_LIMIT,
    setup: "Register a dedicated single-tenant Azure Bot and Entra application per Teams connector, configure the Teams channel, route `POST /hooks/inbound/conversations/<route>` over public HTTPS, grant the required Microsoft Graph and RSC permissions, and install the packaged Teams app into the target chats or teams. Credential values belong in the company's `secrets.env` and are referenced via `${SECRET_NAME}`.",
    manifest: None,
    fields: &[
        Field {
            name: "tenant_id",
            rule: Rule::Identifier {
                required: true,
                default: None,
                meaning: "Microsoft Entra tenant ID (GUID) that owns this Teams workspace and bot registration",
            },
        },
        Field {
            name: "app_id",
            rule: Rule::Identifier {
                required: true,
                default: None,
                meaning: "Single-tenant Entra application (client) and Azure Bot Microsoft App ID (GUID)",
            },
        },
        Field {
            name: "app_secret",
            rule: Rule::SecretReference {
                required: true,
                source: "Entra client secret for the bot application (referenced via ${SECRET_NAME})",
            },
        },
        Field {
            name: "admin_group_ids",
            rule: Rule::IdentifierSet {
                required: false,
                meaning: "Entra security-enabled group object IDs whose current full tenant members qualify as company administrators",
            },
        },
        Field {
            name: "admin_role_ids",
            rule: Rule::IdentifierSet {
                required: false,
                meaning: "Entra directory role definition IDs whose active assignments designate company administrators",
            },
        },
        Field {
            name: "admin_role_scope",
            rule: Rule::Identifier {
                required: false,
                default: Some(DEFAULT_ADMIN_ROLE_SCOPE),
                meaning: "Entra directory scope for active admin role assignments (defaults to tenant-wide `/`)",
            },
        },
        Field {
            name: "site_reader_app_id",
            rule: Rule::Identifier {
                required: false,
                default: None,
                meaning: "Dedicated single-tenant SharePoint site-reader Entra application ID for channel file siteGroup resolution",
            },
        },
        Field {
            name: "site_reader_cert_thumbprint",
            rule: Rule::Identifier {
                required: false,
                default: None,
                meaning: "SHA-256 certificate thumbprint (base64url x5t#S256) registered on the SharePoint site-reader application",
            },
        },
        Field {
            name: "site_reader_private_key",
            rule: Rule::SecretReference {
                required: false,
                source: "PEM-encoded RSA private key for PS256 client assertions of the SharePoint site-reader application (referenced via ${SECRET_NAME})",
            },
        },
        Field {
            name: "sharepoint_origin",
            rule: Rule::Identifier {
                required: false,
                default: None,
                meaning: "Approved tenant SharePoint HTTPS origin (for example `https://contoso.sharepoint.com`) for site-group lookups and file redirects",
            },
        },
        Field {
            name: "allowed_site_ids",
            rule: Rule::IdentifierSet {
                required: false,
                meaning: "Pinned SharePoint site IDs granted Sites.Selected read access for channel file resolution",
            },
        },
        Field {
            name: "context_messages",
            rule: Rule::PositiveCount {
                default: DEFAULT_CONTEXT_MESSAGES,
                meaning: CONTEXT_MESSAGES_MEANING,
            },
        },
    ],
};
