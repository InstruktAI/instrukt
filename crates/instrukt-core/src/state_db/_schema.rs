//! The state database's schema: the baseline that creates it at its
//! version, and each later version's migration, oldest first. instrukt owns
//! every one; each migration moves the schema forward by one version and is
//! never edited once shipped. Tables and columns are the `state-database`
//! spec's.

use std::num::NonZeroU32;

use rusqlite::params;

/// One migration: a script, or a step that looks at the database first.
pub enum Migration {
    Sql(&'static str),
    Step(fn(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>),
}

/// A store's schema: the script that creates an empty store at the
/// `baseline` version, and the migrations of each version after it, oldest
/// first. A store below the baseline is refused; its schema version is the
/// baseline plus the count of later migrations. A stored version of 0 is a
/// store not created yet, so no baseline is 0.
#[derive(Clone, Copy)]
pub struct Schema {
    pub baseline: NonZeroU32,
    pub create: &'static str,
    pub migrations: &'static [Migration],
}

impl Schema {
    /// The schema version this build writes.
    pub fn version(&self) -> u32 {
        self.baseline.get() + self.migrations.len() as u32
    }

    /// `version` as the baseline of a schema declared as a constant, where
    /// a version of 0 fails to compile.
    pub const fn baseline(version: u32) -> NonZeroU32 {
        match NonZeroU32::new(version) {
            Some(baseline) => baseline,
            None => unreachable!(),
        }
    }
}

/// The state database's schema this build ships.
pub(super) const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(62),
    create: include_str!("schema-v62.sql"),
    migrations: &[
        Migration::Step(migrate_v63_subtract_drift),
        Migration::Step(migrate_v64_subtract_runner_drift),
        Migration::Step(migrate_v65_simplify_withdrawal_and_company_outbox),
        Migration::Sql(
            "CREATE TABLE outside_pull_requests (
                 project                 TEXT NOT NULL,
                 pr_number               INTEGER NOT NULL,
                 head_sha                TEXT NOT NULL,
                 proposal_digest         TEXT NOT NULL,
                 base_sha                TEXT NOT NULL DEFAULT '',
                 pr_title                TEXT NOT NULL DEFAULT '',
                 pr_author               TEXT NOT NULL DEFAULT '',
                 pr_url                  TEXT NOT NULL DEFAULT '',
                 stage1_status           TEXT NOT NULL CHECK (stage1_status IN ('passed', 'failed', 'incomplete')),
                 stage1_findings_json    TEXT NOT NULL DEFAULT '[]',
                 status_published_digest TEXT,
                 findings_comment_id     INTEGER,
                 screening_flagged       INTEGER,
                 assessment_json         TEXT,
                 assessed_at             TEXT,
                 notified_at             TEXT,
                 decision                TEXT CHECK (decision IS NULL OR decision IN ('adopted', 'declined')),
                 decision_actor          TEXT,
                 decision_source         TEXT,
                 decided_at              TEXT,
                 adopted_todo_id         TEXT,
                 adopted_todo_slug       TEXT,
                 adopted_base_sha        TEXT,
                 adoption_comment_posted INTEGER NOT NULL DEFAULT 0,
                 delivery_closed_at      TEXT,
                 updated_at              TEXT NOT NULL,
                 PRIMARY KEY (project, pr_number, head_sha)
             );
             CREATE UNIQUE INDEX outside_pull_requests_one_adoption
                 ON outside_pull_requests (project, pr_number)
                 WHERE decision = 'adopted';
             CREATE INDEX outside_pull_requests_adopted_todo
                 ON outside_pull_requests (project, adopted_todo_id)
                 WHERE adopted_todo_id IS NOT NULL;",
        ),
        Migration::Sql(
            "CREATE TABLE jailed_conversations (
                 id              TEXT PRIMARY KEY,
                 company         TEXT NOT NULL,
                 procedure_id    TEXT NOT NULL,
                 principal_kind  TEXT NOT NULL CHECK (principal_kind IN ('visitor', 'customer')),
                 principal_id    TEXT NOT NULL,
                 verified_email  TEXT,
                 status          TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'closed')),
                 created_at      TEXT NOT NULL,
                 updated_at      TEXT NOT NULL
             );
             CREATE INDEX jailed_conversations_company_proc
                 ON jailed_conversations (company, procedure_id, updated_at DESC);

             CREATE TABLE jailed_turns (
                 id              TEXT PRIMARY KEY,
                 conversation_id TEXT NOT NULL REFERENCES jailed_conversations(id) ON DELETE CASCADE,
                 ordinal         INTEGER NOT NULL,
                 request_id      TEXT NOT NULL,
                 verified_email  TEXT,
                 input_text      TEXT NOT NULL,
                 reply_text      TEXT,
                 provider        TEXT,
                 model           TEXT,
                 status          TEXT NOT NULL CHECK (status IN ('running', 'completed', 'failed')),
                 error_summary   TEXT,
                 created_at      TEXT NOT NULL,
                 completed_at    TEXT,
                 UNIQUE (conversation_id, ordinal),
                 UNIQUE (conversation_id, request_id)
             );

             CREATE TABLE jailed_steps (
                 id              INTEGER PRIMARY KEY AUTOINCREMENT,
                 conversation_id TEXT NOT NULL REFERENCES jailed_conversations(id) ON DELETE CASCADE,
                 turn_id         TEXT NOT NULL REFERENCES jailed_turns(id) ON DELETE CASCADE,
                 attempt         INTEGER NOT NULL,
                 ordinal         INTEGER NOT NULL,
                 company         TEXT NOT NULL,
                 procedure_id    TEXT NOT NULL,
                 verified_email  TEXT,
                 provider        TEXT NOT NULL,
                 model           TEXT NOT NULL,
                 tool_kind       TEXT NOT NULL,
                 tool_target     TEXT NOT NULL,
                 arguments_json  TEXT NOT NULL,
                 decision        TEXT NOT NULL CHECK (decision IN ('allowed', 'refused')),
                 outcome         TEXT NOT NULL CHECK (outcome IN ('pending', 'succeeded', 'failed', 'refused')),
                 result_text     TEXT,
                 created_at      TEXT NOT NULL,
                 completed_at    TEXT
             );
             CREATE INDEX jailed_steps_turn_order
                 ON jailed_steps (turn_id, attempt, ordinal);
             CREATE INDEX jailed_steps_audit_lookup
                 ON jailed_steps (company, procedure_id, created_at DESC);

             CREATE TABLE jailed_failure_episodes (
                 company         TEXT NOT NULL,
                 slot_key        TEXT NOT NULL,
                 kind            TEXT NOT NULL CHECK (kind IN ('auth_failure', 'candidates_exhausted')),
                 generation      INTEGER NOT NULL DEFAULT 1,
                 state           TEXT NOT NULL CHECK (state IN ('open', 'closed')),
                 provider        TEXT,
                 summary         TEXT NOT NULL,
                 opened_at       TEXT NOT NULL,
                 closed_at       TEXT,
                 updated_at      TEXT NOT NULL,
                 PRIMARY KEY (company, slot_key, kind)
             );",
        ),
        // Version 68: jailed visitor conversations, turns, and audited steps
        // moved into the dedicated registered store `state/helpdesk.db`
        // (ADR-0013). `jailed_failure_episodes` stays in `state/instrukt.db`
        // so opening an episode stays atomic with `OperatorAttentionRequested`
        // in `events`. The upgrade boundary copies and verifies any existing
        // pre-v68 rows into `state/helpdesk.db` before running this migration.
        Migration::Sql(
            "DROP TABLE IF EXISTS jailed_steps;
             DROP TABLE IF EXISTS jailed_turns;
             DROP TABLE IF EXISTS jailed_conversations;",
        ),
        // Version 69: record space-joined configured `sign_in.scopes` on
        // dynamic `mcp_registrations` rows so changing `sign_in.scopes`
        // retires and re-registers the cached dynamic OAuth client.
        Migration::Sql("ALTER TABLE mcp_registrations ADD COLUMN scopes TEXT;"),
        // Version 70: post-effect timestamp recording that a voice transcript
        // echo was attempted for this addressed message so redeliveries, retry
        // loops, and restarts do not repost it.
        Migration::Sql("ALTER TABLE conversation_turns ADD COLUMN voice_echo_attempted_at TEXT;"),
        // Version 71: the choices each role started on at the last wake-up, per
        // home, as digests. NULL on a home upgraded to this version: every
        // role counts as changed once, because nothing records what the
        // earlier version started its sessions on.
        Migration::Sql("ALTER TABLE wakeups ADD COLUMN role_choices TEXT;"),
        // Version 72: the account a company's own sign-in was made for and its
        // login was accepted for, in lower case. NULL on every other row: a
        // member's key is their address, and the machine operator's has none
        // on record.
        Migration::Sql(
            "ALTER TABLE mcp_logins ADD COLUMN account TEXT;
             ALTER TABLE mcp_sign_ins ADD COLUMN account TEXT;",
        ),
        // Version 73: a conversation's title no longer starts with its company,
        // which the project it is listed in already names, and a direct message
        // reads `DM <name>`. Every earlier title was written with the company
        // prefix, and a direct message's as `DM with <name>`.
        Migration::Sql(
            "UPDATE connected_conversations
             SET display_title = substr(display_title, length(company || ' · ') + 1)
             WHERE substr(display_title, 1, length(company || ' · ')) = company || ' · ';
             UPDATE connected_conversations
             SET display_title = 'DM ' || substr(display_title, length('DM with ') + 1)
             WHERE substr(display_title, 1, length('DM with ')) = 'DM with ';",
        ),
        // Version 74: the edit whose text a turn carries, and the one fixed
        // reply to an edit of its message. NULL on every earlier row: its turn
        // carries the message as first written, and no edit was answered.
        Migration::Sql(
            "ALTER TABLE conversation_turns ADD COLUMN edited_at TEXT;
             ALTER TABLE conversation_turns ADD COLUMN edit_feedback_at TEXT;",
        ),
        // Version 75: the other computer a todo's sessions run on, with the
        // name it has in the runtime, whether a person chose it, since when, and the
        // generation that fences off commands of an earlier placement, the
        // computers of earlier generations, and the commands from there that
        // were applied. No earlier todo ran elsewhere, so none has a row.
        Migration::Sql(
            "CREATE TABLE todo_placements (
                 todo_id    TEXT PRIMARY KEY REFERENCES todos(id) ON DELETE CASCADE,
                 computer   TEXT,
                 name       TEXT,
                 chosen     INTEGER NOT NULL DEFAULT 0,
                 at         TEXT NOT NULL,
                 generation INTEGER NOT NULL
             );
             CREATE TABLE todo_placement_history (
                 todo_id    TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
                 generation INTEGER NOT NULL,
                 computer   TEXT NOT NULL,
                 PRIMARY KEY (todo_id, generation)
             );
             CREATE TABLE todo_remote_commands (
                 todo_id   TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
                 operation TEXT NOT NULL,
                 request   TEXT NOT NULL,
                 revision  INTEGER NOT NULL,
                 PRIMARY KEY (todo_id, operation)
             );",
        ),
        // Version 76: the todos whose sessions run here while their record is
        // on another computer, and how long the computer a watched execution
        // runs on has been away. None ran elsewhere before. And whether
        // this computer can do a project's work, which nobody asked before.
        Migration::Sql(
            "CREATE TABLE hosted_todos (
                 todo_id    TEXT PRIMARY KEY,
                 project    TEXT NOT NULL,
                 slug       TEXT NOT NULL,
                 home       TEXT NOT NULL,
                 generation INTEGER NOT NULL
             );
             CREATE UNIQUE INDEX hosted_todos_name ON hosted_todos (project, slug);
             ALTER TABLE executions ADD COLUMN absence TEXT;
             CREATE TABLE build_readiness (
                 project        TEXT PRIMARY KEY,
                 verdict        TEXT NOT NULL,
                 reason         TEXT,
                 at             TEXT NOT NULL,
                 session        TEXT,
                 checked_commit TEXT,
                 needs          TEXT NOT NULL
             );",
        ),
        // Version 77: which channel of the messaging workspace is a
        // customer's. One channel per customer, one customer per channel.
        Migration::Sql(
            "CREATE TABLE customer_channels (
                 company      TEXT NOT NULL,
                 customer     TEXT NOT NULL,
                 connector    TEXT NOT NULL,
                 workspace    TEXT NOT NULL,
                 channel      TEXT NOT NULL,
                 confirmed_at TEXT NOT NULL,
                 PRIMARY KEY (company, customer),
                 UNIQUE (company, workspace, channel)
             );",
        ),
        // Version 78: which of the developer's computers keeps a project's
        // todos, once a build computer found out. Unknown for every project
        // until it asks. And a command from another computer is looked up by
        // its own name, before the todo it creates exists.
        Migration::Sql(
            "CREATE TABLE todo_list_keepers (
                 project  TEXT PRIMARY KEY,
                 computer TEXT NOT NULL
             );
             CREATE INDEX todo_remote_commands_name ON todo_remote_commands (operation);",
        ),
        // Version 79: a channel can have one agent for all its threads. No
        // channel had one before, so every recorded turn is its conversation's.
        // What the agent was given of its channel, and what changed there since.
        Migration::Sql(
            "ALTER TABLE conversation_turns ADD COLUMN channel TEXT;
             CREATE TABLE channel_agents (
                 company    TEXT NOT NULL,
                 connector  TEXT NOT NULL,
                 channel    TEXT NOT NULL,
                 session    TEXT,
                 given      TEXT,
                 offered    TEXT,
                 offered_by TEXT,
                 PRIMARY KEY (company, connector, channel)
             );
             CREATE TABLE channel_thread_notes (
                 company    TEXT NOT NULL,
                 connector  TEXT NOT NULL,
                 channel    TEXT NOT NULL,
                 thread     TEXT NOT NULL,
                 message    TEXT NOT NULL,
                 author     TEXT,
                 written_us INTEGER,
                 noted_us   INTEGER NOT NULL,
                 PRIMARY KEY (company, connector, channel, thread, message)
             );",
        ),
        // Version 80: a build computer takes a todo without finding out
        // first whether it can do the project's work.
        Migration::Sql("DROP TABLE build_readiness;"),
        // Version 81: atomic per-inbox cursor, watch expiry, and alert state
        // for push-triggered company shared-mailbox intake (`company-mail-arrival-events`).
        Migration::Sql(
            "CREATE TABLE IF NOT EXISTS company_inbox_cursors (
                 company          TEXT NOT NULL,
                 inbox            TEXT NOT NULL,
                 cursor           TEXT,
                 cursor_at        TEXT,
                 watch_expiration TEXT,
                 watch_renewed_at TEXT,
                 last_push_at     TEXT,
                 delivery_alerted INTEGER NOT NULL DEFAULT 0,
                 auth_alerted     INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (company, inbox)
             );",
        ),
    ],
};

