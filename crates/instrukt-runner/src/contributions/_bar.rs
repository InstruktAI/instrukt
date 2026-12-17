//! Pure mechanical contribution-bar evaluator
//! (`project/instrukt/spec/feature/runner/outside-contributions`, "The contribution bar").
//!
//! Decides every mechanical requirement without any model call:
//! - Deterministic minimal line-edit byte accounting over original bytes with
//!   original terminators (`similar`), full-object accounting for nontext,
//!   40-byte OID accounting per changed side for gitlinks, 0 bytes for mode-only,
//!   and path-by-path comparison without rename detection (moves count both sides).
//! - Required Markdown headings with content beyond whitespace and HTML comments
//!   (`pulldown-cmark`).
//! - Protected paths checked across every changed path (both sides of moves).
//! - Hidden and direction-changing Unicode characters (`icu_properties`) across
//!   PR title, description, commit messages, changed paths, and introduced text.

use std::collections::BTreeSet;

use icu_properties::CodePointMapData;
use icu_properties::CodePointSetData;
use icu_properties::props::{BidiControl, DefaultIgnorableCodePoint, GeneralCategory};
use instrukt_core::config::ContributionBar;
use instrukt_core::git::{ChangedEntry, EntryContent, IsolatedComparison};
use instrukt_core::ids::{CommitSha, ComparisonDigest};
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use similar::{Algorithm, ChangeTag, TextDiff};

/// One mechanical requirement missed by a contribution head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarMiss {
    SizeExceeded {
        changed_bytes: u64,
        max_changed_bytes: u64,
    },
    MissingSection {
        heading: String,
    },
    ProtectedPath {
        path: String,
        rule: String,
    },
    HiddenCharacter {
        location: HiddenCharLocation,
        codepoint: u32,
    },
}

/// Safe structural location of a hidden/direction-changing character (never
/// echoing untrusted prose).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HiddenCharLocation {
    Title,
    Description,
    CommitMessage { index: usize },
    Path { path: String },
    IntroducedText { path: String },
}

impl BarMiss {
    /// Fixed requirement identifier scoped to `pull_number` for check-run output.
    pub fn requirement_id(&self, pull_number: u64) -> String {
        match self {
            Self::SizeExceeded {
                changed_bytes,
                max_changed_bytes,
            } => format!(
                "PR #{pull_number}: size-limit ({changed_bytes} changed bytes exceeds {max_changed_bytes} bytes)"
            ),
            Self::MissingSection { heading } => {
                format!("PR #{pull_number}: required-section (`{heading}`)")
            }
            Self::ProtectedPath { path, rule } => {
                format!("PR #{pull_number}: protected-path (`{path}` matches `{rule}`)")
            }
            Self::HiddenCharacter {
                location,
                codepoint,
            } => {
                let loc = match location {
                    HiddenCharLocation::Title => "title".to_owned(),
                    HiddenCharLocation::Description => "description".to_owned(),
                    HiddenCharLocation::CommitMessage { index } => {
                        format!("commit-message[{}]", index + 1)
                    }
                    HiddenCharLocation::Path { path } => format!("path `{path}`"),
                    HiddenCharLocation::IntroducedText { path } => format!("file `{path}`"),
                };
                format!("PR #{pull_number}: hidden-character (U+{codepoint:04X} in {loc})")
            }
        }
    }
}

