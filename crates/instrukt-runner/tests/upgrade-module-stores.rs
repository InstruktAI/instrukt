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
