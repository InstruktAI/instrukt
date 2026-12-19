//! The state database's schema: the baseline that creates it at its
//! version, and each later version's migration, oldest first. instrukt owns
//! every one; each migration moves the schema forward by one version and is
//! never edited once shipped. Tables and columns are the `state-database`
//! spec's.

use std::collections::BTreeSet;
use std::num::NonZeroU32;

use rusqlite::{OptionalExtension, params};

use super::StateMigrationContext;

/// One migration: a script, or a step that looks at the database first.
pub enum Migration {
    Sql(&'static str),
    Step(fn(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>),
    StepWithContext(
        fn(&rusqlite::Transaction<'_>, &StateMigrationContext<'_>) -> rusqlite::Result<()>,
    ),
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
    baseline: Schema::baseline(45),
    create: include_str!("schema-v45.sql"),
    migrations: &[
        Migration::Sql("DROP TABLE company_issuers;"),
        Migration::Step(drop_delivery_bookkeeping),
        Migration::Sql(
            "CREATE TABLE worktree_submissions (
                 project       TEXT NOT NULL,
                 worktree      TEXT NOT NULL,
                 submission_id TEXT NOT NULL,
                 branch        TEXT NOT NULL,
                 head          TEXT NOT NULL,
                 session       TEXT,
                 submitted_at  TEXT NOT NULL,
                 PRIMARY KEY (project, worktree)
             );
             CREATE INDEX worktree_submissions_project ON worktree_submissions (project);",
        ),
        Migration::Step(migrate_v49_github_mentions),
        Migration::Step(consolidate_review_schema),
        Migration::StepWithContext(migrate_v51_company_inbound_nats),
        Migration::Step(migrate_v52_approval_source_action),
        Migration::Sql(
            "CREATE TABLE review_gates (
                 project      TEXT NOT NULL,
                 pull_request INTEGER NOT NULL,
                 cause        TEXT NOT NULL CHECK (cause IN ('owner_asked', 'owner_involved')),
                 asked_by     TEXT,
                 owner_actor  TEXT,
                 source_ref   TEXT NOT NULL,
                 head_commit  TEXT NOT NULL,
                 involved_at  TEXT NOT NULL,
                 todo_id      TEXT,
                 PRIMARY KEY (project, pull_request)
             );
             CREATE TABLE review_owner_approvals (
                 id                 INTEGER PRIMARY KEY,
                 project            TEXT NOT NULL,
                 pull_request       INTEGER NOT NULL,
                 head_commit        TEXT NOT NULL,
                 owner_actor        TEXT NOT NULL,
                 source_kind        TEXT NOT NULL CHECK (source_kind IN ('native_review', 'comment_words', 'carried')),
                 source_ref         TEXT NOT NULL,
                 source_url         TEXT,
                 writers            TEXT NOT NULL,
                 decision_words     TEXT,
                 carried_from_head  TEXT,
                 carried_by_session TEXT,
                 recorded_at        TEXT NOT NULL,
                 UNIQUE (project, pull_request, head_commit)
             );
             CREATE TABLE review_pull_heads (
                 project      TEXT NOT NULL,
                 pull_request INTEGER NOT NULL,
                 head_commit  TEXT NOT NULL,
                 todo_id      TEXT,
                 observed_at  TEXT NOT NULL,
                 PRIMARY KEY (project, pull_request, head_commit)
             );
             CREATE INDEX review_pull_heads_head
                 ON review_pull_heads (project, head_commit);
             CREATE INDEX review_pull_heads_todo
                 ON review_pull_heads (project, todo_id)
                 WHERE todo_id IS NOT NULL;
             CREATE TABLE review_input_cursors (
                 project          TEXT NOT NULL,
                 pull_request     INTEGER NOT NULL,
                 scope_key        TEXT NOT NULL,
                 last_comment_key TEXT NOT NULL,
                 last_comment_at  TEXT NOT NULL,
                 PRIMARY KEY (project, pull_request, scope_key)
             );",
        ),
        Migration::Step(migrate_v54_mcp_issuer_proof),
        Migration::Sql(
            "CREATE TABLE outside_call_counts (
                 hour_utc TEXT NOT NULL,
                 service  TEXT NOT NULL,
                 scope    TEXT NOT NULL,
                 resource TEXT NOT NULL,
                 caller   TEXT NOT NULL,
                 charged  INTEGER NOT NULL CHECK (charged IN (0, 1)),
                 count    INTEGER NOT NULL CHECK (count >= 0),
                 PRIMARY KEY (hour_utc, service, scope, resource, caller, charged)
             );
             CREATE TABLE outside_allowance_marks (
                 service        TEXT NOT NULL,
                 scope          TEXT NOT NULL,
                 resource       TEXT NOT NULL,
                 reset_at       TEXT NOT NULL,
                 limit_total    INTEGER NOT NULL,
                 remaining      INTEGER NOT NULL,
                 trigger_caller TEXT NOT NULL,
                 marked_at      TEXT NOT NULL,
                 notified_at    TEXT,
                 PRIMARY KEY (service, scope, resource, reset_at)
             );
             CREATE TABLE read_heads (
                 project      TEXT NOT NULL,
                 subject_kind TEXT NOT NULL CHECK (subject_kind IN ('candidate', 'canonical', 'dependency', 'proposal')),
                 subject_key  TEXT NOT NULL,
                 head         TEXT NOT NULL,
                 observed_at  TEXT NOT NULL,
                 PRIMARY KEY (project, subject_kind, subject_key)
             );
             CREATE TABLE review_publications (
                 project            TEXT NOT NULL,
                 commit_id          TEXT NOT NULL,
                 destination_kind   TEXT NOT NULL CHECK (destination_kind IN ('status', 'pull_review')),
                 pull_request       INTEGER NOT NULL,
                 verdict            TEXT NOT NULL,
                 name               TEXT NOT NULL,
                 moment             TEXT NOT NULL,
                 status_state       TEXT,
                 status_description TEXT,
                 review_url         TEXT,
                 written_at         TEXT NOT NULL,
                 PRIMARY KEY (project, commit_id, destination_kind, pull_request)
             );
             ALTER TABLE wakeups ADD COLUMN last_sweep_at TEXT;",
        ),
        Migration::StepWithContext(migrate_v56_encrypt_stored_credentials),
        Migration::Step(retire_task_preferences),
        Migration::Step(migrate_v58_hold_needs_human),
        Migration::Step(migrate_v59_task_binding_authorization),
        Migration::Sql("ALTER TABLE conversation_turns ADD COLUMN reply_reference TEXT;"),
        Migration::Step(migrate_v61_release_completed_prior_executor_task_bindings),
        Migration::Sql("ALTER TABLE reflections ADD COLUMN native_issue TEXT;"),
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
    ],
};

