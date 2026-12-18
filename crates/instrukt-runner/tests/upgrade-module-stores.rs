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

impl instrukt_core::interfaces::ContributionReadiness for UnusedGitHub {
    fn contribution_readiness(
        &self,
        _repository: &str,
        _now: Timestamp,
    ) -> instrukt_core::interfaces::ContributionReadinessReport {
        let unmet = || instrukt_core::interfaces::OperationReadiness::Unmet("unused".into());
        instrukt_core::interfaces::ContributionReadinessReport {
            project_app_id: None,
            project_bot: None,
            read: unmet(),
            check: unmet(),
            notice: unmet(),
            disposition: unmet(),
        }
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
        "../../instrukt-core/src/state_db/schema-v45.sql"
    ))?;
    conn.execute_batch(
            "DROP TABLE company_issuers;
             DROP TABLE event_attempts; DROP TABLE event_parking; DROP TABLE handled_events;
             DROP TABLE consumer_cursors; DROP TABLE consumer_outcomes; DROP TABLE consumer_sources;
             CREATE TABLE worktree_submissions (project TEXT NOT NULL, worktree TEXT NOT NULL, submission_id TEXT NOT NULL, branch TEXT NOT NULL, head TEXT NOT NULL, session TEXT, submitted_at TEXT NOT NULL, PRIMARY KEY (project, worktree));
             ALTER TABLE stamps ADD COLUMN source_comment_key TEXT;
             DROP INDEX IF EXISTS stamps_decision_source;
             ALTER TABLE stamps DROP COLUMN source_comment;
             CREATE UNIQUE INDEX stamps_decision_source_key ON stamps (todo_id, source_comment_key) WHERE source_comment_key IS NOT NULL;
             DROP TABLE inbound_commands;
             ALTER TABLE reflections DROP COLUMN comments_since;
             ALTER TABLE runtime_inputs ADD COLUMN dispatch_command_id TEXT;
             CREATE TABLE github_mention_cursors (todo_id TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE, scope_key TEXT NOT NULL, target_number INTEGER NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (todo_id, scope_key));
             DROP TABLE review_asks;
             CREATE TABLE review_settlements (project TEXT NOT NULL, commit_id TEXT NOT NULL, standing TEXT NOT NULL, cause TEXT, changed_at TEXT NOT NULL, PRIMARY KEY (project, commit_id));
             CREATE TABLE review_versions (project TEXT NOT NULL, commit_id TEXT NOT NULL, version INTEGER NOT NULL, verdict TEXT NOT NULL, reviewer TEXT, model TEXT, recorded_at TEXT NOT NULL, findings TEXT, PRIMARY KEY (project, commit_id, version));
             CREATE TABLE review_exemptions (project TEXT NOT NULL, commit_id TEXT NOT NULL, basis TEXT NOT NULL, recorded_at TEXT NOT NULL, PRIMARY KEY (project, commit_id));
             CREATE TABLE review_derived_approvals (project TEXT NOT NULL, commit_id TEXT NOT NULL, derived_from TEXT NOT NULL, recorded_at TEXT NOT NULL, PRIMARY KEY (project, commit_id));
             ALTER TABLE connected_conversations ADD COLUMN turns_pruned INTEGER NOT NULL DEFAULT 0;
             CREATE TABLE conversation_turns (company TEXT NOT NULL, connector TEXT NOT NULL, conversation TEXT NOT NULL, turn TEXT NOT NULL, source_message TEXT, packet_ref TEXT, started_at TEXT NOT NULL, ended_at TEXT, PRIMARY KEY (company, connector, conversation, turn));
             CREATE TABLE connector_watermarks (company TEXT NOT NULL, connector TEXT NOT NULL, watermark_us INTEGER NOT NULL, PRIMARY KEY (company, connector));
             DROP TABLE conversation_messages; DROP TABLE conversation_context_receipts; DROP TABLE conversation_answers; DROP TABLE conversation_refusals; DROP TABLE conversation_missed_identities; DROP TABLE connector_read_back_seed; DROP TABLE conversation_relay;
             ALTER TABLE reflections ADD COLUMN sign_off_reflected INTEGER NOT NULL DEFAULT 0;
             CREATE TABLE review_gates (project TEXT NOT NULL, pull_request INTEGER NOT NULL, cause TEXT NOT NULL, asked_by TEXT, owner_actor TEXT, source_ref TEXT NOT NULL, head_commit TEXT NOT NULL, involved_at TEXT NOT NULL, todo_id TEXT, PRIMARY KEY (project, pull_request));
             CREATE TABLE review_owner_approvals (id INTEGER PRIMARY KEY, project TEXT NOT NULL, pull_request INTEGER NOT NULL, head_commit TEXT NOT NULL, owner_actor TEXT NOT NULL, source_kind TEXT NOT NULL, source_ref TEXT NOT NULL, source_url TEXT, writers TEXT NOT NULL, decision_words TEXT, carried_from_head TEXT, carried_by_session TEXT, recorded_at TEXT NOT NULL, UNIQUE (project, pull_request, head_commit));
             CREATE TABLE review_pull_heads (project TEXT NOT NULL, pull_request INTEGER NOT NULL, head_commit TEXT NOT NULL, todo_id TEXT, observed_at TEXT NOT NULL, PRIMARY KEY (project, pull_request, head_commit));
             CREATE TABLE review_input_cursors (project TEXT NOT NULL, pull_request INTEGER NOT NULL, scope_key TEXT NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (project, pull_request, scope_key));
             ALTER TABLE mcp_registrations ADD COLUMN signed_return INTEGER CHECK (signed_return IN (0, 1));
             ALTER TABLE mcp_sign_ins ADD COLUMN issuer_proof TEXT CHECK (issuer_proof IN ('named_return', 'accepted', 'signed_return'));
             ALTER TABLE mcp_sign_ins ADD COLUMN issuer TEXT;
             ALTER TABLE mcp_sign_ins ADD COLUMN key_set TEXT;
             ALTER TABLE mcp_sign_ins ADD COLUMN id_token_algorithms TEXT;
             CREATE TABLE outside_call_counts (hour_utc TEXT NOT NULL, service TEXT NOT NULL, scope TEXT NOT NULL, resource TEXT NOT NULL, caller TEXT NOT NULL, charged INTEGER NOT NULL, count INTEGER NOT NULL, PRIMARY KEY (hour_utc, service, scope, resource, caller, charged));
             CREATE TABLE outside_allowance_marks (service TEXT NOT NULL, scope TEXT NOT NULL, resource TEXT NOT NULL, reset_at TEXT NOT NULL, limit_total INTEGER NOT NULL, remaining INTEGER NOT NULL, trigger_caller TEXT NOT NULL, marked_at TEXT NOT NULL, notified_at TEXT, PRIMARY KEY (service, scope, resource, reset_at));
             CREATE TABLE read_heads (project TEXT NOT NULL, subject_kind TEXT NOT NULL, subject_key TEXT NOT NULL, head TEXT NOT NULL, observed_at TEXT NOT NULL, PRIMARY KEY (project, subject_kind, subject_key));
             CREATE TABLE review_publications (project TEXT NOT NULL, commit_id TEXT NOT NULL, destination_kind TEXT NOT NULL, pull_request INTEGER NOT NULL, verdict TEXT NOT NULL, name TEXT NOT NULL, moment TEXT NOT NULL, status_state TEXT, status_description TEXT, review_url TEXT, written_at TEXT NOT NULL, PRIMARY KEY (project, commit_id, destination_kind, pull_request));
             ALTER TABLE wakeups ADD COLUMN last_sweep_at TEXT;",
        )?;
    conn.execute(
            "INSERT INTO mcp_logins (company, person, server, resource, subject, return_id, access_token, expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until)
             VALUES ('acme', 'alice@example.com', 'drive', 'https://drive.example/mcp', 'sub:alice', 'ret-u', ?1, NULL, 1, NULL, 'openid', '2026-12-01T00:00:00Z', NULL, NULL)",
            params![access_token],
        )?;
    conn.pragma_update(None, "user_version", 55)?;
    Ok(())
}

#[test]
fn check_preserves_earlier_copies_and_encrypted_restore_requires_the_existing_key()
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

    let key = state_db::StateCredentialKey::try_from_hex(&hex::encode([0x77; 32]))?;
    let enc_access = key.encrypt(
        state_db::CredentialAad::McpLoginAccessToken {
            company: "acme",
            person: "alice@example.com",
            server: "drive",
        },
        "restored-token",
    )?;
    seed_pre_v56_state_db(&home.state_db_file(), &enc_access)?;
    request.check = false;
    assert!(
        matches!(upgrade(&request), Err(InstallationError::Migration(error))
        if matches!(*error, MigrationError::State(state_db::StateDbError::Invalid { .. })))
    );
    assert!(!home.secrets_file().exists());
    assert!(!home.root().join("backups").exists());
    Ok(())
}
