//! Telegram Bot API connector (`telegram-conversations` spec):
//! - Outbound-only long-polling intake (`getUpdates`) with no public webhook
//!   endpoint for Telegram traffic.
//! - Private 1:1 human-authored chat intake preserving stable numeric sender
//!   IDs, display names, and credential-free `file_id` attachment locators.
//! - Fail-closed workspace admission (`Admission::NotOwn`); public customer
//!   intake routes through the company's `admit: public_visitors` flow.
//! - Markdown-to-HTML replies with plain-text fallback on entity rejection,
//!   explicit closed-channel classification, typing indicators, and strict
//!   bot-token redaction across all diagnostics.

mod _api;
mod _connector;
mod _declaration;
mod _files;
mod _format;
mod _outside;

pub use _connector::{TelegramConnector, TelegramKind};
pub use _declaration::{TELEGRAM, TELEGRAM_DECLARATION, TELEGRAM_MESSAGE_LIMIT};
pub use _outside::{API_URL_SETTING, TelegramEndpoint, TelegramError};
