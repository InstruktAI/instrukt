//! Microsoft Teams connector declaration (`TEAMS_DECLARATION`): fields,
//! registration identity, message split budget, and initial setup guidance.

use instrukt_connector::{
    Declaration, Field, IdentifierFormat, Rule, Transport, conversation_ingress_limits_text,
};

/// The connector kind key under `connectors.<name>.kind` and
/// `ingress.conversations.<route>.kind`.
pub const TEAMS: &str = "teams";

/// Default maximum number of earlier discussion messages accompanying an
/// addressed Teams message when `context_messages` is omitted.
pub const DEFAULT_CONTEXT_MESSAGES: u64 = 25;

/// Conservative per-piece character limit for Teams replies.
///
/// Shared spaces wrap each piece in an Adaptive Card `TextBlock` whose JSON
/// body must stay well below Bot Connector's activity body limit even under
/// worst-case JSON escaping plus card wrapper and opaque `TextBlock.id` origin
/// marker overhead.
pub const TEAMS_MESSAGE_LIMIT: usize = 3_500;

/// Default Entra directory scope for active administrator role assignments.
pub const DEFAULT_ADMIN_ROLE_SCOPE: &str = "/";

/// Registration fields that identify one Teams bot registration on an ingress
/// conversation route.
pub const TEAMS_REGISTRATION_FIELDS: &[&str] = &["tenant_id", "app_id"];

/// Exact format rule shared by schema, config validation, admission, and
/// connector open for `sharepoint_origin`.
pub(crate) const SHAREPOINT_ORIGIN_FORMAT: IdentifierFormat = IdentifierFormat::HttpsOrigin {
    allowed_host_suffixes: teams_protocol::APPROVED_SHAREPOINT_HOST_SUFFIXES,
};

const CONTEXT_MESSAGES_MEANING: &str = "the largest number of earlier discussion messages that accompany an addressed message: a positive whole number; 25 when omitted";

const TEAMS_APP_MANIFEST: &str = include_str!("app-manifest.json");

