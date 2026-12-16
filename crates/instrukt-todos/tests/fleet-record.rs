//! Focused isolated-store integration test for `Work`'s `FleetRecord`
//! contract (`project/instrukt/spec/feature/runner/fleet-attention`).

use std::sync::Arc;

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::StateDb;
use instrukt_runner::interfaces::FleetRecord as _;
use instrukt_runtime::RuntimeRegistry;
use instrukt_todos::work::Work;
use jiff::Timestamp;

#[test]
fn has_manual_hold_counts_only_unreleased_manual_holds_on_active_todos()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let db = StateDb::open(&home)?;
    let work = Work::new(
        home.clone(),
        Env::default(),
        Arc::new(|| Timestamp::UNIX_EPOCH),
        RuntimeRegistry::default(),
    );
    let project = ProjectSlug::parse("demo")?;

    let check = |db: &StateDb| -> Result<bool, Box<dyn std::error::Error>> {
        let tx = db.conn().unchecked_transaction()?;
        let result = work.has_manual_hold(&tx, &project)?;
        tx.commit()?;
        Ok(result)
    };

    assert!(!check(&db)?);

    // Active todo with automatic hold -> false.
    db.conn().execute(
        "INSERT INTO todos(id,project,slug,kind,status,created_at,created_by,revision,catch_up,sequence)
         VALUES('t1','demo','auto-held','change','active','2026-12-10T00:00:00Z','{}',1,'once',1)",
        [],
    )?;
    db.conn().execute(
        "INSERT INTO holds(todo_id,source,reason,needs_human,needs_human_by,needs_human_at,set_by,set_at)
         VALUES('t1','automatic','anomaly',1,'{}','2026-12-10T00:01:00Z','{}','2026-12-10T00:01:00Z')",
        [],
    )?;
    assert!(!check(&db)?);

    // Active todo with released manual hold -> false.
    db.conn().execute(
        "INSERT INTO holds(todo_id,source,reason,needs_human,needs_human_by,needs_human_at,set_by,set_at,released_at,released_by)
         VALUES('t1','manual','done',0,'{}','2026-12-10T00:02:00Z','{}','2026-12-10T00:02:00Z','2026-12-10T00:03:00Z','{}')",
        [],
    )?;
    assert!(!check(&db)?);

    // Delivered todo with unreleased manual hold -> false.
    db.conn().execute(
        "INSERT INTO todos(id,project,slug,kind,status,created_at,created_by,revision,catch_up,sequence)
         VALUES('t2','demo','delivered-held','change','delivered','2026-12-10T00:00:00Z','{}',1,'once',2)",
        [],
    )?;
    db.conn().execute(
        "INSERT INTO holds(todo_id,source,reason,needs_human,needs_human_by,needs_human_at,set_by,set_at)
         VALUES('t2','manual','stale',0,'{}','2026-12-10T00:04:00Z','{}','2026-12-10T00:04:00Z')",
        [],
    )?;
    assert!(!check(&db)?);

    // Active todo with unreleased manual hold -> true.
    db.conn().execute(
        "INSERT INTO todos(id,project,slug,kind,status,created_at,created_by,revision,catch_up,sequence)
         VALUES('t3','demo','manual-held','change','active','2026-12-10T00:00:00Z','{}',1,'once',3)",
        [],
    )?;
    db.conn().execute(
        "INSERT INTO holds(todo_id,source,reason,needs_human,needs_human_by,needs_human_at,set_by,set_at)
         VALUES('t3','manual','waits on main',0,'{}','2026-12-10T00:05:00Z','{}','2026-12-10T00:05:00Z')",
        [],
    )?;
    assert!(check(&db)?);
    Ok(())
}