/// Version 59: bring pre-change `assignment = 'task'` `session_bindings`
/// evidence forward to the current `task_run` authorization shape
/// (`{"kind":"prior_executor"}`) so domain code knows only the current shape.
fn migrate_v59_task_binding_authorization(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE session_bindings
         SET evidence = json_set(evidence, '$.task_run', json('{\"kind\":\"prior_executor\"}'))
         WHERE json_extract(evidence, '$.assignment') = 'task'
           AND json_extract(evidence, '$.task_run') IS NULL",
        [],
    )?;
    Ok(())
}

/// Version 61: release pre-change `prior_executor` task bindings whose
/// occurrence already carries a matching terminal `task_outcome` stamp.
/// Pre-v59 executions recorded `task_outcome` without setting `released_at` or
/// `completion_sequence` on the `session_bindings` row, so hosts upgraded to
/// v59 retain unreleased `prior_executor` bindings for already-completed
/// occurrences. Genuinely unresolved `prior_executor` bindings (with no
/// matching `task_outcome` stamp) stay untouched.
fn migrate_v61_release_completed_prior_executor_task_bindings(
    tx: &rusqlite::Transaction<'_>,
) -> rusqlite::Result<()> {
    let mut select_bindings = tx.prepare(
        "SELECT rowid, todo_id, json_extract(evidence, '$.occurrence')
         FROM session_bindings
         WHERE json_extract(evidence, '$.assignment') = 'task'
           AND json_extract(evidence, '$.task_run.kind') = 'prior_executor'
           AND (released_at IS NULL OR json_extract(evidence, '$.released_at') IS NULL)
           AND json_extract(evidence, '$.occurrence') IS NOT NULL",
    )?;
    let candidates: Vec<(i64, String, String)> = select_bindings
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    drop(select_bindings);

    if candidates.is_empty() {
        return Ok(());
    }

    let mut select_outcomes = tx.prepare(
        "SELECT sequence, at, json_extract(evidence, '$.occurrence')
         FROM stamps
         WHERE todo_id = ?1
           AND fact = 'task_outcome'
           AND json_extract(evidence, '$.occurrence') IS NOT NULL
         ORDER BY sequence DESC",
    )?;
    let mut update_binding = tx.prepare(
        "UPDATE session_bindings
         SET completion_sequence = COALESCE(completion_sequence, ?1),
             released_at = COALESCE(released_at, ?2),
             evidence = json_set(
                 evidence,
                 '$.completion_sequence', COALESCE(json_extract(evidence, '$.completion_sequence'), ?1),
                 '$.released_at', COALESCE(json_extract(evidence, '$.released_at'), ?2)
             )
         WHERE rowid = ?3",
    )?;

    for (rowid, todo_id, occ_text) in candidates {
        let Ok(binding_occ) = occ_text.parse::<jiff::Timestamp>() else {
            continue;
        };
        let outcomes: Vec<(i64, String, String)> = select_outcomes
            .query_map([&todo_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let matching = outcomes.into_iter().find(|(_, at, stamp_occ)| {
            stamp_occ
                .parse::<jiff::Timestamp>()
                .is_ok_and(|ts| ts == binding_occ)
                && at.parse::<jiff::Timestamp>().is_ok()
        });
        if let Some((sequence, at, _)) = matching {
            update_binding.execute(params![sequence, at, rowid])?;
        }
    }
    Ok(())
}

/// Keep historical selection inputs beside the exact generation they
/// described. SQLite edits only the top-level array, preserving other fields.
fn retire_task_preferences(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE todos RENAME COLUMN agent TO retired_agent;
                      ALTER TABLE todos RENAME COLUMN tier TO retired_tier;",
    )?;
    for table in [
        "runtime_bindings",
        "runtime_generations",
        "procedure_responsibilities",
        "procedure_generations",
        "manual_standing_reservations",
        "connected_conversations",
    ] {
        tx.execute(&format!("UPDATE {table} SET request=json_remove(json_set(request,'$.retired_preferences',json_extract(request,'$.preferences')),'$.preferences')
            WHERE request IS NOT NULL AND json_type(request,'$.preferences')='array'"),[])?;
    }
    Ok(())
}

/// Version 47: the event streams hold delivery bookkeeping, so its six
/// tables go. Refused, naming each count, while retries or parkings are
/// still in progress: the build that wrote them drains them first.
fn drop_delivery_bookkeeping(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    let count = |table: &str| -> rusqlite::Result<u64> {
        tx.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
    };
    let (attempts, parkings) = (count("event_attempts")?, count("event_parking")?);
    if attempts > 0 || parkings > 0 {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),
            Some(format!(
                "{attempts} event retries and {parkings} parkings are still in progress; let the earlier build drain them before this one"
            )),
        ));
    }
    tx.execute_batch(
        "DROP TABLE event_attempts; DROP TABLE event_parking; DROP TABLE handled_events;
         DROP TABLE consumer_cursors; DROP TABLE consumer_outcomes; DROP TABLE consumer_sources;",
    )
}
/// Version 49: retire `/instrukt` issue commands (`inbound_commands`,
/// `reflections.comments_since`, numeric `stamps.source_comment`), backfill
/// canonical `stamps.source_comment_key`, normalize pre-v49 `approval` and
/// `changes_requested` `evidence` JSON rows in place, add
/// `runtime_inputs.dispatch_command_id` + `runtime_inputs_github_mention_id`
/// for idempotent GitHub-mention delivery and handover lookups, and add the
/// single compact `work`-owned `github_mention_cursors` table.
fn migrate_v49_github_mentions(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE stamps ADD COLUMN source_comment_key TEXT;
         UPDATE stamps
            SET source_comment_key = 'issue-comment:' || CAST(source_comment AS TEXT)
          WHERE source_comment IS NOT NULL;",
    )?;
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare(
            "SELECT rowid, evidence FROM stamps WHERE fact IN ('approval', 'changes_requested')",
        )?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    {
        let mut update = tx.prepare("UPDATE stamps SET evidence = ?1 WHERE rowid = ?2")?;
        for (rowid, evidence) in rows {
            let mut value: serde_json::Value = serde_json::from_str(&evidence).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    1,
                    rusqlite::types::Type::Text,
                    Box::new(err),
                )
            })?;
            if let Some(obj) = value.as_object_mut() {
                for key in ["decision_words", "source_comment_url", "writers"] {
                    obj.entry(key).or_insert(serde_json::Value::Null);
                }
            }
            update.execute(rusqlite::params![value.to_string(), rowid])?;
        }
    }
    tx.execute_batch(
        "DROP INDEX IF EXISTS stamps_decision_source;
         ALTER TABLE stamps DROP COLUMN source_comment;
         CREATE UNIQUE INDEX stamps_decision_source_key
            ON stamps (todo_id, source_comment_key)
          WHERE source_comment_key IS NOT NULL;
         DROP TABLE inbound_commands;
         ALTER TABLE reflections DROP COLUMN comments_since;
         ALTER TABLE runtime_inputs ADD COLUMN dispatch_command_id TEXT;
         CREATE INDEX runtime_inputs_dispatch_command
            ON runtime_inputs (runtime, session, dispatch_command_id)
          WHERE dispatch_command_id IS NOT NULL;
         CREATE INDEX runtime_inputs_github_mention_id
            ON runtime_inputs (input_id)
          WHERE kind = 'github_mention';
         CREATE TABLE github_mention_cursors (
             todo_id          TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
             scope_key        TEXT NOT NULL,
             target_number    INTEGER NOT NULL,
             last_comment_key TEXT NOT NULL,
             last_comment_at  TEXT NOT NULL,
             PRIMARY KEY (todo_id, scope_key)
         );",
    )
}