/// Typed inventory of nontext, mode, symlink, gitlink, and snippet changes
/// supplied to the tool-less assessment after the mechanical bar passes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ChangeInventory {
    pub changed_files: Vec<String>,
    pub nontext_changes: Vec<NontextChange>,
    pub mode_changes: Vec<ModeChange>,
    pub symlink_changes: Vec<String>,
    pub gitlink_changes: Vec<GitlinkChange>,
    pub snippet_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NontextChange {
    pub path: String,
    pub old_bytes: u64,
    pub new_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModeChange {
    pub path: String,
    pub old_mode: String,
    pub new_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GitlinkChange {
    pub path: String,
    pub old_oid: Option<String>,
    pub new_oid: Option<String>,
}

/// Complete mechanical evaluation result for one isolated comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarEvaluation {
    pub changed_bytes: u64,
    pub max_changed_bytes: u64,
    pub misses: Vec<BarMiss>,
    pub inventory: ChangeInventory,
    /// Deterministic text diff summary of text changes for downstream screening
    /// and capability-free assessment when the mechanical bar passes.
    pub text_diff_summary: String,
}

impl BarEvaluation {
    pub fn passed(&self) -> bool {
        self.misses.is_empty()
    }
}

/// Inputs hashed into one contribution comparison's canonical SHA-256 digest.
#[derive(Debug, Clone, Copy)]
pub struct ComparisonDigestInput<'a> {
    pub repository: &'a str,
    pub pull_number: u64,
    pub head: &'a CommitSha,
    pub target_branch: &'a str,
    pub merge_base: &'a CommitSha,
    pub title: &'a str,
    pub body: &'a str,
    pub bar: &'a ContributionBar,
}

/// Computes the deterministic SHA-256 digest covering repository, PR number,
/// head SHA, target branch, unique merge base, PR title, PR description, and
/// the committed contribution bar.
pub fn comparison_digest(input: &ComparisonDigestInput<'_>) -> ComparisonDigest {
    #[derive(Serialize)]
    struct CanonicalDigestInput<'a> {
        repository: &'a str,
        pull_number: u64,
        head: &'a str,
        target_branch: &'a str,
        merge_base: &'a str,
        title: &'a str,
        body: &'a str,
        bar: &'a ContributionBar,
    }
    let payload = CanonicalDigestInput {
        repository: input.repository,
        pull_number: input.pull_number,
        head: input.head.as_str(),
        target_branch: input.target_branch,
        merge_base: input.merge_base.as_str(),
        title: input.title,
        body: input.body,
        bar: input.bar,
    };
    let encoded = serde_json::to_vec(&payload).unwrap_or_default();
    let digest: [u8; 32] = Sha256::digest(&encoded).into();
    ComparisonDigest::from_sha256(digest)
}

