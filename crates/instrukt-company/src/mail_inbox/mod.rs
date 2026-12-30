//! Push-triggered company shared-mailbox intake, event-confined message
//! inspection, safe original PDF retrieval, and fail-closed screened evidence
//! (`project/instrukt/spec/feature/company/mail-arrival-events`,
//! `project/instrukt/adr/0014-direct-gmail-rest-client-for-company-inboxes`).

pub mod _gmail;
pub mod _pdf;
pub mod _store;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use instrukt_core::config::{CompanyInboxConfig, Configuration};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::machine_id;
use instrukt_outside::{
    Attempted, Backoff, CallMeter, Extent, Gate, Key, Named, Reason, Settings, Tried, Unavailable,
};
use instrukt_runner::event_log;
use instrukt_runner::events::{
    CompanyMailReceived, EmissionContext, EventHome, EventHomeOwner, OperatorAttentionRequested,
    ReferenceKind,
};
use instrukt_runner::interfaces::{
    CompanyInboxSyncRequest, ScreeningOutcome, ScreeningRequest, TextScreening,
};
use instrukt_runner::mcp::inbox::{
    self as inbox_oauth, InboxAccessTokenError, InboxSignInCompletion,
};
use instrukt_runner::standing::BindingHome;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

use crate::email_responder::strip_html_to_plain_text;
pub use _gmail::{GMAIL_API_URL_ENV, MessagePartMeta};
pub use _pdf::{MAX_EVIDENCE_TEXT_BYTES, MAX_PDF_BYTES, PdfError};
use _store::{AlertColumn, InboxCursorRecord};
pub use instrukt_runner::mcp::inbox::{
    GOOGLE_OAUTH_URL_ENV, InboxClientRegistration, InboxLoginState, InboxSignInStart,
    complete_pending_inbox_sign_in, ensure_inbox_registration, inbox_login_state, sign_out_inbox,
    start_inbox_sign_in,
};

const WATCH_RENEW_INTERVAL_SECS: i64 = 24 * 60 * 60;
const WATCH_EXPIRY_MARGIN_SECS: i64 = 6 * 24 * 60 * 60;
const WATCH_PUSH_GRACE_SECS: i64 = 15 * 60;
const EXPIRED_HISTORY_OVERLAP_SECS: i64 = 60 * 60;
const SCREENING_TIMEOUT: Duration = Duration::from_secs(30);

/// Backoff applied through runner's `outside_gate` when Gmail API calls fail
/// transiently (429, 403 quota/rate-limit, 5xx, timeout, or unreachable):
/// starts at 1s and doubles up to 5 minutes, honoring `Retry-After` when sent.
fn gmail_gate_settings() -> Settings<'static> {
    Settings {
        backoff: Backoff::new(Duration::from_secs(1), Duration::from_secs(300))
            .unwrap_or(Backoff::DEFAULT),
        rules: &[],
    }
}

/// Closed outcome vocabulary for `show`, `fetch`, and `evidence` commands
/// (`project/instrukt/spec/feature/company/mail-arrival-events`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosedMailOutcome {
    Safe,
    Unavailable,
    Revoked,
    Gone,
    TooLarge,
    NotPdf,
    Encrypted,
    NoText,
    Unsafe,
    Unscreenable,
}

/// Structured error carrying a closed outcome label and redacted diagnostic
/// (never containing raw mail, PDF bytes, sender/subject/filename, or credentials).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailOutcomeError {
    pub outcome: ClosedMailOutcome,
    pub message: String,
}

impl std::fmt::Display for MailOutcomeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", outcome_label(self.outcome), self.message)
    }
}

impl std::error::Error for MailOutcomeError {}

pub fn outcome_label(outcome: ClosedMailOutcome) -> &'static str {
    match outcome {
        ClosedMailOutcome::Safe => "safe",
        ClosedMailOutcome::Unavailable => "unavailable",
        ClosedMailOutcome::Revoked => "revoked",
        ClosedMailOutcome::Gone => "gone",
        ClosedMailOutcome::TooLarge => "too_large",
        ClosedMailOutcome::NotPdf => "not_pdf",
        ClosedMailOutcome::Encrypted => "encrypted",
        ClosedMailOutcome::NoText => "no_text",
        ClosedMailOutcome::Unsafe => "unsafe",
        ClosedMailOutcome::Unscreenable => "unscreenable",
    }
}

/// Verified event coordinates confined strictly to `(company, inbox, message_id)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfinedMailEvent {
    pub event_id: String,
    pub company: ProjectSlug,
    pub inbox: ProjectSlug,
    pub message_id: String,
}

/// Safe structural summary returned by `instrukt company mail show <event-id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShowMessageResult {
    pub event_id: String,
    pub company: String,
    pub inbox: String,
    pub message_id: String,
    pub has_body: bool,
    pub parts: Vec<MessagePartMeta>,
}

/// Non-secret confirmation returned by `instrukt company mail fetch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FetchPdfResult {
    pub event_id: String,
    pub inbox: String,
    pub part_id: String,
    pub sha256: String,
    pub size_bytes: usize,
    pub path: String,
}

/// Screened evidence returned by `instrukt company mail evidence` ONLY when
/// `instrukt-screening` returns `Safe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScreenedEvidenceResult {
    pub outcome: ClosedMailOutcome,
    pub event_id: String,
    pub source: String,
    pub sha256: String,
    pub untrusted_evidence: String,
}

/// Retry emission summary returned by `instrukt company mail retry <event-id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetryMailResult {
    pub original_event_id: String,
    pub retry_event_id: String,
    pub inbox: String,
    pub message_id: String,
}

/// Non-secret operational standing of one configured inbox (`instrukt company mail status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InboxStatusEntry {
    pub inbox: String,
    pub provider: String,
    pub address: String,
    pub enabled: bool,
    pub login: InboxLoginState,
    pub cursor_present: bool,
    pub cursor_at: Option<String>,
    pub watch_expiration: Option<String>,
    pub watch_renewed_at: Option<String>,
    pub last_push_at: Option<String>,
    pub delivery_alerted: bool,
    pub auth_alerted: bool,
}

/// Summary of one explicit or push-triggered inbox sync pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InboxSyncSummary {
    pub company: String,
    pub inbox: String,
    pub watch_renewed: bool,
    pub events_appended: usize,
    pub cursor_recovered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watch_error: Option<String>,
}

