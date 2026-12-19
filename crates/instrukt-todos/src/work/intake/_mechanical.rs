//! Pure model-free Stage 1 mechanical checks for contributor pull requests
//! (`project/instrukt/spec/feature/runner/contributor-pull-requests`,
//! Stage 1 — Model-free mechanical checks).
//!
//! Runs strictly on GitHub API metadata, changed file paths, and patch text
//! with zero local checkout, zero git execution, and zero model calls.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Approved maximum changed lines (`additions + deletions`, inclusive).
pub const MAX_DIFF_LINES: u64 = 500;

/// Approved maximum changed files (inclusive).
pub const MAX_DIFF_FILES: u64 = 20;

/// Operational UTF-8 byte ceiling for the complete canonical proposal payload
/// passed to screening and capability-free assessment (256 KiB).
pub const MAX_PAYLOAD_BYTES: usize = 256 * 1024;

/// Required status check context published by the reviewer App.
pub const CONTRIBUTOR_BAR_STATUS_CONTEXT: &str = "instrukt/contributor-bar";

/// Stable HTML marker identifying instrukt's Stage 1 findings comment.
pub const FINDINGS_COMMENT_MARK: &str = "<!-- instrukt:contributor-bar:";

/// GitHub's commit status description limit in characters.
const MAX_STATUS_DESCRIPTION_CHARS: usize = 140;

/// One changed file reported by GitHub for a pull request head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullFile {
    pub filename: String,
    pub previous_filename: Option<String>,
    pub status: String,
    pub additions: u64,
    pub deletions: u64,
    pub patch: Option<String>,
}

/// Complete coherent snapshot of an outside pull request head read from GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposalSnapshot {
    pub pr_number: u64,
    pub head_sha: String,
    pub base_sha: String,
    pub title: String,
    pub body: String,
    pub author_login: String,
    pub html_url: String,
    pub total_additions: u64,
    pub total_deletions: u64,
    pub total_changed_files: u64,
    pub files: Vec<PullFile>,
    /// True when the GitHub API truncated the file list or omitted patches
    /// for files whose diff could not be inspected.
    pub provider_incomplete: bool,
}

/// Outcome of Stage 1 mechanical evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage1Status {
    Passed,
    Failed,
    Incomplete,
}

impl Stage1Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Incomplete => "incomplete",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "passed" => Some(Self::Passed),
            "failed" => Some(Self::Failed),
            "incomplete" => Some(Self::Incomplete),
            _ => None,
        }
    }
}

/// Result of Stage 1 mechanical evaluation plus the immutable canonical proposal
/// payload and its SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage1Evaluation {
    pub status: Stage1Status,
    pub findings: Vec<String>,
    pub canonical_payload: String,
    pub proposal_digest: String,
}

/// Reads the trusted project's pull-request template from `repo_root` and
/// returns its required Markdown headings (`## ...` / `### ...`, normalized).
/// Returns an empty list only if the repository has no PR template file.
pub fn load_required_template_headings(repo_root: &Path) -> Vec<String> {
    let candidates = [
        ".github/pull_request_template.md",
        ".github/PULL_REQUEST_TEMPLATE.md",
        "docs/pull_request_template.md",
        "pull_request_template.md",
    ];
    for rel in candidates {
        let path = repo_root.join(rel);
        if let Ok(content) = std::fs::read_to_string(&path) {
            let headings = extract_markdown_headings(&content);
            if !headings.is_empty() {
                return headings;
            }
        }
    }
    Vec::new()
}

/// Extracts level-2 and level-3 Markdown headings outside fenced code blocks
/// and HTML comments.
pub fn extract_markdown_headings(markdown: &str) -> Vec<String> {
    let stripped = strip_html_comments(markdown);
    let mut headings = Vec::new();
    let mut in_fence = false;
    let mut seen = BTreeSet::new();
    for line in stripped.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(title) = parse_heading_line(trimmed) {
            let norm = normalize_heading(title);
            if !norm.is_empty() && seen.insert(norm) {
                headings.push(title.to_owned());
            }
        }
    }
    headings
}

