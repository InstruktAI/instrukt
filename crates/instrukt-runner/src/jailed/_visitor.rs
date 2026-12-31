//! Channel-neutral public visitor assistance persistence & verifier contract
//! inside `state/helpdesk.db` (`project/instrukt/spec/feature/company/visitor-assistance`,
//! `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`).
//!
//! Owns:
//! - Deterministic email-wall channel state (`helpdesk_channels`)
//! - Cryptographically random single-use expiring verification tokens stored
//!   only as SHA-256 digests (`helpdesk_verification_tokens`)
//! - Per-conversation & per-target-email verification send throttling
//! - Atomic cross-channel UTC daily AI turn accounting (`helpdesk_daily_usage`)
//! - Idempotent inbound message deduplication (`helpdesk_processed_messages`)
//! - Published `consume_verification_token` verifier contract shared by the
//!   loopback ingress receiver (`/hooks/inbound/helpdesk/verify/<token>`) and
//!   downstream channel connectors (such as `website-chat-widget`).

use instrukt_core::config::HelpdeskRetentionConfig;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, Row, params};
use jiff::{SignedDuration, Timestamp};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::_helpdesk_db::HelpdeskStore;
use super::_lifecycle::normalize_email;
use crate::state::{self, StateError};

/// Maximum verification emails sent for a single conversation within one
/// throttle window (`VERIFICATION_THROTTLE_WINDOW`).
pub const MAX_VERIFICATION_SENDS_PER_CONVERSATION: i64 = 3;

/// Maximum verification emails sent to one canonical target email address
/// across all conversations of a company within one throttle window.
pub const MAX_VERIFICATION_SENDS_PER_EMAIL: i64 = 5;

/// Sliding window for verification-email send throttling (15 minutes).
pub const VERIFICATION_THROTTLE_WINDOW: SignedDuration = SignedDuration::from_secs(15 * 60);

/// Minimum spacing between two consecutive verification sends for the same
/// conversation (30 seconds).
pub const MIN_CONVERSATION_VERIFICATION_SPACING: SignedDuration = SignedDuration::from_secs(30);

/// Raw verification token byte length (256 bits of CSPRNG entropy -> 64 lowercase hex chars).
const RAW_TOKEN_BYTES: usize = 32;
const RAW_TOKEN_HEX_LEN: usize = RAW_TOKEN_BYTES * 2;

/// Deterministic email-wall & hand-over state of one visitor channel conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisitorChannelState {
    Greeted,
    AwaitingVerification,
    AwaitingHuman,
    Verified,
    HandedOver,
}

impl VisitorChannelState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Greeted => "greeted",
            Self::AwaitingVerification => "awaiting_verification",
            Self::AwaitingHuman => "awaiting_human",
            Self::Verified => "verified",
            Self::HandedOver => "handed_over",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "greeted" => Some(Self::Greeted),
            "awaiting_verification" => Some(Self::AwaitingVerification),
            "awaiting_human" => Some(Self::AwaitingHuman),
            "verified" => Some(Self::Verified),
            "handed_over" => Some(Self::HandedOver),
            _ => None,
        }
    }
}

/// Lifecycle state of the automatic opening jailed turn triggered once an
/// email-verification link is clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpeningTurnStatus {
    None,
    Pending,
    Completed,
}

impl OpeningTurnStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pending => "pending",
            Self::Completed => "completed",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "none" => Some(Self::None),
            "pending" => Some(Self::Pending),
            "completed" => Some(Self::Completed),
            _ => None,
        }
    }
}

