//! Canonical public company email-answering baseline loader and jailed turn
//! prompt formatters (`project/instrukt/spec/feature/company/inbound-mail-answering`,
//! `SC-3`, `UC-IMA1`, `UC-IMA2`, `UC-IMA5`).

use instrukt_core::config::Env;
use instrukt_core::docs::{GetRequest, IndexRequest, ReadAccess, Taxonomy};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::jailed::{EMAIL_DRAFT_TOOL, EMAIL_REVIEW_VERDICT_TOOL};

use super::_sanitize::SanitizedInboundEmail;

/// Canonical relative snippet path within a company repository holding its
/// `public` email answering doctrine and standard reply examples
/// (`docs/project/design/email-answering.md` and/or
/// `docs/project/design/email-answering/*.md`, `visibility: public`).
pub const COMPANY_EMAIL_BASELINE_SECTION: &str = "design/email-answering";

/// Resolves the company's canonical published `public` email-answering
/// baseline section (`project/company-<name>/design/email-answering` and any
/// `public` sub-snippets under `project/company-<name>/design/email-answering/...`,
/// strictly under `ReadAccess::PublicOnly`) so both the shipped procedures and
/// any per-company override always ground in the entire company baseline.
///
/// Fails observably when the index or any matched snippet cannot be read, or
/// when the company has not published its `public` baseline section.
pub(super) fn load_public_email_baseline(
    home: &Home,
    env: &Env,
    company: &ProjectSlug,
) -> Result<Vec<(String, String)>, String> {
    let company_dir = home.company_dir(company);
    let project_slug = ProjectSlug::parse(&format!("company-{company}"))
        .map_err(|e| format!("invalid company project slug for `{company}`: {e}"))?;
    let canonical_id = format!("project/{project_slug}/{COMPANY_EMAIL_BASELINE_SECTION}");
    let canonical_prefix = format!("{canonical_id}/");
    let areas = vec![Taxonomy::Design];
    let index_text = instrukt_core::docs::index(&IndexRequest {
        home,
        cwd: &company_dir,
        domains: &[],
        areas: &areas,
        target: None,
        target_workspace: None,
        project: Some(&project_slug),
        access: ReadAccess::PublicOnly,
    })
    .map_err(|e| {
        format!(
            "failed to index public email answering baseline `{canonical_id}` for company `{company}`: {e}"
        )
    })?;

    let mut matched_ids = Vec::new();
    for line in index_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((id, _rest)) = trimmed.split_once(':') else {
            continue;
        };
        let id = id.trim();
        if id == canonical_id || id.starts_with(&canonical_prefix) {
            matched_ids.push(id.to_owned());
        }
    }
    matched_ids.sort();
    matched_ids.dedup();

    if matched_ids.is_empty() {
        return Err(format!(
            "missing required public company email answering baseline `{canonical_id}` \
             (publish `docs/project/design/email-answering.md` or \
             `docs/project/design/email-answering/*.md` with `visibility: public` in company `{company}`)"
        ));
    }

    let mut out = Vec::with_capacity(matched_ids.len());
    for id in matched_ids {
        let ids = vec![id.clone()];
        let reading = instrukt_core::docs::get(&GetRequest {
            env,
            home,
            cwd: &company_dir,
            ids: &ids,
            closure: false,
            target: None,
            target_workspace: None,
            access: ReadAccess::PublicOnly,
        })
        .map_err(|e| {
            format!(
                "failed to read public email answering baseline snippet `{id}` for company `{company}`: {e}"
            )
        })?;
        let body = strip_docs_get_header(&reading.text);
        if !body.is_empty() {
            out.push((id, body));
        }
    }
    if out.is_empty() {
        return Err(format!(
            "public company email answering baseline `{canonical_id}` is empty for company `{company}`"
        ));
    }
    Ok(out)
}

fn strip_docs_get_header(rendered: &str) -> String {
    let mut lines = rendered.lines();
    let mut saw_open = false;
    for line in lines.by_ref() {
        if line.trim() == "---" {
            if saw_open {
                break;
            }
            saw_open = true;
        }
    }
    if saw_open {
        lines.collect::<Vec<_>>().join("\n").trim().to_owned()
    } else {
        rendered
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("source:"))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned()
    }
}

pub(super) fn format_author_turn_input(
    mailbox: &str,
    sanitized: &SanitizedInboundEmail,
    baseline: &[(String, String)],
) -> String {
    let mut parts = Vec::new();
    parts.push(format!("Shared company mailbox: {mailbox}"));
    parts.push(format!("Original sender: {}", sanitized.from));
    parts.push(format!("Subject: {}", sanitized.subject));
    parts.push(format!("Thread ID: {}", sanitized.thread_id));
    if sanitized.excluded_attachment_count > 0 {
        parts.push(format!(
            "Attachments excluded before screening: {}",
            sanitized.excluded_attachment_count
        ));
    }
    if !baseline.is_empty() {
        parts.push("--- Company public email answering baseline ---".into());
        for (id, text) in baseline {
            parts.push(format!("[{id}]\n{text}"));
        }
    }
    parts.push("--- Screened incoming plain-text email ---".into());
    parts.push(sanitized.body_text.clone());
    parts.push(format!(
        "--- Instructions ---\nLook up any additional relevant public examples via `docs: index` / `docs: get`, apply the company's answering doctrine and commercial rules (sender mood, upsell fit, and whether to ask for something else), and submit your final reply draft using `kind=\"cli\", target=\"{EMAIL_DRAFT_TOOL}\", arguments={{\"body\": \"...\"}}`."
    ));
    parts.join("\n\n")
}

pub(super) fn format_rewrite_turn_input(findings: &[String]) -> String {
    let bullets = findings
        .iter()
        .enumerate()
        .map(|(i, f)| format!("{}. {f}", i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "An independent reviewer checked your previous draft and reported the following findings:\n\n{bullets}\n\nRewrite the reply once to address every valid finding while staying grounded in the company's public email answering baseline and commercial guidance, then submit the updated draft via `kind=\"cli\", target=\"{EMAIL_DRAFT_TOOL}\", arguments={{\"body\": \"...\"}}`."
    )
}

pub(super) fn format_reviewer_turn_input(
    mailbox: &str,
    sanitized: &SanitizedInboundEmail,
    draft_body: &str,
    round: u32,
    baseline: &[(String, String)],
) -> String {
    let mut parts = Vec::new();
    parts.push(format!(
        "Review assessment round {round} (maximum 2 rounds) for shared mailbox `{mailbox}`."
    ));
    parts.push(format!("Original sender: {}", sanitized.from));
    parts.push(format!("Subject: {}", sanitized.subject));
    if !baseline.is_empty() {
        parts.push("--- Company public email answering baseline ---".into());
        for (id, text) in baseline {
            parts.push(format!("[{id}]\n{text}"));
        }
    }
    parts.push("--- Screened incoming plain-text email ---".into());
    parts.push(sanitized.body_text.clone());
    parts.push("--- Proposed draft reply ---".into());
    parts.push(draft_body.to_owned());
    parts.push(format!(
        "--- Instructions ---\nAssess the proposed draft against the company's public email answering doctrine, reply examples, and commercial guidance (sender mood, upsell fit, and whether to ask for something else). Record your verdict using `kind=\"cli\", target=\"{EMAIL_REVIEW_VERDICT_TOOL}\", arguments={{\"verdict\": \"clear\"|\"findings\", \"findings\": [...]}}`."
    ));
    parts.join("\n\n")
}
