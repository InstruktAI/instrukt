//! Integration test verifying that the public installation upgrade boundary
//! detects, backs up, and migrates module-owned SQLite stores under each
//! store's own lock (`project/instrukt/spec/feature/runner/module-installation`).

use std::error::Error;
use std::path::Path;
use std::time::Duration;

use instrukt_core::config::{BoardRef, Env};
use instrukt_core::fsx;
use instrukt_core::github::AppError;
use instrukt_core::home::Home;
use instrukt_core::interfaces::{AutomaticReviewReadiness, ProposalReadiness, ReviewReadiness};
use instrukt_core::state_db::rusqlite::{OpenFlags, params};
use instrukt_core::state_db::{self, Migration, Schema, Store, StoreError, StoreLock};
use instrukt_runner::install::{Scheduler, SchedulerLocations, WakeUp};
use instrukt_runner::installation::{
    InstallScope, InstallationError, MigrationError, MigrationSources, Request, converge, upgrade,
};
use instrukt_runner::interfaces::GitHubReadiness;
use instrukt_runtime::RuntimeRegistry;
use jiff::Timestamp;

#[derive(Default)]
struct Fixture {
    env: Env,
    runtimes: RuntimeRegistry,
    meter: instrukt_outside::CallMeter,
}

impl Fixture {
    fn request<'a>(&'a self, home: &'a Home) -> Result<Request<'a>, Box<dyn Error>> {
        Ok(Request {
            home,
            cwd: home.machine_user_home(),
            env: &self.env,
            runtimes: &self.runtimes,
            scheduler: Scheduler::Crontab,
            wake: WakeUp {
                home,
                locations: SchedulerLocations::resolve(home, &self.env)?,
                executable: Path::new("/usr/bin/true"),
                path_env: "",
            },
            check: false,
            scope: InstallScope::All,
            github: &UnusedGitHub,
            now: "2026-12-08T08:00:00Z".parse()?,
            company: None,
            migrations: MigrationSources::default(),
            migrated: false,
            defer_runner_restart: false,
            meter: &self.meter,
            release_docs: None,
        })
    }
}

struct UnusedGitHub;

impl AutomaticReviewReadiness for UnusedGitHub {
    fn review_readiness(&self, _repository: &str, _now: Timestamp) -> ReviewReadiness {
        ReviewReadiness::Unmet("unused".into())
    }
}

impl ProposalReadiness for UnusedGitHub {
    fn proposal_readiness(&self, _repository: &str, _now: Timestamp) -> ReviewReadiness {
        ReviewReadiness::Unmet("unused".into())
    }
}

impl GitHubReadiness for UnusedGitHub {
    fn reflection_ready(
        &self,
        _repository: &str,
        _board: Option<&BoardRef>,
        _now: Timestamp,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn upgrade_boundary_detects_and_migrates_module_stores_under_their_lock()
-> Result<(), Box<dyn Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.state_dir())?;
    fsx::create_dir_all(home.locks_dir())?;

    let module_db = home.state_dir().join("synthetic-module.db");
    let module_lock = home.state_dir().join("synthetic-module.lock");
    {
        let conn = fsx::open_database(
            &module_db,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )?;
        conn.execute_batch(
            "CREATE TABLE items (id INTEGER PRIMARY KEY); PRAGMA user_version = 1;",
        )?;
    }
    let module_store = Store {
        name: "the synthetic module store",
        file: module_db.clone(),
        lock: StoreLock::Exclusive(module_lock.clone(), Duration::from_secs(5)),
        schema: Schema {
            baseline: Schema::baseline(1),
            create: "CREATE TABLE items (id INTEGER PRIMARY KEY);",
            migrations: &[Migration::Sql(
                "CREATE TABLE items_v2 (id INTEGER PRIMARY KEY);",
            )],
        },
    };