/// Version 63: drop retired dead tables (`standing_bindings`, `standing_starts`,
/// `conversation_relay_positions`, `conversation_links`, `provider_deferrals`)
/// and `runtime_generations.legacy_evidence`; unify `github_mention_cursors`
/// and `review_input_cursors` into one `github_surface_cursors` table and clear
/// obsolete `mentions:` / `coreview:` validator rows; normalize retired driver
/// roles (`prepare-orchestrator`, `todo-orchestrator`, `work-orchestrator`) and
/// `lane = 'prepare'` in `session_bindings` and `executions` so domain code
/// knows only `todo-owner` and `Lane::Work`.
fn migrate_v63_subtract_drift(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "DROP TABLE IF EXISTS standing_bindings;
         DROP TABLE IF EXISTS standing_starts;
         DROP TABLE IF EXISTS conversation_relay_positions;
         DROP TABLE IF EXISTS conversation_links;
         DROP TABLE IF EXISTS provider_deferrals;
         ALTER TABLE runtime_generations DROP COLUMN legacy_evidence;

         CREATE TABLE github_surface_cursors (
             project          TEXT NOT NULL,
             number           INTEGER NOT NULL,
             scope_key        TEXT NOT NULL,
             last_comment_key TEXT NOT NULL,
             last_comment_at  TEXT NOT NULL,
             PRIMARY KEY (project, number, scope_key)
         );
         INSERT INTO github_surface_cursors (project, number, scope_key, last_comment_key, last_comment_at)
         SELECT t.project, c.target_number, 'mention:' || c.todo_id || ':' || c.scope_key, c.last_comment_key, c.last_comment_at
         FROM github_mention_cursors c
         JOIN todos t ON t.id = c.todo_id;
         INSERT INTO github_surface_cursors (project, number, scope_key, last_comment_key, last_comment_at)
         SELECT project, pull_request, 'review:' || scope_key, last_comment_key, last_comment_at
         FROM review_input_cursors;
         DROP TABLE github_mention_cursors;
         DROP TABLE review_input_cursors;
         DELETE FROM request_validators
         WHERE substr(request, 1, 9) = 'mentions:'
            OR substr(request, 1, 9) = 'coreview:';

         UPDATE session_bindings
         SET evidence = json_set(evidence, '$.lane', 'work')
         WHERE json_extract(evidence, '$.lane') = 'prepare';",
    )?;

    let now = jiff::Timestamp::now().to_string();

    // Release any unreleased retired `prepare-orchestrator` driver bindings
    // in place (preserving historical evidence without converting them to
    // `todo-owner`, since they ran on the retired `<slug>/prepare` lane).
    tx.execute(
        "UPDATE session_bindings
         SET released_at = ?1,
             evidence = json_set(evidence, '$.released_at', ?1)
         WHERE role = 'prepare-orchestrator'
           AND json_extract(evidence, '$.assignment') = 'driver'
           AND released_at IS NULL",
        params![now],
    )?;

    // Normalize retired `todo-orchestrator` / `work-orchestrator` driver rows
    // per todo in exact `rowid` order.
    let affected_todos: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT todo_id
             FROM session_bindings
             WHERE role IN ('todo-orchestrator', 'work-orchestrator')
               AND json_extract(evidence, '$.assignment') = 'driver'
             ORDER BY todo_id",
        )?;
        stmt.query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };

    for todo_id in affected_todos {
        struct BindingRow {
            rowid: i64,
            role: String,
            attempt: i64,
            session: Option<String>,
            released_at: Option<String>,
            semantic_key: String,
            assignment: Option<String>,
        }
        let rows: Vec<BindingRow> = {
            let mut stmt = tx.prepare(
                "SELECT rowid, role, attempt, session, released_at, semantic_key,
                        json_extract(evidence, '$.assignment')
                 FROM session_bindings
                 WHERE todo_id = ?1
                   AND role IN ('todo-owner', 'todo-orchestrator', 'work-orchestrator')
                 ORDER BY rowid ASC",
            )?;
            stmt.query_map(params![todo_id], |row| {
                Ok(BindingRow {
                    rowid: row.get(0)?,
                    role: row.get(1)?,
                    attempt: row.get(2)?,
                    session: row.get(3)?,
                    released_at: row.get(4)?,
                    semantic_key: row.get(5)?,
                    assignment: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?
        };

        let mut to_own: Vec<(i64, String, i64)> = Vec::new();
        for row in rows {
            if row.role == "todo-owner" {
                to_own.push((row.rowid, row.role, row.attempt));
                continue;
            }
            if row.assignment.as_deref() != Some("driver") {
                continue;
            }
            if row.session.is_none() {
                if row.released_at.is_none() {
                    let has_runtime_start: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM runtime_bindings WHERE semantic_key = ?1)",
                        params![row.semantic_key],
                        |r| r.get(0),
                    )?;
                    if has_runtime_start {
                        // Preserve unresolved runtime start as `todo-owner` so
                        // dispatch refuses double-start until reconciled.
                        to_own.push((row.rowid, row.role, row.attempt));
                    } else {
                        tx.execute(
                            "UPDATE session_bindings
                             SET released_at = ?1,
                                 evidence = json_set(evidence, '$.released_at', ?1)
                             WHERE rowid = ?2",
                            params![now, row.rowid],
                        )?;
                    }
                }
                continue;
            }
            to_own.push((row.rowid, row.role, row.attempt));
        }

        // Compute deterministic strictly increasing attempt numbers in `rowid`
        // order, preserving existing numbers where compatible and staging any
        // rewritten rows through temporary negative attempts to avoid PK
        // collisions without deleting/reinserting rows.
        let mut updates: Vec<(i64, i64)> = Vec::new();
        let mut last_attempt = 0i64;
        for (rowid, role, attempt) in to_own {
            let final_attempt = if attempt > last_attempt {
                attempt
            } else {
                last_attempt + 1
            };
            last_attempt = final_attempt;
            if role != "todo-owner" || final_attempt != attempt {
                updates.push((rowid, final_attempt));
            }
        }
        for &(rowid, _) in &updates {
            tx.execute(
                "UPDATE session_bindings
                 SET role = 'todo-owner', attempt = ?1
                 WHERE rowid = ?2",
                params![-rowid, rowid],
            )?;
        }
        for (rowid, final_attempt) in updates {
            tx.execute(
                "UPDATE session_bindings
                 SET attempt = ?1,
                     evidence = json_set(evidence, '$.role', 'todo-owner', '$.attempt', ?1)
                 WHERE rowid = ?2",
                params![final_attempt, rowid],
            )?;
        }
    }

    // Migrate live `executions` rows for retired driver roles.
    tx.execute(
        "DELETE FROM executions WHERE role = 'prepare-orchestrator'",
        [],
    )?;
    let retired_executions: Vec<(i64, String, String, i64, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT rowid, project, todo_id, recovery_sent, anomaly_raised
             FROM executions
             WHERE role IN ('todo-orchestrator', 'work-orchestrator')
             ORDER BY rowid ASC",
        )?;
        stmt.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    for (rowid, project, todo_id, recovery_sent, anomaly_raised) in retired_executions {
        let owner_exists: bool = tx.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM executions
                 WHERE project = ?1 AND todo_id = ?2 AND role = 'todo-owner'
             )",
            params![project, todo_id],
            |r| r.get(0),
        )?;
        if owner_exists {
            tx.execute(
                "UPDATE executions
                 SET recovery_sent = MAX(recovery_sent, ?1),
                     anomaly_raised = MAX(anomaly_raised, ?2)
                 WHERE project = ?3 AND todo_id = ?4 AND role = 'todo-owner'",
                params![recovery_sent, anomaly_raised, project, todo_id],
            )?;
            tx.execute("DELETE FROM executions WHERE rowid = ?1", params![rowid])?;
        } else {
            tx.execute(
                "UPDATE executions SET role = 'todo-owner' WHERE rowid = ?1",
                params![rowid],
            )?;
        }
    }

    Ok(())
}