/// Verifies strictly from `state/instrukt.db` that `event_id` is a recorded
/// `company.mail.received` event with `ReferenceKind::MailMessage` belonging
/// to `expected_company`. Refuses cross-company events, unknown events, and
/// spoofed webhook events BEFORE any external provider call.
pub fn resolve_confined_mail_event(
    home: &Home,
    expected_company: &ProjectSlug,
    event_id: &str,
) -> Result<ConfinedMailEvent, MailOutcomeError> {
    let trimmed = event_id.trim();
    if trimmed.is_empty() {
        return Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "event ID is required".into(),
        });
    }
    let event = event_log::load_event_by_id(home, trimmed)
        .map_err(|_| MailOutcomeError {
            outcome: ClosedMailOutcome::Unavailable,
            message: "state database unavailable while verifying mail event".into(),
        })?
        .ok_or_else(|| MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "mail arrival event not found in this computer's event log".into(),
        })?;
    let EventHome::Company(ref event_company) = event.home else {
        return Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "event is not confined to a company home".into(),
        });
    };
    if event_company != expected_company {
        return Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "event does not belong to the caller's company".into(),
        });
    }
    if event.event_type != CompanyMailReceived::EVENT_TYPE
        || event.subject.kind() != ReferenceKind::MailMessage.as_str()
    {
        return Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "event is not a verified company mail arrival event".into(),
        });
    }
    let inbox_raw = event
        .data
        .get("inbox")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "mail arrival event omitted inbox reference".into(),
        })?;
    let inbox = ProjectSlug::parse(inbox_raw).map_err(|_| MailOutcomeError {
        outcome: ClosedMailOutcome::Gone,
        message: "mail arrival event carries invalid inbox key".into(),
    })?;
    let message_id = event
        .data
        .get("message")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "mail arrival event omitted message reference".into(),
        })?
        .to_owned();
    let expected_subject =
        CompanyMailReceived::subject_identity(expected_company, &inbox, &message_id);
    if event.subject.identity() != expected_subject {
        return Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "mail arrival event subject does not match its inbox and message references"
                .into(),
        });
    }
    Ok(ConfinedMailEvent {
        event_id: event.id,
        company: expected_company.clone(),
        inbox,
        message_id,
    })
}

fn load_company_inbox(
    home: &Home,
    company: &ProjectSlug,
    inbox_key: &ProjectSlug,
) -> Result<CompanyInboxConfig, MailOutcomeError> {
    let cfg = Configuration::load_company(home, company).map_err(|_| MailOutcomeError {
        outcome: ClosedMailOutcome::Unavailable,
        message: "company configuration unavailable".into(),
    })?;
    let inboxes = cfg.inboxes().map_err(|_| MailOutcomeError {
        outcome: ClosedMailOutcome::Unavailable,
        message: "company inbox configuration invalid".into(),
    })?;
    inboxes
        .into_iter()
        .find(|i| &i.key == inbox_key)
        .ok_or_else(|| MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: format!("inbox `{inbox_key}` is not declared for company `{company}`"),
        })
}

fn map_token_error(err: InboxAccessTokenError) -> MailOutcomeError {
    match err {
        InboxAccessTokenError::NotSignedIn | InboxAccessTokenError::Revoked(_) => {
            MailOutcomeError {
                outcome: ClosedMailOutcome::Revoked,
                message: "company inbox OAuth access is missing or revoked".into(),
            }
        }
        InboxAccessTokenError::Transient(msg) => MailOutcomeError {
            outcome: ClosedMailOutcome::Unavailable,
            message: msg,
        },
    }
}

fn map_gmail_error(err: _gmail::GmailError) -> MailOutcomeError {
    match err {
        _gmail::GmailError::Unauthorized => MailOutcomeError {
            outcome: ClosedMailOutcome::Revoked,
            message: "company inbox OAuth grant rejected by provider".into(),
        },
        _gmail::GmailError::PermissionDenied(msg) => MailOutcomeError {
            outcome: ClosedMailOutcome::Unavailable,
            message: msg,
        },
        _gmail::GmailError::RateLimited { detail, .. } => MailOutcomeError {
            outcome: ClosedMailOutcome::Unavailable,
            message: detail,
        },
        _gmail::GmailError::NotFound | _gmail::GmailError::HistoryExpired => MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "referenced message or attachment no longer exists".into(),
        },
        _gmail::GmailError::IncompleteRecovery(msg) => MailOutcomeError {
            outcome: ClosedMailOutcome::Unavailable,
            message: msg,
        },
        _gmail::GmailError::TooLarge => MailOutcomeError {
            outcome: ClosedMailOutcome::TooLarge,
            message: "attachment exceeds maximum admitted size".into(),
        },
        _gmail::GmailError::Unavailable(msg) => MailOutcomeError {
            outcome: ClosedMailOutcome::Unavailable,
            message: msg,
        },
    }
}

fn map_pdf_error(err: PdfError) -> MailOutcomeError {
    match err {
        PdfError::TooLarge => MailOutcomeError {
            outcome: ClosedMailOutcome::TooLarge,
            message: "attachment exceeds 25 MiB limit".into(),
        },
        PdfError::NotPdf => MailOutcomeError {
            outcome: ClosedMailOutcome::NotPdf,
            message: "attachment is not a valid PDF document".into(),
        },
        PdfError::Encrypted => MailOutcomeError {
            outcome: ClosedMailOutcome::Encrypted,
            message: "PDF is encrypted or password-protected".into(),
        },
        PdfError::NoText => MailOutcomeError {
            outcome: ClosedMailOutcome::NoText,
            message: "PDF contains no extractable text layer (scanned or empty)".into(),
        },
        PdfError::Unscreenable => MailOutcomeError {
            outcome: ClosedMailOutcome::Unscreenable,
            message: "extracted text exceeded screening limit or extraction timed out".into(),
        },
        PdfError::Unavailable(msg) | PdfError::OutputFailed(msg) => MailOutcomeError {
            outcome: ClosedMailOutcome::Unavailable,
            message: msg,
        },
    }
}

enum InboxCallError {
    Revoked(String),
    PermissionDenied(String),
    RateLimited {
        retry_after: Option<Named>,
        detail: String,
    },
    HistoryExpired,
    IncompleteRecovery(String),
    NotFound,
    TooLarge,
    Transient(String),
}

impl InboxCallError {
    fn from_token(err: InboxAccessTokenError) -> Self {
        match err {
            InboxAccessTokenError::NotSignedIn => {
                Self::Revoked("company inbox is not signed in".into())
            }
            InboxAccessTokenError::Revoked(msg) => Self::Revoked(msg),
            InboxAccessTokenError::Transient(msg) => Self::Transient(msg),
        }
    }

    fn from_gmail(err: _gmail::GmailError) -> Self {
        match err {
            _gmail::GmailError::Unauthorized => {
                Self::Revoked("company inbox OAuth grant rejected by provider".into())
            }
            _gmail::GmailError::PermissionDenied(msg) => Self::PermissionDenied(msg),
            _gmail::GmailError::RateLimited {
                retry_after,
                detail,
            } => Self::RateLimited {
                retry_after,
                detail,
            },
            _gmail::GmailError::NotFound => Self::NotFound,
            _gmail::GmailError::HistoryExpired => Self::HistoryExpired,
            _gmail::GmailError::IncompleteRecovery(msg) => Self::IncompleteRecovery(msg),
            _gmail::GmailError::TooLarge => Self::TooLarge,
            _gmail::GmailError::Unavailable(msg) => Self::Transient(msg),
        }
    }

