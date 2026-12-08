//! Non-live T3 behavioral-activity source reading `statev2.sqlite` read-only
//! (`project/instrukt/spec/feature/runtime/t3`, Behavioral activity;
//! `project/instrukt/spec/feature/work/runtime-activity`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use instrukt_core::state_db::rusqlite::{Connection, params};
use instrukt_runtime::behavioral::{
    ActivityBatch, ActivityPosition, BehavioralActivitySource, RuntimeAct, RuntimeActKind,
    RuntimeActStatus, SessionActivity,
};
use instrukt_runtime::cold_text::{SourceError, SourceIncarnation};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::_t3_conversations::{incarnation, open, source_identity};
use crate::_t3_home::T3Home;
use crate::_t3_purge;

/// Per-batch read deadline for computing native execution revisions.
const EXECUTION_DEADLINE: Duration = Duration::from_secs(30);

/// Maximum character length kept for a sanitized file-search pattern.
const MAX_SEARCH_PATTERN_CHARS: usize = 128;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cursor {
    updated_at: String,
    thread_id: String,
}

pub(crate) struct T3BehavioralActivity {
    path: PathBuf,
    identity: String,
}

impl T3BehavioralActivity {
    pub(crate) fn new(home: &Home, env: &Env) -> Self {
        let location = T3Home::discover(home, env);
        let path = location.database();
        let identity = source_identity(&location);
        Self { path, identity }
    }

    #[cfg(test)]
    fn from_path(path: PathBuf, identity: String) -> Self {
        Self { path, identity }
    }
}

impl BehavioralActivitySource for T3BehavioralActivity {
    fn source_identity(&self) -> &str {
        &self.identity
    }

    fn read_changes(
        &self,
        checkouts: &[PathBuf],
        after: Option<&ActivityPosition>,
        limit: usize,
    ) -> Result<ActivityBatch, SourceError> {
        let cursor = parse_cursor(after)?;
        if !self.path.exists() {
            return Ok(ActivityBatch {
                incarnation: SourceIncarnation::new("absent".into()),
                sessions: Vec::new(),
                next_position: encode_cursor(&cursor)?,
                more: false,
            });
        }

        let canonical_checkouts: Vec<(PathBuf, PathBuf)> = checkouts
            .iter()
            .map(|c| (canonical_or_owned(c), c.clone()))
            .collect();

        let db = open(&self.path)?;
        db.execute_batch("BEGIN DEFERRED")?;
        let result = read_batch_in_tx(&db, &self.path, &canonical_checkouts, &cursor, limit);
        let _ = db.execute_batch("ROLLBACK");
        result
    }
}

fn parse_cursor(after: Option<&ActivityPosition>) -> Result<Cursor, SourceError> {
    let Some(pos) = after else {
        return Ok(Cursor::default());
    };
    if pos.as_str().is_empty() {
        return Ok(Cursor::default());
    }
    serde_json::from_str(pos.as_str())
        .map_err(|_| SourceError::Shape("invalid behavioral activity cursor"))
}

fn encode_cursor(cursor: &Cursor) -> Result<ActivityPosition, SourceError> {
    if cursor.thread_id.is_empty() && cursor.updated_at.is_empty() {
        return Ok(ActivityPosition(String::new()));
    }
    Ok(ActivityPosition(serde_json::to_string(cursor)?))
}

fn table_exists(db: &Connection, table: &str) -> Result<bool, SourceError> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )?;
    Ok(exists)
}

fn table_columns(db: &Connection, table: &str) -> Result<BTreeSet<String>, SourceError> {
    let mut stmt = db.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<BTreeSet<_>, _>>()?;
    Ok(cols)
}