/// Persisted visitor channel record from `helpdesk_channels`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpdeskChannelRecord {
    pub channel_ref: String,
    pub company: ProjectSlug,
    pub connector: String,
    pub conversation: String,
    pub sender_id: String,
    pub sender_display: Option<String>,
    pub reply_context_json: Option<String>,
    pub state: VisitorChannelState,
    pub verified_email: Option<String>,
    pub verified_at: Option<String>,
    pub customer_id: Option<String>,
    pub customer_summary: Option<String>,
    pub jailed_conversation_id: Option<String>,
    pub pending_opening_text: Option<String>,
    pub opening_turn_status: OpeningTurnStatus,
    pub opening_request_id: Option<String>,
    pub handover_reason: Option<String>,
    pub handover_turn_id: Option<String>,
    pub last_owner_notified_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Persisted cross-channel daily AI turn counter from `helpdesk_daily_usage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyUsageRecord {
    pub company: ProjectSlug,
    pub verified_email: String,
    pub utc_day: String,
    pub turn_count: u32,
    pub updated_at: String,
}

/// Freshly minted verification challenge (the raw token is returned solely to
/// build the outbound verification email URL and is never persisted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationChallenge {
    pub challenge_id: String,
    pub raw_token: String,
    pub email: String,
    pub expires_at: Timestamp,
}

/// Outcome of attempting to mint a new verification challenge for a channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MintVerificationOutcome {
    Issued(VerificationChallenge),
    Throttled,
}

/// Authoritative channel link returned when a verification token is atomically
/// consumed (`consume_verification_token`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedChannelLink {
    pub channel_ref: String,
    pub challenge_id: String,
    pub company: ProjectSlug,
    pub connector: String,
    pub conversation: String,
    pub sender_id: String,
    pub email: String,
    pub pending_opening_text: Option<String>,
    pub opening_request_id: String,
    pub reply_context_json: Option<String>,
}

/// Outcome of presenting a verification token to [`consume_verification_token`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerificationOutcome {
    Verified(Box<VerifiedChannelLink>),
    InvalidOrExpired,
    AlreadyUsed,
}

/// Outcome of recording a non-email human-waiting message against the quiet
/// cooldown window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HumanWaitingOutcome {
    pub should_notify_owner: bool,
    pub should_reply_visitor: bool,
}

/// Outcome of atomically checking and reserving one slot against the per-person
/// UTC daily AI turn cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DailyCapDecision {
    Allowed { used_today: u32, cap: u32 },
    LimitReached { used_today: u32, cap: u32 },
}

/// Channel identity metadata supplied when recording or updating a channel row.
pub struct VisitorChannelInput<'a> {
    pub company: &'a ProjectSlug,
    pub connector: &'a str,
    pub conversation: &'a str,
    pub sender_id: &'a str,
    pub sender_display: Option<&'a str>,
    pub reply_context_json: Option<&'a str>,
}

/// Formats `ts` as a canonical UTC calendar day `YYYY-MM-DD`.
pub fn utc_day_string(ts: Timestamp) -> String {
    ts.to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .date()
        .to_string()
}

/// Whether `raw_token` has the exact fixed syntax of a minted 256-bit hex token.
pub fn is_valid_verification_token_syntax(raw_token: &str) -> bool {
    raw_token.len() == RAW_TOKEN_HEX_LEN
        && raw_token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Computes the hex SHA-256 digest persisted in `helpdesk_verification_tokens`.
pub fn hash_verification_token(raw_token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw_token.as_bytes());
    hex::encode(hasher.finalize())
}

/// Deterministic, zero-AI email address detector for visitor email-wall inputs.
///
/// Inspects whitespace-delimited tokens (stripping ordinary outer delimiters
/// such as `<...>`, `(...)`, `,`, `.`, `;`, `:`, `!`, `?`, quotes) and returns
/// the canonical lowercased email address ONLY when the message contains
/// exactly one syntactically valid email address (refusing URLs with `://` and
/// ambiguous multi-email messages). Zero NLP or semantic heuristics.
pub fn extract_email_address(text: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for raw_token in text.split_whitespace() {
        if raw_token.contains("://") {
            continue;
        }
        let cleaned = raw_token.trim_matches(|c: char| {
            matches!(
                c,
                '<' | '>' | '(' | ')' | '[' | ']' | ',' | '.' | ';' | ':' | '!' | '?' | '"' | '\''
            )
        });
        let cleaned = cleaned
            .strip_prefix("mailto:")
            .or_else(|| cleaned.strip_prefix("MAILTO:"))
            .unwrap_or(cleaned);
        if !cleaned.contains('@') {
            continue;
        }
        let Ok(canonical) = normalize_email(cleaned) else {
            continue;
        };
        let Some((local, domain)) = canonical.split_once('@') else {
            continue;
        };
        // Reject stray punctuation in local/domain labels that normalize_email permits.
        if local.starts_with('.')
            || local.ends_with('.')
            || local.contains("..")
            || domain.contains("..")
            || !domain.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            continue;
        }
        // Require a sensible TLD of at least 2 ASCII letters.
        let tld = domain.rsplit('.').next().unwrap_or("");
        if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        match &found {
            None => found = Some(canonical),
            Some(prev) if prev == &canonical => {}
            Some(_) => return None,
        }
    }
    found
}

/// Whether `channel` currently holds an active, unexpired verified email link
/// under `retention.verified_links` at `now`.
pub fn is_verified_link_active(
    channel: &HelpdeskChannelRecord,
    retention: HelpdeskRetentionConfig,
    now: Timestamp,
) -> bool {
    if channel.verified_email.is_none() {
        return false;
    }
    let Some(verified_at) = channel
        .verified_at
        .as_deref()
        .and_then(|s| s.parse::<Timestamp>().ok())
    else {
        return false;
    };
    let cutoff = now
        .checked_sub(retention.verified_links)
        .unwrap_or(Timestamp::MIN);
    verified_at >= cutoff
}

/// Whether `channel` currently holds an active, unexpired verified email link
/// bound specifically to `sender_id` under `retention.verified_links` at `now`.
pub fn is_verified_link_active_for_sender(
    channel: &HelpdeskChannelRecord,
    sender_id: &str,
    retention: HelpdeskRetentionConfig,
    now: Timestamp,
) -> bool {
    channel.sender_id == sender_id && is_verified_link_active(channel, retention, now)
}