    fn into_tried<T>(self) -> Tried<T, Self> {
        match self {
            Self::RateLimited {
                ref retry_after, ..
            } => {
                let named = *retry_after;
                Tried::Unavailable(
                    Unavailable {
                        reason: Reason::RateLimited,
                        extent: Extent::Scope,
                        named,
                    },
                    self,
                )
            }
            Self::Transient(_) | Self::PermissionDenied(_) => Tried::Unavailable(
                Unavailable {
                    reason: Reason::Unavailable { status: None },
                    extent: Extent::Key,
                    named: None,
                },
                self,
            ),
            Self::Revoked(_)
            | Self::HistoryExpired
            | Self::IncompleteRecovery(_)
            | Self::NotFound
            | Self::TooLarge => Tried::Defect(self),
        }
    }
}

fn clear_revoked_login_logged(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    now: Timestamp,
) {
    if let Err(error) = inbox_oauth::clear_revoked_inbox_login(home, company, inbox, now) {
        tracing::warn!(
            event = "company_inbox_revoked_login_clear_failed",
            company = %company,
            inbox = %inbox,
            %error,
        );
    }
}

fn with_inbox_token_raw<T, F>(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    meter: &CallMeter,
    now: Timestamp,
    op: F,
) -> Result<T, InboxCallError>
where
    F: Fn(&str) -> Result<T, _gmail::GmailError>,
{
    let token = inbox_oauth::valid_inbox_access_token(home, company, inbox, meter, now, None)
        .map_err(InboxCallError::from_token)?;
    match op(&token) {
        Ok(val) => Ok(val),
        Err(_gmail::GmailError::Unauthorized) => {
            let refreshed = inbox_oauth::valid_inbox_access_token(
                home,
                company,
                inbox,
                meter,
                now,
                Some(token.as_str()),
            )
            .map_err(InboxCallError::from_token)?;
            match op(&refreshed) {
                Ok(val) => Ok(val),
                Err(_gmail::GmailError::Unauthorized) => {
                    clear_revoked_login_logged(home, company, &inbox.key, now);
                    Err(InboxCallError::from_gmail(_gmail::GmailError::Unauthorized))
                }
                Err(other) => Err(InboxCallError::from_gmail(other)),
            }
        }
        Err(other) => Err(InboxCallError::from_gmail(other)),
    }
}

fn with_inbox_token<T, F>(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    meter: &CallMeter,
    now: Timestamp,
    op: F,
) -> Result<T, MailOutcomeError>
where
    F: Fn(&str) -> Result<T, _gmail::GmailError>,
{
    let token = inbox_oauth::valid_inbox_access_token(home, company, inbox, meter, now, None)
        .map_err(map_token_error)?;
    match op(&token) {
        Ok(val) => Ok(val),
        Err(_gmail::GmailError::Unauthorized) => {
            let refreshed = inbox_oauth::valid_inbox_access_token(
                home,
                company,
                inbox,
                meter,
                now,
                Some(token.as_str()),
            )
            .map_err(map_token_error)?;
            match op(&refreshed) {
                Ok(val) => Ok(val),
                Err(_gmail::GmailError::Unauthorized) => {
                    clear_revoked_login_logged(home, company, &inbox.key, now);
                    Err(map_gmail_error(_gmail::GmailError::Unauthorized))
                }
                Err(other) => Err(map_gmail_error(other)),
            }
        }
        Err(other) => Err(map_gmail_error(other)),
    }
}

/// Inspects the verified message structure for `<event-id>` without exposing
/// sender, subject, raw filename, or body text.
pub fn show_message(
    home: &Home,
    company: &ProjectSlug,
    event_id: &str,
    meter: &CallMeter,
    now: Timestamp,
) -> Result<ShowMessageResult, MailOutcomeError> {
    let confined = resolve_confined_mail_event(home, company, event_id)?;
    let inbox = load_company_inbox(home, &confined.company, &confined.inbox)?;
    let parsed = with_inbox_token(home, &confined.company, &inbox, meter, now, |tok| {
        _gmail::get_message(tok, &confined.message_id, meter)
    })?;
    let has_body = parsed.plain_body.is_some() || parsed.html_body.is_some();
    Ok(ShowMessageResult {
        event_id: confined.event_id,
        company: confined.company.to_string(),
        inbox: confined.inbox.to_string(),
        message_id: confined.message_id,
        has_body,
        parts: parsed.parts,
    })
}

fn fetch_part_bytes(
    home: &Home,
    confined: &ConfinedMailEvent,
    inbox: &CompanyInboxConfig,
    part_id: &str,
    meter: &CallMeter,
    now: Timestamp,
) -> Result<Vec<u8>, MailOutcomeError> {
    let parsed = with_inbox_token(home, &confined.company, inbox, meter, now, |tok| {
        _gmail::get_message(tok, &confined.message_id, meter)
    })?;
    let Some(part) = parsed.parts.iter().find(|p| p.part_id == part_id) else {
        return Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: format!("MIME part `{part_id}` not found on verified message"),
        });
    };
    if part.size_bytes > MAX_PDF_BYTES as u64 {
        return Err(MailOutcomeError {
            outcome: ClosedMailOutcome::TooLarge,
            message: "attachment exceeds 25 MiB limit".into(),
        });
    }
    if let Some(ref att_id) = part.attachment_id {
        with_inbox_token(home, &confined.company, inbox, meter, now, |tok| {
            _gmail::get_attachment_bytes(tok, &confined.message_id, att_id, meter)
        })
    } else if let Some(ref inline) = part.inline_data {
        let bytes = _gmail::decode_gmail_base64(inline).map_err(|_| MailOutcomeError {
            outcome: ClosedMailOutcome::Unavailable,
            message: "invalid base64 inline attachment data".into(),
        })?;
        if bytes.len() > MAX_PDF_BYTES {
            return Err(MailOutcomeError {
                outcome: ClosedMailOutcome::TooLarge,
                message: "attachment exceeds 25 MiB limit".into(),
            });
        }
        Ok(bytes)
    } else {
        Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Gone,
            message: "referenced MIME part has no downloadable content".into(),
        })
    }
}

/// Fetches original verified `%PDF-` bytes for `<event-id>` + `--part <part-id>`
/// and writes them atomically to a new `0600` file at `output_path`.
pub fn fetch_pdf(
    home: &Home,
    company: &ProjectSlug,
    event_id: &str,
    part_id: &str,
    output_path: &Path,
    meter: &CallMeter,
    now: Timestamp,
) -> Result<FetchPdfResult, MailOutcomeError> {
    let confined = resolve_confined_mail_event(home, company, event_id)?;
    let inbox = load_company_inbox(home, &confined.company, &confined.inbox)?;
    let bytes = fetch_part_bytes(home, &confined, &inbox, part_id, meter, now)?;
    let sha256 = _pdf::write_pdf_atomic_0600(output_path, &bytes).map_err(map_pdf_error)?;
    Ok(FetchPdfResult {
        event_id: confined.event_id,
        inbox: confined.inbox.to_string(),
        part_id: part_id.to_owned(),
        sha256,
        size_bytes: bytes.len(),
        path: output_path.display().to_string(),
    })
}

/// Target selector for `instrukt company mail evidence`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceTarget<'a> {
    Body,
    Part(&'a str),
}