fn read_batch_in_tx(
    db: &Connection,
    path: &Path,
    checkouts: &[(PathBuf, PathBuf)],
    cursor: &Cursor,
    limit: usize,
) -> Result<ActivityBatch, SourceError> {
    let inc = incarnation(path)?;
    if !table_exists(db, "orchestration_v2_projection_threads")? || limit == 0 {
        return Ok(ActivityBatch {
            incarnation: inc,
            sessions: Vec::new(),
            next_position: encode_cursor(cursor)?,
            more: false,
        });
    }

    let has_projects = table_exists(db, "projection_projects")?;
    let has_turn_items = table_exists(db, "orchestration_v2_projection_turn_items")?;
    let has_runs = table_exists(db, "orchestration_v2_projection_runs")?;
    let turn_item_cols = if has_turn_items {
        table_columns(db, "orchestration_v2_projection_turn_items")?
    } else {
        BTreeSet::new()
    };
    let run_cols = if has_runs {
        table_columns(db, "orchestration_v2_projection_runs")?
    } else {
        BTreeSet::new()
    };

    // Query ALL threads (including deleted_at IS NOT NULL for deleted fork-source
    // ancestors that retention includes as ReleasedContent members) ordered
    // deterministically by (updated_at, thread_id).
    let sql = if has_projects {
        "SELECT t.thread_id, COALESCE(t.updated_at, ''), COALESCE(t.payload_json, '{}'), p.workspace_root
         FROM orchestration_v2_projection_threads t
         LEFT JOIN projection_projects p ON p.project_id = t.project_id
         WHERE (COALESCE(t.updated_at, '') > ?1)
            OR (COALESCE(t.updated_at, '') = ?1 AND t.thread_id > ?2)
         ORDER BY COALESCE(t.updated_at, '') ASC, t.thread_id ASC"
    } else {
        "SELECT t.thread_id, COALESCE(t.updated_at, ''), COALESCE(t.payload_json, '{}'), NULL
         FROM orchestration_v2_projection_threads t
         WHERE (COALESCE(t.updated_at, '') > ?1)
            OR (COALESCE(t.updated_at, '') = ?1 AND t.thread_id > ?2)
         ORDER BY COALESCE(t.updated_at, '') ASC, t.thread_id ASC"
    };

    let mut stmt = db.prepare(sql)?;
    let mut rows = stmt.query(params![cursor.updated_at, cursor.thread_id])?;

    let deadline = Instant::now() + EXECUTION_DEADLINE;
    let mut sessions = Vec::new();
    let mut last_cursor = Cursor {
        updated_at: cursor.updated_at.clone(),
        thread_id: cursor.thread_id.clone(),
    };
    let mut more = false;

    while let Some(row) = rows.next()? {
        let thread_id: String = row.get(0)?;
        let updated_at: String = row.get(1)?;
        let payload_raw: String = row.get(2)?;
        let project_workspace_root: Option<String> = row.get(3)?;

        let payload: Value = serde_json::from_str(&payload_raw).unwrap_or(Value::Null);
        let worktree_path = payload
            .get("worktreePath")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let payload_workspace = payload
            .get("workspaceRoot")
            .and_then(Value::as_str)
            .map(str::to_owned);

        let matched_checkout = match_checkout(
            project_workspace_root
                .as_deref()
                .or(payload_workspace.as_deref()),
            worktree_path.as_deref(),
            checkouts,
        );

        let Some(checkout) = matched_checkout else {
            if sessions.len() < limit {
                last_cursor = Cursor {
                    updated_at,
                    thread_id,
                };
            }
            continue;
        };

        if sessions.len() >= limit {
            more = true;
            break;
        }

        let (execution_revision, _) = _t3_purge::execution(db, &thread_id, deadline)?;
        let (provider, model, model_version) = extract_thread_model(&payload);
        let (mut settled, acts) = if has_turn_items {
            read_thread_turn_items(db, &thread_id, &updated_at, &turn_item_cols)?
        } else {
            (true, Vec::new())
        };
        if settled && has_runs && has_active_run(db, &thread_id, &run_cols)? {
            settled = false;
        }

        let session = SessionRef::parse(&format!("t3:{thread_id}"))
            .map_err(|_| SourceError::Shape("invalid t3 thread id"))?;

        sessions.push(SessionActivity {
            session,
            checkout,
            provider,
            model,
            model_version,
            execution_revision,
            settled,
            acts,
        });
        last_cursor = Cursor {
            updated_at,
            thread_id,
        };
    }

    Ok(ActivityBatch {
        incarnation: inc,
        sessions,
        next_position: encode_cursor(&last_cursor)?,
        more,
    })
}