/// Version 50: consolidate review evidence tables into `state/instrukt.db`,
/// drop the retired `review_asks` table, and migrate leadership of any pre-v50
/// mixed `runtime_inputs` delivery group whose leader is a retired
/// `review_ask`/`verdict` row to its earliest surviving member before removing
/// retired rows.
fn consolidate_review_schema(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE review_settlements (
             id         INTEGER PRIMARY KEY,
             project    TEXT NOT NULL,
             commit_id  TEXT NOT NULL,
             standing   TEXT NOT NULL CHECK (standing IN ('stands', 'handed_off', 'set_aside')),
             cause      TEXT,
             changed_at TEXT NOT NULL
         );
         CREATE UNIQUE INDEX review_settlements_stands ON review_settlements (project, commit_id) WHERE standing = 'stands';
         CREATE INDEX review_settlements_commit ON review_settlements (project, commit_id);
         CREATE TABLE review_versions (
             settlement_id     INTEGER NOT NULL REFERENCES review_settlements (id) ON DELETE CASCADE,
             number            INTEGER NOT NULL,
             verdict           TEXT NOT NULL CHECK (verdict IN ('approve', 'needs_work')),
             name              TEXT NOT NULL,
             report            TEXT NOT NULL,
             reviewer          TEXT NOT NULL,
             entered_by        TEXT,
             base              TEXT NOT NULL,
             base_on_canonical INTEGER NOT NULL,
             request           INTEGER,
             unattributed      TEXT NOT NULL,
             moment            TEXT NOT NULL,
             recorded_at       TEXT NOT NULL,
             recorded_on       TEXT NOT NULL,
             PRIMARY KEY (settlement_id, number)
         );
         CREATE INDEX review_versions_name ON review_versions (name);
         CREATE TABLE review_exemptions (
             project       TEXT NOT NULL,
             commit_id     TEXT NOT NULL,
             basis         TEXT NOT NULL,
             declared_by   TEXT,
             names_session INTEGER NOT NULL,
             recorded_at   TEXT NOT NULL,
             recorded_on   TEXT NOT NULL,
             PRIMARY KEY (project, commit_id)
         );
         CREATE TABLE review_derived_approvals (
             project      TEXT NOT NULL,
             candidate    TEXT NOT NULL,
             canonical    TEXT NOT NULL,
             coverage     TEXT NOT NULL,
             name         TEXT NOT NULL,
             moment       TEXT NOT NULL,
             recorded_at  TEXT NOT NULL,
             withdrawn_at TEXT,
             uncovered    TEXT,
             imported     INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (project, candidate)
         );
         CREATE INDEX events_name_project ON events (name, project);
         DROP TABLE review_asks;",
    )?;

    struct RetiredLeader {
        runtime: String,
        session: String,
        input_id: String,
        selected_content: Option<String>,
        waiting: i64,
        retry_blocked: i64,
        accepted_at: Option<String>,
        evidence_source: Option<String>,
        evidence_at: Option<String>,
        entered_run: Option<String>,
        replayed_run: Option<String>,
        watch_run: i64,
    }

    let leaders: Vec<RetiredLeader> = {
        let mut stmt = tx.prepare(
            "SELECT runtime, session, input_id, selected_content, waiting, retry_blocked,
                    accepted_at, evidence_source, evidence_at, entered_run, replayed_run, watch_run
             FROM runtime_inputs
             WHERE kind IN ('review_ask', 'verdict')
               AND group_id = input_id",
        )?;
        stmt.query_map([], |row| {
            Ok(RetiredLeader {
                runtime: row.get(0)?,
                session: row.get(1)?,
                input_id: row.get(2)?,
                selected_content: row.get(3)?,
                waiting: row.get(4)?,
                retry_blocked: row.get(5)?,
                accepted_at: row.get(6)?,
                evidence_source: row.get(7)?,
                evidence_at: row.get(8)?,
                entered_run: row.get(9)?,
                replayed_run: row.get(10)?,
                watch_run: row.get(11)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };

    for leader in leaders {
        let survivor: Option<String> = tx
            .query_row(
                "SELECT input_id
                 FROM runtime_inputs
                 WHERE runtime = ?1
                   AND session = ?2
                   AND group_id = ?3
                   AND kind NOT IN ('review_ask', 'verdict')
                 ORDER BY rowid
                 LIMIT 1",
                params![leader.runtime, leader.session, leader.input_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(survivor_id) = survivor {
            // Release the unique waiting slot on the retiring leader before
            // transferring it to the promoted survivor.
            tx.execute(
                "UPDATE runtime_inputs
                 SET waiting = 0
                 WHERE runtime = ?1 AND session = ?2 AND input_id = ?3",
                params![leader.runtime, leader.session, leader.input_id],
            )?;
            tx.execute(
                "UPDATE runtime_inputs
                 SET selected_content = COALESCE(?4, selected_content),
                     waiting = MAX(waiting, ?5),
                     retry_blocked = MAX(retry_blocked, ?6),
                     accepted_at = COALESCE(accepted_at, ?7),
                     evidence_source = COALESCE(evidence_source, ?8),
                     evidence_at = COALESCE(evidence_at, ?9),
                     entered_run = COALESCE(entered_run, ?10),
                     replayed_run = COALESCE(replayed_run, ?11),
                     watch_run = MAX(watch_run, ?12)
                 WHERE runtime = ?1 AND session = ?2 AND input_id = ?3",
                params![
                    leader.runtime,
                    leader.session,
                    survivor_id,
                    leader.selected_content,
                    leader.waiting,
                    leader.retry_blocked,
                    leader.accepted_at,
                    leader.evidence_source,
                    leader.evidence_at,
                    leader.entered_run,
                    leader.replayed_run,
                    leader.watch_run,
                ],
            )?;
            tx.execute(
                "UPDATE runtime_inputs
                 SET group_id = ?4
                 WHERE runtime = ?1
                   AND session = ?2
                   AND group_id = ?3
                   AND kind NOT IN ('review_ask', 'verdict')",
                params![leader.runtime, leader.session, leader.input_id, survivor_id],
            )?;
        }
    }

    tx.execute(
        "DELETE FROM runtime_inputs WHERE kind IN ('review_ask', 'verdict')",
        [],
    )?;

    // Defensive hygiene sweep: any surviving active row whose group leader no
    // longer exists resets to pending so it is never stranded.
    tx.execute(
        "UPDATE runtime_inputs
         SET state = 'pending',
             group_id = NULL,
             waiting = 0,
             selected_content = NULL,
             retry_blocked = 0
         WHERE state IN ('selected', 'accepted')
           AND group_id IS NOT NULL
           AND NOT EXISTS (
               SELECT 1
               FROM runtime_inputs AS leader
               WHERE leader.runtime = runtime_inputs.runtime
                 AND leader.session = runtime_inputs.session
                 AND leader.input_id = runtime_inputs.group_id
           )",
        [],
    )?;

    Ok(())
}

/// Version 51: retire the bespoke SQLite inbound conversation queue, relay,
/// refusal/outage ledgers, context receipts, and read-back seed tables in
/// favor of `INSTRUKT_CONVERSATIONS` on local NATS JetStream, keeping only
/// `connected_conversations` (with `turns_pruned`), `conversation_turns`,
/// `connector_watermarks`, and `connector_states`.
fn migrate_v51_company_inbound_nats(
    tx: &rusqlite::Transaction<'_>,
    ctx: &StateMigrationContext<'_>,
) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE connected_conversations ADD COLUMN turns_pruned INTEGER NOT NULL DEFAULT 0;
         CREATE TABLE conversation_turns (
             company             TEXT NOT NULL,
             connector           TEXT NOT NULL,
             conversation        TEXT NOT NULL,
             message             TEXT NOT NULL,
             dispatch_command_id TEXT,
             attempt_status      TEXT NOT NULL CHECK (attempt_status IN ('dispatched', 'retry_pending', 'settled')),
             retry_count         INTEGER NOT NULL DEFAULT 0,
             boundary            TEXT,
             packet_ref          TEXT,
             sender              TEXT,
             sender_name         TEXT,
             sender_email        TEXT,
             sender_is_admin     INTEGER NOT NULL DEFAULT 0,
             is_direct           INTEGER NOT NULL DEFAULT 0,
             observed_run_id     TEXT,
             replied_at          TEXT,
             provider_post_id    TEXT,
             settled_at          TEXT,
             failure             TEXT,
             updated_at          TEXT NOT NULL,
             PRIMARY KEY (company, connector, conversation, message)
         );
         CREATE INDEX conversation_turns_dispatch
             ON conversation_turns (company, connector, dispatch_command_id)
             WHERE dispatch_command_id IS NOT NULL;
         CREATE INDEX conversation_turns_settled
             ON conversation_turns (settled_at)
             WHERE settled_at IS NOT NULL;
         CREATE TABLE connector_watermarks (
             company      TEXT NOT NULL,
             connector    TEXT NOT NULL,
             watermark_us INTEGER,
             failure      TEXT,
             updated_at   TEXT NOT NULL,
             PRIMARY KEY (company, connector)
         );",
    )?;

    struct LegacyDispatchedRow {
        company: String,
        connector: String,
        conversation: String,
        message: String,
        dispatch_command_id: Option<String>,
        state: String,
        failed_turns: i64,
        boundary: Option<String>,
        content: Option<String>,
        sender: Option<String>,
        sender_name: Option<String>,
        sender_email: Option<String>,
        sender_is_admin: i64,
        is_direct: i64,
        observed_run_id: Option<String>,
        turn: Option<String>,
        turn_ended_at: Option<String>,
        attempted_at: Option<String>,
        arrived_at: String,
        failure: Option<String>,
    }

    let dispatched_rows: Vec<LegacyDispatchedRow> = {
        let mut stmt = tx.prepare(
            "SELECT company, connector, conversation, message, dispatch_command_id, state,
                    failed_turns, boundary, content, sender, sender_name, sender_email,
                    sender_is_admin, is_direct, observed_run_id, turn, turn_ended_at,
                    attempted_at, arrived_at, failure
             FROM conversation_messages
             WHERE state IN ('sent', 'answered', 'failed')
               AND (dispatch_command_id IS NOT NULL OR boundary IS NOT NULL)",
        )?;
        stmt.query_map([], |row| {
            Ok(LegacyDispatchedRow {
                company: row.get(0)?,
                connector: row.get(1)?,
                conversation: row.get(2)?,
                message: row.get(3)?,
                dispatch_command_id: row.get(4)?,
                state: row.get(5)?,
                failed_turns: row.get(6)?,
                boundary: row.get(7)?,
                content: row.get(8)?,
                sender: row.get(9)?,
                sender_name: row.get(10)?,
                sender_email: row.get(11)?,
                sender_is_admin: row.get(12)?,
                is_direct: row.get(13)?,
                observed_run_id: row.get(14)?,
                turn: row.get(15)?,
                turn_ended_at: row.get(16)?,
                attempted_at: row.get(17)?,
                arrived_at: row.get(18)?,
                failure: row.get(19)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };

    {
        let mut find_answer = tx.prepare(
            "SELECT posted_at, provider_post_id
             FROM conversation_answers
             WHERE company = ?1
               AND connector = ?2
               AND conversation = ?3
               AND posted_at IS NOT NULL
               AND (source_message = ?4 OR (source_message IS NULL AND ?5 IS NOT NULL AND turn = ?5))
             ORDER BY posted_at DESC, piece DESC
             LIMIT 1",
        )?;
        let mut insert_turn = tx.prepare(
            "INSERT INTO conversation_turns (
                 company, connector, conversation, message, dispatch_command_id,
                 attempt_status, retry_count, boundary, packet_ref,
                 sender, sender_name, sender_email, sender_is_admin, is_direct,
                 observed_run_id, replied_at, provider_post_id, settled_at,
                 failure, updated_at
             ) VALUES (
                 ?1, ?2, ?3, ?4, ?5,
                 ?6, ?7, ?8, ?9,
                 ?10, ?11, ?12, ?13, ?14,
                 ?15, ?16, ?17, ?18,
                 ?19, ?20
             )",
        )?;
        for row in dispatched_rows {
            let answer: Option<(String, Option<String>)> = find_answer
                .query_row(
                    params![
                        row.company,
                        row.connector,
                        row.conversation,
                        row.message,
                        row.turn,
                    ],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (replied_at, provider_post_id) = match answer {
                Some((posted_at, post_id)) => (Some(posted_at), post_id),
                None => (None, None),
            };
            let attempt_status = match row.state.as_str() {
                "answered" => "settled",
                "failed" => "retry_pending",
                _ => "dispatched",
            };
            let packet_ref = match (
                row.content.as_deref(),
                row.boundary.as_deref(),
                ctx.packet_ref,
            ) {
                (Some(content), Some(boundary), Some(compute)) => compute(content, boundary),
                _ => None,
            };
            let updated_at = row
                .turn_ended_at
                .or_else(|| replied_at.clone())
                .or(row.attempted_at)
                .unwrap_or(row.arrived_at);
            let settled_at = (attempt_status == "settled").then(|| updated_at.clone());
            insert_turn.execute(params![
                row.company,
                row.connector,
                row.conversation,
                row.message,
                row.dispatch_command_id,
                attempt_status,
                row.failed_turns,
                row.boundary,
                packet_ref,
                row.sender,
                row.sender_name,
                row.sender_email,
                row.sender_is_admin,
                row.is_direct,
                row.observed_run_id,
                replied_at,
                provider_post_id,
                settled_at,
                row.failure,
                updated_at,
            ])?;
        }
    }

    let mut connectors: BTreeSet<(String, String)> = BTreeSet::new();
    for query in [
        "SELECT DISTINCT company, connector FROM conversation_messages",
        "SELECT DISTINCT company, connector FROM connector_read_back_seed",
    ] {
        let mut stmt = tx.prepare(query)?;
        let pairs = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        connectors.extend(pairs);
    }
    connectors.extend(ctx.legacy_read_back_watermarks.keys().cloned());

    let now = jiff::Timestamp::now().to_string();
    for (company, connector) in connectors {
        let min_unsettled: Option<i64> = tx.query_row(
            "SELECT MIN(written_us)
             FROM conversation_messages
             WHERE company = ?1
               AND connector = ?2
               AND state IN ('received', 'pending', 'sent', 'failed')
               AND superseded_at IS NULL
               AND send_unknown_at IS NULL",
            params![company, connector],
            |row| row.get(0),
        )?;
        let watermark = if let Some(unsettled_us) = min_unsettled {
            Some(unsettled_us)
        } else {
            let max_settled: Option<i64> = tx.query_row(
                "SELECT MAX(written_us)
                 FROM conversation_messages
                 WHERE company = ?1
                   AND connector = ?2",
                params![company, connector],
                |row| row.get(0),
            )?;
            let first_seen: Option<i64> = tx
                .query_row(
                    "SELECT first_seen
                     FROM connector_read_back_seed
                     WHERE company = ?1
                       AND connector = ?2",
                    params![company, connector],
                    |row| row.get(0),
                )
                .optional()?;
            let retained_until = ctx
                .legacy_read_back_watermarks
                .get(&(company.clone(), connector.clone()))
                .copied();
            if max_settled.is_some() || first_seen.is_some() || retained_until.is_some() {
                Some(
                    max_settled
                        .unwrap_or(0)
                        .max(first_seen.unwrap_or(0))
                        .max(retained_until.unwrap_or(0)),
                )
            } else {
                None
            }
        };
        if let Some(watermark_us) = watermark {
            tx.execute(
                "INSERT INTO connector_watermarks (company, connector, watermark_us, failure, updated_at)
                 VALUES (?1, ?2, ?3, NULL, ?4)",
                params![company, connector, watermark_us, now],
            )?;
        }
    }

    tx.execute_batch(
        "DROP TABLE conversation_messages;
         DROP TABLE conversation_context_receipts;
         DROP TABLE conversation_answers;
         DROP TABLE conversation_refusals;
         DROP TABLE conversation_missed_identities;
         DROP TABLE connector_read_back_seed;
         DROP TABLE conversation_relay;",
    )
}

/// Version 52: normalize pre-v52 `approval` stamp `evidence` JSON rows in place
/// with `"source_action": null` for strict `StampFact::Approval` deserialization,
/// and add `reflections.sign_off_reflected` bookkeeping for mid-flight
/// `workflow.irreversible_sign_off` issue synchronization.
fn migrate_v52_approval_source_action(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    let rows: Vec<(i64, String)> = {
        let mut stmt = tx.prepare("SELECT rowid, evidence FROM stamps WHERE fact = 'approval'")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    {
        let mut update = tx.prepare("UPDATE stamps SET evidence = ?1 WHERE rowid = ?2")?;
        for (rowid, evidence) in rows {
            let mut value: serde_json::Value = serde_json::from_str(&evidence).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    1,
                    rusqlite::types::Type::Text,
                    Box::new(err),
                )
            })?;
            if let Some(obj) = value.as_object_mut() {
                obj.entry("source_action")
                    .or_insert(serde_json::Value::Null);
            }
            update.execute(params![value.to_string(), rowid])?;
        }
    }
    tx.execute_batch(
        "ALTER TABLE reflections ADD COLUMN sign_off_reflected INTEGER NOT NULL DEFAULT 0;",
    )
}

/// Version 54: add `mcp_registrations.signed_return` (dynamic registration
/// grant bookkeeping) and the four pinned issuer-proof columns on
/// `mcp_sign_ins`, closing any pre-migration `open` or `exchanging` sign-in
/// rows as `expired` because their issuer proof cannot be reconstructed.
fn migrate_v54_mcp_issuer_proof(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE mcp_registrations ADD COLUMN signed_return INTEGER CHECK (signed_return IN (0, 1));
         ALTER TABLE mcp_sign_ins ADD COLUMN issuer_proof TEXT CHECK (issuer_proof IN ('named_return', 'accepted', 'signed_return'));
         ALTER TABLE mcp_sign_ins ADD COLUMN issuer TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN key_set TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN id_token_algorithms TEXT;",
    )?;
    let now = jiff::Timestamp::now().to_string();
    tx.execute(
        "UPDATE mcp_sign_ins
         SET state = 'expired',
             closed_at = COALESCE(closed_at, ?1),
             code_verifier = NULL,
             nonce = NULL,
             link = NULL
         WHERE state IN ('open', 'exchanging')",
        params![now],
    )?;
    Ok(())
}
/// Version 56: encrypt stored MCP credentials (`mcp_logins.{access_token,refresh_token}`,
/// `mcp_registrations.client_secret`, and `mcp_sign_ins.code_verifier`) in place
/// under machine-local `INSTRUKT_STATE_KEY`. Databases with zero credential rows
/// advance without requiring a key; existing valid `enc:v1:` envelopes (such as
/// from a restored encrypted pre-v56 backup) are authenticated and preserved
/// without double-encryption; foreign-key or tampered envelopes fail closed.
fn migrate_v56_encrypt_stored_credentials(
    tx: &rusqlite::Transaction<'_>,
    ctx: &StateMigrationContext<'_>,
) -> rusqlite::Result<()> {
    let path_owned = tx.path().map(std::path::PathBuf::from);
    let path = path_owned
        .as_deref()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("state/instrukt.db"));
    let to_sqlite = |err: super::StateDbError| match err {
        super::StateDbError::Sqlite { source, .. } => source,
        other => rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),
            Some(other.to_string()),
        ),
    };
    let inventory = super::_crypto::inspect_stored_credentials(tx, path).map_err(to_sqlite)?;
    if !inventory.has_any() {
        return Ok(());
    }
    let Some(key) = ctx.state_key else {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ABORT),
            Some(format!(
                "migrating stored credentials to schema version 56 requires {} in machine-local secrets.env",
                super::_crypto::STATE_KEY_SECRET
            )),
        ));
    };
    super::_crypto::encrypt_stored_credentials_in_tx(tx, path, key).map_err(to_sqlite)?;
    Ok(())
}