/// Extracts plain text from the verified message body or PDF part, enforces
/// strict size bounds (zero silent truncation), and gates release behind
/// fail-closed `instrukt-screening`.
pub fn read_evidence(
    home: &Home,
    company: &ProjectSlug,
    event_id: &str,
    target: EvidenceTarget<'_>,
    screening: Option<&Arc<dyn TextScreening>>,
    meter: &CallMeter,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
) -> Result<ScreenedEvidenceResult, MailOutcomeError> {
    let now = clock();
    let confined = resolve_confined_mail_event(home, company, event_id)?;
    let inbox = load_company_inbox(home, &confined.company, &confined.inbox)?;

    let (source_label, extracted_text, content_sha) = match target {
        EvidenceTarget::Body => {
            let parsed = with_inbox_token(home, &confined.company, &inbox, meter, now, |tok| {
                _gmail::get_message(tok, &confined.message_id, meter)
            })?;
            let text = parsed
                .plain_body
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    parsed
                        .html_body
                        .as_deref()
                        .map(strip_html_to_plain_text)
                        .filter(|s| !s.trim().is_empty())
                })
                .ok_or_else(|| MailOutcomeError {
                    outcome: ClosedMailOutcome::NoText,
                    message: "message has no extractable text body".into(),
                })?;
            if text.len() > MAX_EVIDENCE_TEXT_BYTES {
                return Err(MailOutcomeError {
                    outcome: ClosedMailOutcome::Unscreenable,
                    message: "message body exceeds 64 KiB screening ceiling (refusing truncation)"
                        .into(),
                });
            }
            let digest = _pdf::sha256_hex(text.as_bytes());
            ("body".to_owned(), text, digest)
        }
        EvidenceTarget::Part(part_id) => {
            let bytes = fetch_part_bytes(home, &confined, &inbox, part_id, meter, now)?;
            let digest = _pdf::sha256_hex(&bytes);
            let text = _pdf::extract_pdf_text_isolated(&bytes).map_err(map_pdf_error)?;
            (format!("part:{part_id}"), text, digest)
        }
    };

    let Some(screening) = screening else {
        return Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Unscreenable,
            message: "untrusted-text screening is not configured".into(),
        });
    };
    let gate = Gate::new(
        clock,
        Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );
    let stop = || false;
    match screening.screen(ScreeningRequest {
        home,
        text: &extracted_text,
        gate: &gate,
        meter,
        caller: "mail_inbox.evidence.screening",
        stop: &stop,
        timeout: SCREENING_TIMEOUT,
    }) {
        ScreeningOutcome::Safe => Ok(ScreenedEvidenceResult {
            outcome: ClosedMailOutcome::Safe,
            event_id: confined.event_id,
            source: source_label,
            sha256: content_sha,
            untrusted_evidence: extracted_text,
        }),
        ScreeningOutcome::Unsafe => Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Unsafe,
            message: "content flagged unsafe by untrusted-text screening".into(),
        }),
        ScreeningOutcome::Unsettled(_) => Err(MailOutcomeError {
            outcome: ClosedMailOutcome::Unscreenable,
            message: "untrusted-text screening could not settle safely".into(),
        }),
    }
}

/// Emits a fresh `company.mail.received` occurrence on the exact same
/// `mail_message` subject referencing `event_id` as `causationid`, waking the
/// subscribed procedure for recovery.
pub fn retry_event(
    home: &Home,
    company: &ProjectSlug,
    event_id: &str,
    now: Timestamp,
) -> Result<RetryMailResult, MailOutcomeError> {
    let confined = resolve_confined_mail_event(home, company, event_id)?;
    let _ = load_company_inbox(home, &confined.company, &confined.inbox)?;
    let computer = machine_id(home).map_err(|_| MailOutcomeError {
        outcome: ClosedMailOutcome::Unavailable,
        message: "cannot resolve local machine ID".into(),
    })?;
    let ctx = emission_context(computer.as_str(), now);
    let nonce = format!("retry:{}", now.as_nanosecond());
    let envelope = CompanyMailReceived {
        company: confined.company.clone(),
        inbox: confined.inbox.clone(),
        message: confined.message_id.clone(),
        causation_id: Some(confined.event_id.clone()),
        retry_nonce: Some(nonce),
    }
    .envelope(&ctx)
    .map_err(|_| MailOutcomeError {
        outcome: ClosedMailOutcome::Unavailable,
        message: "failed to construct retry mail event".into(),
    })?;
    _store::record_single_event(home, &envelope, now).map_err(|msg| MailOutcomeError {
        outcome: ClosedMailOutcome::Unavailable,
        message: msg,
    })?;
    publish_local_pending_best_effort(home, now);
    Ok(RetryMailResult {
        original_event_id: confined.event_id,
        retry_event_id: envelope.id,
        inbox: confined.inbox.to_string(),
        message_id: confined.message_id,
    })
}

/// Lists non-secret status for every configured inbox in `company`.
pub fn list_inbox_status(
    home: &Home,
    company: &ProjectSlug,
    now: Timestamp,
) -> Result<Vec<InboxStatusEntry>, String> {
    let cfg = Configuration::load_company(home, company)
        .map_err(|e| format!("cannot load company `{company}` config: {e}"))?;
    let inboxes = cfg
        .inboxes()
        .map_err(|e| format!("invalid `inboxes` configuration: {e}"))?;
    let mut out = Vec::with_capacity(inboxes.len());
    for inbox in inboxes {
        let login = inbox_oauth::inbox_login_state(home, company, &inbox.key, now)
            .map_err(|e| format!("failed reading inbox login state: {e}"))?;
        let rec = _store::load_cursor(home, company, &inbox.key)
            .map_err(|e| format!("failed reading inbox cursor state: {e}"))?;
        out.push(InboxStatusEntry {
            inbox: inbox.key.to_string(),
            provider: inbox.provider.as_str().to_owned(),
            address: inbox.address,
            enabled: inbox.enabled,
            login,
            cursor_present: rec.as_ref().is_some_and(|r| r.cursor.is_some()),
            cursor_at: rec
                .as_ref()
                .and_then(|r| r.cursor_at.map(|t| t.to_string())),
            watch_expiration: rec
                .as_ref()
                .and_then(|r| r.watch_expiration.map(|t| t.to_string())),
            watch_renewed_at: rec
                .as_ref()
                .and_then(|r| r.watch_renewed_at.map(|t| t.to_string())),
            last_push_at: rec
                .as_ref()
                .and_then(|r| r.last_push_at.map(|t| t.to_string())),
            delivery_alerted: rec.as_ref().is_some_and(|r| r.delivery_alerted),
            auth_alerted: rec.as_ref().is_some_and(|r| r.auth_alerted),
        });
    }
    Ok(out)
}