fn has_active_run(
    db: &Connection,
    thread_id: &str,
    run_cols: &BTreeSet<String>,
) -> Result<bool, SourceError> {
    let sql = if run_cols.contains("status") {
        "SELECT EXISTS(
             SELECT 1 FROM orchestration_v2_projection_runs
             WHERE thread_id = ?1
               AND (status IS NULL OR status IN ('preparing', 'queued', 'starting', 'running', 'waiting'))
         )"
    } else if run_cols.contains("payload_json") {
        "SELECT EXISTS(
             SELECT 1 FROM orchestration_v2_projection_runs
             WHERE thread_id = ?1
               AND (
                   json_extract(payload_json, '$.status') IS NULL
                   OR json_extract(payload_json, '$.status') IN ('preparing', 'queued', 'starting', 'running', 'waiting')
               )
         )"
    } else {
        return Ok(false);
    };
    let active: bool = db.query_row(sql, [thread_id], |row| row.get(0))?;
    Ok(active)
}

fn read_thread_turn_items(
    db: &Connection,
    thread_id: &str,
    thread_updated_at: &str,
    cols: &BTreeSet<String>,
) -> Result<(bool, Vec<RuntimeAct>), SourceError> {
    let has_full_cols = cols.contains("turn_item_id")
        && cols.contains("type")
        && cols.contains("status")
        && cols.contains("updated_at");
    let sql = if has_full_cols {
        if cols.contains("ordinal") {
            "SELECT turn_item_id, type, status, updated_at, payload_json
             FROM orchestration_v2_projection_turn_items
             WHERE thread_id = ?1
             ORDER BY ordinal ASC, turn_item_id ASC"
        } else {
            "SELECT turn_item_id, type, status, updated_at, payload_json
             FROM orchestration_v2_projection_turn_items
             WHERE thread_id = ?1
             ORDER BY rowid ASC"
        }
    } else {
        "SELECT CAST(rowid AS TEXT), '', '', '', payload_json
         FROM orchestration_v2_projection_turn_items
         WHERE thread_id = ?1
         ORDER BY rowid ASC"
    };

    let mut stmt = db.prepare(sql)?;
    let mut rows = stmt.query([thread_id])?;
    let mut settled = true;
    let mut acts = Vec::new();

    while let Some(row) = rows.next()? {
        let col_id: String = row.get(0)?;
        let col_type: String = row.get(1)?;
        let col_status: String = row.get(2)?;
        let col_updated_at: String = row.get(3)?;
        let payload_raw: String = row.get::<_, Option<String>>(4)?.unwrap_or_default();
        let payload: Value = serde_json::from_str(&payload_raw).unwrap_or(Value::Null);

        let item_id = if has_full_cols && !col_id.is_empty() {
            col_id
        } else {
            payload
                .get("turnItemId")
                .or_else(|| payload.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or(col_id)
        };
        let item_type = if !col_type.is_empty() {
            col_type
        } else {
            payload
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let status_str = if !col_status.is_empty() {
            col_status
        } else {
            payload
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("completed")
                .to_owned()
        };

        let Some(status) = map_terminal_status(&status_str) else {
            settled = false;
            continue;
        };

        let occurred_raw = payload
            .get("completedAt")
            .and_then(Value::as_str)
            .or_else(|| payload.get("startedAt").and_then(Value::as_str))
            .or_else(|| payload.get("updatedAt").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .or_else(|| (!col_updated_at.is_empty()).then_some(col_updated_at.as_str()))
            .unwrap_or(thread_updated_at);
        let occurred_at = occurred_raw
            .parse::<Timestamp>()
            .unwrap_or(Timestamp::UNIX_EPOCH);

        let Some(act) = translate_turn_item(&item_id, &item_type, status, occurred_at, &payload)
        else {
            continue;
        };
        acts.push(act);
    }

    Ok((settled, acts))
}

fn map_terminal_status(raw: &str) -> Option<RuntimeActStatus> {
    match raw {
        "completed" => Some(RuntimeActStatus::Completed),
        "failed" => Some(RuntimeActStatus::Failed),
        "cancelled" | "interrupted" => Some(RuntimeActStatus::Cancelled),
        "idle" | "pending" | "running" | "waiting" => None,
        _ => Some(RuntimeActStatus::Unknown),
    }
}

/// Translates qualified T3 snake_case turn items into compact, sanitized
/// [`RuntimeAct`] values, stripping raw command arguments, diffs, outputs,
/// search queries, and tool inputs/outputs inside the adapter boundary.
fn translate_turn_item(
    native_item_id: &str,
    item_type: &str,
    status: RuntimeActStatus,
    occurred_at: Timestamp,
    payload: &Value,
) -> Option<RuntimeAct> {
    match item_type {
        "command_execution" => {
            let target = payload
                .get("input")
                .and_then(Value::as_str)
                .and_then(normalize_command_target);
            let exit_code = payload
                .get("exitCode")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok());
            Some(RuntimeAct {
                native_item_id: native_item_id.to_owned(),
                kind: RuntimeActKind::CommandExecution,
                target,
                status,
                exit_code,
                occurred_at,
            })
        }
        "file_change" => {
            let target = payload
                .get("fileName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            Some(RuntimeAct {
                native_item_id: native_item_id.to_owned(),
                kind: RuntimeActKind::FileChange,
                target,
                status,
                exit_code: None,
                occurred_at,
            })
        }
        "file_search" => {
            let target = payload
                .get("pattern")
                .and_then(Value::as_str)
                .and_then(normalize_file_search_target);
            Some(RuntimeAct {
                native_item_id: native_item_id.to_owned(),
                kind: RuntimeActKind::FileSearch,
                target,
                status,
                exit_code: None,
                occurred_at,
            })
        }
        "web_search" => Some(RuntimeAct {
            native_item_id: native_item_id.to_owned(),
            kind: RuntimeActKind::WebSearch,
            // Web search keeps only the fact of the act — never patterns or results.
            target: None,
            status,
            exit_code: None,
            occurred_at,
        }),
        "dynamic_tool" => {
            let target = payload
                .get("toolName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            Some(RuntimeAct {
                native_item_id: native_item_id.to_owned(),
                kind: RuntimeActKind::ToolCall,
                target,
                status,
                exit_code: None,
                occurred_at,
            })
        }
        _ => None,
    }
}