    let fixture = Fixture::default();
    let mut req = fixture.request(&home)?;
    req.migrations.stores.push(module_store.clone());
    let upgraded = upgrade(&req)?;
    assert!(upgraded.migrated);
    assert!(module_lock.exists(), "migration must acquire store's lock");
    assert_eq!(module_store.stored_schema()?, Some(2));

    // A second call after migration reports nothing left to migrate.
    let rerun = upgrade(&req)?;
    assert!(!rerun.migrated);
    Ok(())
}

fn seed_pre_v56_state_db(path: &Path, access_token: &str) -> Result<(), Box<dyn Error>> {
    fsx::create_dir_all(path.parent().ok_or("missing fixture parent")?)?;
    let conn = fsx::open_database(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    conn.execute_batch(include_str!(
        "../../instrukt-core/src/state_db/schema-v62.sql"
    ))?;
    conn.execute(
        "INSERT INTO mcp_logins (company, person, server, resource, subject, return_id, access_token, expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until)
         VALUES ('acme', 'alice@example.com', 'drive', 'https://drive.example/mcp', 'sub:alice', 'ret-u', ?1, NULL, 1, NULL, 'openid', '2026-12-01T00:00:00Z', NULL, NULL)",
        params![access_token],
    )?;
    conn.pragma_update(None, "user_version", 55)?;
    Ok(())
}

#[test]
fn check_preserves_earlier_copies_and_encrypted_earlier_copy_requires_the_existing_key()
-> Result<(), Box<dyn Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let fixture = Fixture::default();
    let mut request = fixture.request(&home)?;
    request.check = true;
    request.scope = InstallScope::History;
    let baseline = converge(&request)?.findings;
    let earlier_db = home
        .root()
        .join("backups/pre-migrate-20261201T000000Z/state/instrukt.db");
    seed_pre_v56_state_db(&earlier_db, "plain-earlier-token")?;
    let before = std::fs::read(&earlier_db)?;
    let checked = converge(&request)?;
    // Scheduler findings depend on the host. Only the copy adds a finding.
    let added = checked
        .findings
        .strip_suffix(baseline.as_slice())
        .ok_or("unrelated findings changed")?;
    insta::assert_snapshot!(added.join("\n").replace(&*earlier_db.to_string_lossy(), "[COPY]"),
        @"pre-migration backup ([COPY]): holds plaintext stored credentials from a pre-schema-56 release; run `instrukt install` to encrypt them in place");
    assert!(!home.secrets_file().exists());
    assert_eq!(std::fs::read(&earlier_db)?, before);

    let outside = dir.path().join("outside.db");
    fsx::rename(&earlier_db, &outside)?;
    fsx::symlink(&outside, &earlier_db)?;
    assert!(
        matches!(converge(&request), Err(InstallationError::Migration(error))
        if matches!(*error, MigrationError::Store(StoreError::Symlink { .. })))
    );
    fsx::remove_file(&earlier_db)?;
    fsx::remove_dir_all(home.root().join("backups"))?;

    // An earlier backup copy holding both an existing envelope and a plaintext
    // credential must fail closed without creating a replacement key.
    let key = state_db::StateCredentialKey::try_from_hex(&hex::encode([0x77; 32]))?;
    let enc_access = key.encrypt(
        state_db::CredentialAad::McpLoginAccessToken {
            company: "acme",
            person: "alice@example.com",
            server: "drive",
        },
        "restored-token",
    )?;
    seed_pre_v56_state_db(&earlier_db, &enc_access)?;
    {
        let conn = fsx::open_database(&earlier_db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.execute(
            "INSERT INTO mcp_logins (company, person, server, resource, subject, return_id, access_token, expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until)
             VALUES ('acme', 'bob@example.com', 'drive', 'https://drive.example/mcp', 'sub:bob', 'ret-u2', 'plain-bob-token', NULL, 1, NULL, 'openid', '2026-12-01T00:00:00Z', NULL, NULL)",
            [],
        )?;
    }
    request.check = false;
    assert!(
        matches!(upgrade(&request), Err(InstallationError::Migration(error))
        if matches!(*error, MigrationError::State(state_db::StateDbError::Invalid { .. })))
    );
    assert!(!home.secrets_file().exists());
    Ok(())
}

/// Seeds a schema v67 `state/instrukt.db` holding the legacy `jailed_*` tables
/// (optionally populated with rows) so v67 → v68 upgrade-boundary behavior can
/// be verified end-to-end.
fn seed_v67_state_db(home: &Home, with_rows: bool) -> Result<(), Box<dyn Error>> {
    // Open at current schema first, drop post-v67 tables, recreate the legacy
    // v67 tables, and rewind `user_version = 67`.
    drop(state_db::StateDb::open(home)?);
    let conn = fsx::open_database(home.state_db_file(), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch(
        "DROP TABLE IF EXISTS website_chat_messages;
         DROP TABLE IF EXISTS website_chat_conversations;
         CREATE TABLE jailed_conversations (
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
         );",
    )?;
    if with_rows {
        conn.execute(
            "INSERT INTO jailed_conversations
                 (id, company, procedure_id, principal_kind, principal_id, verified_email, status, created_at, updated_at)
             VALUES ('jconv_v67', 'acme', 'project/company-acme/procedure/help-desk', 'customer', 'cust-1', 'alice@example.com', 'active', '2026-12-20T10:00:00Z', '2026-12-20T10:05:00Z')",
            [],
        )?;
        conn.execute(
            "INSERT INTO jailed_turns
                 (id, conversation_id, ordinal, request_id, verified_email, input_text, reply_text, provider, model, status, error_summary, created_at, completed_at)
             VALUES ('jturn_v67', 'jconv_v67', 1, 'req-v67', 'alice@example.com', 'Where is my order?', 'Shipped yesterday.', 'openrouter', 'google/gemini-2.5-flash', 'completed', NULL, '2026-12-20T10:00:00Z', '2026-12-20T10:05:00Z')",
            [],
        )?;
        conn.execute(
            "INSERT INTO jailed_steps
                 (id, conversation_id, turn_id, attempt, ordinal, company, procedure_id, verified_email, provider, model, tool_kind, tool_target, arguments_json, decision, outcome, result_text, created_at, completed_at)
             VALUES (42, 'jconv_v67', 'jturn_v67', 1, 1, 'acme', 'project/company-acme/procedure/help-desk', 'alice@example.com', 'openrouter', 'google/gemini-2.5-flash', 'docs', 'get', '{}', 'allowed', 'succeeded', 'ok', '2026-12-20T10:01:00Z', '2026-12-20T10:01:01Z')",
            [],
        )?;
        conn.execute(
            "INSERT INTO jailed_failure_episodes
                 (company, slot_key, kind, generation, state, provider, summary, opened_at, closed_at, updated_at)
             VALUES ('acme', 'openrouter:or_key', 'auth_failure', 1, 'open', 'openrouter', 'auth failed', '2026-12-20T10:00:00Z', NULL, '2026-12-20T10:00:00Z')",
            [],
        )?;
    }
    conn.pragma_update(None, "user_version", 67)?;
    Ok(())
}

#[test]
fn upgrade_boundary_migrates_v67_jailed_rows_to_helpdesk_db_and_drops_legacy_tables()
-> Result<(), Box<dyn Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.state_dir())?;
    fsx::create_dir_all(home.locks_dir())?;
    seed_v67_state_db(&home, true)?;

    // Before upgrade, helpdesk operations refuse while state/instrukt.db is pending v68.
    let runtime = instrukt_runner::jailed::JailedRuntime::new(home.clone(), Env::default());
    let company = instrukt_core::ids::ProjectSlug::parse("acme")?;
    let err = runtime
        .export_by_email(&company, "alice@example.com")
        .expect_err("helpdesk export must refuse while state/instrukt.db is behind v68");
    assert!(
        err.to_string().contains("instrukt install"),
        "expected instrukt install door, got: {err}"
    );

    let fixture = Fixture::default();
    let req = fixture.request(&home)?;
    let upgraded = upgrade(&req)?;
    assert!(upgraded.migrated);
    assert!(
        home.helpdesk_db_file().exists(),
        "state/helpdesk.db must be created when v67 rows exist"
    );
    assert_eq!(
        Store::state(&home).stored_schema()?,
        Some(instrukt_core::state_db::schema_version())
    );
    assert_eq!(
        instrukt_runner::jailed::helpdesk_store(&home).stored_schema()?,
        Some(1)
    );

    // Pre-migration backup was written before migration.
    let backups_dir = home.root().join("backups");
    let backup_entries: Vec<_> = std::fs::read_dir(&backups_dir)?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("pre-migrate-"))
        .collect();
    assert_eq!(backup_entries.len(), 1);
    assert!(backup_entries[0].path().join("state/instrukt.db").is_file());

    // Legacy tables dropped from state/instrukt.db; jailed_failure_episodes kept intact.
    let state_conn = fsx::open_database(home.state_db_file(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    for dropped in ["jailed_conversations", "jailed_turns", "jailed_steps"] {
        let exists: bool = state_conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            params![dropped],
            |r| r.get(0),
        )?;
        assert!(!exists, "{dropped} must be dropped in v68");
    }
    let episode_count: i64 =
        state_conn.query_row("SELECT COUNT(*) FROM jailed_failure_episodes", [], |r| {
            r.get(0)
        })?;
    assert_eq!(episode_count, 1);
    let freelist_count: i64 =
        state_conn.pragma_query_value(None, "freelist_count", |r| r.get(0))?;
    assert_eq!(
        freelist_count, 0,
        "v68 migration must vacuum dropped jailed rows out of state/instrukt.db freelist"
    );
    drop(state_conn);

    // No migrated visitor personal data may linger in state/instrukt.db or its WAL.
    let mut state_bytes = std::fs::read(home.state_db_file())?;
    let state_wal = home.state_db_file().with_extension("db-wal");
    if state_wal.exists() {
        state_bytes.extend(std::fs::read(&state_wal)?);
    }
    for sentinel in [
        b"alice@example.com".as_slice(),
        b"Where is my order?".as_slice(),
        b"Shipped yesterday.".as_slice(),
    ] {
        assert!(
            !state_bytes.windows(sentinel.len()).any(|w| w == sentinel),
            "dropped visitor data {:?} must not linger in state/instrukt.db or its WAL",
            String::from_utf8_lossy(sentinel)
        );
    }

    // Migrated rows are readable via JailedRuntime on state/helpdesk.db with exact PKs preserved.
    let exported = runtime.export_by_email(&company, "alice@example.com")?;
    assert_eq!(exported.conversations.len(), 1);
    assert_eq!(exported.conversations[0].id, "jconv_v67");
    assert_eq!(exported.turns.len(), 1);
    assert_eq!(exported.turns[0].id, "jturn_v67");
    assert_eq!(exported.steps.len(), 1);
    assert_eq!(exported.steps[0].id, 42);

    // Re-running upgrade is an idempotent no-op.
    assert!(!upgrade(&req)?.migrated);
    Ok(())
}

#[test]
fn upgrade_boundary_v67_to_v68_with_zero_jailed_rows_leaves_helpdesk_db_uncreated()
-> Result<(), Box<dyn Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.state_dir())?;
    fsx::create_dir_all(home.locks_dir())?;
    seed_v67_state_db(&home, false)?;

    let fixture = Fixture::default();
    let req = fixture.request(&home)?;
    let upgraded = upgrade(&req)?;
    assert!(upgraded.migrated);
    assert_eq!(
        Store::state(&home).stored_schema()?,
        Some(instrukt_core::state_db::schema_version())
    );
    assert!(
        !home.helpdesk_db_file().exists(),
        "empty v67 home must not eagerly create state/helpdesk.db"
    );
    Ok(())
}
