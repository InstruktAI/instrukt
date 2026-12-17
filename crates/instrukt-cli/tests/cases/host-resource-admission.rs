//! `project/instrukt/spec/feature/runner/host-resource-admission`: synchronous,
//! zero-LLM disk headroom admission that reclaims owned output before
//! escalating, pauses only fresh unattended `work`-phase pickup on persistent
//! shortage, alerts the operator directly without spawning an LLM, and
//! auto-resumes once every monitored volume reaches the recovery mark.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use instrukt_core::config::BYTES_PER_GIB;
use instrukt_core::state_db::rusqlite::Connection;
use instrukt_runner::capacity::available_bytes;
use serde_json::Value;

use crate::fixtures::documented::{snippet, sync};
use crate::fixtures::flavor::Tracked;

/// Removes an allocated pressure file even if an assertion panics or returns early.
struct CleanupGuard(PathBuf);

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Replaces `disk_headroom_floor: ...` in the isolated test home's global
/// `instrukt.yaml` with `floor_gib` GiB.
fn set_disk_headroom_floor(
    project: &Tracked,
    floor_gib: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let path = project.env.instrukt_home().join("instrukt.yaml");
    let raw = std::fs::read_to_string(&path)?;
    let mut replaced = false;
    let mut lines: Vec<String> = Vec::new();
    for line in raw.lines() {
        if line.trim_start().starts_with("disk_headroom_floor:") {
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            lines.push(format!("{indent}disk_headroom_floor: {floor_gib}"));
            replaced = true;
        } else {
            lines.push(line.to_owned());
        }
    }
    if !replaced {
        return Err("expected runner.disk_headroom_floor line in test global instrukt.yaml".into());
    }
    let mut updated = lines.join("\n");
    updated.push('\n');
    std::fs::write(&path, updated)?;
    Ok(())
}

/// Adds `regenerable: [build/out]` and `.gitignore` to `project`'s repository
/// and syncs + pushes `main` so runner reclamation admits `build/out`.
fn enable_regenerable_build_out(project: &Tracked) -> Result<(), Box<dyn std::error::Error>> {
    let current = project.repo.read("instrukt.yaml");
    project.repo.write(
        "instrukt.yaml",
        &format!("{current}regenerable:\n  - build/out\n"),
    );
    project.repo.write(".gitignore", "/build\n");
    project.repo.commit("declare regenerable build/out");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    sync(&project.env, &project.repo);
    Ok(())
}

/// Creates an unclaimed change todo already approved for `work`-phase pickup.
fn create_work_phase_change(project: &Tracked, slug: &str) {
    project.todo([
        "create",
        slug,
        "Deliver the planned change.",
        "--kind",
        "change",
        "--approved",
    ]);
    project.todo([
        "artifacts",
        "write",
        slug,
        "implementation-plan",
        "Step 1: implement the planned work.",
    ]);
    project.todo([
        "artifacts",
        "write",
        slug,
        "plan-review-findings",
        "Approved.",
    ]);
    project.todo([
        "stamp",
        slug,
        "--verdict",
        "approve",
        "--phase",
        "plan_review",
    ]);
}

/// Creates a held `Idle` todo whose `<slug>/work` worktree exists on disk with
/// no open role attempts, returning its worktree path.
fn create_idle_worktree(
    project: &Tracked,
    slug: &str,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    create_work_phase_change(project, slug);
    let before = project.rt.started_count();
    project.tick().success();
    let started = project.rt.started_count();
    if started != before + 1 {
        return Err(format!("expected {slug} to start a session, got {before}->{started}").into());
    }
    let sid = format!("s{started}");
    let wt = project
        .rt
        .worktree(&sid)
        .ok_or_else(|| format!("expected worktree for {sid}"))?;
    project.todo([
        "update",
        slug,
        "--hold",
        "--reason",
        "paused while awaiting operator review",
        "--needs-human",
        "true",
    ]);
    Ok(wt)
}

/// Writes `bytes` of non-zero data to `path` and flushes to disk so APFS/ext4
/// allocates real blocks on the underlying volume.
fn write_allocated_blob(
    path: &Path,
    bytes: u64,
) -> Result<CleanupGuard, Box<dyn std::error::Error>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::create(path)?;
    let chunk = vec![0xA5u8; 1024 * 1024];
    let mut remaining = bytes;
    while remaining > 0 {
        let take = usize::try_from(remaining.min(chunk.len() as u64))?;
        file.write_all(&chunk[..take])?;
        remaining -= take as u64;
    }
    file.sync_all()?;
    Ok(CleanupGuard(path.to_path_buf()))
}