/// Version 64: drop `poll_deferrals` (in-process `instrukt-outside::Gate` owns
/// CI/review source pacing), move feedback retirement attempt timestamps onto
/// `runtime_bindings.last_start_attempt_at` and drop `runtime_key_locks` (the
/// per-key OS lock is the exclusion mechanism), and merge `agent_quota` into
/// `agent_availability` under a closed `source` column (`manual` | `quota`).
fn migrate_v64_subtract_runner_drift(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "DROP TABLE IF EXISTS poll_deferrals;

         ALTER TABLE runtime_bindings ADD COLUMN last_start_attempt_at TEXT;
         UPDATE runtime_bindings
         SET last_start_attempt_at = (
             SELECT acquired_at
             FROM runtime_key_locks
             WHERE runtime_key_locks.runtime = runtime_bindings.runtime
               AND runtime_key_locks.semantic_key = runtime_bindings.semantic_key
         )
         WHERE kind = 'feedback';
         DROP TABLE IF EXISTS runtime_key_locks;

         CREATE TABLE agent_availability_v64 (
             agent        TEXT NOT NULL,
             model        TEXT NOT NULL DEFAULT '',
             source       TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('manual', 'quota')),
             status       TEXT NOT NULL,
             status_until TEXT,
             reason       TEXT,
             PRIMARY KEY (agent, model, source)
         );
         INSERT INTO agent_availability_v64 (agent, model, source, status, status_until, reason)
         SELECT agent, model, 'manual', status, status_until, reason
         FROM agent_availability;
         INSERT INTO agent_availability_v64 (agent, model, source, status, status_until, reason)
         SELECT agent, model, 'quota', status, status_until, reason
         FROM agent_quota;
         DROP TABLE agent_availability;
         ALTER TABLE agent_availability_v64 RENAME TO agent_availability;
         DROP TABLE agent_quota;",
    )
}