const TEAMS_SETUP: &str = concat!(
    "Each named Teams connector uses its own dedicated single-tenant Microsoft Entra application and Azure Bot registration (matching `tenant_id` and `app_id`), with the Microsoft Teams channel enabled in Azure Bot. A further connector of this kind uses a separate Entra app, Azure Bot, and packaged app with `office` replaced by that connector's handle without the `@`.\n",
    "Messaging endpoint and edge: expose `POST https://<ingress-host>/hooks/inbound/conversations/<route>` over public HTTPS (never plaintext HTTP) pointing to `instrukt webhooks serve` on `ingress.computer`. Keep edge limits at or below ",
    conversation_ingress_limits_text!(),
    " inside Teams' 10-15s webhook timeout.\n",
    "Routing and pairing: declare the route under `ingress.conversations.<route>` with `kind: teams`, `company`, `connector`, `computer` (destination computer ID), and `registration: {tenant_id, app_id}`. Local routes (`ingress.computer == route.computer`) publish directly to local `INSTRUKT_CONVERSATIONS`. Paired remote routes (`ingress.computer != route.computer`) require a TLS-first `nats.cluster.url` (`tls://`), a dedicated reciprocal NATS XKey pair (`ingress_public_key` / `ingress_private_key` and `destination_public_key` / `destination_private_key`), directional Core NATS ACLs allowing ingress to publish `instrukt.relay.conversations.v1.submit.<destination-computer>.<route>` and subscribe to `instrukt.relay.conversations.v1.reply.<ingress-computer>.<route>.*` (and the destination to do the reverse), verification before cutover, and independent rotation of route keys.\n",
    "Credentials and secret custody (never display secret values in guidance, logs, or diagnostics):\n",
    "- Machine-local secrets (`instrukt secrets set <NAME>`): store `ingress_private_key` (only on the ingress computer for paired remote routes).\n",
    "- Company secrets (`instrukt secrets set <NAME> --company <name>`): store `app_secret` (the bot Entra client password used for `https://api.botframework.com/.default` and `https://graph.microsoft.com/.default` via the tenant token endpoint), `destination_private_key` (on the destination computer for paired remote routes), and optional `site_reader_private_key` (PEM RSA private key for PS256 client assertions of the dedicated SharePoint site-reader app).\n",
    "Dedicated SharePoint site-reader app (optional; required to resolve team site groups on standard channel uploads): register a separate single-tenant Entra app with certificate credentials only. Upload only its public certificate in Entra; set `site_reader_app_id`, `site_reader_cert_thumbprint` (base64url SHA-256 `x5t#S256`), `site_reader_private_key` (`${NAME}` in company `secrets.env`), `sharepoint_origin` (exact approved HTTPS tenant SharePoint origin), and `allowed_site_ids` (pinned team site GUIDs).\n",
    "Permissions (grant, exposure, approver, resource, and proof):\n",
    "- `User.Read.All` (Microsoft Graph application permission): exposes tenant user profiles, enabled state, and member vs guest type; approved by an Entra tenant administrator in Entra; required for every speaker check, for listing members and for finding one by email; proved by `instrukt company members` and live speaker checks.\n",
    "- `GroupMember.Read.All` (Microsoft Graph application permission): exposes tenant security and M365 group memberships; approved by an Entra tenant administrator in Entra; required for `admin_group_ids`, group-derived role assignments, and channel SharePoint team-group member expansion (even when administrator mapping does not use groups), and for finding the tenant's teams when channels are listed or addressed by name; configured `admin_group_ids` are probed at startup, and member/team lookups are proved on standing, channel, and file checks.\n",
    "- `RoleManagement.Read.Directory` (Microsoft Graph application permission): exposes active Entra directory role assignments; approved by an Entra tenant administrator in Entra; required when `admin_role_ids` is configured, constrained to `admin_role_scope` (default `/`); configured `admin_role_ids` are probed at startup.\n",
    "- `Member.Read.Hidden` (Microsoft Graph application permission): exposes hidden group memberships; approved by an Entra tenant administrator in Entra; grant only when a designated administrator group uses hidden membership.\n",
    "- `Files.Read.All` (Microsoft Graph application permission): exposes read access to tenant OneDrive/SharePoint drive item metadata, effective sharing permissions, and file content (the connector exposes no general URL or file browser to sessions); approved by an Entra tenant administrator in Entra; required for file delivery and audience verification; proved by a normal upload and denial of a restricted upload. Note Microsoft's January 2027 manifest transition to read-only `File.ReadSelected.User` for personal bot downloads; it does not replace Graph `Files.Read.All`.\n",
    "- `Chat.Read.WhereInstalled` (Microsoft Graph application permission, optional): exposes the messages of every chat this app is installed in, the bot's personal chats included; approved by an Entra tenant administrator in Entra; required for personal-chat first-contact checks (`--first`) and for bringing the answer back from a personal-chat question (`--reply-to-me`). Without it those personal-chat operations are refused while shared-space `--reply-to-me` uses the installed RSC history consents and everything else keeps working; proved by asking a consenting colleague a personal-chat question with `--reply-to-me` and seeing the answer arrive with it.\n",
    "- `Sites.Selected` on the SharePoint Online resource (application permission on the dedicated site-reader app only; never grant tenant-wide SharePoint read, write, role management, or `FullControl`): exposes read access to each explicitly granted site; approved by an Entra tenant administrator in Entra, and an authorized site administrator grants that reader app `Read` on each pinned team site outside the connector; proved with a normal channel upload and denial of a restricted upload.\n",
    "- Resource-Specific Consent (RSC) in the app package: `ChannelMessage.Read.Group`, `ChannelMember.Read.Group` and `ChannelSettings.Read.Group` (team channels; the last to find a channel by name) and `ChatMessage.Read.Chat` and `ChatMember.Read.Chat` (group chats). Approved by the team owner or chat owner at app installation or reinstall under tenant policy. Installing RSC makes **unmentioned messages** in consented channels and group chats accessible to build conversation context and return `--reply-to-me` answers. Inspect installed grants through the installing administrator's own surface; do not add permanent app-management permissions.\n",
    "App package and installation: package `app-manifest.json` with `color.png` (192x192) and `outline.png` (32x32) after replacing `<teams-app-id>`, `<bot-app-id>`, and `<company-*>` placeholders. Keep `personal`, `groupChat`, and `team` scopes, `supportsFiles: true`, `webApplicationInfo`, and the RSC permissions intact. Upload and install into each target personal chat, group chat, or team; reinstall after any manifest or permission change. The agent can write first only to people the app is installed for: a Teams administrator can install it for everyone, or a colleague adds it themselves. In a team it writes in the standard channels; private and shared channels are out of its reach.\n",
    "Administrator designations: configure explicit Entra `admin_group_ids` and/or `admin_role_ids` (with `admin_role_scope`). Guest access, team ownership, and granting consent confer no administrator standing.\n",
    "Completion checks (schema validity alone establishes none of these): startup readiness verifies bot/Graph/site-reader token acquisition and configured `admin_group_ids`/`admin_role_ids` mappings, not every directory, history, or file grant. Before reporting setup complete, confirm startup readiness reports ready, verify positive and negative checks in every installed scope, verify a normal upload succeeds while a restricted or cross-audience document is refused, verify role/group revocation takes effect on the next question, verify `instrukt company members` and `instrukt company channels` list what they should, verify a message to a consenting colleague who never wrote to the bot arrives in their personal chat only, and verify shared-space Adaptive Card `TextBlock` origin-marker round trips succeed."
);