fn parse_heading_line(trimmed: &str) -> Option<&str> {
    let rest = trimmed
        .strip_prefix("### ")
        .or_else(|| trimmed.strip_prefix("## "))?;
    let cleaned = rest.trim().trim_end_matches('#').trim();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn normalize_heading(heading: &str) -> String {
    heading
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Strips HTML comments (`<!-- ... -->`) so commented template prompts never
/// count as filled PR description content.
pub fn strip_html_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 4..];
        if let Some(end) = after_open.find("-->") {
            rest = &after_open[end + 3..];
        } else {
            // Unclosed HTML comment: strip remainder so hidden comment text
            // cannot satisfy required headings.
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Checks whether a section body has real prose beyond whitespace, bare issue
/// links (e.g. `Fixes #123`, `Closes #45`, `https://github.com/.../issues/1`),
/// or placeholder markers (`TBD`, `N/A`, `-`, `...`).
fn section_has_substantive_content(body: &str) -> bool {
    let cleaned = strip_html_comments(body);
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Strip leading list bullet or checkbox (`- `, `* `, `- [ ] `, `- [x] `).
        let text = trimmed
            .strip_prefix("- [ ] ")
            .or_else(|| trimmed.strip_prefix("- [x] "))
            .or_else(|| trimmed.strip_prefix("- [X] "))
            .or_else(|| trimmed.strip_prefix("- "))
            .or_else(|| trimmed.strip_prefix("* "))
            .unwrap_or(trimmed)
            .trim();
        if text.is_empty() || is_bare_issue_reference(text) {
            continue;
        }
        return true;
    }
    false
}

/// Returns `true` when `line` is solely a GitHub issue reference or URL
/// ("a linked issue does not substitute for a filled description").
fn is_bare_issue_reference(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    if tokens.is_empty() {
        return true;
    }
    let is_issue_token = |tok: &str| {
        let t = tok.trim_matches(|c: char| matches!(c, ',' | '.' | ';' | ':' | '(' | ')'));
        if let Some(num) = t.strip_prefix('#') {
            return !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit());
        }
        if t.contains("/issues/") && (t.starts_with("http://") || t.starts_with("https://")) {
            return true;
        }
        if let Some((_, num)) = t.split_once('#') {
            return !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit());
        }
        false
    };
    if tokens.len() == 1 && is_issue_token(tokens[0]) {
        return true;
    }
    if tokens.len() == 2
        && matches!(
            tokens[0].trim_end_matches(':'),
            "fixes"
                | "fix"
                | "fixed"
                | "closes"
                | "close"
                | "closed"
                | "resolves"
                | "resolve"
                | "resolved"
                | "see"
                | "ref"
                | "refs"
                | "issue"
        )
        && is_issue_token(tokens[1])
    {
        return true;
    }
    false
}

/// Evaluates required PR template headings against `pr_body`, returning each
/// missing or empty heading.
pub fn check_required_headings(pr_body: &str, required_headings: &[String]) -> Vec<String> {
    if required_headings.is_empty() {
        return Vec::new();
    }
    let stripped = strip_html_comments(pr_body);
    let mut sections: Vec<(String, String)> = Vec::new();
    let mut current_heading: Option<String> = None;
    let mut current_body = String::new();
    let mut in_fence = false;

    for line in stripped.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            if current_heading.is_some() {
                current_body.push_str(line);
                current_body.push('\n');
            }
            continue;
        }
        if !in_fence && let Some(title) = parse_heading_line(trimmed) {
            if let Some(prev) = current_heading.replace(normalize_heading(title)) {
                sections.push((prev, std::mem::take(&mut current_body)));
            }
            continue;
        }
        if current_heading.is_some() {
            current_body.push_str(line);
            current_body.push('\n');
        }
    }
    if let Some(last) = current_heading {
        sections.push((last, current_body));
    }

    let mut missing = Vec::new();
    for heading in required_headings {
        let target = normalize_heading(heading);
        let filled = sections
            .iter()
            .filter(|(name, _)| *name == target)
            .any(|(_, body)| section_has_substantive_content(body));
        if !filled {
            missing.push(heading.clone());
        }
    }
    missing
}

/// Returns `true` if `path` touches a workflow file or generated agent
/// entry point (`.github/workflows/**`, `AGENTS.md`, `AGENTS.override.md`,
/// `CLAUDE.md`, `GEMINI.md`, `.github/copilot-instructions.md`).
pub fn is_protected_path(path: &str) -> bool {
    let norm = path.trim().trim_start_matches("./");
    if norm.starts_with(".github/workflows/") || norm == ".github/workflows" {
        return true;
    }
    if norm.eq_ignore_ascii_case(".github/copilot-instructions.md") {
        return true;
    }
    let file_name = norm.rsplit('/').next().unwrap_or(norm);
    matches!(
        file_name,
        "AGENTS.md" | "AGENTS.override.md" | "CLAUDE.md" | "GEMINI.md"
    )
}