pub fn channel_ref_for(
    company: &ProjectSlug,
    connector: &str,
    conversation: &str,
    sender_id: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(company.as_str().as_bytes());
    hasher.update([0]);
    hasher.update(connector.as_bytes());
    hasher.update([0]);
    hasher.update(conversation.as_bytes());
    hasher.update([0]);
    hasher.update(sender_id.as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("hdch_{}", &digest[..20])
}

fn random_hex(bytes_len: usize) -> Result<String, StateError> {
    let rng = SystemRandom::new();
    let mut buf = vec![0u8; bytes_len];
    rng.fill(&mut buf).map_err(|_| StateError::InvalidFile {
        path: std::path::PathBuf::from("helpdesk.db"),
        message: "system CSPRNG unavailable while minting verification token".into(),
    })?;
    Ok(hex::encode(buf))
}

pub(crate) fn row_to_channel(
    path: &std::path::Path,
    r: &Row<'_>,
) -> Result<HelpdeskChannelRecord, StateError> {
    let channel_ref: String = r.get(0).map_err(state::sql(path))?;
    let company_raw: String = r.get(1).map_err(state::sql(path))?;
    let connector: String = r.get(2).map_err(state::sql(path))?;
    let conversation: String = r.get(3).map_err(state::sql(path))?;
    let sender_id: String = r.get(4).map_err(state::sql(path))?;
    let sender_display: Option<String> = r.get(5).map_err(state::sql(path))?;
    let reply_context_json: Option<String> = r.get(6).map_err(state::sql(path))?;
    let state_raw: String = r.get(7).map_err(state::sql(path))?;
    let verified_email: Option<String> = r.get(8).map_err(state::sql(path))?;
    let verified_at: Option<String> = r.get(9).map_err(state::sql(path))?;
    let customer_id: Option<String> = r.get(10).map_err(state::sql(path))?;
    let customer_summary: Option<String> = r.get(11).map_err(state::sql(path))?;
    let jailed_conversation_id: Option<String> = r.get(12).map_err(state::sql(path))?;
    let pending_opening_text: Option<String> = r.get(13).map_err(state::sql(path))?;
    let opening_raw: String = r.get(14).map_err(state::sql(path))?;
    let opening_request_id: Option<String> = r.get(15).map_err(state::sql(path))?;
    let handover_reason: Option<String> = r.get(16).map_err(state::sql(path))?;
    let handover_turn_id: Option<String> = r.get(17).map_err(state::sql(path))?;
    let last_owner_notified_at: Option<String> = r.get(18).map_err(state::sql(path))?;
    let created_at: String = r.get(19).map_err(state::sql(path))?;
    let updated_at: String = r.get(20).map_err(state::sql(path))?;

    let company = ProjectSlug::parse(&company_raw).map_err(|_| {
        StateError::Db(instrukt_core::state_db::StateDbError::Invalid {
            path: path.to_path_buf(),
            message: format!("invalid company slug `{company_raw}` in helpdesk_channels"),
        })
    })?;
    let state = VisitorChannelState::parse(&state_raw).ok_or_else(|| {
        StateError::Db(instrukt_core::state_db::StateDbError::Invalid {
            path: path.to_path_buf(),
            message: format!("invalid state `{state_raw}` in helpdesk_channels"),
        })
    })?;
    let opening_turn_status = OpeningTurnStatus::parse(&opening_raw).ok_or_else(|| {
        StateError::Db(instrukt_core::state_db::StateDbError::Invalid {
            path: path.to_path_buf(),
            message: format!("invalid opening_turn_status `{opening_raw}` in helpdesk_channels"),
        })
    })?;

    Ok(HelpdeskChannelRecord {
        channel_ref,
        company,
        connector,
        conversation,
        sender_id,
        sender_display,
        reply_context_json,
        state,
        verified_email,
        verified_at,
        customer_id,
        customer_summary,
        jailed_conversation_id,
        pending_opening_text,
        opening_turn_status,
        opening_request_id,
        handover_reason,
        handover_turn_id,
        last_owner_notified_at,
        created_at,
        updated_at,
    })
}

const CHANNEL_SELECT: &str = "SELECT channel_ref, company, connector, conversation, sender_id,
        sender_display, reply_context_json, state, verified_email, verified_at,
        customer_id, customer_summary, jailed_conversation_id, pending_opening_text,
        opening_turn_status, opening_request_id, handover_reason, handover_turn_id,
        last_owner_notified_at, created_at, updated_at
 FROM helpdesk_channels";

/// Atomically claims `(company, connector, conversation, message_id)` so NATS
/// redeliveries never double-greet, double-email, double-notify, or double-charge.
/// Returns `true` if newly claimed, `false` if already processed.
pub fn claim_processed_message(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    connector: &str,
    conversation: &str,
    message_id: &str,
    now: Timestamp,
) -> Result<bool, StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO helpdesk_processed_messages
                     (company, connector, conversation, message_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![company.as_str(), connector, conversation, message_id, ts],
            )
            .map_err(state::sql(&path))?;
        Ok(inserted == 1)
    })
}