/// Static declaration for the `teams` push connector kind.
pub static TEAMS_DECLARATION: Declaration = Declaration {
    key: TEAMS,
    transport: Transport::Push {
        registration_fields: TEAMS_REGISTRATION_FIELDS,
        supports_handshake: false,
        verification_secrets: &[],
    },
    message_chars: TEAMS_MESSAGE_LIMIT,
    setup: TEAMS_SETUP,
    manifest: Some(TEAMS_APP_MANIFEST),
    fields: &[
        Field {
            name: "tenant_id",
            rule: Rule::Identifier {
                required: true,
                default: None,
                format: IdentifierFormat::Guid,
                meaning: "Microsoft Entra tenant ID (GUID) that owns this Teams workspace and bot registration",
            },
        },
        Field {
            name: "app_id",
            rule: Rule::Identifier {
                required: true,
                default: None,
                format: IdentifierFormat::Guid,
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
                format: IdentifierFormat::Guid,
                meaning: "Entra security-enabled group object IDs whose current full tenant members qualify as company administrators",
            },
        },
        Field {
            name: "admin_role_ids",
            rule: Rule::IdentifierSet {
                required: false,
                format: IdentifierFormat::Guid,
                meaning: "Entra directory role definition IDs whose active assignments designate company administrators",
            },
        },
        Field {
            name: "admin_role_scope",
            rule: Rule::Identifier {
                required: false,
                default: Some(DEFAULT_ADMIN_ROLE_SCOPE),
                format: IdentifierFormat::DirectoryScope,
                meaning: "Entra directory scope for active admin role assignments (defaults to tenant-wide `/`)",
            },
        },
        Field {
            name: "site_reader_app_id",
            rule: Rule::Identifier {
                required: false,
                default: None,
                format: IdentifierFormat::Guid,
                meaning: "Dedicated single-tenant SharePoint site-reader Entra application ID for channel file siteGroup resolution",
            },
        },
        Field {
            name: "site_reader_cert_thumbprint",
            rule: Rule::Identifier {
                required: false,
                default: None,
                format: IdentifierFormat::Plain,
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
                format: SHAREPOINT_ORIGIN_FORMAT,
                meaning: "Approved tenant SharePoint HTTPS origin (for example `https://contoso.sharepoint.com`) for site-group lookups and file redirects",
            },
        },
        Field {
            name: "allowed_site_ids",
            rule: Rule::IdentifierSet {
                required: false,
                format: IdentifierFormat::Plain,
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
