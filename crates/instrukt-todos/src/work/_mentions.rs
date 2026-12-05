//! Pure GitHub mention parsing, HTML-comment stripping, writer classification,
//! bounded context selection, and deterministic project-App reply/notice
//! formatting (`project/instrukt/spec/feature/work/github-record`).

use std::collections::BTreeMap;
use std::ops::Range;

use instrukt_core::ids::TodoSlug;
use instrukt_runner::interfaces::TodoKind;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use super::_github_surfaces::{CollaboratorRole, CommentWriter};
use super::_mentions_db::MentionCursor;

/// Maximum number of prior comments included in a `[Instrukt GitHub Context]`
/// envelope.
pub const GITHUB_CONTEXT_MAX_COMMENTS: usize = 20;

/// Maximum combined UTF-8 byte length of prior comment bodies included in a
/// `[Instrukt GitHub Context]` envelope (keeping combined runtime input well
/// under the 64 KiB budget).
pub const GITHUB_CONTEXT_MAX_BYTES: usize = 32 * 1024;

/// Classification of the complete writer set (author + every editor) of an
/// addressed mention comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterClass {
    /// Any writer is a bot account — excluded from waking and fixed replies.
    Bot,
    /// Every writer is a non-bot collaborator with repository write/admin
    /// access. `owners_only` is true iff every writer is a repository admin
    /// or listed in project `github.approvers`.
    TrustedCollaborator { owners_only: bool },
    /// At least one writer lacks repository write access (or edit history
    /// could not be verified).
    NonCollaborator,
}

/// Trust level of a prior comment in thread context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextTrust {
    /// All writers are non-bot write-access collaborators or instrukt's own
    /// configured GitHub Apps.
    Direct,
    /// At least one writer lacks write access (including Moderate/Read/None),
    /// is an external bot, or has unverified edit history.
    Outside,
}

/// One candidate prior comment considered for thread context assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawContextComment {
    pub comment_key: String,
    pub comment_url: String,
    pub author_login: String,
    pub is_instrukt: bool,
    pub created_at: String,
    pub raw_body: String,
    pub trust: ContextTrust,
}

/// Post-strip prior comment selected into the bounded context window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedContextComment {
    pub comment_key: String,
    pub comment_url: String,
    pub author_login: String,
    pub is_instrukt: bool,
    pub created_at: String,
    pub stripped_body: String,
    pub trust: ContextTrust,
}

/// Bounded, post-strip prior context window for an admitted mention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedContextWindow {
    pub omitted_count: usize,
    pub comments: Vec<SelectedContextComment>,
}

/// One child todo of a structural holder, with its locally recorded reflected
/// GitHub issue number when already reflected (`SC-9`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuralHolderChild {
    pub slug: TodoSlug,
    pub issue_number: Option<u64>,
}

/// Why an admitted collaborator mention does not wake any model and instead
/// receives a deterministic fixed reply from the project App (`SC-9`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NonWakingReason {
    Held {
        reason: Option<String>,
    },
    Iceboxed,
    StructuralHolder {
        children: Vec<StructuralHolderChild>,
    },
    WaitingOnPrerequisites(Vec<TodoSlug>),
    AutostartWithheld {
        kind: TodoKind,
    },
    ScheduledTask,
    Finalized,
}

fn gfm_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
}

