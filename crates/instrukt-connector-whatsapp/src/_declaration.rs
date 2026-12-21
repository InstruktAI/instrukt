//! WhatsApp Business Cloud API connector declaration (`WHATSAPP_DECLARATION`):
//! fields, public registration identity, verification-only secret fields,
//! message split budget, and Meta App Dashboard setup guidance.

use instrukt_connector::{
    Declaration, Field, IdentifierFormat, Rule, Transport, conversation_ingress_limits_text,
};

/// The connector kind key under `connectors.<name>.kind` and
/// `ingress.conversations.<route>.kind`.
pub const WHATSAPP: &str = "whatsapp";

/// Default pinned Meta Graph API version used when `api_version` is omitted.
pub const DEFAULT_API_VERSION: &str = "v22.0";

/// WhatsApp Cloud API per-message character limit for free-form text replies.
pub const WHATSAPP_MESSAGE_LIMIT: usize = 4_096;

/// Public registration field identifying one WhatsApp Business phone number on
/// an ingress conversation route.
pub const WHATSAPP_REGISTRATION_FIELDS: &[&str] = &["phone_number_id"];

/// Narrow subset of company connector secret fields resolved solely for inbound
/// webhook handshake and signature verification (never includes `access_token`).
pub const WHATSAPP_VERIFICATION_SECRETS: &[&str] =
    &["app_secret", "previous_app_secret", "verify_token"];

const WHATSAPP_SETUP: &str = concat!(
    "Each named WhatsApp connector binds one verified Meta WhatsApp Business phone number (`phone_number_id`) to a company home. Multiple named WhatsApp connectors in one company home must use distinct `phone_number_id` registrations and routes.\n",
    "Webhook endpoint and public ingress: expose `https://<ingress-host>/hooks/inbound/conversations/<route>` over HTTPS through the company guest's outbound Cloudflare Tunnel (`instrukt ingress provision`) pointing to the guest's local loopback `instrukt webhooks serve`. Keep edge limits at or below ",
    conversation_ingress_limits_text!(),
    ". Because Meta webhooks require company-held verification secrets, the route must be guest-local (`computer == ingress.computer`).\n",
    "Meta App Dashboard setup:\n",
    "- In your Meta App under WhatsApp -> Configuration, set Callback URL to `https://<ingress-host>/hooks/inbound/conversations/<route>` and Verify token to the value stored in your company `verify_token` secret.\n",
    "- Subscribe to the `messages` webhook field on the WhatsApp Business Account.\n",
    "- Configure `admit: public_visitors` on the company connector to route customer chats through the zero-AI email verification wall, jailed help-desk procedure, and verified-email late-reply fallback when Meta's 24-hour customer-service window closes (`131047`). Under internal `members` or `admins_only` admission, WhatsApp fails closed.\n",
    "Credentials and secret custody (store with `instrukt secrets set <NAME> --company <name>`; never commit or print secret values):\n",
    "- `access_token`: permanent/system-user Meta Cloud API bearer token for posting replies, marking messages read, and fetching admitted media (never exposed to ingress webhook verification).\n",
    "- `app_secret`: Meta App Secret used for constant-time `X-Hub-Signature-256` HMAC verification of raw webhook POST bodies.\n",
    "- `previous_app_secret` (optional): prior Meta App Secret accepted alongside `app_secret` during zero-downtime secret rotation.\n",
    "- `verify_token`: secret token matched in constant time during Meta's `GET` webhook subscription verification handshake."
);

/// Static declaration for the `whatsapp` push connector kind.
pub static WHATSAPP_DECLARATION: Declaration = Declaration {
    key: WHATSAPP,
    transport: Transport::Push {
        registration_fields: WHATSAPP_REGISTRATION_FIELDS,
        supports_handshake: true,
        verification_secrets: WHATSAPP_VERIFICATION_SECRETS,
    },
    message_chars: WHATSAPP_MESSAGE_LIMIT,
    setup: WHATSAPP_SETUP,
    manifest: None,
    fields: &[
        Field {
            name: "phone_number_id",
            rule: Rule::Identifier {
                required: true,
                default: None,
                format: IdentifierFormat::Plain,
                meaning: "Meta WhatsApp Business phone number ID (ASCII digits) served by this connector",
            },
        },
        Field {
            name: "access_token",
            rule: Rule::SecretReference {
                required: true,
                source: "Meta Cloud API access token (referenced via ${SECRET_NAME} in company secrets)",
            },
        },
        Field {
            name: "app_secret",
            rule: Rule::SecretReference {
                required: true,
                source: "Meta App Secret used for X-Hub-Signature-256 webhook verification (referenced via ${SECRET_NAME} in company secrets)",
            },
        },
        Field {
            name: "previous_app_secret",
            rule: Rule::SecretReference {
                required: false,
                source: "Optional prior Meta App Secret accepted during zero-downtime webhook secret rotation (referenced via ${SECRET_NAME} in company secrets)",
            },
        },
        Field {
            name: "verify_token",
            rule: Rule::SecretReference {
                required: true,
                source: "Webhook subscription verification token matched during Meta GET handshake (referenced via ${SECRET_NAME} in company secrets)",
            },
        },
        Field {
            name: "api_version",
            rule: Rule::Identifier {
                required: false,
                default: Some(DEFAULT_API_VERSION),
                format: IdentifierFormat::Plain,
                meaning: "Meta Graph API version segment such as `v22.0` (defaults to `v22.0`)",
            },
        },
    ],
};

/// Strict validation of a Meta WhatsApp Business `phone_number_id` (1..=32
/// ASCII digits) so URL path interpolation can never traverse paths.
pub fn is_valid_phone_number_id(value: &str) -> bool {
    (1..=32).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

/// Strict validation of a Meta Graph API version segment (`v<digits>.<digits>`).
pub fn is_valid_api_version(value: &str) -> bool {
    let Some(rest) = value.strip_prefix('v') else {
        return false;
    };
    let Some((major, minor)) = rest.split_once('.') else {
        return false;
    };
    (1..=3).contains(&major.len())
        && (1..=3).contains(&minor.len())
        && major.bytes().all(|b| b.is_ascii_digit())
        && minor.bytes().all(|b| b.is_ascii_digit())
}

/// Strict validation of a Meta media object ID (1..=128 ASCII alphanumeric,
/// `-`, or `_` characters) so URL path interpolation cannot traverse paths.
pub fn is_valid_media_id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Strict validation of a WhatsApp customer ID (`wa_id`: 1..=32 ASCII digits).
pub fn is_valid_wa_id(value: &str) -> bool {
    (1..=32).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}
