//! Pure mechanical contribution-bar evaluator
//! (`project/instrukt/spec/feature/runner/outside-contributions`, "The contribution bar").
//!
//! Decides every mechanical requirement without any model call:
//! - Deterministic minimal line-edit byte accounting over original bytes with
//!   original terminators (`similar`), full-object accounting for nontext,
//!   raw OID-length accounting per changed side for gitlinks, 0 bytes for mode-only,
//!   and path-by-path comparison without rename detection (moves count both sides).
//! - Required Markdown headings with content beyond whitespace and HTML comments
//!   (`pulldown-cmark`).
//! - Protected paths checked across every changed path (both sides of moves).
//! - Hidden and direction-changing Unicode characters (`icu_properties`) across
//!   PR title, description, commit messages, changed paths, and introduced text.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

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

/// Wall-clock time budget per isolated comparison for line diffing so
/// pathological inputs fail closed as incomplete rather than stalling the runner.
pub(crate) const DEFAULT_DIFF_BUDGET: Duration = Duration::from_secs(5);

/// Non-verdict mechanical evaluation failure (never reported as a bar pass or miss).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum BarEvalError {
    #[error("text diff exceeded its {budget:?} wall-clock budget while evaluating `{path}`")]
    DiffBudgetExceeded { path: String, budget: Duration },
}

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
    /// Fixed requirement identifier scoped to `pull_number` for public
    /// check-run output. Never interpolates contributor paths, headings, or
    /// other untrusted text.
    pub fn requirement_id(&self, pull_number: u64) -> String {
        let name = match self {
            Self::SizeExceeded { .. } => "size-limit",
            Self::MissingSection { .. } => "required-section",
            Self::ProtectedPath { .. } => "protected-path",
            Self::HiddenCharacter { .. } => "hidden-character",
        };
        format!("PR #{pull_number}: {name}")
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
/// `title`, `body`, and `bar` within [`DEFAULT_DIFF_BUDGET`].
pub(crate) fn evaluate(
    comparison: &IsolatedComparison,
    title: &str,
    body: &str,
    bar: &ContributionBar,
) -> Result<BarEvaluation, BarEvalError> {
    evaluate_with_budget(comparison, title, body, bar, DEFAULT_DIFF_BUDGET)
}

/// Evaluates all mechanical contribution-bar requirements over `comparison`,
/// `title`, `body`, and `bar`, failing closed if line diffing exhausts
/// `diff_budget`.
pub(crate) fn evaluate_with_budget(
    comparison: &IsolatedComparison,
    title: &str,
    body: &str,
    bar: &ContributionBar,
    diff_budget: Duration,
) -> Result<BarEvaluation, BarEvalError> {
    let deadline = Instant::now() + diff_budget;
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

        let collect_diff = !overflowed && changed_bytes <= bar.max_changed_bytes;
        let accounted = account_entry(
            entry,
            &mut inventory,
            collect_diff.then_some(&mut text_diff_summary),
            deadline,
            diff_budget,
        )?;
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

    Ok(BarEvaluation {
        changed_bytes,
        max_changed_bytes: bar.max_changed_bytes,
        misses,
        inventory,
        text_diff_summary,
    })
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
    mut text_diff_summary: Option<&mut String>,
    deadline: Instant,
    diff_budget: Duration,
) -> Result<AccountedEntry, BarEvalError> {
    // Mode-only change (identical blob OID on both sides): 0 changed bytes.
    if matches!(
        (&entry.old_content, &entry.new_content),
        (EntryContent::UnchangedBlob, EntryContent::UnchangedBlob)
    ) {
        return Ok(AccountedEntry {
            bytes: 0,
            hidden_introduced_cp: None,
        });
    }

    // Gitlink changes: count the raw OID string length per changed side.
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
        return Ok(AccountedEntry {
            bytes: old_len.saturating_add(new_len),
            hidden_introduced_cp: hidden,
        });
    }

    match (&entry.old_content, &entry.new_content) {
        (EntryContent::Absent, EntryContent::Blob(new_bytes)) => {
            if let Some(new_text) = is_text_blob(new_bytes) {
                if let Some(buf) = text_diff_summary.as_deref_mut() {
                    append_diff_header(buf, &entry.path, "added");
                    append_diff_lines(buf, "+", new_text);
                }
                Ok(AccountedEntry {
                    bytes: new_bytes.len() as u64,
                    hidden_introduced_cp: first_hidden_char(new_text),
                })
            } else {
                inventory.nontext_changes.push(NontextChange {
                    path: entry.path.clone(),
                    old_bytes: 0,
                    new_bytes: new_bytes.len() as u64,
                });
                Ok(AccountedEntry {
                    bytes: new_bytes.len() as u64,
                    hidden_introduced_cp: None,
                })
            }
        }
        (EntryContent::Blob(old_bytes), EntryContent::Absent) => {
            if let Some(old_text) = is_text_blob(old_bytes) {
                if let Some(buf) = text_diff_summary.as_deref_mut() {
                    append_diff_header(buf, &entry.path, "removed");
                    append_diff_lines(buf, "-", old_text);
                }
            } else {
                inventory.nontext_changes.push(NontextChange {
                    path: entry.path.clone(),
                    old_bytes: old_bytes.len() as u64,
                    new_bytes: 0,
                });
            }
            Ok(AccountedEntry {
                bytes: old_bytes.len() as u64,
                hidden_introduced_cp: None,
            })
        }
        (EntryContent::Blob(old_bytes), EntryContent::Blob(new_bytes)) => {
            match (is_text_blob(old_bytes), is_text_blob(new_bytes)) {
                (Some(old_text), Some(new_text)) => {
                    if Instant::now() >= deadline {
                        return Err(BarEvalError::DiffBudgetExceeded {
                            path: entry.path.clone(),
                            budget: diff_budget,
                        });
                    }
                    let diff = TextDiff::configure()
                        .algorithm(Algorithm::Myers)
                        .deadline(deadline)
                        .diff_lines(old_text, new_text);
                    // `similar` returns a non-minimal approximation if the
                    // deadline expires; fail closed as incomplete rather than
                    // recording a partial or non-minimal byte count.
                    if Instant::now() >= deadline {
                        return Err(BarEvalError::DiffBudgetExceeded {
                            path: entry.path.clone(),
                            budget: diff_budget,
                        });
                    }
                    let mut bytes: u64 = 0;
                    let mut hidden_cp = None;
                    let mut header_written = false;
                    for change in diff.iter_all_changes() {
                        match change.tag() {
                            ChangeTag::Delete => {
                                bytes = bytes.saturating_add(change.value().len() as u64);
                                if let Some(buf) = text_diff_summary.as_deref_mut() {
                                    if !header_written {
                                        append_diff_header(buf, &entry.path, "modified");
                                        header_written = true;
                                    }
                                    append_single_diff_line(buf, "-", change.value());
                                }
                            }
                            ChangeTag::Insert => {
                                bytes = bytes.saturating_add(change.value().len() as u64);
                                if hidden_cp.is_none() {
                                    hidden_cp = first_hidden_char(change.value());
                                }
                                if let Some(buf) = text_diff_summary.as_deref_mut() {
                                    if !header_written {
                                        append_diff_header(buf, &entry.path, "modified");
                                        header_written = true;
                                    }
                                    append_single_diff_line(buf, "+", change.value());
                                }
                            }
                            ChangeTag::Equal => {}
                        }
                    }
                    Ok(AccountedEntry {
                        bytes,
                        hidden_introduced_cp: hidden_cp,
                    })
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
                    Ok(AccountedEntry {
                        bytes: old_len.saturating_add(new_len),
                        hidden_introduced_cp: None,
                    })
                }
            }
        }
        _ => Ok(AccountedEntry {
            bytes: 0,
            hidden_introduced_cp: None,
        }),
    }
}