/// Evaluates all mechanical contribution-bar requirements over `comparison`,
/// `title`, `body`, and `bar`.
pub fn evaluate(
    comparison: &IsolatedComparison,
    title: &str,
    body: &str,
    bar: &ContributionBar,
) -> BarEvaluation {
    let mut misses = Vec::new();
    let mut inventory = ChangeInventory::default();
    let mut changed_bytes: u64 = 0;
    let mut overflowed = false;
    let mut text_diff_summary = String::new();

    // 1. Hidden characters in PR title, description, and commit messages.
    if let Some(cp) = first_hidden_char(title) {
        misses.push(BarMiss::HiddenCharacter {
            location: HiddenCharLocation::Title,
            codepoint: cp,
        });
    }
    if let Some(cp) = first_hidden_char(body) {
        misses.push(BarMiss::HiddenCharacter {
            location: HiddenCharLocation::Description,
            codepoint: cp,
        });
    }
    for (index, message) in comparison.commit_messages.iter().enumerate() {
        if let Some(cp) = first_hidden_char(message) {
            misses.push(BarMiss::HiddenCharacter {
                location: HiddenCharLocation::CommitMessage { index },
                codepoint: cp,
            });
        }
    }

    // 2. Required Markdown headings with non-empty, non-comment-only content.
    let present_sections = parse_nonempty_sections(body);
    for required in &bar.required_headings {
        if !section_satisfied(required, &present_sections) {
            misses.push(BarMiss::MissingSection {
                heading: required.clone(),
            });
        }
    }

    // 3. Per-path protected-path check, byte accounting, hidden characters in
    //    names and introduced text, and nontext/mode/symlink/gitlink inventory.
    let mut reported_hidden_paths = BTreeSet::new();
    for entry in &comparison.entries {
        inventory.changed_files.push(entry.path.clone());
        if is_snippet_path(&entry.path) {
            inventory.snippet_paths.push(entry.path.clone());
        }

        // Protected paths (checked on every entry, so both sides of moves are checked).
        for rule in &bar.protected_paths {
            if rule.matches(&entry.path) {
                misses.push(BarMiss::ProtectedPath {
                    path: entry.path.clone(),
                    rule: rule.as_str().to_owned(),
                });
            }
        }

        // Hidden characters in changed path names.
        if let Some(cp) = first_hidden_char(&entry.path) {
            misses.push(BarMiss::HiddenCharacter {
                location: HiddenCharLocation::Path {
                    path: entry.path.clone(),
                },
                codepoint: cp,
            });
        }

        // Mode & symlink & gitlink inventory.
        if entry.old_mode.is_present()
            && entry.new_mode.is_present()
            && entry.old_mode != entry.new_mode
        {
            inventory.mode_changes.push(ModeChange {
                path: entry.path.clone(),
                old_mode: entry.old_mode.as_str().to_owned(),
                new_mode: entry.new_mode.as_str().to_owned(),
            });
        }
        if entry.old_mode.is_symlink() || entry.new_mode.is_symlink() {
            inventory.symlink_changes.push(entry.path.clone());
        }
        if entry.old_mode.is_gitlink() || entry.new_mode.is_gitlink() {
            inventory.gitlink_changes.push(GitlinkChange {
                path: entry.path.clone(),
                old_oid: entry.old_oid.as_ref().map(|s| s.as_str().to_owned()),
                new_oid: entry.new_oid.as_ref().map(|s| s.as_str().to_owned()),
            });
        }

        let accounted = account_entry(entry, &mut inventory, &mut text_diff_summary);
        match changed_bytes.checked_add(accounted.bytes) {
            Some(sum) => changed_bytes = sum,
            None => {
                changed_bytes = u64::MAX;
                overflowed = true;
            }
        }
        if let Some(cp) = accounted.hidden_introduced_cp
            && reported_hidden_paths.insert(entry.path.clone())
        {
            misses.push(BarMiss::HiddenCharacter {
                location: HiddenCharLocation::IntroducedText {
                    path: entry.path.clone(),
                },
                codepoint: cp,
            });
        }
    }

    if overflowed || changed_bytes > bar.max_changed_bytes {
        misses.push(BarMiss::SizeExceeded {
            changed_bytes,
            max_changed_bytes: bar.max_changed_bytes,
        });
    }

    BarEvaluation {
        changed_bytes,
        max_changed_bytes: bar.max_changed_bytes,
        misses,
        inventory,
        text_diff_summary,
    }
}

struct AccountedEntry {
    bytes: u64,
    hidden_introduced_cp: Option<u32>,
}