/// Releases an earlier message claim when a transient failure prevented the
/// handler from completing delivery so a subsequent retry can process it.
pub fn unclaim_processed_message(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    connector: &str,
    conversation: &str,
    message_id: &str,
) -> Result<(), StateError> {
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "DELETE FROM helpdesk_processed_messages
             WHERE company = ?1 AND connector = ?2 AND conversation = ?3 AND message_id = ?4",
            params![company.as_str(), connector, conversation, message_id],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

pub fn load_channel(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    connector: &str,
    conversation: &str,
    sender_id: &str,
) -> Result<Option<HelpdeskChannelRecord>, StateError> {
    let sql = format!(
        "{CHANNEL_SELECT} WHERE company = ?1 AND connector = ?2 AND conversation = ?3 AND sender_id = ?4"
    );
    let found = helpdesk.read(|conn, path| {
        let mut stmt = conn.prepare(&sql).map_err(state::sql(path))?;
        let mut rows = stmt
            .query(params![
                company.as_str(),
                connector,
                conversation,
                sender_id
            ])
            .map_err(state::sql(path))?;
        match rows.next().map_err(state::sql(path))? {
            Some(row) => row_to_channel(path, row).map(Some),
            None => Ok(None),
        }
    })?;
    Ok(found.flatten())
}

pub fn load_channel_by_ref(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    channel_ref: &str,
) -> Result<Option<HelpdeskChannelRecord>, StateError> {
    let sql = format!("{CHANNEL_SELECT} WHERE company = ?1 AND channel_ref = ?2");
    let found = helpdesk.read(|conn, path| {
        let mut stmt = conn.prepare(&sql).map_err(state::sql(path))?;
        let mut rows = stmt
            .query(params![company.as_str(), channel_ref])
            .map_err(state::sql(path))?;
        match rows.next().map_err(state::sql(path))? {
            Some(row) => row_to_channel(path, row).map(Some),
            None => Ok(None),
        }
    })?;
    Ok(found.flatten())
}

pub fn list_channels(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
) -> Result<Vec<HelpdeskChannelRecord>, StateError> {
    let sql = format!("{CHANNEL_SELECT} WHERE company = ?1 ORDER BY updated_at DESC");
    let found = helpdesk.read(|conn, path| {
        let mut stmt = conn.prepare(&sql).map_err(state::sql(path))?;
        let mut rows = stmt
            .query(params![company.as_str()])
            .map_err(state::sql(path))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(state::sql(path))? {
            out.push(row_to_channel(path, row)?);
        }
        Ok(out)
    })?;
    Ok(found.unwrap_or_default())
}

pub fn list_pending_opening_channels(
    helpdesk: &HelpdeskStore,
) -> Result<Vec<HelpdeskChannelRecord>, StateError> {
    let sql =
        format!("{CHANNEL_SELECT} WHERE opening_turn_status = 'pending' ORDER BY updated_at ASC");
    let found = helpdesk.read(|conn, path| {
        let mut stmt = conn.prepare(&sql).map_err(state::sql(path))?;
        let mut rows = stmt.query([]).map_err(state::sql(path))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(state::sql(path))? {
            out.push(row_to_channel(path, row)?);
        }
        Ok(out)
    })?;
    Ok(found.unwrap_or_default())
}

/// Inserts or refreshes a newly contacted unverified channel in `greeted`
/// state, storing the visitor's initial text as `pending_opening_text` so it
/// can be answered automatically once they verify their email.
pub fn record_initial_greeting(
    helpdesk: &HelpdeskStore,
    input: &VisitorChannelInput<'_>,
    initial_text: &str,
    now: Timestamp,
) -> Result<String, StateError> {
    let cref = channel_ref_for(
        input.company,
        input.connector,
        input.conversation,
        input.sender_id,
    );
    let ts = now.to_string();
    let trimmed = initial_text.trim();
    let opening = (!trimmed.is_empty()).then_some(trimmed);
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "INSERT INTO helpdesk_channels (
                 channel_ref, company, connector, conversation, sender_id,
                 sender_display, reply_context_json, state, pending_opening_text,
                 created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'greeted', ?8, ?9, ?9)
             ON CONFLICT(company, connector, conversation, sender_id) DO UPDATE SET
                 sender_display = COALESCE(excluded.sender_display, helpdesk_channels.sender_display),
                 reply_context_json = COALESCE(excluded.reply_context_json, helpdesk_channels.reply_context_json),
                 state = 'greeted',
                 verified_email = NULL,
                 verified_at = NULL,
                 customer_id = NULL,
                 customer_summary = NULL,
                 jailed_conversation_id = NULL,
                 pending_opening_text = COALESCE(excluded.pending_opening_text, helpdesk_channels.pending_opening_text),
                 opening_turn_status = 'none',
                 opening_request_id = NULL,
                 handover_reason = NULL,
                 handover_turn_id = NULL,
                 updated_at = excluded.updated_at",
            params![
                cref,
                input.company.as_str(),
                input.connector,
                input.conversation,
                input.sender_id,
                input.sender_display,
                input.reply_context_json,
                opening,
                ts,
            ],
        )
        .map_err(state::sql(&path))?;
        Ok(cref)
    })
}

/// Records an unverified human-request / non-email follow-up OR a message
/// arriving while already handed over, enforcing the quiet cooldown window.
pub fn record_human_waiting(
    helpdesk: &HelpdeskStore,
    input: &VisitorChannelInput<'_>,
    quiet_window: SignedDuration,
    keep_handed_over: bool,
    now: Timestamp,
) -> Result<HumanWaitingOutcome, StateError> {
    let cref = channel_ref_for(
        input.company,
        input.connector,
        input.conversation,
        input.sender_id,
    );
    let ts = now.to_string();
    let target_state = if keep_handed_over {
        VisitorChannelState::HandedOver.as_str()
    } else {
        VisitorChannelState::AwaitingHuman.as_str()
    };
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let prev_notified: Option<String> = tx
            .query_row(
                "SELECT last_owner_notified_at FROM helpdesk_channels
                 WHERE company = ?1 AND connector = ?2 AND conversation = ?3 AND sender_id = ?4",
                params![
                    input.company.as_str(),
                    input.connector,
                    input.conversation,
                    input.sender_id,
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(state::sql(&path))?
            .flatten();

        let within_cooldown = prev_notified
            .as_deref()
            .and_then(|s| s.parse::<Timestamp>().ok())
            .is_some_and(|last| {
                let elapsed = now.duration_since(last);
                elapsed >= SignedDuration::ZERO && elapsed < quiet_window
            });

        let next_notified = if within_cooldown {
            prev_notified
        } else {
            Some(ts.clone())
        };

        tx.execute(
            "INSERT INTO helpdesk_channels (
                 channel_ref, company, connector, conversation, sender_id,
                 sender_display, reply_context_json, state, last_owner_notified_at,
                 created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
             ON CONFLICT(company, connector, conversation, sender_id) DO UPDATE SET
                 sender_display = COALESCE(excluded.sender_display, helpdesk_channels.sender_display),
                 reply_context_json = COALESCE(excluded.reply_context_json, helpdesk_channels.reply_context_json),
                 state = excluded.state,
                 last_owner_notified_at = excluded.last_owner_notified_at,
                 updated_at = excluded.updated_at",
            params![
                cref,
                input.company.as_str(),
                input.connector,
                input.conversation,
                input.sender_id,
                input.sender_display,
                input.reply_context_json,
                target_state,
                next_notified,
                ts,
            ],
        )
        .map_err(state::sql(&path))?;

        Ok(HumanWaitingOutcome {
            should_notify_owner: !within_cooldown,
            should_reply_visitor: !within_cooldown && !keep_handed_over,
        })
    })
}