fn disk_headroom_events(
    project: &Tracked,
) -> Result<Vec<(String, String)>, Box<dyn std::error::Error>> {
    let db_path = project.env.instrukt_home().join("state/instrukt.db");
    if !db_path.exists() {
        return Ok(Vec::new());
    }
    let db = Connection::open(db_path)?;
    let mut stmt = db.prepare(
        "SELECT id, name FROM events \
         WHERE name IN ('instrukt.upkeep.disk_headroom.stalled', 'instrukt.upkeep.disk_headroom.recovered') \
         ORDER BY seq",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn disk_headroom_activations(project: &Tracked) -> Result<usize, Box<dyn std::error::Error>> {
    let db_path = project.env.instrukt_home().join("state/instrukt.db");
    if !db_path.exists() {
        return Ok(0);
    }
    let db = Connection::open(db_path)?;
    let count: i64 = db.query_row(
        "SELECT COUNT(*) FROM procedure_activations \
         WHERE envelope LIKE '%instrukt.upkeep.disk_headroom.%'",
        [],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count)?)
}

fn events_status_json(project: &Tracked) -> Result<Value, Box<dyn std::error::Error>> {
    let out = project
        .env
        .run(project.env.home(), ["events", "status", "--json"])
        .success();
    Ok(serde_json::from_slice(&out.get_output().stdout)?)
}

fn staged_remnants_beside(worktree: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let parent = worktree
        .parent()
        .ok_or("worktree path unexpectedly had no parent")?;
    let mut found = Vec::new();
    for entry in std::fs::read_dir(parent)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with(".instrukt-rg-") {
            found.push(name);
        }
    }
    Ok(found)
}

fn task_firing_count(project: &Tracked, slug: &str) -> Result<usize, Box<dyn std::error::Error>> {
    let db = Connection::open(project.env.instrukt_home().join("state/instrukt.db"))?;
    let count: i64 = db.query_row(
        "SELECT COUNT(*) FROM stamps s \
         JOIN todos t ON t.id = s.todo_id \
         WHERE t.slug = ?1 AND s.fact = 'task_firing_started'",
        [slug],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count)?)
}

