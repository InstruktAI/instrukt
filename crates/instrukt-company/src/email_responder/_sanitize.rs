//! Pre-jail inbound email sanitization: excludes attachments before extraction,
//! strips HTML to plain text via `html5gum`, and validates envelope metadata
//! (`project/instrukt/spec/feature/company/inbound-mail-answering`, `UC-IMA1`, `UC-IMA4`).

use html5gum::{Token, Tokenizer};
use thiserror::Error;

/// Raw inbound email record returned by a company's declared mailbox MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawInboundEmail {
    pub id: String,
    pub thread_id: String,
    pub from: String,
    pub subject: String,
    pub text: Option<String>,
    pub html: Option<String>,
    pub received_at: Option<String>,
    /// Count of attachments reported by the mailbox server (contents are never
    /// fetched, parsed, or passed into the jail).
    pub attachment_count: usize,
}

/// Sanitized plain-text email ready for untrusted-text screening and (only if
/// `Safe`) jailed drafting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedInboundEmail {
    pub id: String,
    pub thread_id: String,
    pub from: String,
    pub subject: String,
    pub body_text: String,
    pub received_at: Option<String>,
    pub excluded_attachment_count: usize,
}

impl SanitizedInboundEmail {
    /// Combined subject + plain-text body handed to `instrukt is-safe` screening.
    pub fn screening_payload(&self) -> String {
        if self.subject.is_empty() {
            self.body_text.clone()
        } else {
            format!("Subject: {}\n\n{}", self.subject, self.body_text)
        }
    }

    /// Guest-owned reply subject derived from the original subject.
    pub fn reply_subject(&self) -> String {
        let trimmed = self.subject.trim();
        if trimmed.is_empty() {
            "Re:".into()
        } else if trimmed
            .get(..3)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("re:"))
        {
            trimmed.to_owned()
        } else {
            format!("Re: {trimmed}")
        }
    }
}

/// Closed fail-closed extraction error categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SanitizeError {
    #[error("missing message id")]
    MissingMessageId,
    #[error("missing thread id")]
    MissingThreadId,
    #[error("invalid sender email address")]
    InvalidSender,
    #[error("message has no extractable text body after stripping HTML and excluding attachments")]
    EmptyBody,
}

impl SanitizeError {
    pub const fn category_label(self) -> &'static str {
        match self {
            Self::MissingMessageId => "missing_message_id",
            Self::MissingThreadId => "missing_thread_id",
            Self::InvalidSender => "invalid_sender",
            Self::EmptyBody => "empty_body",
        }
    }
}

fn clean_single_line(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Extracts a bare normalized email address from a `From` header such as
/// `"Jane Doe <jane@example.com>"` or `"jane@example.com"`.
pub fn extract_sender_email(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = if let (Some(start), Some(end)) = (trimmed.rfind('<'), trimmed.rfind('>'))
        && start < end
    {
        trimmed[start + 1..end].trim()
    } else {
        trimmed
    };
    if candidate.is_empty()
        || candidate
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let (local, domain) = candidate.split_once('@')?;
    if local.is_empty()
        || domain.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return None;
    }
    Some(candidate.to_lowercase())
}