/// Push-triggered & daily-watch-renewal runner hook (zero periodic mailbox scans).
///
/// Executes ONLY on the reacting computer (`ingress.reacting() == this_computer`):
/// - Records `last_push_at` for every `(company, inbox)` in `request.noticed`.
/// - Skips watch/delta work for disabled (`enabled: false`) inboxes (pending
///   sign-ins already completed via `instrukt_runner::mcp::inbox::complete_pending_inbox_sign_ins`).
/// - Holds unsigned/revoked inboxes strictly by `mcp_logins` absence (zero
///   external Gmail/OAuth calls while unsigned) and automatically runs catch-up
///   whenever a signed-in inbox still has `auth_alerted = 1` or `just_signed_in`.
/// - Routes Gmail API calls through `request.gate` (`instrukt-outside::Gate`)
///   for exponential backoff and `Retry-After` handling, returning any
///   `(company, inbox)` whose delta read remains owed for automatic retry.
pub fn sync_company_inboxes(
    request: CompanyInboxSyncRequest<'_>,
) -> Result<BTreeSet<(ProjectSlug, ProjectSlug)>, String> {
    let CompanyInboxSyncRequest {
        home,
        admitted,
        noticed,
        owed_deltas,
        just_signed_in,
        service_start,
        gate,
        meter,
        now,
        ..
    } = request;
    let computer = machine_id(home).map_err(|e| format!("cannot read machine ID: {e}"))?;
    if let Ok(ingress) = admitted.global().ingress()
        && ingress.reacting() != &computer
    {
        return Ok(BTreeSet::new());
    }

    let mut still_owed = BTreeSet::new();
    for company in admitted.companies() {
        for inbox in &company.inboxes {
            if !inbox.enabled {
                continue;
            }
            let pair = (company.name.clone(), inbox.key.clone());
            let was_noticed = noticed.contains(&pair);
            let was_owed = owed_deltas.contains(&pair);
            let newly_signed_in = just_signed_in.contains(&pair);
            if was_noticed
                && let Err(error) = _store::record_push_seen(home, &company.name, &inbox.key, now)
            {
                tracing::warn!(
                    event = "company_inbox_push_record_failed",
                    company = %company.name,
                    inbox = %inbox.key,
                    %error
                );
            }
            let outcome = sync_inbox_inner(InboxSyncCtx {
                home,
                computer: computer.as_str(),
                company: &company.name,
                inbox,
                run_delta: was_noticed || was_owed || newly_signed_in || service_start,
                gate,
                meter,
                now,
            })?;
            if outcome.delta_still_owed {
                still_owed.insert(pair);
            }
        }
    }
    Ok(still_owed)
}

/// Explicit operator catch-up sync for one enabled company inbox
/// (`instrukt company mail sync`). Refuses disabled inboxes so onboarding
/// never activates a watch or emits events before cutover. Returns `Err` when
/// the inbox is unsigned/revoked, when initial watch registration fails with
/// no stored cursor, or when delta catch-up fails; when a stored cursor exists
/// and delta catch-up succeeds despite a failing watch renewal, returns `Ok`
/// with `watch_renewed: false` and `watch_error: Some(...)` so callers still
/// observe the renewal failure.
pub fn sync_one_inbox(
    home: &Home,
    company: &ProjectSlug,
    inbox_key: &ProjectSlug,
    meter: &CallMeter,
    now: Timestamp,
) -> Result<InboxSyncSummary, String> {
    let cfg = Configuration::load_company(home, company)
        .map_err(|e| format!("cannot load company `{company}` config: {e}"))?;
    let inboxes = cfg
        .inboxes()
        .map_err(|e| format!("invalid `inboxes` config: {e}"))?;
    let inbox = inboxes
        .into_iter()
        .find(|i| &i.key == inbox_key)
        .ok_or_else(|| format!("inbox `{inbox_key}` is not declared for company `{company}`"))?;
    if !inbox.enabled {
        return Err(format!(
            "inbox `{inbox_key}` is disabled (`enabled: false`); enable its subscribed procedure first, then set `inboxes.{inbox_key}.enabled: true` before syncing"
        ));
    }
    match inbox_oauth::complete_pending_inbox_sign_in(home, company, &inbox, meter, now) {
        Ok(
            InboxSignInCompletion::Completed
            | InboxSignInCompletion::NoPending
            | InboxSignInCompletion::WaitingForReturn,
        ) => {}
        Err(error) => {
            tracing::warn!(
                event = "company_inbox_sign_in_complete_failed",
                company = %company,
                inbox = %inbox.key,
                %error
            );
        }
    }
    let computer = machine_id(home).map_err(|e| format!("cannot read machine ID: {e}"))?;
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );
    let outcome = sync_inbox_inner(InboxSyncCtx {
        home,
        computer: computer.as_str(),
        company,
        inbox: &inbox,
        run_delta: true,
        gate: &gate,
        meter,
        now,
    })?;
    if let Some(failure) = outcome.failure {
        return Err(failure);
    }
    publish_local_pending_best_effort(home, now);
    Ok(outcome.summary)
}

struct InboxSyncOutcome {
    summary: InboxSyncSummary,
    delta_still_owed: bool,
    failure: Option<String>,
}

fn watch_renewal_due(rec: Option<&InboxCursorRecord>, now: Timestamp) -> bool {
    let Some(rec) = rec else {
        return true;
    };
    let Some(renewed_at) = rec.watch_renewed_at else {
        return true;
    };
    let renew_age = now.duration_since(renewed_at).as_secs();
    if renew_age >= WATCH_RENEW_INTERVAL_SECS {
        return true;
    }
    let Some(exp) = rec.watch_expiration else {
        return true;
    };
    exp.duration_since(now).as_secs() < WATCH_EXPIRY_MARGIN_SECS
}

fn watch_push_missing_since(rec: Option<&InboxCursorRecord>, now: Timestamp) -> Option<Timestamp> {
    let rec = rec?;
    if rec.delivery_alerted {
        return None;
    }
    let renewed_at = rec.watch_renewed_at?;
    if now.duration_since(renewed_at).as_secs() < WATCH_PUSH_GRACE_SECS {
        return None;
    }
    rec.last_push_at
        .is_none_or(|pushed| pushed < renewed_at)
        .then_some(renewed_at)
}

fn history_id_greater(candidate: &str, stored: &str) -> bool {
    match (
        candidate.trim().parse::<u64>(),
        stored.trim().parse::<u64>(),
    ) {
        (Ok(a), Ok(b)) => a > b,
        _ => candidate.trim() != stored.trim(),
    }
}

enum InboxAlert {
    Once {
        column: AlertColumn,
        kind: &'static str,
        episode: String,
        summary: String,
    },
    Single {
        kind: &'static str,
        episode: String,
        summary: String,
    },
}

