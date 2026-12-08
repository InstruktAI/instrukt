//! Schema v1 of the activity store `state/activity.db`
//! (`project/instrukt/spec/domain/work`, `project/instrukt/adr/0007-separate-activity-store-for-evaluation-evidence`).

use instrukt_core::state_db::Schema;

/// Version 1 baseline schema for `state/activity.db`.
const V1: &str = r#"
CREATE TABLE governed_actions (
    id               INTEGER PRIMARY KEY,
    occurred_at      TEXT NOT NULL,
    machine_id       TEXT NOT NULL,
    session_id       TEXT,
    role             TEXT,
    human_involved   INTEGER,
    scope_kind       TEXT,
    scope_slug       TEXT,
    eval_fingerprint TEXT,
    action           TEXT NOT NULL,
    subject          TEXT,
    outcome          TEXT NOT NULL,
    code             TEXT,
    result_ref       TEXT
);
CREATE INDEX governed_actions_session ON governed_actions (session_id);
CREATE INDEX governed_actions_window_scope ON governed_actions (eval_fingerprint, scope_kind, scope_slug);
CREATE INDEX governed_actions_action_outcome ON governed_actions (action, outcome);
CREATE INDEX governed_actions_scope_time ON governed_actions (scope_kind, scope_slug, occurred_at);

CREATE TABLE session_attributions (
    session_id       TEXT PRIMARY KEY,
    attributed_at    TEXT NOT NULL,
    role             TEXT NOT NULL,
    provider         TEXT,
    model            TEXT,
    model_version    TEXT,
    scope_kind       TEXT,
    scope_slug       TEXT,
    eval_fingerprint TEXT
);
CREATE INDEX session_attributions_window_model ON session_attributions (eval_fingerprint, model);

CREATE TABLE captured_sessions (
    session_id    TEXT PRIMARY KEY,
    source        TEXT NOT NULL,
    incarnation   TEXT NOT NULL,
    scope_kind    TEXT,
    scope_slug    TEXT,
    provider      TEXT,
    model         TEXT,
    model_version TEXT,
    updated_at    TEXT NOT NULL
);

CREATE TABLE runtime_acts (
    id             INTEGER PRIMARY KEY,
    session_id     TEXT NOT NULL,
    native_item_id TEXT NOT NULL,
    kind           TEXT NOT NULL,
    target         TEXT,
    status         TEXT NOT NULL,
    exit_code      INTEGER,
    occurred_at    TEXT NOT NULL,
    UNIQUE(session_id, native_item_id)
);
CREATE INDEX runtime_acts_session_time ON runtime_acts (session_id, occurred_at);
CREATE INDEX runtime_acts_kind_target ON runtime_acts (kind, target);

CREATE TABLE capture_positions (
    source      TEXT NOT NULL,
    incarnation TEXT NOT NULL,
    position    TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    PRIMARY KEY(source, incarnation)
);

CREATE TABLE examined_revisions (
    home               TEXT NOT NULL,
    source             TEXT NOT NULL,
    incarnation        TEXT NOT NULL,
    session_id         TEXT NOT NULL,
    execution_revision TEXT NOT NULL,
    facts              TEXT NOT NULL,
    examined_at        TEXT NOT NULL,
    PRIMARY KEY(home, source, incarnation, session_id)
);
"#;

pub(super) const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(1),
    create: V1,
    migrations: &[],
};