/// Atomically enforces per-channel-sender and per-target-email throttling,
/// invalidates any unused prior token for this `(company, connector, conversation, sender)`,
/// and mints a fresh CSPRNG single-use expiring verification challenge
/// (persisting only its SHA-256 hash).
pub fn mint_verification_token(
    helpdesk: &HelpdeskStore,
    input: &VisitorChannelInput<'_>,
    raw_email: &str,
    ttl: SignedDuration,
    now: Timestamp,
) -> Result<MintVerificationOutcome, StateError> {
    let canonical_email = normalize_email(raw_email).map_err(|msg| {
        StateError::Db(instrukt_core::state_db::StateDbError::Invalid {
            path: std::path::PathBuf::from("helpdesk.db"),
            message: msg,
        })
    })?;
    let cref = channel_ref_for(
        input.company,
        input.connector,
        input.conversation,
        input.sender_id,
    );
    let raw_token = random_hex(RAW_TOKEN_BYTES)?;
    let token_hash = hash_verification_token(&raw_token);
    let challenge_id = format!("hdv_{}", random_hex(12)?);
    let expires_at = now.checked_add(ttl).unwrap_or(now);
    let ts = now.to_string();
    let expires_str = expires_at.to_string();

    helpdesk.write(|tx| {
        let path = state::db_path(tx);

        // 1. Check per-(conversation, sender) throttle.
        let conv_throttle: Option<(Option<String>, Option<String>, i64)> = tx
            .query_row(
                "SELECT last_verification_sent_at, verification_window_start, verification_window_count
                 FROM helpdesk_channels
                 WHERE company = ?1 AND connector = ?2 AND conversation = ?3 AND sender_id = ?4",
                params![
                    input.company.as_str(),
                    input.connector,
                    input.conversation,
                    input.sender_id,
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(state::sql(&path))?;

        let (next_conv_win_start, next_conv_count) = if let Some((last_sent, win_start, count)) = conv_throttle {
            if let Some(last_ts) = last_sent.as_deref().and_then(|s| s.parse::<Timestamp>().ok()) {
                let since = now.duration_since(last_ts);
                if since >= SignedDuration::ZERO && since < MIN_CONVERSATION_VERIFICATION_SPACING {
                    return Ok(MintVerificationOutcome::Throttled);
                }
            }
            let in_window = win_start
                .as_deref()
                .and_then(|s| s.parse::<Timestamp>().ok())
                .is_some_and(|start| {
                    let elapsed = now.duration_since(start);
                    elapsed >= SignedDuration::ZERO && elapsed < VERIFICATION_THROTTLE_WINDOW
                });
            if in_window {
                if count >= MAX_VERIFICATION_SENDS_PER_CONVERSATION {
                    return Ok(MintVerificationOutcome::Throttled);
                }
                (win_start.unwrap_or_else(|| ts.clone()), count + 1)
            } else {
                (ts.clone(), 1)
            }
        } else {
            (ts.clone(), 1)
        };

        // 2. Check per-target-email throttle across all conversations of this company.
        let email_throttle: Option<(String, i64)> = tx
            .query_row(
                "SELECT window_start, send_count FROM helpdesk_email_throttles
                 WHERE company = ?1 AND email = ?2",
                params![input.company.as_str(), canonical_email],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(state::sql(&path))?;

        let (next_email_win_start, next_email_count) = if let Some((win_start, count)) = email_throttle {
            let in_window = win_start
                .parse::<Timestamp>()
                .ok()
                .is_some_and(|start| {
                    let elapsed = now.duration_since(start);
                    elapsed >= SignedDuration::ZERO && elapsed < VERIFICATION_THROTTLE_WINDOW
                });
            if in_window {
                if count >= MAX_VERIFICATION_SENDS_PER_EMAIL {
                    return Ok(MintVerificationOutcome::Throttled);
                }
                (win_start, count + 1)
            } else {
                (ts.clone(), 1)
            }
        } else {
            (ts.clone(), 1)
        };

        // 3. Invalidate any prior unused verification tokens for this (conversation, sender).
        tx.execute(
            "DELETE FROM helpdesk_verification_tokens
             WHERE company = ?1 AND connector = ?2 AND conversation = ?3
               AND sender_id = ?4 AND consumed_at IS NULL",
            params![
                input.company.as_str(),
                input.connector,
                input.conversation,
                input.sender_id,
            ],
        )
        .map_err(state::sql(&path))?;

        // 4. Upsert channel in `awaiting_verification` state and update throttles.
        tx.execute(
            "INSERT INTO helpdesk_channels (
                 channel_ref, company, connector, conversation, sender_id,
                 sender_display, reply_context_json, state,
                 last_verification_sent_at, verification_window_start, verification_window_count,
                 created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'awaiting_verification', ?8, ?9, ?10, ?8, ?8)
             ON CONFLICT(company, connector, conversation, sender_id) DO UPDATE SET
                 sender_display = COALESCE(excluded.sender_display, helpdesk_channels.sender_display),
                 reply_context_json = COALESCE(excluded.reply_context_json, helpdesk_channels.reply_context_json),
                 state = 'awaiting_verification',
                 last_verification_sent_at = excluded.last_verification_sent_at,
                 verification_window_start = excluded.verification_window_start,
                 verification_window_count = excluded.verification_window_count,
                 updated_at = excluded.updated_at",
            params![
                cref,
                input.company.as_str(),
                input.connector,
                input.conversation,
                input.sender_id,
                input.sender_display,
                input.reply_context_json,
                ts,
                next_conv_win_start,
                next_conv_count,
            ],
        )
        .map_err(state::sql(&path))?;

        tx.execute(
            "INSERT INTO helpdesk_email_throttles
                 (company, email, window_start, send_count, last_sent_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(company, email) DO UPDATE SET
                 window_start = excluded.window_start,
                 send_count = excluded.send_count,
                 last_sent_at = excluded.last_sent_at",
            params![
                input.company.as_str(),
                canonical_email,
                next_email_win_start,
                next_email_count,
                ts,
            ],
        )
        .map_err(state::sql(&path))?;

        // 5. Insert hashed single-use token (never storing raw_token).
        tx.execute(
            "INSERT INTO helpdesk_verification_tokens
                 (challenge_id, token_hash, company, connector, conversation, sender_id, email, expires_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                challenge_id,
                token_hash,
                input.company.as_str(),
                input.connector,
                input.conversation,
                input.sender_id,
                canonical_email,
                expires_str,
                ts,
            ],
        )
        .map_err(state::sql(&path))?;

        Ok(MintVerificationOutcome::Issued(VerificationChallenge {
            challenge_id,
            raw_token,
            email: canonical_email,
            expires_at,
        }))
    })
}

/// Revokes an unconsumed challenge when outbound SMTP submission failed before
/// acceptance, so a broken SMTP attempt does not leave an orphaned challenge.
pub fn revoke_verification_challenge(
    helpdesk: &HelpdeskStore,
    challenge_id: &str,
) -> Result<(), StateError> {
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "DELETE FROM helpdesk_verification_tokens
             WHERE challenge_id = ?1 AND consumed_at IS NULL",
            params![challenge_id],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Published channel-neutral email-wall verifier contract consumable by both
/// the loopback ingress landing route (`/hooks/inbound/helpdesk/verify/<token>`)
/// and channel connectors hosting their own landing surface (such as
/// `website-chat-widget`).
///
/// Atomically validates token syntax, expiry, and single-use consumption in
/// `state/helpdesk.db`, links `(company, connector, conversation, sender)` to
/// the canonical lowercased verified email, resets `jailed_conversation_id` if
/// the channel previously belonged to a different email (preventing cross-email
/// transcript disclosure), and marks `opening_turn_status = 'pending'` with a
/// stable `opening_request_id` derived from `challenge_id`.
pub fn consume_verification_token(
    home: &Home,
    raw_token: &str,
    now: Timestamp,
) -> Result<VerificationOutcome, StateError> {
    consume_verification_token_scoped(home, None, raw_token, now)
}

/// Scoped variant of [`consume_verification_token`] for connector-hosted
/// verification endpoints (such as `/chat/<connector>/verify/<token>`):
/// refuses tokens belonging to another company, another connector, or a
/// mismatched expected sender **before** consuming or mutating any token state.
pub fn consume_verification_token_for_connector(
    home: &Home,
    expected_company: &ProjectSlug,
    expected_connector: &str,
    expected_sender_for_conversation: Option<&dyn Fn(&str) -> String>,
    raw_token: &str,
    now: Timestamp,
) -> Result<VerificationOutcome, StateError> {
    consume_verification_token_scoped(
        home,
        Some((
            expected_company,
            expected_connector,
            expected_sender_for_conversation,
        )),
        raw_token,
        now,
    )
}

type ConnectorTokenScope<'a> = (&'a ProjectSlug, &'a str, Option<&'a dyn Fn(&str) -> String>);

fn consume_verification_token_scoped(
    home: &Home,
    scope: Option<ConnectorTokenScope<'_>>,
    raw_token: &str,
    now: Timestamp,
) -> Result<VerificationOutcome, StateError> {
    if !is_valid_verification_token_syntax(raw_token) {
        return Ok(VerificationOutcome::InvalidOrExpired);
    }
    let helpdesk = HelpdeskStore::new(home);
    if !home.helpdesk_db_file().exists() {
        return Ok(VerificationOutcome::InvalidOrExpired);
    }
    let token_hash = hash_verification_token(raw_token);
    let ts = now.to_string();

    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        type TokenRow = (String, String, String, String, String, String, String, Option<String>);
        let row: Option<TokenRow> = tx
            .query_row(
                "SELECT challenge_id, company, connector, conversation, sender_id,
                        email, expires_at, consumed_at
                 FROM helpdesk_verification_tokens
                 WHERE token_hash = ?1",
                params![token_hash],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()
            .map_err(state::sql(&path))?;

        let Some((
            challenge_id,
            company_raw,
            connector,
            conversation,
            sender_id,
            email,
            expires_at_raw,
            consumed_at,
        )) = row
        else {
            return Ok(VerificationOutcome::InvalidOrExpired);
        };

        if let Some((expected_company, expected_connector, expected_sender)) = scope {
            if company_raw != expected_company.as_str() || connector != expected_connector {
                return Ok(VerificationOutcome::InvalidOrExpired);
            }
            if let Some(sender_for_conv) = expected_sender
                && sender_id != sender_for_conv(&conversation)
            {
                return Ok(VerificationOutcome::InvalidOrExpired);
            }
        }

        if consumed_at.is_some() {
            return Ok(VerificationOutcome::AlreadyUsed);
        }
        let expired = expires_at_raw
            .parse::<Timestamp>()
            .map_or(true, |exp| now >= exp);
        if expired {
            return Ok(VerificationOutcome::InvalidOrExpired);
        }

        let updated = tx
            .execute(
                "UPDATE helpdesk_verification_tokens
                 SET consumed_at = ?2
                 WHERE challenge_id = ?1 AND consumed_at IS NULL",
                params![challenge_id, ts],
            )
            .map_err(state::sql(&path))?;
        if updated != 1 {
            return Ok(VerificationOutcome::AlreadyUsed);
        }

        // Invalidate any other unconsumed tokens for this same (channel, sender).
        tx.execute(
            "DELETE FROM helpdesk_verification_tokens
             WHERE company = ?1 AND connector = ?2 AND conversation = ?3
               AND sender_id = ?4 AND challenge_id != ?5 AND consumed_at IS NULL",
            params![company_raw, connector, conversation, sender_id, challenge_id],
        )
        .map_err(state::sql(&path))?;

        let company = ProjectSlug::parse(&company_raw).map_err(|_| {
            StateError::Db(instrukt_core::state_db::StateDbError::Invalid {
                path: path.clone(),
                message: format!("invalid company `{company_raw}` in helpdesk_verification_tokens"),
            })
        })?;

        struct ExistingChannelLink {
            prev_email: Option<String>,
            prev_jailed_id: Option<String>,
            pending_opening_text: Option<String>,
            reply_context_json: Option<String>,
        }
        let existing = tx
            .query_row(
                "SELECT verified_email, jailed_conversation_id, pending_opening_text, reply_context_json
                 FROM helpdesk_channels
                 WHERE company = ?1 AND connector = ?2 AND conversation = ?3 AND sender_id = ?4",
                params![company.as_str(), connector, conversation, sender_id],
                |r| {
                    Ok(ExistingChannelLink {
                        prev_email: r.get(0)?,
                        prev_jailed_id: r.get(1)?,
                        pending_opening_text: r.get(2)?,
                        reply_context_json: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(state::sql(&path))?;

        let (prev_email, prev_jailed_id, pending_opening_text, reply_context_json) = match existing
        {
            Some(row) => (
                row.prev_email,
                row.prev_jailed_id,
                row.pending_opening_text,
                row.reply_context_json,
            ),
            None => (None, None, None, None),
        };

        // If this (channel, sender) previously belonged to a different verified email,
        // detach the prior jailed conversation so history never crosses emails.
        let keep_jailed_id = prev_email
            .as_deref()
            .is_some_and(|prev| prev.eq_ignore_ascii_case(&email))
            .then_some(prev_jailed_id)
            .flatten();

        let cref = channel_ref_for(&company, &connector, &conversation, &sender_id);
        let opening_request_id = format!("verify:{challenge_id}");

        tx.execute(
            "INSERT INTO helpdesk_channels (
                 channel_ref, company, connector, conversation, sender_id,
                 state, verified_email, verified_at, jailed_conversation_id,
                 opening_turn_status, opening_request_id,
                 created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 'verified', ?6, ?7, ?8, 'pending', ?9, ?7, ?7)
             ON CONFLICT(company, connector, conversation, sender_id) DO UPDATE SET
                 state = 'verified',
                 verified_email = excluded.verified_email,
                 verified_at = excluded.verified_at,
                 customer_id = NULL,
                 customer_summary = NULL,
                 jailed_conversation_id = excluded.jailed_conversation_id,
                 opening_turn_status = 'pending',
                 opening_request_id = excluded.opening_request_id,
                 handover_reason = NULL,
                 handover_turn_id = NULL,
                 updated_at = excluded.updated_at",
            params![
                cref,
                company.as_str(),
                connector,
                conversation,
                sender_id,
                email,
                ts,
                keep_jailed_id,
                opening_request_id,
            ],
        )
        .map_err(state::sql(&path))?;

        Ok(VerificationOutcome::Verified(Box::new(VerifiedChannelLink {
            channel_ref: cref,
            challenge_id,
            company,
            connector,
            conversation,
            sender_id,
            email,
            pending_opening_text,
            opening_request_id,
            reply_context_json,
        })))
    })
}

/// Atomically checks the cross-channel per-person UTC daily AI turn cap and
/// increments the counter when under the cap, serializing concurrent channels
/// under `state/helpdesk.lock` so two channels racing for the final slot can
/// never both pass.
pub fn try_reserve_daily_turn(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    verified_email: &str,
    cap: u32,
    now: Timestamp,
) -> Result<DailyCapDecision, StateError> {
    let canonical = verified_email.trim().to_lowercase();
    let day = utc_day_string(now);
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let current: i64 = tx
            .query_row(
                "SELECT turn_count FROM helpdesk_daily_usage
                 WHERE company = ?1 AND verified_email = ?2 AND utc_day = ?3",
                params![company.as_str(), canonical, day],
                |r| r.get(0),
            )
            .optional()
            .map_err(state::sql(&path))?
            .unwrap_or(0);
        let current_u32 = u32::try_from(current).unwrap_or(u32::MAX);
        if current_u32 >= cap {
            return Ok(DailyCapDecision::LimitReached {
                used_today: current_u32,
                cap,
            });
        }
        let next = current + 1;
        tx.execute(
            "INSERT INTO helpdesk_daily_usage
                 (company, verified_email, utc_day, turn_count, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(company, verified_email, utc_day) DO UPDATE SET
                 turn_count = excluded.turn_count,
                 updated_at = excluded.updated_at",
            params![company.as_str(), canonical, day, next, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(DailyCapDecision::Allowed {
            used_today: u32::try_from(next).unwrap_or(cap),
            cap,
        })
    })
}

/// Releases one previously reserved daily turn slot when jailed execution
/// failed before producing an assistant reply (for example container runtime
/// or provider exhaustion failure).
pub fn release_daily_turn(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    verified_email: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let canonical = verified_email.trim().to_lowercase();
    let day = utc_day_string(now);
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE helpdesk_daily_usage
             SET turn_count = CASE WHEN turn_count > 0 THEN turn_count - 1 ELSE 0 END,
                 updated_at = ?4
             WHERE company = ?1 AND verified_email = ?2 AND utc_day = ?3",
            params![company.as_str(), canonical, day, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Persists optional resolved customer identity & summary on the verified channel.
pub fn save_customer_context(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    channel_ref: &str,
    customer_id: Option<&str>,
    customer_summary: Option<&str>,
    now: Timestamp,
) -> Result<(), StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE helpdesk_channels
             SET customer_id = ?3, customer_summary = ?4, updated_at = ?5
             WHERE company = ?1 AND channel_ref = ?2",
            params![
                company.as_str(),
                channel_ref,
                customer_id,
                customer_summary,
                ts,
            ],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Associates a channel with its active `helpdesk_conversations.id`.
pub fn link_jailed_conversation(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    channel_ref: &str,
    jailed_conversation_id: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE helpdesk_channels
             SET jailed_conversation_id = ?3, updated_at = ?4
             WHERE company = ?1 AND channel_ref = ?2",
            params![company.as_str(), channel_ref, jailed_conversation_id, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Marks the post-verification opening turn completed and clears `pending_opening_text`.
pub fn mark_opening_turn_completed(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    channel_ref: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE helpdesk_channels
             SET opening_turn_status = 'completed',
                 pending_opening_text = NULL,
                 updated_at = ?3
             WHERE company = ?1 AND channel_ref = ?2",
            params![company.as_str(), channel_ref, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

/// Atomically transitions a verified channel into `handed_over` state for
/// `turn_id`, deduplicating owner alerts per turn. Returns `true` if this turn
/// newly entered hand-over and should notify the company owner.
pub fn mark_handed_over(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    channel_ref: &str,
    turn_id: &str,
    reason: Option<&str>,
    now: Timestamp,
) -> Result<bool, StateError> {
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        let existing_turn: Option<String> = tx
            .query_row(
                "SELECT handover_turn_id FROM helpdesk_channels
                 WHERE company = ?1 AND channel_ref = ?2",
                params![company.as_str(), channel_ref],
                |r| r.get(0),
            )
            .optional()
            .map_err(state::sql(&path))?
            .flatten();
        if existing_turn.as_deref() == Some(turn_id) {
            return Ok(false);
        }
        let updated = tx
            .execute(
                "UPDATE helpdesk_channels
                 SET state = 'handed_over',
                     handover_reason = ?3,
                     handover_turn_id = ?4,
                     last_owner_notified_at = ?5,
                     updated_at = ?5
                 WHERE company = ?1 AND channel_ref = ?2",
                params![company.as_str(), channel_ref, reason, turn_id, ts],
            )
            .map_err(state::sql(&path))?;
        Ok(updated == 1)
    })
}

/// Explicitly resumes automated jailed handling on a handed-over verified
/// channel (`instrukt helpdesk resume`). Refuses when the channel has no active
/// unexpired verified email link.
pub fn resume_automated_handling(
    helpdesk: &HelpdeskStore,
    company: &ProjectSlug,
    channel_ref: &str,
    retention: HelpdeskRetentionConfig,
    now: Timestamp,
) -> Result<Result<HelpdeskChannelRecord, String>, StateError> {
    let Some(channel) = load_channel_by_ref(helpdesk, company, channel_ref)? else {
        return Ok(Err(format!(
            "help-desk channel `{channel_ref}` does not exist for company `{company}`"
        )));
    };
    if !is_verified_link_active(&channel, retention, now) {
        return Ok(Err(format!(
            "help-desk channel `{channel_ref}` has no active verified email link; automated handling can only resume after email verification"
        )));
    }
    let ts = now.to_string();
    helpdesk.write(|tx| {
        let path = state::db_path(tx);
        tx.execute(
            "UPDATE helpdesk_channels
             SET state = 'verified',
                 handover_reason = NULL,
                 handover_turn_id = NULL,
                 updated_at = ?3
             WHERE company = ?1 AND channel_ref = ?2",
            params![company.as_str(), channel_ref, ts],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })?;
    let updated = load_channel_by_ref(helpdesk, company, channel_ref)?.unwrap_or(channel);
    Ok(Ok(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_single_valid_email_deterministically() {
        assert_eq!(
            extract_email_address("Alice@Example.COM"),
            Some("alice@example.com".into())
        );
        assert_eq!(
            extract_email_address("Sure, my email is <alice+help@example.co.uk>."),
            Some("alice+help@example.co.uk".into())
        );
        assert_eq!(extract_email_address("I want to talk to a human"), None);
        assert_eq!(extract_email_address("https://user@example.com/path"), None);
        assert_eq!(
            extract_email_address("either a@example.com or b@example.com"),
            None
        );
        assert_eq!(extract_email_address("not-an-email@localhost"), None);
    }
}