fn emit_inbox_alert(
    home: &Home,
    computer: &str,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    alert: InboxAlert,
    now: Timestamp,
) {
    let ctx = emission_context(computer, now);
    let (kind, episode, summary, column) = match alert {
        InboxAlert::Once {
            column,
            kind,
            episode,
            summary,
        } => (kind, episode, summary, Some(column)),
        InboxAlert::Single {
            kind,
            episode,
            summary,
        } => (kind, episode, summary, None),
    };
    let envelope = match (OperatorAttentionRequested {
        session: None,
        role: None,
        home: Some(BindingHome::Company(company.clone())),
        episode,
        summary,
        run_id: None,
        deep_link: None,
    })
    .envelope(&ctx)
    {
        Ok(env) => env,
        Err(error) => {
            tracing::warn!(
                event = "company_inbox_alert_build_failed",
                kind,
                company = %company,
                inbox = %inbox,
                %error
            );
            return;
        }
    };
    let persist = match column {
        Some(col) => {
            _store::record_alert_once(home, company, inbox, col, &envelope, now).map(|_| ())
        }
        None => _store::record_single_event(home, &envelope, now).map(|_| ()),
    };
    if let Err(error) = persist {
        tracing::warn!(
            event = "company_inbox_alert_persist_failed",
            kind,
            company = %company,
            inbox = %inbox,
            %error
        );
    }
}

fn emit_auth_alert(
    home: &Home,
    computer: &str,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    now: Timestamp,
) {
    let generation = match inbox_oauth::current_inbox_generation(home, company, inbox) {
        Ok(g) => g,
        Err(error) => {
            tracing::warn!(
                event = "company_inbox_generation_read_failed",
                company = %company,
                inbox = %inbox,
                %error,
            );
            0
        }
    };
    emit_inbox_alert(
        home,
        computer,
        company,
        inbox,
        InboxAlert::Once {
            column: AlertColumn::Auth,
            kind: "auth",
            episode: format!("mail-inbox-auth:{company}:{inbox}:g{generation}"),
            summary: format!(
                "Company `{company}` inbox `{inbox}` OAuth login is missing or revoked; cursor held safely. Re-authorize with `instrukt company mail sign-in --company {company} {inbox}`."
            ),
        },
        now,
    );
}

fn emit_missing_push_alert(
    home: &Home,
    computer: &str,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    watch_renewed_at: Timestamp,
    now: Timestamp,
) {
    emit_inbox_alert(
        home,
        computer,
        company,
        inbox,
        InboxAlert::Once {
            column: AlertColumn::Delivery,
            kind: "delivery",
            episode: format!(
                "mail-inbox-delivery:{company}:{inbox}:{}",
                watch_renewed_at.as_second()
            ),
            summary: format!(
                "Company `{company}` inbox `{inbox}` received no verified Pub/Sub push notification within 15 minutes of Gmail watch renewal; check Pub/Sub subscription and ingress delivery."
            ),
        },
        now,
    );
}

fn emit_cursor_recovery_alert(
    home: &Home,
    computer: &str,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    recovered_count: usize,
    now: Timestamp,
) {
    emit_inbox_alert(
        home,
        computer,
        company,
        inbox,
        InboxAlert::Single {
            kind: "cursor_reset",
            episode: format!(
                "mail-inbox-cursor-reset:{company}:{inbox}:{}",
                now.as_second()
            ),
            summary: format!(
                "Company `{company}` inbox `{inbox}` Gmail history cursor expired (HTTP 404) and was reset via bounded fallback recovery ({recovered_count} message references queued)."
            ),
        },
        now,
    );
}

fn emit_incomplete_recovery_alert(
    home: &Home,
    computer: &str,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    detail: &str,
    now: Timestamp,
) {
    emit_inbox_alert(
        home,
        computer,
        company,
        inbox,
        InboxAlert::Single {
            kind: "recovery_incomplete",
            episode: format!(
                "mail-inbox-recovery-incomplete:{company}:{inbox}:{}",
                now.as_second() / 3600
            ),
            summary: format!(
                "Company `{company}` inbox `{inbox}` recovery did not complete ({detail}); cursor held without advancing past unread mail."
            ),
        },
        now,
    );
}

fn emit_permission_alert(
    home: &Home,
    computer: &str,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    detail: &str,
    now: Timestamp,
) {
    emit_inbox_alert(
        home,
        computer,
        company,
        inbox,
        InboxAlert::Single {
            kind: "permission",
            episode: format!(
                "mail-inbox-permission:{company}:{inbox}:{}",
                now.as_second() / 3600
            ),
            summary: format!(
                "Company `{company}` inbox `{inbox}` Gmail API denied permission ({detail}); check Pub/Sub topic publish permission (`gmail-api-push@system.gserviceaccount.com`), Gmail API enablement, and `gmail.readonly` grant."
            ),
        },
        now,
    );
}

fn emit_watch_renewal_alert(
    home: &Home,
    computer: &str,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    rec: Option<&InboxCursorRecord>,
    detail: &str,
    now: Timestamp,
) {
    let summary = match rec.and_then(|r| r.cursor.as_deref().and(r.watch_expiration)) {
        None => format!(
            "Company `{company}` inbox `{inbox}` initial Gmail watch registration failed ({detail}); no watch is active and push delivery has not started. Check topic configuration and permissions while registration retries."
        ),
        Some(exp) if exp > now => format!(
            "Company `{company}` inbox `{inbox}` Gmail watch renewal failed ({detail}); the current watch remains active until {exp}; renewal does not block delta reads while it retries."
        ),
        Some(exp) => format!(
            "Company `{company}` inbox `{inbox}` Gmail watch renewal failed ({detail}) and the previous watch expired at {exp}; push delivery is stopped until renewal succeeds (manual `instrukt company mail sync` still reads deltas)."
        ),
    };
    emit_inbox_alert(
        home,
        computer,
        company,
        inbox,
        InboxAlert::Single {
            kind: "watch_renewal",
            episode: format!(
                "mail-inbox-watch:{company}:{inbox}:{}",
                now.as_second() / 3600
            ),
            summary,
        },
        now,
    );
}

struct InboxSyncCtx<'a> {
    home: &'a Home,
    computer: &'a str,
    company: &'a ProjectSlug,
    inbox: &'a CompanyInboxConfig,
    run_delta: bool,
    gate: &'a Gate,
    meter: &'a CallMeter,
    now: Timestamp,
}