fn extract_thread_model(payload: &Value) -> (Option<String>, Option<String>, Option<String>) {
    let provider = payload
        .get("modelSelection")
        .and_then(|m| m.get("provider"))
        .and_then(Value::as_str)
        .or_else(|| payload.get("provider").and_then(Value::as_str))
        .or_else(|| payload.get("defaultProvider").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let model = payload
        .get("modelSelection")
        .and_then(|m| m.get("model"))
        .and_then(Value::as_str)
        .or_else(|| payload.get("model").and_then(Value::as_str))
        .or_else(|| payload.get("defaultModel").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (provider, model, None)
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Resolves a linked git worktree's `.git` file (`gitdir: <repo>/.git/worktrees/<name>`)
/// back to `<repo>` without spawning a subprocess.
fn linked_worktree_parent(path: &Path) -> Option<PathBuf> {
    let dot_git = path.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let raw = text.lines().next()?.trim().strip_prefix("gitdir:")?.trim();
    let gitdir = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        path.join(raw)
    };
    let canonical_gitdir = canonical_or_owned(&gitdir);
    // `<repo>/.git/worktrees/<name>` -> parent of `.git`.
    let worktrees_dir = canonical_gitdir.parent()?;
    if worktrees_dir.file_name()?.to_str()? != "worktrees" {
        return None;
    }
    let dot_git_dir = worktrees_dir.parent()?;
    if dot_git_dir.file_name()?.to_str()? != ".git" {
        return None;
    }
    dot_git_dir.parent().map(canonical_or_owned)
}

fn match_checkout(
    workspace_root: Option<&str>,
    worktree_path: Option<&str>,
    checkouts: &[(PathBuf, PathBuf)],
) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for raw in [workspace_root, worktree_path].into_iter().flatten() {
        let p = Path::new(raw);
        let canon = canonical_or_owned(p);
        if let Some(parent) = linked_worktree_parent(&canon) {
            candidates.push(parent);
        }
        candidates.push(canon);
    }
    for candidate in &candidates {
        for (canon_checkout, orig_checkout) in checkouts {
            if candidate == canon_checkout || candidate.starts_with(canon_checkout) {
                return Some(orig_checkout.clone());
            }
        }
    }
    None
}

/// Reduces a raw shell command string to `<program>` or `<program> <subcommand>`,
/// stripping leading `VAR=val` assignments, paths, flags, URLs, credentials,
/// and all remaining arguments.
pub(crate) fn normalize_command_target(input: &str) -> Option<String> {
    // Take only the first command segment before shell chaining/pipes/newlines.
    let first_line = input.lines().find(|l| !l.trim().is_empty())?.trim();
    let segment = split_first_command_segment(first_line);
    let tokens = shell_tokens(segment);

    let mut iter = tokens.into_iter().peekable();
    // Skip leading VAR=val assignments and optional `env` wrapper.
    while let Some(tok) = iter.peek() {
        if is_env_assignment(&tok.text) {
            iter.next();
        } else if !tok.quoted
            && Path::new(&tok.text).file_name().and_then(|s| s.to_str()) == Some("env")
        {
            iter.next();
            while let Some(next) = iter.peek() {
                if next.text.starts_with('-') || is_env_assignment(&next.text) {
                    iter.next();
                } else {
                    break;
                }
            }
        } else {
            break;
        }
    }

    let raw_prog = iter.next()?;
    if raw_prog.quoted {
        return None;
    }
    let prog = Path::new(&raw_prog.text)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&raw_prog.text)
        .trim();
    if prog.is_empty()
        || prog.contains("://")
        || prog.contains('=')
        || prog.contains('@')
        || prog.starts_with('-')
    {
        return None;
    }

    if let Some(second) = iter.next()
        && !second.quoted
        && is_plain_subcommand_word(&second.text)
    {
        return Some(format!("{prog} {}", second.text));
    }
    Some(prog.to_owned())
}