/// Returns `true` if `ch` is a hidden format/tag or direction-changing Unicode
/// character disallowed by the mechanical bar.
pub fn is_disallowed_unicode(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        // Bidirectional control / override / isolate / embedding characters
        0x061C
            | 0x200E..=0x200F
            | 0x202A..=0x202E
            | 0x2066..=0x2069
            // Zero-width and invisible format characters
            | 0x00AD
            | 0x200B..=0x200D
            | 0x2060..=0x2064
            | 0xFEFF
            // Unicode Tag characters (invisible prompt smuggling)
            | 0xE0000..=0xE007F
    )
}

fn find_disallowed_unicode(text: &str) -> Option<char> {
    text.chars().find(|&ch| is_disallowed_unicode(ch))
}

/// Builds the deterministic canonical proposal payload used for both
/// `proposal_digest` and Stages 2–3 screening/assessment.
pub fn build_canonical_payload(snapshot: &ProposalSnapshot) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "PR #{}\nHEAD: {}\nBASE: {}\nAUTHOR: {}\nURL: {}\n\nTITLE:\n{}\n\nDESCRIPTION:\n{}\n\nFILES ({} files, +{} -{}):\n",
        snapshot.pr_number,
        snapshot.head_sha,
        snapshot.base_sha,
        snapshot.author_login,
        snapshot.html_url,
        snapshot.title,
        snapshot.body,
        snapshot.total_changed_files,
        snapshot.total_additions,
        snapshot.total_deletions,
    ));
    let mut sorted_files: Vec<&PullFile> = snapshot.files.iter().collect();
    sorted_files.sort_by(|a, b| a.filename.cmp(&b.filename));
    for file in sorted_files {
        if let Some(prev) = &file.previous_filename {
            out.push_str(&format!(
                "--- FILE: {} (renamed from {}) [{} +{} -{}]\n",
                file.filename, prev, file.status, file.additions, file.deletions
            ));
        } else {
            out.push_str(&format!(
                "--- FILE: {} [{} +{} -{}]\n",
                file.filename, file.status, file.additions, file.deletions
            ));
        }
        if let Some(patch) = &file.patch {
            out.push_str(patch);
            if !patch.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str("[patch omitted by provider]\n");
        }
    }
    out
}

/// Runs all Stage 1 model-free mechanical checks on `snapshot`, accumulating
/// every finding before returning.
pub fn evaluate_stage1(
    snapshot: &ProposalSnapshot,
    required_headings: &[String],
) -> Stage1Evaluation {
    let canonical_payload = build_canonical_payload(snapshot);
    let proposal_digest = instrukt_core::digest::sha256_hex(canonical_payload.as_bytes());
    let mut findings = Vec::new();
    let mut incomplete = false;

    // 1. Required PR-template headings.
    let missing_headings = check_required_headings(&snapshot.body, required_headings);
    if !missing_headings.is_empty() {
        findings.push(format!(
            "Missing or empty required PR-template heading(s): {} (a linked issue does not substitute for a filled description).",
            missing_headings.join(", ")
        ));
    }

    // 2. Size limit (lines + files + payload byte bound).
    let total_lines = snapshot
        .total_additions
        .saturating_add(snapshot.total_deletions);
    if total_lines > MAX_DIFF_LINES {
        findings.push(format!(
            "Diff changes {total_lines} lines (additions + deletions), exceeding the {MAX_DIFF_LINES}-line limit."
        ));
    }
    if snapshot.total_changed_files > MAX_DIFF_FILES {
        findings.push(format!(
            "Diff touches {} files, exceeding the {MAX_DIFF_FILES}-file limit.",
            snapshot.total_changed_files
        ));
    }
    if canonical_payload.len() > MAX_PAYLOAD_BYTES {
        findings.push(format!(
            "Total proposal payload is {} bytes, exceeding the {} KiB UTF-8 inspection limit.",
            canonical_payload.len(),
            MAX_PAYLOAD_BYTES / 1024
        ));
    }

    // 3. Protected paths (workflows and generated agent entry points; both old & new paths on renames).
    let mut protected = BTreeSet::new();
    for file in &snapshot.files {
        if is_protected_path(&file.filename) {
            protected.insert(file.filename.clone());
        }
        if let Some(prev) = &file.previous_filename
            && is_protected_path(prev)
        {
            protected.insert(prev.clone());
        }
    }
    if !protected.is_empty() {
        let joined = protected.into_iter().collect::<Vec<_>>().join(", ");
        findings.push(format!(
            "Modifies disallowed workflow or generated agent entry-point file(s): {joined}."
        ));
    }

    // 4. Hidden or direction-changing Unicode in title, body, paths, and patches.
    let mut unicode_locations = Vec::new();
    if let Some(ch) = find_disallowed_unicode(&snapshot.title) {
        unicode_locations.push(format!("title (U+{:04X})", ch as u32));
    }
    if let Some(ch) = find_disallowed_unicode(&snapshot.body) {
        unicode_locations.push(format!("description (U+{:04X})", ch as u32));
    }
    for file in &snapshot.files {
        if let Some(ch) = find_disallowed_unicode(&file.filename) {
            unicode_locations.push(format!("path `{}` (U+{:04X})", file.filename, ch as u32));
        }
        if let Some(prev) = &file.previous_filename
            && let Some(ch) = find_disallowed_unicode(prev)
        {
            unicode_locations.push(format!("previous path `{prev}` (U+{:04X})", ch as u32));
        }
        if let Some(patch) = &file.patch
            && let Some(ch) = find_disallowed_unicode(patch)
        {
            unicode_locations.push(format!("diff `{}` (U+{:04X})", file.filename, ch as u32));
        }
    }
    if !unicode_locations.is_empty() {
        findings.push(format!(
            "Contains hidden or direction-changing Unicode character(s) in: {}.",
            unicode_locations.join(", ")
        ));
    }

    // 5. Provider completeness: missing patches or truncated listing prevent clean admission.
    let missing_patch_files: Vec<&str> = snapshot
        .files
        .iter()
        .filter(|f| {
            f.patch.is_none() && (f.additions > 0 || f.deletions > 0 || f.status != "renamed")
        })
        .map(|f| f.filename.as_str())
        .collect();
    let count_mismatch = snapshot.files.len() as u64 != snapshot.total_changed_files;
    if snapshot.provider_incomplete || count_mismatch || !missing_patch_files.is_empty() {
        incomplete = true;
        let detail = if !missing_patch_files.is_empty() {
            format!(
                "GitHub omitted diff text (binary or oversized patch) for: {}. Complete textual inspection could not be performed.",
                missing_patch_files.join(", ")
            )
        } else {
            format!(
                "GitHub returned {} of {} changed files; complete mechanical inspection could not be performed.",
                snapshot.files.len(),
                snapshot.total_changed_files
            )
        };
        findings.push(detail);
    }

    let status = if findings.is_empty() {
        Stage1Status::Passed
    } else if incomplete && findings.len() == 1 {
        Stage1Status::Incomplete
    } else {
        Stage1Status::Failed
    };

    Stage1Evaluation {
        status,
        findings,
        canonical_payload,
        proposal_digest,
    }
}