/// Version 58: add `needs_human`, `needs_human_by`, and `needs_human_at` to
/// `holds` as `NOT NULL` columns with no schema default, carrying over every
/// existing row (current and released) as waiting on a person stated by
/// `set_by` at `set_at` while preserving exact `rowid` order.
fn migrate_v58_hold_needs_human(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE holds_v58 (
             todo_id        TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE,
             source         TEXT NOT NULL,
             reason         TEXT NOT NULL,
             needs_human    INTEGER NOT NULL CHECK (needs_human IN (0, 1)),
             needs_human_by TEXT NOT NULL,
             needs_human_at TEXT NOT NULL,
             set_by         TEXT NOT NULL,
             set_at         TEXT NOT NULL,
             released_at    TEXT,
             released_by    TEXT
         );
         INSERT INTO holds_v58 (
             rowid, todo_id, source, reason,
             needs_human, needs_human_by, needs_human_at,
             set_by, set_at, released_at, released_by
         )
         SELECT rowid, todo_id, source, reason,
                1, set_by, set_at,
                set_by, set_at, released_at, released_by
         FROM holds
         ORDER BY rowid;
         DROP TABLE holds;
         ALTER TABLE holds_v58 RENAME TO holds;
         CREATE UNIQUE INDEX holds_current ON holds (todo_id) WHERE released_at IS NULL;
         CREATE INDEX holds_todo ON holds (todo_id);",
    )
}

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
