//! Reserved built-in guest proxy CLI tools for inbound email answering and
//! reviewing (`project/instrukt/spec/feature/company/inbound-mail-answering`).
//!
//! Both tools keep mailbox, destination, threading, and send authority
//! exclusively on the guest:
//! - `cli: email-draft` accepts strictly `{"body": string}`.
//! - `cli: email-review-verdict` accepts strictly
//!   `{"verdict": "clear" | "findings", "findings": string[]}` with zero
//!   external write capability.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Reserved built-in guest proxy CLI tool slug for guest-bound inbound email
/// reply draft submission (`UC-IMA1`, `UC-IMA3`). Accepts strictly
/// `{"body": string}` — destination, thread, mailbox, and send authority
/// remain exclusively on the guest.
pub const EMAIL_DRAFT_TOOL: &str = "email-draft";

/// Reserved built-in guest proxy CLI tool slug for structured jailed email
/// review verdicts (`UC-IMA2`). Accepts strictly
/// `{"verdict": "clear" | "findings", "findings": string[]}` with zero
/// external write capability.
pub const EMAIL_REVIEW_VERDICT_TOOL: &str = "email-review-verdict";

/// Guest-captured reply draft body emitted when an allowlisted jailed email
/// answering procedure calls `cli: email-draft`. Carries strictly the reply
/// body text; mailbox, recipient, thread, and send switch live on the guest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailDraftSubmission {
    pub body: String,
}

/// Closed verdict enum emitted by `cli: email-review-verdict`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdictKind {
    Clear,
    Findings,
}

/// Structured review verdict emitted when an allowlisted jailed email reviewer
/// calls `cli: email-review-verdict`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailReviewVerdict {
    pub verdict: ReviewVerdictKind,
    #[serde(default)]
    pub findings: Vec<String>,
}

/// Validates `cli: email-draft` arguments strictly as `{"body": <non-blank string>}`.
pub(super) fn parse_email_draft_arguments(arguments: &Value) -> Result<String, String> {
    let Some(map) = arguments.as_object() else {
        return Err(format!(
            "refused: `cli {EMAIL_DRAFT_TOOL}` arguments must be a JSON object with strictly `body`"
        ));
    };
    for k in map.keys() {
        if k != "body" {
            return Err(format!(
                "refused: `cli {EMAIL_DRAFT_TOOL}` accepts strictly `body`; guest-bound destination, thread, and mailbox fields (`{k}`) cannot be supplied by the jailed agent"
            ));
        }
    }
    let Some(raw_body) = map.get("body").and_then(Value::as_str) else {
        return Err(format!(
            "refused: `cli {EMAIL_DRAFT_TOOL}` requires a non-empty string `body`"
        ));
    };
    let trimmed = raw_body.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "refused: `cli {EMAIL_DRAFT_TOOL}` requires a non-blank `body`"
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates `cli: email-review-verdict` arguments strictly against the closed
/// `clear | findings` verdict envelope.
pub(super) fn parse_email_review_verdict_arguments(
    arguments: &Value,
) -> Result<EmailReviewVerdict, String> {
    let Some(map) = arguments.as_object() else {
        return Err(format!(
            "refused: `cli {EMAIL_REVIEW_VERDICT_TOOL}` arguments must be a JSON object with `verdict` and optional `findings`"
        ));
    };
    for k in map.keys() {
        if k != "verdict" && k != "findings" {
            return Err(format!(
                "refused: `cli {EMAIL_REVIEW_VERDICT_TOOL}` accepts only `verdict` and `findings`, not `{k}`"
            ));
        }
    }
    let verdict_kind = match map.get("verdict").and_then(Value::as_str) {
        Some("clear") => ReviewVerdictKind::Clear,
        Some("findings") => ReviewVerdictKind::Findings,
        _ => {
            return Err(format!(
                "refused: `cli {EMAIL_REVIEW_VERDICT_TOOL}` requires `verdict` to be `\"clear\"` or `\"findings\"`"
            ));
        }
    };
    let findings = match map.get("findings") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(text) = item.as_str() else {
                    return Err(format!(
                        "refused: `cli {EMAIL_REVIEW_VERDICT_TOOL}` `findings` entries must be strings"
                    ));
                };
                let cleaned = text.trim();
                if !cleaned.is_empty() {
                    out.push(cleaned.to_owned());
                }
            }
            out
        }
        Some(_) => {
            return Err(format!(
                "refused: `cli {EMAIL_REVIEW_VERDICT_TOOL}` `findings` must be an array of strings"
            ));
        }
    };
    if verdict_kind == ReviewVerdictKind::Findings && findings.is_empty() {
        return Err(format!(
            "refused: `cli {EMAIL_REVIEW_VERDICT_TOOL}` with `verdict: \"findings\"` requires at least one non-empty finding"
        ));
    }
    if verdict_kind == ReviewVerdictKind::Clear && !findings.is_empty() {
        return Err(format!(
            "refused: `cli {EMAIL_REVIEW_VERDICT_TOOL}` with `verdict: \"clear\"` must have empty `findings`"
        ));
    }
    Ok(EmailReviewVerdict {
        verdict: verdict_kind,
        findings,
    })
}