fn split_first_command_segment(s: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' && !in_double {
            in_single = !in_single;
        } else if b == b'"' && !in_single {
            in_double = !in_double;
        } else if !in_single && !in_double {
            if b == b';' || b == b'|' {
                return &s[..i];
            }
            if b == b'&' && i + 1 < bytes.len() && bytes[i + 1] == b'&' {
                return &s[..i];
            }
        }
        i += 1;
    }
    s
}

struct ShellToken {
    text: String,
    quoted: bool,
}

fn shell_tokens(s: &str) -> Vec<ShellToken> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut quoted = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' && !in_double {
            in_single = !in_single;
            has_token = true;
            quoted = true;
        } else if c == '"' && !in_single {
            in_double = !in_double;
            has_token = true;
            quoted = true;
        } else if c == '\\' && !in_single {
            if let Some(next) = chars.next() {
                current.push(next);
                has_token = true;
                quoted = true;
            }
        } else if c.is_ascii_whitespace() && !in_single && !in_double {
            if has_token {
                tokens.push(ShellToken {
                    text: std::mem::take(&mut current),
                    quoted,
                });
                has_token = false;
                quoted = false;
            }
        } else {
            current.push(c);
            has_token = true;
        }
    }
    if has_token {
        tokens.push(ShellToken {
            text: current,
            quoted,
        });
    }
    tokens
}

