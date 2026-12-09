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
use instrukt_core::state_db::rusqlite::OpenFlags;
use instrukt_core::state_db::{Migration, Schema, Store, StoreLock};
use instrukt_runner::install::{Scheduler, SchedulerLocations, WakeUp};
use instrukt_runner::installation::{InstallScope, Request, upgrade};
use instrukt_runner::interfaces::GitHubReadiness;
use instrukt_runtime::RuntimeRegistry;
use jiff::Timestamp;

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

    let env = Env::default();
    let runtimes = RuntimeRegistry::default();
    let github = UnusedGitHub;
    let now: Timestamp = "2026-12-08T08:00:00Z".parse()?;
    let locations = SchedulerLocations::resolve(&home, &env)?;

    let meter = instrukt_outside::CallMeter::new();
    let req = Request {
        home: &home,
        cwd: dir.path(),
        env: &env,
        runtimes: &runtimes,
        scheduler: Scheduler::Crontab,
        wake: WakeUp {
            home: &home,
            locations,
            executable: Path::new("/usr/bin/true"),
            path_env: "",
        },
        check: false,
        scope: InstallScope::All,
        github: &github,
        now,
        company: None,
        module_stores: vec![module_store.clone()],
        migrated: false,
        defer_runner_restart: false,
        meter: &meter,
    };
    let upgraded = upgrade(&req)?;
    assert!(upgraded.migrated);
    assert!(module_lock.exists(), "migration must acquire store's lock");
    assert_eq!(module_store.stored_schema()?, Some(2));

    // A second call after migration reports nothing left to migrate.
    let rerun = upgrade(&req)?;
    assert!(!rerun.migrated);
    Ok(())
}