fn is_text_blob(bytes: &[u8]) -> Option<&str> {
    if bytes.contains(&0) {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

fn account_entry(
    entry: &ChangedEntry,
    inventory: &mut ChangeInventory,
    text_diff_summary: &mut String,
) -> AccountedEntry {
    // Mode-only change (identical blob OID on both sides): 0 changed bytes.
    if matches!(
        (&entry.old_content, &entry.new_content),
        (EntryContent::UnchangedBlob, EntryContent::UnchangedBlob)
    ) {
        return AccountedEntry {
            bytes: 0,
            hidden_introduced_cp: None,
        };
    }

    // Gitlink changes: raw length of object ID (40 bytes) per changed side.
    if matches!(entry.old_content, EntryContent::Gitlink(_))
        || matches!(entry.new_content, EntryContent::Gitlink(_))
    {
        let old_len = match &entry.old_content {
            EntryContent::Absent | EntryContent::UnchangedBlob => 0,
            EntryContent::Gitlink(oid) => oid.as_str().len() as u64,
            EntryContent::Blob(b) => b.len() as u64,
        };
        let new_len = match &entry.new_content {
            EntryContent::Absent | EntryContent::UnchangedBlob => 0,
            EntryContent::Gitlink(oid) => oid.as_str().len() as u64,
            EntryContent::Blob(b) => b.len() as u64,
        };
        let hidden = match &entry.new_content {
            EntryContent::Blob(b) => is_text_blob(b).and_then(first_hidden_char),
            _ => None,
        };
        return AccountedEntry {
            bytes: old_len.saturating_add(new_len),
            hidden_introduced_cp: hidden,
        };
    }

    match (&entry.old_content, &entry.new_content) {
        (EntryContent::Absent, EntryContent::Blob(new_bytes)) => {
            if let Some(new_text) = is_text_blob(new_bytes) {
                append_diff_header(text_diff_summary, &entry.path, "added");
                append_diff_lines(text_diff_summary, "+", new_text);
                AccountedEntry {
                    bytes: new_bytes.len() as u64,
                    hidden_introduced_cp: first_hidden_char(new_text),
                }
            } else {
                inventory.nontext_changes.push(NontextChange {
                    path: entry.path.clone(),
                    old_bytes: 0,
                    new_bytes: new_bytes.len() as u64,
                });
                AccountedEntry {
                    bytes: new_bytes.len() as u64,
                    hidden_introduced_cp: None,
                }
            }
        }
        (EntryContent::Blob(old_bytes), EntryContent::Absent) => {
            if let Some(old_text) = is_text_blob(old_bytes) {
                append_diff_header(text_diff_summary, &entry.path, "removed");
                append_diff_lines(text_diff_summary, "-", old_text);
            } else {
                inventory.nontext_changes.push(NontextChange {
                    path: entry.path.clone(),
                    old_bytes: old_bytes.len() as u64,
                    new_bytes: 0,
                });
            }
            AccountedEntry {
                bytes: old_bytes.len() as u64,
                hidden_introduced_cp: None,
            }
        }
        (EntryContent::Blob(old_bytes), EntryContent::Blob(new_bytes)) => {
            match (is_text_blob(old_bytes), is_text_blob(new_bytes)) {
                (Some(old_text), Some(new_text)) => {
                    let diff = TextDiff::configure()
                        .algorithm(Algorithm::Myers)
                        .diff_lines(old_text, new_text);
                    let mut bytes: u64 = 0;
                    let mut hidden_cp = None;
                    let mut header_written = false;
                    for change in diff.iter_all_changes() {
                        match change.tag() {
                            ChangeTag::Delete => {
                                bytes = bytes.saturating_add(change.value().len() as u64);
                                if !header_written {
                                    append_diff_header(text_diff_summary, &entry.path, "modified");
                                    header_written = true;
                                }
                                append_single_diff_line(text_diff_summary, "-", change.value());
                            }
                            ChangeTag::Insert => {
                                bytes = bytes.saturating_add(change.value().len() as u64);
                                if hidden_cp.is_none() {
                                    hidden_cp = first_hidden_char(change.value());
                                }
                                if !header_written {
                                    append_diff_header(text_diff_summary, &entry.path, "modified");
                                    header_written = true;
                                }
                                append_single_diff_line(text_diff_summary, "+", change.value());
                            }
                            ChangeTag::Equal => {}
                        }
                    }
                    AccountedEntry {
                        bytes,
                        hidden_introduced_cp: hidden_cp,
                    }
                }
                _ => {
                    // Nontext replacement: count both whole objects.
                    let old_len = old_bytes.len() as u64;
                    let new_len = new_bytes.len() as u64;
                    inventory.nontext_changes.push(NontextChange {
                        path: entry.path.clone(),
                        old_bytes: old_len,
                        new_bytes: new_len,
                    });
                    AccountedEntry {
                        bytes: old_len.saturating_add(new_len),
                        hidden_introduced_cp: None,
                    }
                }
            }
        }
        _ => AccountedEntry {
            bytes: 0,
            hidden_introduced_cp: None,
        },
    }
}

const MAX_DIFF_SUMMARY_BYTES: usize = 64 * 1024;

fn append_diff_header(buf: &mut String, path: &str, kind: &str) {
    if buf.len() >= MAX_DIFF_SUMMARY_BYTES {
        return;
    }
    buf.push_str(&format!("--- {kind}: {path}\n"));
}

fn append_diff_lines(buf: &mut String, prefix: &str, text: &str) {
    for line in text.split_inclusive('\n') {
        if buf.len() >= MAX_DIFF_SUMMARY_BYTES {
            return;
        }
        append_single_diff_line(buf, prefix, line);
    }
}

fn append_single_diff_line(buf: &mut String, prefix: &str, line: &str) {
    if buf.len() >= MAX_DIFF_SUMMARY_BYTES {
        return;
    }
    buf.push_str(prefix);
    buf.push_str(line);
    if !line.ends_with('\n') {
        buf.push('\n');
    }
}

fn is_snippet_path(path: &str) -> bool {
    path.ends_with(".md")
        && (path.starts_with("docs/") || path.starts_with("skills/") || path == "AGENTS.md")
}

/// Checks whether `text` contains any invisible, direction-changing, or
/// disallowed control character using `icu_properties`. Allows ordinary
/// formatting whitespace (`' '`, `'\t'`, `'\n'`, `'\r'`).
pub fn first_hidden_char(text: &str) -> Option<u32> {
    let gc = CodePointMapData::<GeneralCategory>::new();
    let bidi = CodePointSetData::new::<BidiControl>();
    let ignorable = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r') {
            continue;
        }
        if bidi.contains(ch) || ignorable.contains(ch) {
            return Some(ch as u32);
        }
        match gc.get(ch) {
            GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator => return Some(ch as u32),
            _ => {}
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSection {
    level: u8,
    heading: String,
    has_content: bool,
}

fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Strips HTML comments (`<!-- ... -->`) from raw HTML fragments so template
/// placeholder comments never count as section content.
fn strip_html_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            // Unclosed HTML comment consumes the rest of the fragment.
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn mark_section_content(sections: &mut [ParsedSection]) {
    let Some(last) = sections.last_mut() else {
        return;
    };
    last.has_content = true;
    let mut child_level = last.level;
    // Propagate non-empty content upward to enclosing higher-level headings
    // (e.g. `## Problem` followed by `### Details\nReal text`), while leaving
    // sibling or lower headings unaffected.
    for section in sections.iter_mut().rev().skip(1) {
        if section.level < child_level {
            section.has_content = true;
            child_level = section.level;
        }
    }
}

fn parse_nonempty_sections(body: &str) -> Vec<ParsedSection> {
    let mut sections: Vec<ParsedSection> = Vec::new();
    let mut in_heading: Option<(u8, String)> = None;
    let mut in_html_comment = false;

    for event in Parser::new(body) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                in_heading = Some((heading_level_num(level), String::new()));
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, text)) = in_heading.take() {
                    sections.push(ParsedSection {
                        level,
                        heading: text.trim().to_owned(),
                        has_content: false,
                    });
                }
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, heading_buf)) = in_heading.as_mut() {
                    heading_buf.push_str(&text);
                } else if !in_html_comment && !text.trim().is_empty() {
                    mark_section_content(&mut sections);
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                if let Some((_, heading_buf)) = in_heading.as_mut() {
                    heading_buf.push_str(&strip_html_comments(&html));
                } else if !sections.is_empty() {
                    let s = html.as_ref();
                    if in_html_comment {
                        if let Some(end) = s.find("-->") {
                            in_html_comment = false;
                            let trailing = strip_html_comments(&s[end + 3..]);
                            if !trailing.trim().is_empty() {
                                mark_section_content(&mut sections);
                            }
                        }
                    } else {
                        let stripped = strip_html_comments(s);
                        if s.contains("<!--") && !s[s.rfind("<!--").unwrap_or(0)..].contains("-->")
                        {
                            in_html_comment = true;
                        }
                        if !stripped.trim().is_empty() {
                            mark_section_content(&mut sections);
                        }
                    }
                }
            }
            Event::Start(Tag::Image { .. }) => {
                mark_section_content(&mut sections);
            }
            _ => {}
        }
    }
    sections
}

fn parse_required_heading(raw: &str) -> (Option<u8>, &str) {
    let trimmed = raw.trim();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes)
        && trimmed
            .as_bytes()
            .get(hashes)
            .is_some_and(u8::is_ascii_whitespace)
    {
        (Some(hashes as u8), trimmed[hashes..].trim())
    } else {
        (None, trimmed)
    }
}

fn section_satisfied(required: &str, sections: &[ParsedSection]) -> bool {
    let (req_level, req_text) = parse_required_heading(required);
    sections.iter().any(|section| {
        section.has_content
            && section.heading == req_text
            && req_level.is_none_or(|lvl| section.level == lvl)
    })
}