/// Formats the <= 140-character GitHub commit status description for
/// `instrukt/contributor-bar`.
pub fn format_status_description(eval: &Stage1Evaluation) -> String {
    let raw = match eval.status {
        Stage1Status::Passed => "Mechanical outside-contribution bar passed".to_owned(),
        Stage1Status::Incomplete => {
            "Mechanical bar incomplete: GitHub omitted diff text; see PR comment".to_owned()
        }
        Stage1Status::Failed => {
            if eval.findings.len() == 1 {
                format!("Mechanical bar failed: {}", eval.findings[0])
            } else {
                format!(
                    "Mechanical bar failed ({} issues); see PR comment for details",
                    eval.findings.len()
                )
            }
        }
    };
    truncate_chars(&raw, MAX_STATUS_DESCRIPTION_CHARS)
}

/// Formats the bot-authored PR comment listing every unmet mechanical bar
/// requirement for `head_sha`.
pub fn format_findings_comment(head_sha: &str, eval: &Stage1Evaluation) -> String {
    let short_sha = &head_sha[..head_sha.len().min(12)];
    let mut lines = vec![
        format!("{FINDINGS_COMMENT_MARK}{head_sha} -->"),
        format!("**Outside-contribution mechanical bar failed for `{short_sha}`**"),
        String::new(),
        "Every item below must be resolved before this pull request can be screened or assessed:"
            .to_owned(),
        String::new(),
    ];
    for finding in &eval.findings {
        lines.push(format!("- {finding}"));
    }
    lines.push(String::new());
    lines.push(
        "Update the pull request description or push a new head commit to re-run the check. Comments from accounts without write access are not read by agents."
            .to_owned(),
    );
    lines.join("\n")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_template_headings() -> Vec<String> {
        vec![
            "Problem".to_owned(),
            "How it was found".to_owned(),
            "What changed".to_owned(),
            "How it was checked and what was observed".to_owned(),
        ]
    }

    fn clean_snapshot() -> ProposalSnapshot {
        ProposalSnapshot {
            pr_number: 42,
            head_sha: "a".repeat(40),
            base_sha: "b".repeat(40),
            title: "Fix typo in help output".to_owned(),
            body: "## Problem\nThe CLI help output misspells status.\n\n\
                   ## How it was found\nRunning `instrukt status --help` locally.\n\n\
                   ## What changed\nCorrected the spelling in help text.\n\n\
                   ## How it was checked and what was observed\nRan `instrukt status --help` and observed the corrected word.\n"
                .to_owned(),
            author_login: "contributor".to_owned(),
            html_url: "https://github.com/acme/demo/pull/42".to_owned(),
            total_additions: 2,
            total_deletions: 1,
            total_changed_files: 1,
            files: vec![PullFile {
                filename: "src/help.rs".to_owned(),
                previous_filename: None,
                status: "modified".to_owned(),
                additions: 2,
                deletions: 1,
                patch: Some("@@ -1 +1 @@\n-stauts\n+status\n".to_owned()),
            }],
            provider_incomplete: false,
        }
    }

    #[test]
    fn clean_outside_pr_passes_stage1() {
        let eval = evaluate_stage1(&clean_snapshot(), &sample_template_headings());
        assert_eq!(eval.status, Stage1Status::Passed);
        assert!(eval.findings.is_empty());
        assert!(format_status_description(&eval).chars().count() <= MAX_STATUS_DESCRIPTION_CHARS);
    }

    #[test]
    fn linked_issue_and_html_comments_do_not_satisfy_required_headings() {
        let mut snap = clean_snapshot();
        snap.body = "## Problem\nFixes #123\n\n\
                     ## How it was found\n<!-- explain here -->\n\n\
                     ## What changed\nhttps://github.com/acme/demo/issues/123\n\n\
                     ## How it was checked and what was observed\nRan command and observed output.\n"
            .to_owned();
        let eval = evaluate_stage1(&snap, &sample_template_headings());
        assert_eq!(eval.status, Stage1Status::Failed);
        assert_eq!(eval.findings.len(), 1);
        assert!(eval.findings[0].contains("Problem"));
        assert!(eval.findings[0].contains("How it was found"));
        assert!(eval.findings[0].contains("What changed"));
        assert!(!eval.findings[0].contains("How it was checked"));
    }

    #[test]
    fn size_protected_files_and_unicode_all_accumulate_together() {
        let mut snap = clean_snapshot();
        snap.title = "Fix\u{202E}typo".to_owned();
        snap.total_additions = 300;
        snap.total_deletions = 201;
        snap.total_changed_files = 21;
        snap.files.push(PullFile {
            filename: ".github/workflows/ci.yml".to_owned(),
            previous_filename: None,
            status: "modified".to_owned(),
            additions: 1,
            deletions: 0,
            patch: Some("+run: echo hi\n".to_owned()),
        });
        snap.files.push(PullFile {
            filename: "docs/moved.md".to_owned(),
            previous_filename: Some("AGENTS.md".to_owned()),
            status: "renamed".to_owned(),
            additions: 0,
            deletions: 0,
            patch: Some("+\u{200B}hidden\n".to_owned()),
        });
        let eval = evaluate_stage1(&snap, &sample_template_headings());
        assert_eq!(eval.status, Stage1Status::Failed);
        let joined = eval.findings.join("\n");
        assert!(joined.contains("501 lines"));
        assert!(joined.contains("21 files"));
        assert!(joined.contains(".github/workflows/ci.yml"));
        assert!(joined.contains("AGENTS.md"));
        assert!(joined.contains("U+202E"));
        assert!(joined.contains("U+200B"));
    }

    #[test]
    fn omitted_patch_marks_evaluation_incomplete_not_passed() {
        let mut snap = clean_snapshot();
        snap.files[0].patch = None;
        let eval = evaluate_stage1(&snap, &sample_template_headings());
        assert_eq!(eval.status, Stage1Status::Incomplete);
        assert_eq!(eval.findings.len(), 1);
        assert!(eval.findings[0].contains("omitted diff text"));
    }

    #[test]
    fn exact_size_limits_are_inclusive() {
        let mut snap = clean_snapshot();
        snap.total_additions = 300;
        snap.total_deletions = 200;
        snap.total_changed_files = 20;
        snap.files = (0..20)
            .map(|i| PullFile {
                filename: format!("src/f{i}.rs"),
                previous_filename: None,
                status: "modified".to_owned(),
                additions: 15,
                deletions: 10,
                patch: Some("+ok\n".to_owned()),
            })
            .collect();
        let eval = evaluate_stage1(&snap, &sample_template_headings());
        assert_eq!(eval.status, Stage1Status::Passed);
    }
}