// spec: project/instrukt/spec/feature/runner/host-resource-admission UC-HRA1
#[test]
fn owned_output_restores_pickup_in_the_same_tick() -> Result<(), Box<dyn std::error::Error>> {
    let project = Tracked::new(true);
    enable_regenerable_build_out(&project)?;

    let idle_wt = create_idle_worktree(&project, "idle-reclaim")?;
    let sessions_after_idle = project.rt.started_count();

    // Measure live available space and pick an integer GiB floor with at least
    // 256 MiB margin on both sides so a real non-sparse file inside `build/out`
    // pushes available space below the floor before reclamation and restoring
    // it brings available space back at or above the floor in the same tick.
    let margin: u64 = 256 * 1024 * 1024;
    let avail_before = available_bytes(&project.env.instrukt_home())?;
    let avail_gib = avail_before / BYTES_PER_GIB;
    if avail_gib < 3 {
        return Err(
            format!("test host needs >= 3 GiB free for UC-HRA1, found {avail_gib} GiB").into(),
        );
    }
    let remainder = avail_before % BYTES_PER_GIB;
    let (floor_gib, alloc_bytes) = if remainder >= margin {
        (avail_gib, remainder + margin)
    } else {
        (avail_gib - 1, BYTES_PER_GIB + remainder + margin)
    };
    let floor_bytes = floor_gib * BYTES_PER_GIB;

    let blob_path = idle_wt.join("build/out/regenerable-cache.bin");
    let _guard = write_allocated_blob(&blob_path, alloc_bytes)?;
    let avail_with_blob = available_bytes(&project.env.instrukt_home())?;
    assert!(
        avail_with_blob < floor_bytes,
        "precondition: allocated output must push available ({avail_with_blob}) below floor ({floor_bytes})"
    );

    create_work_phase_change(&project, "ready-work");
    set_disk_headroom_floor(&project, floor_gib)?;

    project.tick().success();

    assert!(
        !idle_wt.join("build/out").exists(),
        "owned regenerable output must be deleted synchronously before re-measuring"
    );
    assert!(
        staged_remnants_beside(&idle_wt)?.is_empty(),
        "no staging remnants may remain beside the reclaimed worktree"
    );
    assert_eq!(
        project.rt.started_count(),
        sessions_after_idle + 1,
        "fresh work-phase todo must be picked up in the same tick once reclamation restores headroom: {:?}",
        project.rt.calls()
    );
    let new_sid = format!("s{}", project.rt.started_count());
    assert!(
        project.rt.opening(&new_sid).contains("ready-work"),
        "newly started session must be for ready-work"
    );
    assert!(
        disk_headroom_events(&project)?.is_empty(),
        "silent self-reclamation must emit no disk headroom stalled or recovered event"
    );
    assert!(
        project.rt.notifications().is_empty(),
        "silent self-reclamation must deliver no operator alert: {:?}",
        project.rt.notifications()
    );
    let status = events_status_json(&project)?;
    assert_eq!(status["disk_headroom"]["standing"], "healthy");
    assert!(status["disk_headroom"]["latest_stall"].is_null());
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/host-resource-admission UC-HRA2
#[test]
fn persistent_shortage_defers_only_new_work_and_notifies_once()
-> Result<(), Box<dyn std::error::Error>> {
    let mut project = Tracked::new(true);
    enable_regenerable_build_out(&project)?;

    // 1. Idle worktree holding eligible regenerable output (must still be reclaimed).
    let idle_wt = create_idle_worktree(&project, "idle-cleanup")?;
    let idle_blob = idle_wt.join("build/out/stale.bin");
    let _guard = write_allocated_blob(&idle_blob, 2 * 1024 * 1024)?;

    // 2. Active in-flight work-phase todo started before the shortage.
    create_work_phase_change(&project, "inflight-work");
    let before_inflight = project.rt.started_count();
    project.tick().success();
    assert_eq!(project.rt.started_count(), before_inflight + 1);
    let inflight_sid = format!("s{}", project.rt.started_count());
    assert!(project.rt.opening(&inflight_sid).contains("inflight-work"));

    // Publish a wildcard `*` subscribed standing procedure after setup ticks so
    // any activation during the shortage proves whether disk headroom events
    // ever enter procedure routing.
    project.repo.write(
        "docs/domain/acme/procedure/watch-all.md",
        &snippet(
            "procedure",
            "watch-all",
            "Watch all domain events.",
            "role: watcher\nsubscription_home: project\nsubscriptions:\n  - \"*\"\n",
            &[],
            "Observe events.\n",
        ),
    );
    project.repo.commit("add wildcard subscribed procedure");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    sync(&project.env, &project.repo);

    // 3. Due authorized task todo (must NOT fire while disk is short).
    let task_session = project.authorized_task_in("paused-task", None, &[]);
    let task_sent_before = project.rt.sent_count(&task_session);

    // 4. Fresh unclaimed work-phase change todo (must stay paused).
    create_work_phase_change(&project, "paused-work");

    // 5. Fresh prep-phase change todo (must STILL dispatch normally!).
    project.todo([
        "create",
        "prep-allowed",
        "Prepare a design while work pickup is paused.",
        "--kind",
        "change",
        "--approved",
    ]);

    let sessions_before_breach = project.rt.started_count();
    let avail_gib = available_bytes(&project.env.instrukt_home())? / BYTES_PER_GIB;
    set_disk_headroom_floor(&project, avail_gib + 50)?;

    // Two ticks under persistent shortage: tick 1 reclaims, pauses only new work,
    // dispatches prep, records one stall and delivers one alert; tick 2 is silent.
    project.tick_at("2030-01-06T09:00:20Z").success();
    project.tick_at("2030-01-06T09:01:20Z").success();

    assert!(
        !idle_wt.join("build/out").exists(),
        "owned reclamation must still run on breach even when shortage persists"
    );
    assert!(
        project.rt.worktree(&inflight_sid).is_some(),
        "in-flight work session and worktree must remain undisturbed"
    );
    assert_eq!(
        project.rt.sent_count(&task_session),
        task_sent_before,
        "due authorized task must not be woken during disk shortage"
    );
    assert_eq!(
        task_firing_count(&project, "paused-task")?,
        0,
        "due authorized task must record no firing during disk shortage"
    );

    // Exactly ONE new session should have started: `prep-allowed` (NOT `paused-work`
    // and NOT any wildcard standing-agent activation for disk headroom!).
    assert_eq!(
        project.rt.started_count(),
        sessions_before_breach + 1,
        "only prep-allowed may start during persistent disk shortage: {:?}",
        project.rt.calls()
    );
    let prep_sid = format!("s{}", project.rt.started_count());
    assert!(
        project.rt.opening(&prep_sid).contains("prep-allowed"),
        "prep-phase todo must dispatch normally while work-phase pickup is paused"
    );
    assert!(
        !project
            .todo(["show", "paused-work"])
            .contains("Claimed by:"),
        "paused-work must remain unclaimed while deferred"
    );
    assert_eq!(
        disk_headroom_activations(&project)?,
        0,
        "wildcard `*` procedures must never activate on disk headroom transitions"
    );

    let events = disk_headroom_events(&project)?;
    assert_eq!(
        events.len(),
        1,
        "repeated ticks under persistent shortage must record exactly one stalled transition: {events:?}"
    );
    assert_eq!(events[0].1, "instrukt.upkeep.disk_headroom.stalled");
    let occ_id = &events[0].0;

    let alerts = project.rt.notifications();
    assert_eq!(
        alerts.len(),
        1,
        "repeated ticks under persistent shortage must deliver exactly one operator alert: {alerts:?}"
    );
    let alert = &alerts[0];
    assert!(
        alert.chars().count() <= 400,
        "alert must stay bounded: {alert}"
    );
    assert!(alert.contains("disk-headroom"), "alert: {alert}");
    assert!(alert.contains(&format!("occ={occ_id}")), "alert: {alert}");
    assert!(alert.contains("dev="), "alert: {alert}");
    assert!(alert.contains("avail="), "alert: {alert}");
    assert!(alert.contains("floor="), "alert: {alert}");
    assert!(
        alert.contains("inspect=instrukt events status"),
        "alert must direct operator to local status inspection: {alert}"
    );
    assert!(
        !alert.contains("demo")
            && !alert.contains(&project.env.instrukt_home().display().to_string())
            && !alert.contains(&project.repo.path().display().to_string()),
        "external alert must not leak project names or machine-local paths: {alert}"
    );

    let status = events_status_json(&project)?;
    assert_eq!(status["disk_headroom"]["standing"], "stalled");
    assert_eq!(
        status["disk_headroom"]["latest_stall"]["occurrence_id"],
        occ_id.as_str()
    );
    assert_eq!(status["disk_headroom"]["latest_stall"]["open"], true);
    assert_eq!(
        status["disk_headroom"]["latest_stall"]["volume"]["resolved"]["resolution"],
        "home"
    );
    let dirs = status["disk_headroom"]["latest_stall"]["directories"]
        .as_array()
        .ok_or("expected directories array in events status")?;
    assert!(
        !dirs.is_empty() && dirs.len() <= 8,
        "events status must surface a bounded directory summary: {dirs:?}"
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/host-resource-admission UC-HRA3
#[test]
fn restarted_runner_waits_for_recovery_then_resumes_once() -> Result<(), Box<dyn std::error::Error>>
{
    let project = Tracked::new(true);
    let avail_gib = available_bytes(&project.env.instrukt_home())? / BYTES_PER_GIB;
    if avail_gib < 7 {
        return Err(
            format!("test host needs >= 7 GiB free for UC-HRA3, found {avail_gib} GiB").into(),
        );
    }

    create_work_phase_change(&project, "waiting-work");
    let before = project.rt.started_count();

    // Process 1: breach below floor -> stalled, paused, 1 alert.
    set_disk_headroom_floor(&project, avail_gib + 50)?;
    project.tick().success();
    assert_eq!(project.rt.started_count(), before);
    let events_after_breach = disk_headroom_events(&project)?;
    assert_eq!(events_after_breach.len(), 1);
    assert_eq!(
        events_after_breach[0].1,
        "instrukt.upkeep.disk_headroom.stalled"
    );
    assert_eq!(project.rt.notifications().len(), 1);
    assert_eq!(
        events_status_json(&project)?["disk_headroom"]["standing"],
        "stalled"
    );

    // Process 2 (fresh CLI process): available space is now >= floor but strictly
    // below floor + 5 GiB recovery mark -> stays paused, no duplicate stall/alert,
    // no recovered transition.
    let hysteresis_floor = avail_gib - 2;
    set_disk_headroom_floor(&project, hysteresis_floor)?;
    project.tick().success();
    assert_eq!(
        project.rt.started_count(),
        before,
        "pickup must remain paused inside the [floor, floor + 5 GiB) hysteresis band"
    );
    assert_eq!(
        disk_headroom_events(&project)?.len(),
        1,
        "no duplicate stall or premature recovery inside hysteresis band"
    );
    assert_eq!(
        project.rt.notifications().len(),
        1,
        "no duplicate alert inside hysteresis band"
    );
    assert_eq!(
        events_status_json(&project)?["disk_headroom"]["standing"],
        "stalled"
    );

    // Process 3 (fresh CLI process): available space >= floor + 5 GiB (1 + 5 = 6 GiB <= avail_gib)
    // -> records one recovered transition, emits no alert, automatically resumes pickup.
    set_disk_headroom_floor(&project, 1)?;
    project.tick().success();
    assert_eq!(
        project.rt.started_count(),
        before + 1,
        "paused work-phase todo must resume automatically once headroom reaches recovery mark: {:?}",
        project.rt.calls()
    );
    let resumed_sid = format!("s{}", project.rt.started_count());
    assert!(project.rt.opening(&resumed_sid).contains("waiting-work"));
    let events_after_recovery = disk_headroom_events(&project)?;
    assert_eq!(events_after_recovery.len(), 2);
    assert_eq!(
        events_after_recovery[1].1,
        "instrukt.upkeep.disk_headroom.recovered"
    );
    assert_eq!(
        project.rt.notifications().len(),
        1,
        "recovery must not deliver an operator alert"
    );
    let healthy_status = events_status_json(&project)?;
    assert_eq!(healthy_status["disk_headroom"]["standing"], "healthy");
    assert!(healthy_status["disk_headroom"]["repair_door"].is_null());
    assert_eq!(
        healthy_status["disk_headroom"]["latest_stall"]["occurrence_id"],
        events_after_breach[0].0.as_str()
    );
    assert_eq!(
        healthy_status["disk_headroom"]["latest_stall"]["open"],
        false
    );
    assert_eq!(
        healthy_status["disk_headroom"]["latest_stall"]["volume"]["resolved"]["resolution"],
        "home"
    );

    // Process 4: subsequent healthy tick is silent.
    project.tick().success();
    assert_eq!(disk_headroom_events(&project)?.len(), 2);
    assert_eq!(project.rt.notifications().len(), 1);

    // Process 5: a later breach opens a fresh episode with a new occurrence ID and alert.
    set_disk_headroom_floor(&project, avail_gib + 50)?;
    project.tick().success();
    let events_second_episode = disk_headroom_events(&project)?;
    assert_eq!(events_second_episode.len(), 3);
    assert_eq!(
        events_second_episode[2].1,
        "instrukt.upkeep.disk_headroom.stalled"
    );
    assert_ne!(
        events_second_episode[2].0, events_second_episode[0].0,
        "a later breach after recovery must open a distinct episode"
    );
    assert_eq!(
        project.rt.notifications().len(),
        2,
        "a new episode after recovery must deliver a fresh operator alert"
    );
    Ok(())
}

#[test]
fn disk_headroom_admission_and_status_work_without_event_transport()
-> Result<(), Box<dyn std::error::Error>> {
    let project = Tracked::without_nats(true);
    let avail_gib = available_bytes(&project.env.instrukt_home())? / BYTES_PER_GIB;
    if avail_gib < 7 {
        return Err(format!("test host needs >= 7 GiB free, found {avail_gib} GiB").into());
    }

    create_work_phase_change(&project, "local-only-work");
    let before = project.rt.started_count();

    set_disk_headroom_floor(&project, avail_gib + 50)?;
    project.tick().success();
    assert_eq!(
        project.rt.started_count(),
        before,
        "admission must still defer fresh work even when NATS transport is unconfigured"
    );
    let stalled_events = disk_headroom_events(&project)?;
    assert_eq!(stalled_events.len(), 1);
    let stalled_status = events_status_json(&project)?;
    assert_eq!(stalled_status["disk_headroom"]["standing"], "stalled");
    assert_eq!(
        stalled_status["disk_headroom"]["latest_stall"]["occurrence_id"],
        stalled_events[0].0.as_str()
    );
    assert_eq!(
        stalled_status["disk_headroom"]["latest_stall"]["open"],
        true
    );

    set_disk_headroom_floor(&project, 1)?;
    project.tick().success();
    assert_eq!(
        project.rt.started_count(),
        before + 1,
        "admission must still auto-resume locally when NATS transport is unconfigured"
    );
    let recovered_status = events_status_json(&project)?;
    assert_eq!(recovered_status["disk_headroom"]["standing"], "healthy");
    assert!(recovered_status["disk_headroom"]["repair_door"].is_null());
    assert_eq!(
        recovered_status["disk_headroom"]["latest_stall"]["occurrence_id"],
        stalled_events[0].0.as_str()
    );
    assert_eq!(
        recovered_status["disk_headroom"]["latest_stall"]["open"],
        false
    );
    assert_eq!(
        recovered_status["disk_headroom"]["latest_stall"]["volume"]["resolved"]["resolution"],
        "home"
    );
    assert_eq!(disk_headroom_events(&project)?.len(), 2);
    Ok(())
}