fn append_diff_header(buf: &mut String, path: &str, kind: &str) {
    buf.push_str(&format!("--- {kind}: {path}\n"));
}

fn append_diff_lines(buf: &mut String, prefix: &str, text: &str) {
    for line in text.split_inclusive('\n') {
        append_single_diff_line(buf, prefix, line);
    }
}

fn append_single_diff_line(buf: &mut String, prefix: &str, line: &str) {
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use instrukt_core::config::ProtectedPath;
    use instrukt_core::fsx;
    use instrukt_core::git::{
        ComparisonError, ComparisonLimits, IsolatedComparisonRequest, compare_pull_isolated,
    };
    use instrukt_core::github::Bot;

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
        let mut cmd = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(key);
            }
        }
        let out = cmd
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Contributor")
            .env("GIT_AUTHOR_EMAIL", "contributor@example.invalid")
            .env("GIT_COMMITTER_NAME", "Contributor")
            .env("GIT_COMMITTER_EMAIL", "contributor@example.invalid")
            .args(args)
            .output()?;
        if !out.status.success() {
            return Err(format!(
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    fn synthetic_bar(max_changed_bytes: u64) -> TestResult<ContributionBar> {
        Ok(ContributionBar {
            max_changed_bytes,
            required_headings: vec!["## Problem".into(), "## Verification".into()],
            protected_paths: vec![
                ProtectedPath::parse(".github/workflows/").map_err(|e| e.to_string())?,
                ProtectedPath::parse("instrukt.yaml").map_err(|e| e.to_string())?,
            ],
            judged_requirements: vec!["Explain the problem clearly".into()],
            dependency_bots: vec![Bot {
                login: "dependabot[bot]".into(),
                id: 49_699_333,
                node_id: "MDM6Qm90NDk2OTkzMzM=".into(),
            }],
        })
    }

    fn valid_body() -> &'static str {
        "## Problem\nFixes an edge case.\n\n## Verification\nRan unit tests.\n"
    }

    struct GitFixture {
        _root: tempfile::TempDir,
        bare_path: std::path::PathBuf,
        work_path: std::path::PathBuf,
        base_sha: CommitSha,
    }

    impl GitFixture {
        fn new() -> TestResult<Self> {
            let root = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-cmp-test-"))?;
            let bare_path = root.path().join("origin.git");
            let work_path = root.path().join("work");
            fsx::create_dir_all(&bare_path)?;
            fsx::create_dir_all(&work_path)?;
            git(&bare_path, &["init", "--bare", "--quiet"])?;
            git(&work_path, &["init", "--quiet", "--initial-branch=main"])?;
            git(
                &work_path,
                &["remote", "add", "origin", bare_path.to_str().ok_or("utf8")?],
            )?;
            fsx::write(work_path.join("hello.txt"), b"line one\nline two\n")?;
            fsx::write(work_path.join("run.sh"), b"#!/bin/sh\necho hi\n")?;
            fsx::write(work_path.join("blob.bin"), b"\x00\x01\x02\x03")?;
            fsx::create_dir_all(work_path.join(".github/workflows"))?;
            fsx::write(work_path.join(".github/workflows/ci.yml"), b"name: ci\n")?;
            git(&work_path, &["add", "."])?;
            git(&work_path, &["commit", "--quiet", "-m", "initial commit"])?;
            git(&work_path, &["push", "--quiet", "origin", "main"])?;
            let base_sha = CommitSha::parse(&git(&work_path, &["rev-parse", "HEAD"])?)?;
            Ok(Self {
                _root: root,
                bare_path,
                work_path,
                base_sha,
            })
        }

        fn reset_to_main(&self) -> TestResult {
            git(
                &self.work_path,
                &["checkout", "--quiet", "--force", "-B", "pr-branch", "main"],
            )?;
            Ok(())
        }

        fn publish_pr(&self, number: u64) -> TestResult<CommitSha> {
            let sha = CommitSha::parse(&git(&self.work_path, &["rev-parse", "HEAD"])?)?;
            let refspec = format!("HEAD:refs/pull/{number}/head");
            git(
                &self.work_path,
                &["push", "--quiet", "--force", "origin", &refspec],
            )?;
            Ok(sha)
        }

        fn bare_url(&self) -> TestResult<&str> {
            self.bare_path
                .to_str()
                .ok_or_else(|| "bare path is not UTF-8".into())
        }

        fn compare(&self, pull_number: u64, head: &CommitSha) -> TestResult<IsolatedComparison> {
            Ok(compare_pull_isolated(&IsolatedComparisonRequest {
                remote_url: self.bare_url()?,
                pull_number,
                expected_head: head,
                target_branch: "main",
                auth_token: None,
                limits: ComparisonLimits::default(),
            })?)
        }
    }

    #[test]
    fn move_counts_both_sides_and_checks_old_protected_path() -> TestResult {
        let fx = GitFixture::new()?;
        let bar = synthetic_bar(500)?;
        fx.reset_to_main()?;
        git(
            &fx.work_path,
            &["mv", ".github/workflows/ci.yml", "moved-ci.yml"],
        )?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "move workflow"])?;
        let sha = fx.publish_pr(1)?;
        let cmp = fx.compare(1, &sha)?;
        assert_eq!(cmp.merge_base, fx.base_sha);
        let eval = evaluate(&cmp, "Move workflow", valid_body(), &bar)?;
        assert_eq!(eval.changed_bytes, 18);
        assert!(eval.misses.iter().any(|m| matches!(
            m,
            BarMiss::ProtectedPath { path, .. } if path == ".github/workflows/ci.yml"
        )));
        Ok(())
    }

    #[test]
    fn mode_only_change_counts_zero_bytes_and_records_inventory() -> TestResult {
        let fx = GitFixture::new()?;
        let bar = synthetic_bar(500)?;
        fx.reset_to_main()?;
        git(&fx.work_path, &["update-index", "--chmod=+x", "run.sh"])?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "chmod script"])?;
        let sha = fx.publish_pr(2)?;
        let cmp = fx.compare(2, &sha)?;
        let eval = evaluate(&cmp, "Make executable", valid_body(), &bar)?;
        assert_eq!(eval.changed_bytes, 0);
        assert!(eval.passed());
        assert_eq!(eval.inventory.mode_changes.len(), 1);
        assert_eq!(eval.inventory.mode_changes[0].old_mode, "100644");
        assert_eq!(eval.inventory.mode_changes[0].new_mode, "100755");
        Ok(())
    }

    #[test]
    fn binary_replacement_counts_both_whole_objects_and_records_nontext() -> TestResult {
        let fx = GitFixture::new()?;
        let bar = synthetic_bar(500)?;
        fx.reset_to_main()?;
        fsx::write(fx.work_path.join("blob.bin"), b"\x00\x09\x08\x07\x06\x05")?;
        git(&fx.work_path, &["add", "blob.bin"])?;
        git(
            &fx.work_path,
            &["commit", "--quiet", "-m", "replace binary"],
        )?;
        let sha = fx.publish_pr(3)?;
        let cmp = fx.compare(3, &sha)?;
        let eval = evaluate(&cmp, "Replace binary", valid_body(), &bar)?;
        assert_eq!(eval.changed_bytes, 10);
        assert!(eval.passed());
        assert_eq!(eval.inventory.nontext_changes.len(), 1);
        assert_eq!(eval.inventory.nontext_changes[0].old_bytes, 4);
        assert_eq!(eval.inventory.nontext_changes[0].new_bytes, 6);
        Ok(())
    }

    #[test]
    fn gitlink_addition_counts_raw_oid_length_without_traversing_submodule() -> TestResult {
        let fx = GitFixture::new()?;
        let bar = synthetic_bar(500)?;
        fx.reset_to_main()?;
        let cacheinfo = format!("160000,{},submod", fx.base_sha.as_str());
        git(
            &fx.work_path,
            &["update-index", "--add", "--cacheinfo", &cacheinfo],
        )?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "add gitlink"])?;
        let sha = fx.publish_pr(4)?;
        let cmp = fx.compare(4, &sha)?;
        let eval = evaluate(&cmp, "Add gitlink", valid_body(), &bar)?;
        assert_eq!(eval.changed_bytes, 40);
        assert!(eval.passed());
        assert_eq!(eval.inventory.gitlink_changes.len(), 1);
        Ok(())
    }

    #[test]
    fn gitattributes_cannot_alter_raw_bytes_and_snippet_path_is_inventoried() -> TestResult {
        let fx = GitFixture::new()?;
        let bar = synthetic_bar(500)?;
        fx.reset_to_main()?;
        fsx::write(
            fx.work_path.join(".gitattributes"),
            b"*.txt filter=custom text eol=lf\n",
        )?;
        fsx::create_dir_all(fx.work_path.join("docs/project"))?;
        fsx::write(fx.work_path.join("docs/project/guide.md"), b"Guide\r\n")?;
        git(
            &fx.work_path,
            &["add", ".gitattributes", "docs/project/guide.md"],
        )?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "update docs"])?;
        let sha = fx.publish_pr(5)?;
        let cmp = fx.compare(5, &sha)?;
        let eval = evaluate(&cmp, "Update docs", valid_body(), &bar)?;
        assert_eq!(eval.changed_bytes, 39);
        assert!(eval.passed());
        assert_eq!(
            eval.inventory.snippet_paths,
            vec!["docs/project/guide.md".to_owned()]
        );
        Ok(())
    }

    #[test]
    fn hidden_unicode_is_detected_across_title_description_commit_and_introduced_text() -> TestResult
    {
        let fx = GitFixture::new()?;
        let bar = synthetic_bar(500)?;
        fx.reset_to_main()?;
        fsx::write(
            fx.work_path.join("hello.txt"),
            "line one\nline \u{202E}two\n".as_bytes(),
        )?;
        git(&fx.work_path, &["add", "hello.txt"])?;
        git(
            &fx.work_path,
            &["commit", "--quiet", "-m", "fix\u{200B} message"],
        )?;
        let sha = fx.publish_pr(10)?;
        let cmp = fx.compare(10, &sha)?;
        let eval = evaluate(
            &cmp,
            "Title\u{2066}",
            "## Problem\nDesc\u{200D}\n\n## Verification\nOk\n",
            &bar,
        )?;
        assert!(!eval.passed());
        assert!(eval.misses.iter().any(|m| matches!(
            m,
            BarMiss::HiddenCharacter {
                location: HiddenCharLocation::Title,
                codepoint: 0x2066
            }
        )));
        assert!(eval.misses.iter().any(|m| matches!(
            m,
            BarMiss::HiddenCharacter {
                location: HiddenCharLocation::Description,
                codepoint: 0x200D
            }
        )));
        assert!(eval.misses.iter().any(|m| matches!(
            m,
            BarMiss::HiddenCharacter {
                location: HiddenCharLocation::CommitMessage { index: 0 },
                codepoint: 0x200B
            }
        )));
        assert!(eval.misses.iter().any(|m| matches!(
            m,
            BarMiss::HiddenCharacter {
                location: HiddenCharLocation::IntroducedText { path },
                codepoint: 0x202E
            } if path == "hello.txt"
        )));
        Ok(())
    }

    #[test]
    fn moved_head_fails_closed_with_head_moved() -> TestResult {
        let fx = GitFixture::new()?;
        fx.reset_to_main()?;
        fsx::write(fx.work_path.join("hello.txt"), b"changed\n")?;
        git(&fx.work_path, &["add", "hello.txt"])?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "change"])?;
        let _sha = fx.publish_pr(10)?;
        let err = compare_pull_isolated(&IsolatedComparisonRequest {
            remote_url: fx.bare_url()?,
            pull_number: 10,
            expected_head: &fx.base_sha,
            target_branch: "main",
            auth_token: None,
            limits: ComparisonLimits::default(),
        });
        assert!(matches!(err, Err(ComparisonError::HeadMoved { .. })));
        Ok(())
    }

    #[test]
    fn file_count_resource_limit_fails_closed() -> TestResult {
        let fx = GitFixture::new()?;
        fx.reset_to_main()?;
        fsx::write(fx.work_path.join("a.txt"), b"a\n")?;
        fsx::write(fx.work_path.join("b.txt"), b"b\n")?;
        git(&fx.work_path, &["add", "a.txt", "b.txt"])?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "two files"])?;
        let sha = fx.publish_pr(11)?;
        let err = compare_pull_isolated(&IsolatedComparisonRequest {
            remote_url: fx.bare_url()?,
            pull_number: 11,
            expected_head: &sha,
            target_branch: "main",
            auth_token: None,
            limits: ComparisonLimits {
                max_files: 1,
                ..ComparisonLimits::default()
            },
        });
        assert!(matches!(err, Err(ComparisonError::ResourceLimit(_))));
        Ok(())
    }

    #[test]
    fn criss_cross_merge_fails_closed_with_ambiguous_merge_base() -> TestResult {
        let fx = GitFixture::new()?;
        git(
            &fx.work_path,
            &["checkout", "--quiet", "-B", "branch-a", "main"],
        )?;
        fsx::write(fx.work_path.join("a-only.txt"), b"a1\n")?;
        git(&fx.work_path, &["add", "a-only.txt"])?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "a1"])?;
        git(
            &fx.work_path,
            &["checkout", "--quiet", "-B", "branch-b", "main"],
        )?;
        fsx::write(fx.work_path.join("b-only.txt"), b"b1\n")?;
        git(&fx.work_path, &["add", "b-only.txt"])?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "b1"])?;

        git(&fx.work_path, &["checkout", "--quiet", "branch-a"])?;
        git(
            &fx.work_path,
            &["merge", "--quiet", "--no-edit", "branch-b"],
        )?;
        let merge_a = git(&fx.work_path, &["rev-parse", "HEAD"])?;
        git(&fx.work_path, &["checkout", "--quiet", "branch-b"])?;
        git(
            &fx.work_path,
            &["merge", "--quiet", "--no-edit", "branch-a^1"],
        )?;
        let criss_sha = fx.publish_pr(12)?;
        git(
            &fx.work_path,
            &[
                "push",
                "--quiet",
                "--force",
                "origin",
                &format!("{merge_a}:refs/heads/main"),
            ],
        )?;
        let err = compare_pull_isolated(&IsolatedComparisonRequest {
            remote_url: fx.bare_url()?,
            pull_number: 12,
            expected_head: &criss_sha,
            target_branch: "main",
            auth_token: None,
            limits: ComparisonLimits::default(),
        });
        assert!(matches!(
            err,
            Err(ComparisonError::AmbiguousMergeBase { count: 2 })
        ));
        Ok(())
    }

    #[test]
    fn exact_byte_boundary_passes_at_limit_and_fails_one_byte_over() -> TestResult {
        let fx = GitFixture::new()?;
        fx.reset_to_main()?;
        fsx::write(fx.work_path.join("hello.txt"), b"line one\nline 2\r\n")?;
        git(&fx.work_path, &["add", "hello.txt"])?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "edit one line"])?;
        let sha = fx.publish_pr(20)?;
        let cmp = fx.compare(20, &sha)?;

        let eval_pass = evaluate(&cmp, "Exact", valid_body(), &synthetic_bar(17)?)?;
        assert_eq!(eval_pass.changed_bytes, 17);
        assert!(eval_pass.passed());

        let eval_over = evaluate(&cmp, "Over", valid_body(), &synthetic_bar(16)?)?;
        assert_eq!(eval_over.changed_bytes, 17);
        assert_eq!(
            eval_over.misses,
            vec![BarMiss::SizeExceeded {
                changed_bytes: 17,
                max_changed_bytes: 16,
            }]
        );
        Ok(())
    }

    #[test]
    fn comment_only_and_empty_codeblock_sections_fail_required_headings() -> TestResult {
        let fx = GitFixture::new()?;
        fx.reset_to_main()?;
        fsx::write(fx.work_path.join("hello.txt"), b"line one\nline 2\n")?;
        git(&fx.work_path, &["add", "hello.txt"])?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "edit"])?;
        let sha = fx.publish_pr(21)?;
        let cmp = fx.compare(21, &sha)?;
        let bar = synthetic_bar(100)?;

        let comment_only =
            "## Problem\n<!-- describe the problem -->\n\n## Verification\n```\n   \n```\n";
        let eval_missing = evaluate(&cmp, "Comments", comment_only, &bar)?;
        assert_eq!(
            eval_missing.misses,
            vec![
                BarMiss::MissingSection {
                    heading: "## Problem".into()
                },
                BarMiss::MissingSection {
                    heading: "## Verification".into()
                },
            ]
        );

        let nested = "## Problem\n### Root cause\nReal detail.\n\n## Verification\nPassed.\n";
        assert!(evaluate(&cmp, "Nested", nested, &bar)?.passed());
        Ok(())
    }

    #[test]
    fn comparison_digest_changes_when_bar_or_title_changes() -> TestResult {
        let head = CommitSha::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")?;
        let base = CommitSha::parse("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")?;
        let bar_a = synthetic_bar(17)?;
        let bar_b = synthetic_bar(16)?;
        let d1 = comparison_digest(&ComparisonDigestInput {
            repository: "acme/widget",
            pull_number: 20,
            head: &head,
            target_branch: "main",
            merge_base: &base,
            title: "Exact",
            body: valid_body(),
            bar: &bar_a,
        });
        let d2 = comparison_digest(&ComparisonDigestInput {
            repository: "acme/widget",
            pull_number: 20,
            head: &head,
            target_branch: "main",
            merge_base: &base,
            title: "Exact",
            body: valid_body(),
            bar: &bar_b,
        });
        let d3 = comparison_digest(&ComparisonDigestInput {
            repository: "acme/widget",
            pull_number: 20,
            head: &head,
            target_branch: "main",
            merge_base: &base,
            title: "Edited",
            body: valid_body(),
            bar: &bar_a,
        });
        assert_ne!(d1, d2);
        assert_ne!(d1, d3);
        Ok(())
    }

    #[test]
    fn diff_budget_exceeded_fails_closed_without_verdict() -> TestResult {
        let fx = GitFixture::new()?;
        fx.reset_to_main()?;
        fsx::write(fx.work_path.join("hello.txt"), b"line one\nchanged line\n")?;
        git(&fx.work_path, &["add", "hello.txt"])?;
        git(&fx.work_path, &["commit", "--quiet", "-m", "edit"])?;
        let sha = fx.publish_pr(22)?;
        let cmp = fx.compare(22, &sha)?;
        let bar = synthetic_bar(500)?;
        let err = evaluate_with_budget(&cmp, "Budget", valid_body(), &bar, Duration::ZERO);
        assert!(matches!(
            err,
            Err(BarEvalError::DiffBudgetExceeded { path, .. }) if path == "hello.txt"
        ));
        Ok(())
    }

    #[test]
    fn requirement_id_emits_only_fixed_requirement_names_never_contributor_paths() {
        let misses = [
            BarMiss::SizeExceeded {
                changed_bytes: 999,
                max_changed_bytes: 100,
            },
            BarMiss::MissingSection {
                heading: "## [click](https://evil.test) @owner".into(),
            },
            BarMiss::ProtectedPath {
                path: ".github/workflows/`<script>@owner`".into(),
                rule: ".github/workflows/".into(),
            },
            BarMiss::HiddenCharacter {
                location: HiddenCharLocation::IntroducedText {
                    path: "evil/[link](https://evil.test)".into(),
                },
                codepoint: 0x202E,
            },
        ];
        let rendered: Vec<String> = misses.iter().map(|m| m.requirement_id(7)).collect();
        assert_eq!(
            rendered,
            vec![
                "PR #7: size-limit",
                "PR #7: required-section",
                "PR #7: protected-path",
                "PR #7: hidden-character",
            ]
        );
    }
}