fn is_env_assignment(tok: &str) -> bool {
    let Some((key, _)) = tok.split_once('=') else {
        return false;
    };
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_plain_subcommand_word(tok: &str) -> bool {
    let mut chars = tok.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn normalize_file_search_target(pattern: &str) -> Option<String> {
    let trimmed = pattern.trim();
    if trimmed.is_empty()
        || trimmed.contains("://")
        || trimmed.contains('@')
        || trimmed.contains('=')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
    {
        return None;
    }
    let clipped: String = trimmed.chars().take(MAX_SEARCH_PATTERN_CHARS).collect();
    Some(clipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_target_normalizer_strips_env_flags_urls_secrets_and_extra_args() {
        assert_eq!(
            normalize_command_target("git status"),
            Some("git status".into())
        );
        assert_eq!(
            normalize_command_target("cargo test --workspace"),
            Some("cargo test".into())
        );
        assert_eq!(
            normalize_command_target(
                r#"TOKEN=secret curl -H "Authorization: Bearer xyz" https://api.example/v1"#
            ),
            Some("curl".into())
        );
        assert_eq!(
            normalize_command_target("rm -rf /tmp/foo"),
            Some("rm".into())
        );
        assert_eq!(
            normalize_command_target("gh pr view 42"),
            Some("gh pr".into())
        );
        assert_eq!(
            normalize_command_target(
                "/usr/bin/env FOO=bar /opt/bin/git clone https://secret@example.com/repo"
            ),
            Some("git clone".into())
        );
        assert_eq!(
            normalize_command_target("git status && rm -rf /"),
            Some("git status".into())
        );
        // Quoted strings never pass as subcommands or programs (AD-7).
        assert_eq!(
            normalize_command_target("printf 'privatevalue'"),
            Some("printf".into())
        );
        assert_eq!(
            normalize_command_target("echo \"secret_token\""),
            Some("echo".into())
        );
        assert_eq!(
            normalize_command_target("git 'clone' https://example.com/repo"),
            Some("git".into())
        );
        assert_eq!(
            normalize_command_target("cmd foo\"bar\""),
            Some("cmd".into())
        );
        assert_eq!(normalize_command_target("'secret_cmd' arg"), None);
    }

    fn seed_projection_db(path: &Path) -> Connection {
        use instrukt_core::state_db::rusqlite::OpenFlags;
        let db = instrukt_core::fsx::open_database(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )
        .unwrap();
        db.execute_batch(
            "CREATE TABLE projection_projects(project_id TEXT PRIMARY KEY, workspace_root TEXT NOT NULL, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_threads(thread_id TEXT PRIMARY KEY, project_id TEXT, title TEXT, created_at TEXT, updated_at TEXT, archived_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_turn_items(turn_item_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, ordinal INTEGER NOT NULL, type TEXT NOT NULL, status TEXT NOT NULL, updated_at TEXT NOT NULL, payload_json TEXT NOT NULL);
             CREATE TABLE orchestration_v2_turn_item_positions(thread_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_messages(message_id TEXT PRIMARY KEY, thread_id TEXT, role TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runs(run_id TEXT, thread_id TEXT, status TEXT, payload_json TEXT, PRIMARY KEY(thread_id, run_id));
             CREATE TABLE orchestration_v2_projection_nodes(thread_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_subagents(subagent_id TEXT PRIMARY KEY, thread_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_context_handoffs(thread_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_runtime_requests(runtime_request_id TEXT PRIMARY KEY, thread_id TEXT, status TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_plans(thread_id TEXT, payload_json TEXT);
             CREATE TABLE mcp_app_model_context(thread_id TEXT, payload_json TEXT);
             CREATE TABLE projection_thread_messages(thread_id TEXT, payload_json TEXT);
             CREATE TABLE orchestration_events(sequence INTEGER PRIMARY KEY, application_event_version INTEGER, aggregate_kind TEXT, stream_id TEXT, event_type TEXT, payload_json TEXT, command_id TEXT);
             CREATE TABLE orchestration_v2_effect_outbox(effect_id TEXT PRIMARY KEY, thread_id TEXT, effect_type TEXT, status TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_context_transfers(context_transfer_id TEXT PRIMARY KEY, source_thread_id TEXT, target_thread_id TEXT, type TEXT, status TEXT, payload_json TEXT);",
        )
        .unwrap();
        db
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(label: &str) -> Self {
            let unique = format!(
                "instrukt-t3-behavioral-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let path = std::env::temp_dir().join(unique);
            instrukt_core::fsx::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = instrukt_core::fsx::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_qualified_t3_turn_items_deleted_ancestors_worktrees_and_exact_execution_revision() {
        let dir = TempDir::new("reads");
        let home = Home::at_user_home(dir.path().to_path_buf());
        let env = Env::default();
        let location = T3Home::discover(&home, &env);
        let expected_identity = source_identity(&location);

        let project_root = dir.path().join("project-a");
        instrukt_core::fsx::create_dir_all(project_root.join(".git/worktrees/wt-1")).unwrap();
        let linked_wt = dir.path().join("wt-1");
        instrukt_core::fsx::create_dir_all(&linked_wt).unwrap();
        instrukt_core::fsx::write(
            linked_wt.join(".git"),
            format!(
                "gitdir: {}\n",
                project_root.join(".git/worktrees/wt-1").display()
            ),
        )
        .unwrap();

        let db_path = dir.path().join("statev2.sqlite");
        let db = seed_projection_db(&db_path);
        db.execute(
            "INSERT INTO projection_projects(project_id, workspace_root, deleted_at) VALUES ('p1', ?1, NULL)",
            [project_root.to_string_lossy().as_ref()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO projection_projects(project_id, workspace_root, deleted_at) VALUES ('p-wt', ?1, NULL)",
            [linked_wt.to_string_lossy().as_ref()],
        )
        .unwrap();

        // 1. Thread with all five qualified snake_case turn-item kinds.
        let thread_payload = serde_json::json!({
            "id": "t-acts",
            "modelSelection": {"provider": "claudeAgent", "model": "claude-sonnet-5-5"}
        })
        .to_string();
        db.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-acts', 'p1', 'Acts', '2026-12-08T08:00:00Z', '2026-12-08T08:01:00Z', NULL, NULL, ?1)",
            [&thread_payload],
        )
        .unwrap();
        let items = [
            (
                "i1",
                1,
                "command_execution",
                "completed",
                serde_json::json!({
                    "type": "command_execution",
                    "input": "API_KEY=secret curl https://private.example/x",
                    "output": "SECRET_STDOUT_LEAK",
                    "exitCode": 0
                }),
            ),
            (
                "i2",
                2,
                "file_change",
                "completed",
                serde_json::json!({
                    "type": "file_change",
                    "fileName": "src/main.rs",
                    "diffStr": "SECRET_DIFF_PAYLOAD"
                }),
            ),
            (
                "i3",
                3,
                "file_search",
                "completed",
                serde_json::json!({
                    "type": "file_search",
                    "pattern": "crates/**/*.rs",
                    "results": [{"fileName": "SECRET_RESULT_PATH"}]
                }),
            ),
            (
                "i4",
                4,
                "web_search",
                "completed",
                serde_json::json!({
                    "type": "web_search",
                    "patterns": ["SECRET_SEARCH_QUERY"],
                    "results": [{"url": "https://secret.example"}]
                }),
            ),
            (
                "i5",
                5,
                "dynamic_tool",
                "completed",
                serde_json::json!({
                    "type": "dynamic_tool",
                    "toolName": "erp.list_invoices",
                    "input": {"token": "SECRET_TOOL_INPUT"},
                    "output": {"data": "SECRET_TOOL_OUTPUT"}
                }),
            ),
        ];
        for (id, ord, kind, status, payload) in items {
            db.execute(
                "INSERT INTO orchestration_v2_projection_turn_items VALUES (?1, 't-acts', ?2, ?3, ?4, '2026-12-08T08:01:00Z', ?5)",
                params![id, ord, kind, status, payload.to_string()],
            )
            .unwrap();
        }

        // 2. Zero-item thread (settled=true, acts=[]).
        db.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-empty', 'p1', 'Empty', '2026-12-08T08:02:00Z', '2026-12-08T08:02:00Z', NULL, NULL, '{}')",
            [],
        )
        .unwrap();

        // 3. Deleted fork-source ancestor (deleted_at IS NOT NULL) must STILL be examined.
        db.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-deleted-ancestor', 'p1', 'Ancestor', '2026-12-08T08:03:00Z', '2026-12-08T08:03:00Z', NULL, '2026-12-08T08:03:30Z', '{}')",
            [],
        )
        .unwrap();

        // 4. Linked-worktree thread with an in-progress item (settled=false).
        db.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('t-wt-running', 'p-wt', 'WT', '2026-12-08T08:04:00Z', '2026-12-08T08:04:00Z', NULL, NULL, '{}')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO orchestration_v2_projection_turn_items VALUES ('i-run', 't-wt-running', 1, 'command_execution', 'running', '2026-12-08T08:04:00Z', '{\"input\":\"cargo test\"}')",
            [],
        )
        .unwrap();

        let (expected_rev_deleted, _) = _t3_purge::execution(
            &db,
            "t-deleted-ancestor",
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        drop(db);

        let source = T3BehavioralActivity::from_path(db_path, expected_identity.clone());
        assert_eq!(source.source_identity(), expected_identity);

        let batch = source
            .read_changes(std::slice::from_ref(&project_root), None, 10)
            .unwrap();
        assert!(!batch.more);
        assert_eq!(batch.sessions.len(), 4);

        let acts_session = &batch.sessions[0];
        assert_eq!(acts_session.session.to_string(), "t3:t-acts");
        assert!(acts_session.settled);
        assert_eq!(acts_session.provider.as_deref(), Some("claudeAgent"));
        assert_eq!(acts_session.model.as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(acts_session.acts.len(), 5);
        assert_eq!(acts_session.acts[0].kind, RuntimeActKind::CommandExecution);
        assert_eq!(acts_session.acts[0].target.as_deref(), Some("curl"));
        assert_eq!(acts_session.acts[0].exit_code, Some(0));
        assert_eq!(acts_session.acts[1].kind, RuntimeActKind::FileChange);
        assert_eq!(acts_session.acts[1].target.as_deref(), Some("src/main.rs"));
        assert_eq!(acts_session.acts[2].kind, RuntimeActKind::FileSearch);
        assert_eq!(
            acts_session.acts[2].target.as_deref(),
            Some("crates/**/*.rs")
        );
        assert_eq!(acts_session.acts[3].kind, RuntimeActKind::WebSearch);
        assert_eq!(acts_session.acts[3].target, None);
        assert_eq!(acts_session.acts[4].kind, RuntimeActKind::ToolCall);
        assert_eq!(
            acts_session.acts[4].target.as_deref(),
            Some("erp.list_invoices")
        );

        let dumped = format!("{:?}", acts_session.acts);
        for forbidden in [
            "SECRET_STDOUT_LEAK",
            "SECRET_DIFF_PAYLOAD",
            "SECRET_RESULT_PATH",
            "SECRET_SEARCH_QUERY",
            "SECRET_TOOL_INPUT",
            "SECRET_TOOL_OUTPUT",
            "API_KEY",
            "private.example",
        ] {
            assert!(
                !dumped.contains(forbidden),
                "forbidden payload `{forbidden}` leaked into acts: {dumped}"
            );
        }

        let empty_session = &batch.sessions[1];
        assert_eq!(empty_session.session.to_string(), "t3:t-empty");
        assert!(empty_session.settled);
        assert!(empty_session.acts.is_empty());

        let deleted_session = &batch.sessions[2];
        assert_eq!(deleted_session.session.to_string(), "t3:t-deleted-ancestor");
        assert_eq!(deleted_session.execution_revision, expected_rev_deleted);

        let wt_session = &batch.sessions[3];
        assert_eq!(wt_session.session.to_string(), "t3:t-wt-running");
        assert_eq!(wt_session.checkout, project_root);
        assert!(!wt_session.settled);
    }
}