fn sync_inbox_inner(ctx: InboxSyncCtx<'_>) -> Result<InboxSyncOutcome, String> {
    let InboxSyncCtx {
        home,
        computer,
        company,
        inbox,
        mut run_delta,
        gate,
        meter,
        now,
    } = ctx;
    let mut rec = _store::load_cursor(home, company, &inbox.key)
        .map_err(|e| format!("failed reading inbox cursor: {e}"))?;
    let mut watch_renewed = false;
    let mut cursor_recovered = false;

    let idle_outcome = |watch_renewed: bool,
                        delta_still_owed: bool,
                        watch_error: Option<String>,
                        failure: Option<String>| InboxSyncOutcome {
        summary: InboxSyncSummary {
            company: company.to_string(),
            inbox: inbox.key.to_string(),
            watch_renewed,
            events_appended: 0,
            cursor_recovered: false,
            watch_error,
        },
        delta_still_owed,
        failure,
    };

    // 0. `mcp_logins` absence is the single source of truth for auth hold:
    //    unsigned/revoked inboxes make ZERO external Gmail/OAuth calls until
    //    re-authorized. Once signed in again, a durable `auth_alerted = 1`
    //    automatically schedules catch-up even across transient failures,
    //    restarts, or sign-ins completed by a CLI command.
    let login_state = inbox_oauth::inbox_login_state(home, company, &inbox.key, now)
        .map_err(|e| format!("failed reading inbox login state: {e}"))?;
    if !matches!(login_state, InboxLoginState::SignedIn { .. }) {
        emit_auth_alert(home, computer, company, &inbox.key, now);
        return Ok(idle_outcome(
            false,
            false,
            None,
            Some(format!(
                "company `{company}` inbox `{}` OAuth login is missing or revoked; re-authorize with `instrukt company mail sign-in --company {company} {}`",
                inbox.key, inbox.key
            )),
        ));
    }
    if rec.as_ref().is_some_and(|r| r.auth_alerted) {
        run_delta = true;
    }

    // 1. Check whether previous watch renewal failed to elicit a push within grace window.
    if let Some(renewed_at) = watch_push_missing_since(rec.as_ref(), now) {
        emit_missing_push_alert(home, computer, company, &inbox.key, renewed_at, now);
        rec = _store::load_cursor(home, company, &inbox.key)
            .map_err(|e| format!("failed reloading inbox cursor: {e}"))?;
    }

    let settings = gmail_gate_settings();
    let gmail_key = Key::new("gmail", [company.as_str(), inbox.key.as_str()]);

    // 2. Daily watch renewal (~2 idle calls/inbox/day including Google's
    //    immediate post-watch notification + delta). Gated through outside_gate.
    //    When a stored cursor already exists, a non-revocation renewal failure
    //    raises a redacted operator alert and backs off on `watch_key` ONLY
    //    (`Extent::Key`, even on HTTP 429 / quota 403 since Gmail charges 100
    //    units for `watch` vs 2 units for `history.list`), never blocking
    //    pushed, owed, or manual `sync` delta reads.
    let mut watch_failure: Option<String> = None;
    if watch_renewal_due(rec.as_ref(), now) {
        let watch_key = gmail_key.item("watch");
        match gate.attempt(&watch_key, &settings, || {
            match with_inbox_token_raw(home, company, inbox, meter, now, |tok| {
                _gmail::watch(tok, &inbox.topic, &inbox.label_ids, meter)
            }) {
                Ok(val) => Tried::Done(val),
                Err(InboxCallError::RateLimited {
                    retry_after,
                    detail,
                }) => Tried::Unavailable(
                    Unavailable {
                        reason: Reason::RateLimited,
                        extent: Extent::Key,
                        named: retry_after,
                    },
                    InboxCallError::RateLimited {
                        retry_after,
                        detail,
                    },
                ),
                Err(InboxCallError::NotFound) => Tried::Unavailable(
                    Unavailable {
                        reason: Reason::Unavailable { status: Some(404) },
                        extent: Extent::Key,
                        named: None,
                    },
                    InboxCallError::Transient(
                        "Gmail watch endpoint returned HTTP 404 (check topic)".into(),
                    ),
                ),
                Err(err) => err.into_tried(),
            }
        }) {
            Attempted::Done(watch) => {
                if let Some(stored) = rec.as_ref().and_then(|r| r.cursor.as_deref())
                    && history_id_greater(&watch.history_id, stored)
                {
                    run_delta = true;
                }
                _store::record_watch_renewed(
                    home,
                    company,
                    &inbox.key,
                    &watch.history_id,
                    watch.expiration,
                    now,
                )
                .map_err(|e| format!("failed recording watch renewal: {e}"))?;
                watch_renewed = true;
                rec = _store::load_cursor(home, company, &inbox.key)
                    .map_err(|e| format!("failed reloading inbox cursor: {e}"))?;
            }
            Attempted::Wait { wait, error } => {
                match error.as_ref() {
                    Some(InboxCallError::PermissionDenied(detail)) => {
                        emit_permission_alert(home, computer, company, &inbox.key, detail, now);
                    }
                    Some(other) => {
                        emit_watch_renewal_alert(
                            home,
                            computer,
                            company,
                            &inbox.key,
                            rec.as_ref(),
                            describe_call_error(other),
                            now,
                        );
                    }
                    None => {}
                }
                tracing::warn!(
                    event = "company_inbox_watch_waiting",
                    company = %company,
                    inbox = %inbox.key,
                    wait = %wait,
                );
                let reason = error
                    .as_ref()
                    .map(|e| describe_call_error(e).to_owned())
                    .unwrap_or_else(|| format!("outside gate backoff active ({wait})"));
                let msg = format!("Gmail watch renewal deferred: {reason}");
                if rec.as_ref().and_then(|r| r.cursor.as_deref()).is_none() {
                    return Ok(idle_outcome(false, run_delta, Some(msg.clone()), Some(msg)));
                }
                watch_failure = Some(msg);
            }
            Attempted::Defect(InboxCallError::Revoked(detail)) => {
                emit_auth_alert(home, computer, company, &inbox.key, now);
                return Ok(idle_outcome(
                    false,
                    false,
                    None,
                    Some(format!("Gmail watch renewal revoked: {detail}")),
                ));
            }
            Attempted::Defect(other) => {
                let detail = describe_call_error(&other).to_owned();
                emit_watch_renewal_alert(
                    home,
                    computer,
                    company,
                    &inbox.key,
                    rec.as_ref(),
                    &detail,
                    now,
                );
                tracing::warn!(
                    event = "company_inbox_watch_failed",
                    company = %company,
                    inbox = %inbox.key,
                    error = %detail,
                );
                let msg = format!("Gmail watch renewal failed: {detail}");
                if rec.as_ref().and_then(|r| r.cursor.as_deref()).is_none() {
                    return Ok(idle_outcome(false, run_delta, Some(msg.clone()), Some(msg)));
                }
                watch_failure = Some(msg);
            }
        }
    }

    // 3. Incremental delta read ONLY when push arrived, owed retry, fresh
    //    sign-in/recovery completed, runner started, or daily watch revealed a
    //    higher historyId (never periodic mailbox scan).
    if !run_delta {
        return Ok(idle_outcome(
            watch_renewed,
            false,
            watch_failure.clone(),
            watch_failure,
        ));
    }
    let Some(stored_cursor) = rec.as_ref().and_then(|r| r.cursor.as_deref()) else {
        return Ok(idle_outcome(
            watch_renewed,
            false,
            watch_failure.clone(),
            watch_failure,
        ));
    };

    let delta_key = gmail_key.item("delta");
    let delta_attempt = gate.attempt(&delta_key, &settings, || {
        match with_inbox_token_raw(home, company, inbox, meter, now, |tok| {
            _gmail::list_history(tok, stored_cursor, &inbox.label_ids, meter)
        }) {
            Ok(delta) => Tried::Done(delta),
            Err(err) => err.into_tried(),
        }
    });

    let delta = match delta_attempt {
        Attempted::Done(d) => d,
        Attempted::Wait { wait, error } => {
            if let Some(InboxCallError::PermissionDenied(ref detail)) = error {
                emit_permission_alert(home, computer, company, &inbox.key, detail, now);
            }
            tracing::warn!(
                event = "company_inbox_delta_waiting",
                company = %company,
                inbox = %inbox.key,
                wait = %wait,
            );
            let reason = error
                .as_ref()
                .map(|e| describe_call_error(e).to_owned())
                .unwrap_or_else(|| format!("outside gate backoff active ({wait})"));
            return Ok(idle_outcome(
                watch_renewed,
                true,
                watch_failure,
                Some(format!("Gmail history delta deferred: {reason}")),
            ));
        }
        Attempted::Defect(InboxCallError::HistoryExpired) => {
            // Expired historyId (HTTP 404): paginated per-label OR recovery
            // from last good cursor_at minus 1h overlap.
            let after_ts = rec
                .as_ref()
                .and_then(|r| r.cursor_at)
                .unwrap_or(now)
                .checked_sub(SignedDuration::from_secs(EXPIRED_HISTORY_OVERLAP_SECS))
                .unwrap_or(now);
            let recovery_key = gmail_key.item("recovery");
            match gate.attempt(&recovery_key, &settings, || {
                match with_inbox_token_raw(home, company, inbox, meter, now, |tok| {
                    _gmail::recover_expired_history(
                        tok,
                        after_ts.as_second(),
                        &inbox.label_ids,
                        meter,
                    )
                }) {
                    Ok(delta) => Tried::Done(delta),
                    Err(err) => err.into_tried(),
                }
            }) {
                Attempted::Done(d) => {
                    cursor_recovered = true;
                    d
                }
                Attempted::Wait { wait, error } => {
                    if let Some(InboxCallError::PermissionDenied(ref detail)) = error {
                        emit_permission_alert(home, computer, company, &inbox.key, detail, now);
                    }
                    tracing::warn!(
                        event = "company_inbox_recovery_waiting",
                        company = %company,
                        inbox = %inbox.key,
                        wait = %wait,
                    );
                    let reason = error
                        .as_ref()
                        .map(|e| describe_call_error(e).to_owned())
                        .unwrap_or_else(|| format!("outside gate backoff active ({wait})"));
                    return Ok(idle_outcome(
                        watch_renewed,
                        true,
                        watch_failure,
                        Some(format!("Gmail expired-cursor recovery deferred: {reason}")),
                    ));
                }
                Attempted::Defect(InboxCallError::Revoked(detail)) => {
                    emit_auth_alert(home, computer, company, &inbox.key, now);
                    return Ok(idle_outcome(
                        watch_renewed,
                        false,
                        watch_failure,
                        Some(format!("Gmail expired-cursor recovery revoked: {detail}")),
                    ));
                }
                Attempted::Defect(InboxCallError::IncompleteRecovery(detail)) => {
                    emit_incomplete_recovery_alert(
                        home, computer, company, &inbox.key, &detail, now,
                    );
                    return Ok(idle_outcome(
                        watch_renewed,
                        false,
                        watch_failure,
                        Some(format!(
                            "Gmail expired-cursor recovery incomplete: {detail}"
                        )),
                    ));
                }
                Attempted::Defect(other) => {
                    let detail = describe_call_error(&other).to_owned();
                    tracing::warn!(
                        event = "company_inbox_recovery_failed",
                        company = %company,
                        inbox = %inbox.key,
                        error = %detail,
                    );
                    return Ok(idle_outcome(
                        watch_renewed,
                        false,
                        watch_failure,
                        Some(format!("Gmail expired-cursor recovery failed: {detail}")),
                    ));
                }
            }
        }
        Attempted::Defect(InboxCallError::Revoked(detail)) => {
            emit_auth_alert(home, computer, company, &inbox.key, now);
            return Ok(idle_outcome(
                watch_renewed,
                false,
                watch_failure,
                Some(format!("Gmail history delta revoked: {detail}")),
            ));
        }
        Attempted::Defect(InboxCallError::IncompleteRecovery(detail)) => {
            emit_incomplete_recovery_alert(home, computer, company, &inbox.key, &detail, now);
            return Ok(idle_outcome(
                watch_renewed,
                false,
                watch_failure,
                Some(format!("Gmail history delta incomplete: {detail}")),
            ));
        }
        Attempted::Defect(other) => {
            let detail = describe_call_error(&other).to_owned();
            tracing::warn!(
                event = "company_inbox_delta_failed",
                company = %company,
                inbox = %inbox.key,
                error = %detail,
            );
            return Ok(idle_outcome(
                watch_renewed,
                false,
                watch_failure,
                Some(format!("Gmail history delta failed: {detail}")),
            ));
        }
    };

    let ctx = emission_context(computer, now);
    let mut envelopes = Vec::with_capacity(delta.message_ids.len());
    for message_id in &delta.message_ids {
        let env = CompanyMailReceived {
            company: company.clone(),
            inbox: inbox.key.clone(),
            message: message_id.clone(),
            causation_id: None,
            retry_nonce: None,
        }
        .envelope(&ctx)
        .map_err(|e| format!("failed to build company.mail.received envelope: {e}"))?;
        envelopes.push(env);
    }

    let next_cursor = if delta.latest_history_id.trim().is_empty() {
        stored_cursor.to_owned()
    } else {
        delta.latest_history_id
    };
    let events_appended =
        _store::commit_delta_and_events(home, company, &inbox.key, &next_cursor, &envelopes, now)?;
    if cursor_recovered {
        emit_cursor_recovery_alert(home, computer, company, &inbox.key, envelopes.len(), now);
    }

    Ok(InboxSyncOutcome {
        summary: InboxSyncSummary {
            company: company.to_string(),
            inbox: inbox.key.to_string(),
            watch_renewed,
            events_appended,
            cursor_recovered,
            watch_error: watch_failure,
        },
        delta_still_owed: false,
        failure: None,
    })
}