/// Strips HTML comment spans (`<!-- ... -->`, abrupt `<!-->` / `<!--->`, and
/// unclosed `<!--` through the end of the HTML block) strictly inside
/// `pulldown-cmark` `Event::Html` and `Event::InlineHtml` byte ranges.
///
/// Preserves CommonMark Type-2 closing-line trailing visible text
/// (e.g. `<!-- note --> @instruktai-author approve`), non-comment raw HTML
/// (e.g. `<details>`), fenced/indented/inline code, and backslash-escaped
/// `\<!--` text verbatim.
pub fn strip_html_comments(markdown: &str) -> String {
    let mut html_ranges: Vec<Range<usize>> = Vec::new();
    let mut in_html_block = false;
    let mut current_block: Option<Range<usize>> = None;

    for (event, range) in Parser::new_ext(markdown, gfm_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::HtmlBlock) => {
                in_html_block = true;
                current_block = None;
            }
            Event::End(TagEnd::HtmlBlock) => {
                in_html_block = false;
                if let Some(block) = current_block.take() {
                    push_merged_range(&mut html_ranges, block);
                }
            }
            Event::Html(_) => {
                if in_html_block {
                    current_block = Some(match current_block.take() {
                        Some(prev) => prev.start.min(range.start)..prev.end.max(range.end),
                        None => range,
                    });
                } else {
                    push_merged_range(&mut html_ranges, range);
                }
            }
            Event::InlineHtml(_) => {
                push_merged_range(&mut html_ranges, range);
            }
            _ => {}
        }
    }
    if let Some(block) = current_block.take() {
        push_merged_range(&mut html_ranges, block);
    }

    let mut excise: Vec<Range<usize>> = Vec::new();
    for range in html_ranges {
        let Some(slice) = markdown.get(range.clone()) else {
            continue;
        };
        collect_comment_spans(slice, range.start, &mut excise);
    }
    if excise.is_empty() {
        return markdown.to_owned();
    }

    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0usize;
    for span in excise {
        if span.start > cursor {
            out.push_str(&markdown[cursor..span.start]);
        }
        cursor = cursor.max(span.end);
    }
    if cursor < markdown.len() {
        out.push_str(&markdown[cursor..]);
    }
    out
}

fn push_merged_range(ranges: &mut Vec<Range<usize>>, next: Range<usize>) {
    if next.is_empty() {
        return;
    }
    if let Some(last) = ranges.last_mut()
        && next.start <= last.end
    {
        last.end = last.end.max(next.end);
        return;
    }
    ranges.push(next);
}

fn collect_comment_spans(slice: &str, base: usize, out: &mut Vec<Range<usize>>) {
    let mut pos = 0usize;
    while let Some(rel) = slice[pos..].find("<!--") {
        let start = pos + rel;
        let after_open = start + 4;
        let rest = &slice[after_open..];
        let end = if rest.starts_with('>') {
            after_open + 1
        } else if rest.starts_with("->") {
            after_open + 2
        } else if let Some(close) = rest.find("-->") {
            after_open + close + 3
        } else {
            slice.len()
        };
        push_merged_range(out, (base + start)..(base + end));
        pos = end;
    }
}