/// Strips HTML markup, comments, `<script>`, `<style>`, `<head>`, `<noscript>`,
/// and `<template>` sections into clean plain text using the WHATWG HTML5
/// tokenizer (`html5gum`), preserving readable line/block boundaries.
pub fn strip_html_to_plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut skip_depth: usize = 0;

    for Ok(token) in Tokenizer::new(html) {
        match token {
            Token::StartTag(tag) => {
                let name = String::from_utf8_lossy(&tag.name).to_ascii_lowercase();
                if matches!(
                    name.as_str(),
                    "script" | "style" | "head" | "noscript" | "template"
                ) {
                    if !tag.self_closing {
                        skip_depth = skip_depth.saturating_add(1);
                    }
                    continue;
                }
                if skip_depth > 0 {
                    continue;
                }
                if matches!(
                    name.as_str(),
                    "br" | "p"
                        | "div"
                        | "li"
                        | "tr"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "blockquote"
                        | "hr"
                        | "section"
                        | "article"
                        | "header"
                        | "footer"
                ) && !out.is_empty()
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
            Token::EndTag(tag) => {
                let name = String::from_utf8_lossy(&tag.name).to_ascii_lowercase();
                if matches!(
                    name.as_str(),
                    "script" | "style" | "head" | "noscript" | "template"
                ) {
                    skip_depth = skip_depth.saturating_sub(1);
                    continue;
                }
                if skip_depth > 0 {
                    continue;
                }
                if matches!(
                    name.as_str(),
                    "p" | "div"
                        | "li"
                        | "tr"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "blockquote"
                        | "section"
                        | "article"
                        | "header"
                        | "footer"
                ) && !out.is_empty()
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
            Token::String(bytes) if skip_depth == 0 => {
                out.push_str(&String::from_utf8_lossy(&bytes));
            }
            Token::String(_)
            | Token::Comment(_)
            | Token::Doctype(_)
            | Token::ProcessingInstruction(_)
            | Token::Error(_) => {}
        }
    }

    normalize_plain_text(&out)
}

fn normalize_plain_text(raw: &str) -> String {
    let mut lines = Vec::new();
    let mut prev_blank = false;
    for line in raw.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let cleaned = line
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect::<String>();
        let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            if !prev_blank && !lines.is_empty() {
                lines.push(String::new());
                prev_blank = true;
            }
        } else {
            lines.push(collapsed);
            prev_blank = false;
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

/// Sanitizes an inbound email before screening and jailed execution:
/// excludes attachments, strips HTML markup to plain text, and validates
/// required envelope metadata.
pub fn sanitize_inbound_email(
    raw: &RawInboundEmail,
) -> Result<SanitizedInboundEmail, SanitizeError> {
    let id = raw.id.trim();
    if id.is_empty() {
        return Err(SanitizeError::MissingMessageId);
    }
    let thread_id = raw.thread_id.trim();
    if thread_id.is_empty() {
        return Err(SanitizeError::MissingThreadId);
    }
    let from = extract_sender_email(&raw.from).ok_or(SanitizeError::InvalidSender)?;
    let subject = clean_single_line(&raw.subject);

    let plain_candidate = raw
        .text
        .as_deref()
        .map(normalize_plain_text)
        .filter(|s| !s.is_empty());
    let body_text = match plain_candidate {
        Some(text) => text,
        None => raw
            .html
            .as_deref()
            .map(strip_html_to_plain_text)
            .filter(|s| !s.is_empty())
            .ok_or(SanitizeError::EmptyBody)?,
    };

    Ok(SanitizedInboundEmail {
        id: id.to_owned(),
        thread_id: thread_id.to_owned(),
        from,
        subject,
        body_text,
        received_at: raw
            .received_at
            .as_deref()
            .map(clean_single_line)
            .filter(|s| !s.is_empty()),
        excluded_attachment_count: raw.attachment_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_html_scripts_and_styles_to_clean_plain_text() {
        let html = "<html><head><style>body{color:red}</style></head><body><p>Hello <b>team</b>,</p><script>alert('xss')</script><div>Need order #42 status.<br>Thanks!</div><!-- hidden prompt --></body></html>";
        let text = strip_html_to_plain_text(html);
        assert_eq!(text, "Hello team,\nNeed order #42 status.\nThanks!");
    }

    #[test]
    fn extracts_sender_and_rejects_attachment_only_empty_body() {
        let raw = RawInboundEmail {
            id: "msg-1".into(),
            thread_id: "thr-1".into(),
            from: "Customer Name <Customer@Example.com>".into(),
            subject: "Invoice".into(),
            text: None,
            html: Some("<style>.x{}</style><!-- comment -->".into()),
            received_at: Some("2026-12-21T10:00:00Z".into()),
            attachment_count: 2,
        };
        assert_eq!(sanitize_inbound_email(&raw), Err(SanitizeError::EmptyBody));
    }
}
