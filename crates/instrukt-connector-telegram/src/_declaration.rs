//! Telegram connector declaration (`TELEGRAM_DECLARATION`): fields, message
//! character limit, and setup guidance.

use instrukt_connector::{Declaration, Field, Rule, Transport};

/// The connector kind key under `connectors.<name>.kind`.
pub const TELEGRAM: &str = "telegram";

/// Telegram Bot API's per-message text limit in Unicode characters.
pub const TELEGRAM_MESSAGE_LIMIT: usize = 4_096;

const TELEGRAM_SETUP: &str = "\
Each named Telegram connector uses its own dedicated bot created with `@BotFather` (`/newbot`) and its own `handle` (for example `handle: \"@support\"`). Never reuse the same bot token across two connectors or alongside another polling consumer or active webhook: Telegram refuses concurrent `getUpdates` consumers with `409 Conflict` and blocks polling while a webhook is set.\n\
Credentials and secret custody (never paste tokens into config files, logs, or chat): store the BotFather HTTP API token in company secrets via private entry (`instrukt secrets set <NAME> --company <name>`) and reference it in `bot_token: ${NAME}`.\n\
Admission and public help desk: Telegram has no company workspace membership, so connectors left at `admit: members` or `admit: admins_only` refuse every sender fail-closed. To serve external customers on Telegram, set `admit: public_visitors` on the connector and configure the company's `visitor-assistance` prerequisites (jailed runtime, outbound email, and the public HTTPS verification landing page under `ingress.url`).\n\
Outbound-only transport: the Telegram connector connects outward via long polling (`getUpdates`) and requires no public webhook endpoint or inbound port for Telegram itself (public visitor email verification still uses `visitor-assistance`'s public HTTPS landing page).\n\
Multiple bots per company: add additional named entries under `connectors.<name>` with `kind: telegram`, each with its own `handle`, `bot_token`, and `admit` policy.\n\
Completion checks: confirm operator status reports the connector connected with no `401` or `409` error, send a 1:1 private message (or `/start`) to the bot, and verify that visitor handling or refusal matches the declared `admit` policy.";

/// Static declaration for the `telegram` outbound long-polling connector kind.
pub static TELEGRAM_DECLARATION: Declaration = Declaration {
    key: TELEGRAM,
    transport: Transport::Connection,
    message_chars: TELEGRAM_MESSAGE_LIMIT,
    setup: TELEGRAM_SETUP,
    manifest: None,
    fields: &[Field {
        name: "bot_token",
        rule: Rule::SecretReference {
            required: true,
            source: "the BotFather HTTP API token for this Telegram bot (referenced via ${SECRET_NAME})",
        },
    }],
};