/// Whether `stripped_markdown` addresses `@<author_slug>` outside fenced/indented
/// code blocks, inline code spans, blockquotes (including nested and lazy
/// continuations), HTML blocks, image alt text, link/image URLs, and
/// backslash-escaped `\@`, at non-username boundaries (`[^A-Za-z0-9_-]` or
/// start/end of text), case-insensitively.
pub fn mentions_handle(stripped_markdown: &str, author_slug: &str) -> bool {
    if author_slug.is_empty() {
        return false;
    }
    let needle = format!("@{}", author_slug.to_ascii_lowercase());
    let mut code_block_depth = 0usize;
    let mut blockquote_depth = 0usize;
    let mut html_block_depth = 0usize;
    let mut image_depth = 0usize;
    let mut run = String::new();

    for (event, range) in Parser::new_ext(stripped_markdown, gfm_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                if flush_run_matches(&mut run, &needle) {
                    return true;
                }
                code_block_depth += 1;
            }
            Event::End(TagEnd::CodeBlock) => {
                code_block_depth = code_block_depth.saturating_sub(1);
            }
            Event::Start(Tag::BlockQuote(_)) => {
                if flush_run_matches(&mut run, &needle) {
                    return true;
                }
                blockquote_depth += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                blockquote_depth = blockquote_depth.saturating_sub(1);
            }
            Event::Start(Tag::HtmlBlock) => {
                if flush_run_matches(&mut run, &needle) {
                    return true;
                }
                html_block_depth += 1;
            }
            Event::End(TagEnd::HtmlBlock) => {
                html_block_depth = html_block_depth.saturating_sub(1);
            }
            Event::Start(Tag::Image { .. }) => {
                if flush_run_matches(&mut run, &needle) {
                    return true;
                }
                image_depth += 1;
            }
            Event::End(TagEnd::Image) => {
                image_depth = image_depth.saturating_sub(1);
            }
            Event::Text(text)
                if code_block_depth == 0
                    && blockquote_depth == 0
                    && html_block_depth == 0
                    && image_depth == 0 =>
            {
                let raw = stripped_markdown.get(range.clone());
                let escaped_at = raw == Some("\\@")
                    || (text.starts_with('@')
                        && raw.is_some_and(|s| s.starts_with('@'))
                        && odd_preceding_backslashes(stripped_markdown, range.start));
                if escaped_at {
                    if flush_run_matches(&mut run, &needle) {
                        return true;
                    }
                    // Break any potential `@handle` boundary without emitting `@`.
                    run.push('\\');
                    if let Some(rest) = text.strip_prefix('@') {
                        run.push_str(rest);
                    }
                } else {
                    run.push_str(&text);
                }
            }
            _ => {
                if flush_run_matches(&mut run, &needle) {
                    return true;
                }
            }
        }
    }
    flush_run_matches(&mut run, &needle)
}

fn odd_preceding_backslashes(src: &str, offset: usize) -> bool {
    let bytes = src.as_bytes();
    let mut count = 0usize;
    let mut idx = offset;
    while idx > 0 && bytes[idx - 1] == b'\\' {
        count += 1;
        idx -= 1;
    }
    count % 2 == 1
}

fn flush_run_matches(run: &mut String, needle_lower: &str) -> bool {
    if run.is_empty() {
        return false;
    }
    let matched = contains_handle_token(run, needle_lower);
    run.clear();
    matched
}