fn describe_call_error(err: &InboxCallError) -> &str {
    match err {
        InboxCallError::Revoked(s)
        | InboxCallError::PermissionDenied(s)
        | InboxCallError::RateLimited { detail: s, .. }
        | InboxCallError::IncompleteRecovery(s)
        | InboxCallError::Transient(s) => s,
        InboxCallError::HistoryExpired => "Gmail history cursor expired",
        InboxCallError::NotFound => "Gmail resource not found",
        InboxCallError::TooLarge => "Gmail attachment exceeded size limit",
    }
}

fn emission_context(computer: &str, now: Timestamp) -> EmissionContext {
    EmissionContext {
        source: computer.to_owned(),
        time: now,
        project_owner: EventHomeOwner::Unresolved,
        caller_session: None,
    }
}

fn publish_local_pending_best_effort(home: &Home, now: Timestamp) {
    let Ok(global) = Configuration::load_global(home) else {
        return;
    };
    let Ok(transport) = instrukt_runner::transport::EventTransport::from_config(&global) else {
        return;
    };
    let state = instrukt_runner::state::RunnerState::new(home);
    let log = event_log::DbEventLog::new(state, now);
    if let Err(error) = transport.publish_pending(&log) {
        tracing::warn!(
            event = "company_inbox_local_publish_failed",
            %error
        );
    }
}