/// Version 65: forward-migrate any legacy `withdrawal_intents` rows before
/// dropping `withdrawal_intents` (`branch_state = 'deleted'` finalizes the todo
/// as `removed` preserving its `ReleasedBranch` recovery commit and released
/// worktrees; `'pending'`/`'partial_marker'` leaves the todo live with cleared
/// reflection validators so `instrukt todo remove` can re-run cleanly); drop
/// `connector_states` (live connector diagnostics moved to
/// `state/runner-hosts.json`); forward-migrate any remaining pre-v45
/// `connected_conversations.needs_explicit_rollover != 0` rows by archiving
/// their `runtime_bindings` into `runtime_generations`, failing pending
/// `runtime_inputs`, clearing their conversation session/request/opening
/// columns, and dropping `needs_explicit_rollover`; close legacy unsent open
/// company `mcp_sign_ins` as `undelivered` before dropping the retired outbox
/// columns (`link`, `link_sent_at`, `told_at`).
fn migrate_v65_simplify_withdrawal_and_company_outbox(
    tx: &rusqlite::Transaction<'_>,
) -> rusqlite::Result<()> {
    struct LegacyWithdrawalIntent {
        todo_id: String,
        branch: Option<String>,
        branch_head: Option<String>,
        worktrees: String,
        branch_state: String,
        started_at: String,
    }
    let legacy_intents: Vec<LegacyWithdrawalIntent> = {
        let mut stmt = tx.prepare(
            "SELECT todo_id, branch, branch_head, worktrees, branch_state, started_at
             FROM withdrawal_intents
             ORDER BY rowid ASC",
        )?;
        stmt.query_map([], |row| {
            Ok(LegacyWithdrawalIntent {
                todo_id: row.get(0)?,
                branch: row.get(1)?,
                branch_head: row.get(2)?,
                worktrees: row.get(3)?,
                branch_state: row.get(4)?,
                started_at: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?
    };

    for intent in legacy_intents {
        let surface_prefix = format!("surface:mention:{}:%", intent.todo_id);
        tx.execute(
            "DELETE FROM request_validators WHERE request LIKE ?1",
            params![surface_prefix],
        )?;
        tx.execute(
            "UPDATE reflections SET etag = NULL WHERE todo_id = ?1",
            params![intent.todo_id],
        )?;
        if intent.branch_state == "deleted" {
            let released_worktrees: Vec<String> =
                serde_json::from_str::<serde_json::Value>(&intent.worktrees)
                    .ok()
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|entry| entry.get("released").and_then(|r| r.as_bool()) == Some(true))
                    .filter_map(|entry| {
                        entry
                            .get("path")
                            .and_then(|p| p.as_str())
                            .map(str::to_owned)
                    })
                    .collect();
            let mut removal_obj = serde_json::Map::new();
            if let (Some(name), Some(head)) = (
                intent.branch.as_deref().filter(|s| !s.is_empty()),
                intent.branch_head.as_deref().filter(|s| !s.is_empty()),
            ) {
                removal_obj.insert(
                    "branch".to_owned(),
                    serde_json::json!({ "name": name, "head": head }),
                );
            }
            if !released_worktrees.is_empty() {
                removal_obj.insert(
                    "worktrees".to_owned(),
                    serde_json::json!(released_worktrees),
                );
            }
            let removal_json = (!removal_obj.is_empty())
                .then(|| serde_json::Value::Object(removal_obj).to_string());
            tx.execute(
                "UPDATE todos
                 SET status = 'removed',
                     removed_at = ?1,
                     removed_from = status,
                     removal = ?2,
                     claim_machine = NULL,
                     claim_session = NULL,
                     claim_at = NULL,
                     revision = revision + 1
                 WHERE id = ?3
                   AND status IN ('active', 'iceboxed')",
                params![intent.started_at, removal_json, intent.todo_id],
            )?;
            tx.execute(
                "UPDATE reflections SET pending = 1, etag = NULL WHERE todo_id = ?1",
                params![intent.todo_id],
            )?;
            let cursor_prefix = format!("mention:{}:%", intent.todo_id);
            tx.execute(
                "DELETE FROM github_surface_cursors WHERE scope_key LIKE ?1",
                params![cursor_prefix],
            )?;
        }
    }

    let now = jiff::Timestamp::now().to_string();
    tx.execute(
        "UPDATE mcp_sign_ins
         SET state = 'undelivered',
             closed_at = COALESCE(closed_at, ?1),
             failure = COALESCE(failure, 'sign-in link was never delivered before schema v65 migration'),
             code_verifier = NULL,
             nonce = NULL,
             link = NULL
         WHERE state = 'open'
           AND connector != ''
           AND link_sent_at IS NULL
           AND link IS NOT NULL",
        params![now],
    )?;

    tx.execute_batch(
        "DROP TABLE IF EXISTS withdrawal_intents;
         DROP TABLE IF EXISTS connector_states;

         UPDATE runtime_inputs
         SET state = 'failed',
             waiting = 0,
             failure = 'retired during schema v65 explicit rollover migration'
         WHERE state IN ('pending', 'selected', 'accepted')
           AND (
               (runtime || ':' || session) IN (
                   SELECT b.session
                   FROM runtime_bindings b
                   JOIN connected_conversations c ON c.semantic_key = b.semantic_key
                   WHERE c.needs_explicit_rollover != 0
               )
               OR (runtime || ':' || session) IN (
                   SELECT session
                   FROM connected_conversations
                   WHERE needs_explicit_rollover != 0
                     AND session IS NOT NULL
               )
           );

         INSERT OR IGNORE INTO runtime_generations (
             runtime, semantic_key, generation, session, request, project_id, checkout,
             worktree, branch, base_head, accepted, display_title, start_key,
             replaced_session, legacy_modes
         )
         SELECT runtime, semantic_key, generation, session, request, project_id, checkout,
                worktree, branch, base_head, accepted, display_title, start_key,
                replaced_session, legacy_modes
         FROM runtime_bindings
         WHERE semantic_key IN (
             SELECT semantic_key
             FROM connected_conversations
             WHERE needs_explicit_rollover != 0
         );

         DELETE FROM runtime_bindings
         WHERE semantic_key IN (
             SELECT semantic_key
             FROM connected_conversations
             WHERE needs_explicit_rollover != 0
         );

         UPDATE connected_conversations
         SET session = NULL,
             request = NULL,
             opening = NULL,
             opening_conversation = NULL
         WHERE needs_explicit_rollover != 0;

         ALTER TABLE connected_conversations DROP COLUMN needs_explicit_rollover;
         ALTER TABLE mcp_sign_ins DROP COLUMN link;
         ALTER TABLE mcp_sign_ins DROP COLUMN link_sent_at;
         ALTER TABLE mcp_sign_ins DROP COLUMN told_at;",
    )
}