fn is_username_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn contains_handle_token(text: &str, needle_lower: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find(needle_lower) {
        let start = pos + rel;
        let end = start + needle_lower.len();
        let before_ok = start == 0 || !is_username_char(bytes[start - 1]);
        let after_ok = end == bytes.len() || !is_username_char(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        pos = start + 1;
    }
    false
}

/// Classifies the complete writer set (original author + all editors) of an
/// addressed mention comment.
pub fn classify_writers(
    writers: &[CommentWriter],
    roles: &BTreeMap<String, CollaboratorRole>,
    configured_approvers: &[String],
) -> WriterClass {
    if writers.is_empty() {
        return WriterClass::NonCollaborator;
    }
    if writers.iter().any(|w| {
        w.is_bot
            || roles
                .get(&w.login.to_ascii_lowercase())
                .is_some_and(|r| r.is_bot)
    }) {
        return WriterClass::Bot;
    }
    let all_write = writers.iter().all(|w| {
        roles
            .get(&w.login.to_ascii_lowercase())
            .is_some_and(|r| !r.is_bot && r.permission.can_write())
    });
    if !all_write {
        return WriterClass::NonCollaborator;
    }
    let owners_only = writers.iter().all(|w| {
        let lower = w.login.to_ascii_lowercase();
        roles.get(&lower).is_some_and(|r| r.permission.is_admin())
            || configured_approvers
                .iter()
                .any(|approver| approver.eq_ignore_ascii_case(&w.login))
    });
    WriterClass::TrustedCollaborator { owners_only }
}

/// Classifies a prior thread comment as `Direct` (trusted non-bot write-access
/// collaborators or instrukt's own configured Apps) or `Outside` (requiring
/// stateless safety screening before entering context).
pub fn classify_context_trust(
    writers: &[CommentWriter],
    roles: &BTreeMap<String, CollaboratorRole>,
    instrukt_app_logins: &[String],
) -> ContextTrust {
    if writers.is_empty() {
        return ContextTrust::Outside;
    }
    let all_direct = writers.iter().all(|w| {
        if instrukt_app_logins
            .iter()
            .any(|login| login.eq_ignore_ascii_case(&w.login))
        {
            return true;
        }
        !w.is_bot
            && roles
                .get(&w.login.to_ascii_lowercase())
                .is_some_and(|r| !r.is_bot && r.permission.can_write())
    });
    if all_direct {
        ContextTrust::Direct
    } else {
        ContextTrust::Outside
    }
}

/// Selects the bounded, post-strip context window of prior entries strictly
/// after `cursor` and strictly before `trigger_comment_key` (or strictly
/// earlier than `trigger_created_at` if `trigger_comment_key` is absent from
/// `chronological_thread`, never including entries at or after the trigger).
///
/// Strips HTML comments from every entry, omits outside comments that have
/// zero words after stripping (without calling `is_safe` and without counting
/// them as withheld), and truncates oldest-first to at most
/// [`GITHUB_CONTEXT_MAX_COMMENTS`] entries and [`GITHUB_CONTEXT_MAX_BYTES`]
/// bytes of body text.
pub fn select_context_window(
    chronological_thread: Vec<RawContextComment>,
    cursor: Option<&MentionCursor>,
    trigger_comment_key: &str,
    trigger_created_at: &str,
) -> SelectedContextWindow {
    let before_trigger: Vec<RawContextComment> = if let Some(trigger_pos) = chronological_thread
        .iter()
        .position(|c| c.comment_key == trigger_comment_key)
    {
        chronological_thread.into_iter().take(trigger_pos).collect()
    } else if trigger_created_at.is_empty() {
        Vec::new()
    } else {
        chronological_thread
            .into_iter()
            .filter(|c| {
                super::_github_surfaces::compare_entry_timestamps(&c.created_at, trigger_created_at)
                    .is_lt()
            })
            .collect()
    };

    let start_idx = match cursor {
        None => 0,
        Some(cursor) => {
            if let Some(idx) = before_trigger
                .iter()
                .position(|c| c.comment_key == cursor.last_comment_key)
            {
                idx + 1
            } else {
                before_trigger
                    .iter()
                    .position(|c| {
                        super::_github_surfaces::compare_entry_timestamps(
                            &c.created_at,
                            &cursor.last_comment_at,
                        )
                        .is_gt()
                    })
                    .unwrap_or(before_trigger.len())
            }
        }
    };

    let mut eligible: Vec<SelectedContextComment> = Vec::new();
    for raw in &before_trigger[start_idx..] {
        let stripped_body = strip_html_comments(&raw.raw_body);
        if raw.trust == ContextTrust::Outside && stripped_body.split_whitespace().next().is_none() {
            continue;
        }
        eligible.push(SelectedContextComment {
            comment_key: raw.comment_key.clone(),
            comment_url: raw.comment_url.clone(),
            author_login: raw.author_login.clone(),
            is_instrukt: raw.is_instrukt,
            created_at: raw.created_at.clone(),
            stripped_body,
            trust: raw.trust,
        });
    }

    let mut omitted_count = 0usize;
    if eligible.len() > GITHUB_CONTEXT_MAX_COMMENTS {
        let drop_n = eligible.len() - GITHUB_CONTEXT_MAX_COMMENTS;
        eligible.drain(0..drop_n);
        omitted_count += drop_n;
    }

    let mut total_bytes: usize = eligible.iter().map(|c| c.stripped_body.len()).sum();
    while total_bytes > GITHUB_CONTEXT_MAX_BYTES && !eligible.is_empty() {
        let removed = eligible.remove(0);
        total_bytes = total_bytes.saturating_sub(removed.stripped_body.len());
        omitted_count += 1;
    }

    SelectedContextWindow {
        omitted_count,
        comments: eligible,
    }
}

/// Deterministic fixed reply posted by code as the project App when a
/// write-access collaborator mentions a todo's agent in a non-waking state
/// (`SC-9`).
pub fn format_non_waking_reply(slug: &TodoSlug, reason: &NonWakingReason) -> String {
    match reason {
        NonWakingReason::Held { reason: Some(why) } if !why.trim().is_empty() => format!(
            "Todo `{slug}` is currently on hold ({why}), so its agent was not woken. Remove the `on-hold` label or release the hold to resume."
        ),
        NonWakingReason::Held { .. } => format!(
            "Todo `{slug}` is currently on hold, so its agent was not woken. Remove the `on-hold` label or release the hold to resume."
        ),
        NonWakingReason::Iceboxed => format!(
            "Todo `{slug}` is parked in the icebox, so its agent was not woken. Reactivate the todo first."
        ),
        NonWakingReason::StructuralHolder { children } => {
            if children.is_empty() {
                format!(
                    "Todo `{slug}` is a parent group (structural holder) with no agent of its own, and has no child todos yet."
                )
            } else {
                let refs: Vec<String> = children
                    .iter()
                    .map(|child| match child.issue_number {
                        Some(number) => format!("#{number} (`{}`)", child.slug),
                        None => format!("`{}`", child.slug),
                    })
                    .collect();
                format!(
                    "Todo `{slug}` is a parent group (structural holder) with no agent of its own; continue on its child issues: {}.",
                    refs.join(", ")
                )
            }
        }
        NonWakingReason::WaitingOnPrerequisites(unmet) => {
            let names: Vec<&str> = unmet.iter().map(TodoSlug::as_str).collect();
            format!(
                "Todo `{slug}` is waiting on undelivered prerequisites ({}), so its agent was not woken.",
                names.join(", ")
            )
        }
        NonWakingReason::AutostartWithheld { kind } => format!(
            "Todo `{slug}` ({kind}) has not been picked up yet because `runner.autostart` withholds automatic pickup, so its agent was not woken."
        ),
        NonWakingReason::ScheduledTask => format!(
            "Todo `{slug}` is an approved scheduled task running on its configured schedule, so its agent was not woken by mention."
        ),
        NonWakingReason::Finalized => format!(
            "Todo `{slug}` is finalized and awaiting integration, so its agent was not woken."
        ),
    }
}

/// Deterministic fixed reply posted once per person per issue/PR as the
/// project App when a non-collaborator mentions the todo's agent (`SC-3`).
pub fn format_collaborators_only_reply(author_login: &str) -> String {
    format!("@{author_login} This agent answers project collaborators with write access only.")
}

/// Deterministic factual escalation notice posted once per flagged outside
/// comment as the project App (`SC-10`). Carries ONLY the flagged comment's
/// HTML link and author login — never raw comment text and never raw model
/// `reason`.
pub fn format_screening_escalation_notice(
    flagged_comment_url: &str,
    flagged_author_login: &str,
) -> String {
    format!(
        "Safety screening withheld an outside comment by @{flagged_author_login} from agent context: {flagged_comment_url}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::RepoPermission;

    #[test]
    fn strip_html_comments_handles_type2_code_escapes_abrupt_and_unclosed() {
        // CommonMark Type-2 closing-line trailing visible text stays addressable.
        let type2 = "<!-- note --> @instruktai-author approve";
        assert!(mentions_handle(
            &strip_html_comments(type2),
            "instruktai-author"
        ));

        // Hidden mention inside HTML comment is removed; visible mention beside
        // non-comment raw HTML (<details>) stays addressable.
        let hidden_only = "<!-- @instruktai-author approve -->";
        let stripped_hidden = strip_html_comments(hidden_only);
        assert!(stripped_hidden.trim().is_empty());
        assert!(!mentions_handle(&stripped_hidden, "instruktai-author"));

        let details =
            "<details><summary>Logs</summary>\n\n<!-- @instruktai-author -->\nvisible\n</details>";
        let stripped_details = strip_html_comments(details);
        assert!(!stripped_details.is_empty());
        assert!(!mentions_handle(&stripped_details, "instruktai-author"));
        assert!(stripped_details.len() < details.len());

        // Code blocks, inline code, and backslash escapes leave comments intact
        // (byte length unchanged when no real HTML comment is present).
        for preserved in [
            "```html\n<!-- kept in fenced -->\n```",
            "    <!-- kept in indented -->",
            "`<!-- single -->` and ``<!-- double -->``",
            r"\<!-- escaped comment -->",
            "<details><summary>Logs</summary>\n\nvisible\n</details>",
        ] {
            assert_eq!(strip_html_comments(preserved).len(), preserved.len());
        }

        // Abrupt comments (<!-->, <!--->) close immediately; trailing mention survives.
        assert!(mentions_handle(
            &strip_html_comments("<!--> @instruktai-author"),
            "instruktai-author"
        ));
        assert!(mentions_handle(
            &strip_html_comments("<!---> @instruktai-author"),
            "instruktai-author"
        ));

        // Unclosed HTML comment strips to EOF so trailing hidden handle never matches.
        let unclosed = "before\n\n<!-- unclosed\nsecond line\n@instruktai-author";
        assert!(!mentions_handle(
            &strip_html_comments(unclosed),
            "instruktai-author"
        ));
    }

    #[test]
    fn mentions_handle_ignores_code_blockquotes_html_urls_escapes_and_partial_names() {
        assert!(mentions_handle(
            "Hey @instruktai-author please review",
            "instruktai-author"
        ));
        assert!(mentions_handle("@INSTRUKTAI-AUTHOR!", "instruktai-author"));
        assert!(mentions_handle(
            "[@instruktai-author](https://example.com)",
            "instruktai-author"
        ));

        // Ignored contexts.
        assert!(!mentions_handle(
            "```\n@instruktai-author\n```",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            "    @instruktai-author",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            "`@instruktai-author`",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            "> @instruktai-author",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            ">> nested @instruktai-author",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            "> quote\n@instruktai-author lazy",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            "[link](https://example.com/@instruktai-author)",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            "![@instruktai-author](https://example.com/a.png)",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            r"\@instruktai-author",
            "instruktai-author"
        ));

        // Non-username boundary checks.
        assert!(!mentions_handle(
            "mail@instruktai-author",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            "@instruktai-author-extra",
            "instruktai-author"
        ));
        assert!(!mentions_handle(
            "@instruktai-author_2",
            "instruktai-author"
        ));
    }

    #[test]
    fn context_window_omits_zero_word_outside_comments_and_truncates_oldest_first() {
        let mut thread = Vec::new();
        // Outside comment whose body becomes empty after stripping HTML comments.
        thread.push(RawContextComment {
            comment_key: "issue-comment:1".into(),
            comment_url: "https://github.test/o/r/issues/1#issuecomment-1".into(),
            author_login: "stranger".into(),
            is_instrukt: false,
            created_at: "2026-01-01T00:00:01Z".into(),
            raw_body: "<!-- only hidden text -->   ".into(),
            trust: ContextTrust::Outside,
        });
        for i in 2..=25u64 {
            thread.push(RawContextComment {
                comment_key: format!("issue-comment:{i}"),
                comment_url: format!("https://github.test/o/r/issues/1#issuecomment-{i}"),
                author_login: "alice".into(),
                is_instrukt: false,
                created_at: format!("2026-01-01T00:00:{i:02}Z"),
                raw_body: format!("message {i}"),
                trust: ContextTrust::Direct,
            });
        }
        thread.push(RawContextComment {
            comment_key: "issue-comment:26".into(),
            comment_url: "https://github.test/o/r/issues/1#issuecomment-26".into(),
            author_login: "alice".into(),
            is_instrukt: false,
            created_at: "2026-01-01T00:00:26Z".into(),
            raw_body: "@instruktai-author go".into(),
            trust: ContextTrust::Direct,
        });

        let window =
            select_context_window(thread, None, "issue-comment:26", "2026-01-01T00:00:26Z");
        // 24 non-empty prior comments (1 was empty outside comment -> omitted silently),
        // capped to 20 -> 4 oldest truncated.
        assert_eq!(window.comments.len(), 20);
        assert_eq!(window.omitted_count, 4);
        assert_eq!(window.comments[0].comment_key, "issue-comment:6");
        assert_eq!(window.comments[19].comment_key, "issue-comment:25");

        // Byte cap (32 KiB) truncates oldest-first too.
        let big = "x".repeat(20 * 1024);
        let byte_thread = vec![
            RawContextComment {
                comment_key: "issue-comment:100".into(),
                comment_url: "u1".into(),
                author_login: "alice".into(),
                is_instrukt: false,
                created_at: "2026-01-01T00:01:00Z".into(),
                raw_body: big.clone(),
                trust: ContextTrust::Direct,
            },
            RawContextComment {
                comment_key: "issue-comment:101".into(),
                comment_url: "u2".into(),
                author_login: "alice".into(),
                is_instrukt: false,
                created_at: "2026-01-01T00:01:01Z".into(),
                raw_body: big,
                trust: ContextTrust::Direct,
            },
            RawContextComment {
                comment_key: "issue-comment:102".into(),
                comment_url: "u3".into(),
                author_login: "alice".into(),
                is_instrukt: false,
                created_at: "2026-01-01T00:01:02Z".into(),
                raw_body: "@instruktai-author hi".into(),
                trust: ContextTrust::Direct,
            },
        ];
        let capped = select_context_window(
            byte_thread,
            None,
            "issue-comment:102",
            "2026-01-01T00:01:02Z",
        );
        assert_eq!(capped.comments.len(), 1);
        assert_eq!(capped.omitted_count, 1);
        assert_eq!(capped.comments[0].comment_key, "issue-comment:101");

        // Missing sentinel falls back to strict timestamp bound and never leaks
        // comments at or after the trigger (including empty trigger timestamp).
        let mixed = vec![
            RawContextComment {
                comment_key: "issue-comment:200".into(),
                comment_url: "u200".into(),
                author_login: "alice".into(),
                is_instrukt: false,
                created_at: "2026-01-01T00:02:00Z".into(),
                raw_body: "before".into(),
                trust: ContextTrust::Direct,
            },
            RawContextComment {
                comment_key: "pr-review:201".into(),
                comment_url: "u201".into(),
                author_login: "alice".into(),
                is_instrukt: false,
                created_at: "2026-01-01T00:02:05Z".into(),
                raw_body: "prior review".into(),
                trust: ContextTrust::Direct,
            },
            RawContextComment {
                comment_key: "issue-comment:202".into(),
                comment_url: "u202".into(),
                author_login: "alice".into(),
                is_instrukt: false,
                created_at: "2026-01-01T00:02:10Z".into(),
                raw_body: "same instant".into(),
                trust: ContextTrust::Direct,
            },
            RawContextComment {
                comment_key: "issue-comment:203".into(),
                comment_url: "u203".into(),
                author_login: "alice".into(),
                is_instrukt: false,
                created_at: "2026-01-01T00:02:20Z".into(),
                raw_body: "after".into(),
                trust: ContextTrust::Direct,
            },
        ];
        let bounded =
            select_context_window(mixed.clone(), None, "pr-review:999", "2026-01-01T00:02:10Z");
        assert_eq!(bounded.comments.len(), 2);
        assert_eq!(bounded.comments[0].comment_key, "issue-comment:200");
        assert_eq!(bounded.comments[1].comment_key, "pr-review:201");

        let empty_ts = select_context_window(mixed, None, "pr-review:999", "");
        assert!(empty_ts.comments.is_empty());
    }

    #[test]
    fn classify_writers_and_context_trust_enforce_bots_and_owners() {
        let mut roles = BTreeMap::new();
        roles.insert(
            "admin-u".into(),
            CollaboratorRole {
                login: "admin-u".into(),
                permission: RepoPermission::Admin,
                is_bot: false,
            },
        );
        roles.insert(
            "writer-u".into(),
            CollaboratorRole {
                login: "writer-u".into(),
                permission: RepoPermission::Write,
                is_bot: false,
            },
        );
        roles.insert(
            "reader-u".into(),
            CollaboratorRole {
                login: "reader-u".into(),
                permission: RepoPermission::Read,
                is_bot: false,
            },
        );
        let approvers = vec!["writer-u".to_owned()];
        let apps = vec!["instruktai[bot]".to_owned()];

        assert_eq!(
            classify_writers(
                &[CommentWriter {
                    login: "admin-u".into(),
                    is_bot: false,
                }],
                &roles,
                &[],
            ),
            WriterClass::TrustedCollaborator { owners_only: true }
        );
        assert_eq!(
            classify_writers(
                &[
                    CommentWriter {
                        login: "admin-u".into(),
                        is_bot: false,
                    },
                    CommentWriter {
                        login: "writer-u".into(),
                        is_bot: false,
                    }
                ],
                &roles,
                &approvers,
            ),
            WriterClass::TrustedCollaborator { owners_only: true }
        );
        assert_eq!(
            classify_writers(
                &[CommentWriter {
                    login: "writer-u".into(),
                    is_bot: false,
                }],
                &roles,
                &[],
            ),
            WriterClass::TrustedCollaborator { owners_only: false }
        );
        assert_eq!(
            classify_writers(
                &[CommentWriter {
                    login: "reader-u".into(),
                    is_bot: false,
                }],
                &roles,
                &approvers,
            ),
            WriterClass::NonCollaborator
        );
        assert_eq!(
            classify_writers(
                &[CommentWriter {
                    login: "ext[bot]".into(),
                    is_bot: true,
                }],
                &roles,
                &approvers,
            ),
            WriterClass::Bot
        );

        // Context trust: instrukt's own App is Direct; external bot or reader is Outside.
        assert_eq!(
            classify_context_trust(
                &[CommentWriter {
                    login: "instruktai[bot]".into(),
                    is_bot: true,
                }],
                &roles,
                &apps,
            ),
            ContextTrust::Direct
        );
        assert_eq!(
            classify_context_trust(
                &[CommentWriter {
                    login: "ext[bot]".into(),
                    is_bot: true,
                }],
                &roles,
                &apps,
            ),
            ContextTrust::Outside
        );
        assert_eq!(
            classify_context_trust(
                &[CommentWriter {
                    login: "reader-u".into(),
                    is_bot: false,
                }],
                &roles,
                &apps,
            ),
            ContextTrust::Outside
        );
    }

    #[test]
    fn formatted_project_app_replies_contain_zero_html_comments() {
        let slug = TodoSlug::parse("demo-todo").unwrap();
        let child = TodoSlug::parse("demo-child").unwrap();
        let samples = [
            format_non_waking_reply(&slug, &NonWakingReason::Iceboxed),
            format_non_waking_reply(
                &slug,
                &NonWakingReason::StructuralHolder {
                    children: vec![StructuralHolderChild {
                        slug: child,
                        issue_number: Some(7),
                    }],
                },
            ),
            format_collaborators_only_reply("outsider"),
            format_screening_escalation_notice(
                "https://github.test/acme/demo/issues/1#issuecomment-99",
                "outsider",
            ),
        ];
        for sample in &samples {
            assert!(!sample.is_empty());
            assert_eq!(
                strip_html_comments(sample).len(),
                sample.len(),
                "project-App replies and notices must carry zero embedded HTML reconciliation markers"
            );
        }
    }
}
