//! A home can have review evidence without an existing state database.

use std::error::Error;
use std::path::Path;

use instrukt_core::config::Env;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{self, Connection, OpenFlags};
use instrukt_runner::install::{Scheduler, SchedulerLocations, WakeUp};
use instrukt_runner::installation::{InstallScope, MigrationSources, Request, upgrade};
use instrukt_runtime::RuntimeRegistry;
use instrukt_todos::work::{GitHubAccess, review};

fn open_test_db(path: &Path) -> rusqlite::Result<Connection> {
    fsx::open_database(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )
}

fn seed_legacy_review_db(path: &Path) -> rusqlite::Result<()> {
    let conn = open_test_db(path)?;
    conn.execute_batch(
            "PRAGMA user_version = 2;
             CREATE TABLE settlements (
                 id INTEGER PRIMARY KEY, project TEXT NOT NULL, head TEXT NOT NULL,
                 standing TEXT NOT NULL, cause TEXT, changed_at TEXT NOT NULL
             );
             CREATE TABLE versions (
                 settlement INTEGER NOT NULL, number INTEGER NOT NULL, verdict TEXT NOT NULL,
                 name TEXT NOT NULL, report TEXT NOT NULL, reviewer TEXT NOT NULL,
                 entered_by TEXT, base TEXT NOT NULL, base_on_canonical INTEGER NOT NULL,
                 request INTEGER, unattributed TEXT NOT NULL, moment TEXT NOT NULL,
                 recorded_at TEXT NOT NULL, recorded_on TEXT NOT NULL,
                 PRIMARY KEY (settlement, number)
             );
             CREATE TABLE exemptions (
                 project TEXT NOT NULL, commit_id TEXT NOT NULL, basis TEXT NOT NULL,
                 declared_by TEXT, names_session INTEGER NOT NULL,
                 recorded_at TEXT NOT NULL, recorded_on TEXT NOT NULL,
                 PRIMARY KEY (project, commit_id)
             );
             CREATE TABLE imported_approvals (
                 project TEXT NOT NULL, candidate TEXT NOT NULL, canonical TEXT NOT NULL,
                 coverage TEXT NOT NULL, name TEXT NOT NULL, moment TEXT NOT NULL,
                 imported_at TEXT NOT NULL,
                 PRIMARY KEY (project, candidate)
             );
             INSERT INTO settlements VALUES (42, 'demo', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'stands', NULL, '2026-12-01T10:00:00Z');
             INSERT INTO versions VALUES (42, 1, 'approve', 'sha256:rep1', '# OK', 't3:rev-1', NULL, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 1, NULL, '[]', '2026-12-01T10:00:00.000Z', '2026-12-01T10:00:00Z', 'machine-1');
             INSERT INTO exemptions VALUES ('demo', 'cccccccccccccccccccccccccccccccccccccccc', 'docs only', 't3:auth-1', 1, '2026-12-01T10:00:00Z', 'machine-1');
             INSERT INTO imported_approvals VALUES ('demo', 'dddddddddddddddddddddddddddddddddddddddd', 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', '[]', 'sha256:cov1', '2026-12-01T10:00:00.000Z', '2026-12-01T10:00:00Z');",
        )
}

fn seed_legacy_publication_db(path: &Path) -> rusqlite::Result<()> {
    let conn = open_test_db(path)?;
    conn.execute_batch(
            "PRAGMA user_version = 1;
             CREATE TABLE derived (
                 project TEXT NOT NULL, candidate TEXT NOT NULL, canonical TEXT NOT NULL,
                 coverage TEXT NOT NULL, name TEXT NOT NULL, moment TEXT NOT NULL,
                 recorded_at TEXT NOT NULL, withdrawn_at TEXT, uncovered TEXT,
                 imported INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (project, candidate)
             );
             INSERT INTO derived VALUES ('demo', 'dddddddddddddddddddddddddddddddddddddddd', 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', '[]', 'sha256:cov1', '2026-12-01T10:00:00.000Z', '2026-12-01T10:00:00Z', '2026-12-02T10:00:00Z', '[\"ffff\"]', 0);
             INSERT INTO derived VALUES ('demo', '1111111111111111111111111111111111111111', 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', '[]', 'sha256:cov2', '2026-12-01T11:00:00.000Z', '2026-12-01T11:00:00Z', NULL, NULL, 0);",
        )
}

#[test]
fn migrates_review_only_home_backs_up_remaps_ids_merges_withdrawals_and_unlinks()
-> Result<(), Box<dyn Error>> {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let state = home.state_dir();
    fsx::create_dir_all(&state)?;
    seed_legacy_review_db(&state.join("review.db"))?;
    seed_legacy_publication_db(&state.join("review-publication.db"))?;
    open_test_db(&state.join("review-observation.db"))?
        .execute_batch("CREATE TABLE pages (project TEXT, page INTEGER);")?;
    open_test_db(&state.join("requested-review.db"))?
        .execute_batch("CREATE TABLE asks (id INTEGER PRIMARY KEY);")?;
    let stems = [
        "review",
        "review-publication",
        "review-observation",
        "requested-review",
    ];
    for stem in stems {
        fsx::write(state.join(format!("{stem}.lock")), b"")?;
    }
    let env = Env::default();
    let upgraded = upgrade(&Request {
        home: &home,
        cwd: dir.path(),
        env: &env,
        runtimes: &RuntimeRegistry::default(),
        scheduler: Scheduler::Crontab,
        wake: WakeUp {
            home: &home,
            locations: SchedulerLocations::resolve(&home, &env)?,
            executable: Path::new("/usr/bin/true"),
            path_env: "",
        },
        check: false,
        scope: InstallScope::All,
        github: &GitHubAccess::new(home.clone()),
        now: "2026-12-05T12:00:00Z".parse()?,
        company: None,
        release_docs: None,
        migrations: MigrationSources {
            review: Some(review::review_migration),
            ..Default::default()
        },
        migrated: false,
        defer_runner_restart: false,
        meter: &instrukt_outside::CallMeter::new(),
    })?;
    assert!(upgraded.migrated);
    let backup_state = home
        .root()
        .join("backups/pre-migrate-20261205T120000Z/state");
    for stem in stems {
        let name = format!("{stem}.db");
        assert!(backup_state.join(&name).is_file(), "missing backup {name}");
        assert!(!state.join(name).exists());
        assert!(!state.join(format!("{stem}.lock")).exists());
    }
    // The overlap between the two sources counts only once in the notice.
    insta::assert_snapshot!(upgraded.notices.join("\n")
        .replace(&*state.to_string_lossy(), "[STATE]")
        .replace(&*home.root().to_string_lossy(), "[HOME]"), @r"
    pre-migration backup written to [HOME]/backups/pre-migrate-20261205T120000Z
    consolidated legacy review stores into [STATE]/instrukt.db (1 settlements, 1 exemptions, 2 derived approvals) and removed retired files
    ");
    let old = fsx::open_database(
        backup_state.join("review.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let publication = fsx::open_database(
        backup_state.join("review-publication.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let conn = fsx::open_database(home.state_db_file(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let verdict = |row: &rusqlite::Row<'_>| -> rusqlite::Result<(i64, String, String)> {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    };
    let (old_id, old_verdict, head) = old.query_row(
        "SELECT s.id, v.verdict, s.head FROM versions v JOIN settlements s ON s.id = v.settlement",
        [],
        verdict,
    )?;
    let (id, new_verdict, commit) = conn.query_row(
        "SELECT s.id, v.verdict, s.commit_id FROM review_versions v JOIN review_settlements s ON s.id = v.settlement_id", [], verdict)?;
    assert_ne!(id, old_id);
    assert_eq!((new_verdict, commit), (old_verdict, head));
    let basis: String = old.query_row("SELECT basis FROM exemptions", [], |r| r.get(0))?;
    assert_eq!(
        conn.query_row("SELECT basis FROM review_exemptions", [], |r| r
            .get::<_, String>(0))?,
        basis
    );

    let candidate: String =
        old.query_row("SELECT candidate FROM imported_approvals", [], |r| r.get(0))?;
    let withdrawal: (String, String) = publication.query_row(
        "SELECT withdrawn_at, uncovered FROM derived WHERE candidate = ?1",
        [&candidate],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (withdrawn_at, uncovered, imported): (String, String, bool) = conn.query_row(
        "SELECT withdrawn_at, uncovered, imported FROM review_derived_approvals WHERE candidate = ?1", [&candidate],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    assert_eq!((withdrawn_at, uncovered), withdrawal);
    assert!(imported);
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM review_derived_approvals", [], |r| {
            r.get::<_, usize>(0)
        })?,
        2
    );
    Ok(())
}
