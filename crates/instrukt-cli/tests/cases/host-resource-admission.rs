//! `project/instrukt/spec/feature/runner/host-resource-admission`: synchronous,
//! zero-LLM disk headroom admission that reclaims owned output before
//! escalating, pauses only fresh unattended `work`-phase pickup on persistent
//! shortage, alerts the operator directly without spawning an LLM, and
//! auto-resumes once every monitored volume reaches the recovery mark.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use instrukt_core::config::BYTES_PER_GIB;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension as _};
use instrukt_runner::capacity::available_bytes;
use instrukt_runner::host_resources::{MAX_ALERT_REFERENCE_CHARS, is_valid_root_label};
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
    project.todo(["stamp", slug, "--build-started"]);
}

/// Creates a held `Idle` todo whose `<slug>/work` worktree exists on disk with
/// no open role attempts, returning its worktree path.
fn create_idle_worktree(
    project: &Tracked,
    slug: &str,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    create_work_phase_change(project, slug);
    project.tick().success();
    let (_, worktree) = started_on(project, slug)?;
    hold(project, slug);
    Ok(worktree)
}

/// The session a wake started for `slug`, and its worktree.
fn started_on(
    project: &Tracked,
    slug: &str,
) -> Result<(String, PathBuf), Box<dyn std::error::Error>> {
    for number in 1..=project.rt.started_count() {
        let sid = format!("s{number}");
        if has_open_session_binding(project, slug, &sid)? {
            let worktree = project.rt.worktree(&sid);
            return Ok((sid, worktree.ok_or("the session has no worktree")?));
        }
    }
    Err(format!("no session was started for {slug}").into())
}

/// Holds `slug` for a person, which leaves its worktree idle.
fn hold(project: &Tracked, slug: &str) {
    project.todo([
        "update",
        slug,
        "--hold",
        "--reason",
        "paused while awaiting operator review",
        "--needs-human",
        "true",
    ]);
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

fn event_activations_by_type(
    project: &Tracked,
    event_type: &str,
) -> Result<usize, Box<dyn std::error::Error>> {
    let db_path = project.env.instrukt_home().join("state/instrukt.db");
    if !db_path.exists() {
        return Ok(0);
    }
    let db = Connection::open(db_path)?;
    let count: i64 = db.query_row(
        "SELECT COUNT(*) FROM procedure_activations WHERE event_type = ?1",
        [event_type],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count)?)
}

fn todo_claim_session(
    project: &Tracked,
    slug: &str,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let db = Connection::open(project.env.instrukt_home().join("state/instrukt.db"))?;
    let claim: Option<String> = db
        .query_row(
            "SELECT claim_session FROM todos WHERE project = 'demo' AND slug = ?1 AND status = 'active'",
            [slug],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    Ok(claim)
}

fn has_open_session_binding(
    project: &Tracked,
    slug: &str,
    sid: &str,
) -> Result<bool, Box<dyn std::error::Error>> {
    let db = Connection::open(project.env.instrukt_home().join("state/instrukt.db"))?;
    let expected_session = format!("t3:{}", project.rt.native_id(sid));
    let count: i64 = db.query_row(
        "SELECT COUNT(*) FROM session_bindings b \
         JOIN todos t ON t.id = b.todo_id \
         WHERE t.project = 'demo' AND t.slug = ?1 AND b.session = ?2 AND b.released_at IS NULL",
        [slug, expected_session.as_str()],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn fake_thread_json(project: &Tracked, sid: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let native = project.rt.native_id(sid);
    let raw = std::fs::read_to_string(project.rt.state_dir().join(format!("{native}.json")))?;
    Ok(serde_json::from_str(&raw)?)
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
        has_open_session_binding(&project, "ready-work", &new_sid)?,
        "newly started session must be bound to ready-work"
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

    // 1. Two work-phase todos started before the shortage. One is held since: its
    //    idle worktree holds eligible regenerable output (must still be reclaimed).
    create_work_phase_change(&project, "idle-cleanup");
    create_work_phase_change(&project, "inflight-work");
    project.tick().success();
    let (_, idle_wt) = started_on(&project, "idle-cleanup")?;
    hold(&project, "idle-cleanup");
    let idle_blob = idle_wt.join("build/out/stale.bin");
    let _guard = write_allocated_blob(&idle_blob, 2 * 1024 * 1024)?;

    // 2. The other stays in flight, with protected regenerable output inside its
    //    active worktree.
    let (inflight_sid, inflight_wt) = started_on(&project, "inflight-work")?;
    let active_blob = inflight_wt.join("build/out/active.bin");
    let _active_guard = write_allocated_blob(&active_blob, 1024 * 1024)?;

    // Publish a wildcard `*` subscribed standing procedure after setup ticks so
    // any activation during the shortage proves both that unrelated standing
    // delivery continues and that disk headroom events never enter procedure routing.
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

    // 6. Push a new upstream commit on `origin/main` so ordinary canonical-checkout
    //    maintenance has real work to complete during the shortage.
    let origin_url = project.repo.git(["remote", "get-url", "origin"]);
    let upstream = project
        .env
        .clone_repo(Path::new(&origin_url), "upstream-maint");
    upstream.write("upstream-maintenance.txt", "fast-forward during shortage\n");
    let upstream_head = upstream.commit("upstream maintenance commit");
    upstream.git(["push", "--quiet", "origin", "main"]);

    // 7. Raise an unrelated project attention event so the wildcard standing
    //    procedure receives a real delivery during the shortage.
    project
        .env
        .run(
            project.repo.path(),
            [
                "events",
                "raise",
                "inflight-work",
                "--obligation",
                "verify standing delivery continues during shortage",
            ],
        )
        .success();

    let sessions_before_breach = project.rt.started_count();
    let avail_gib = available_bytes(&project.env.instrukt_home())? / BYTES_PER_GIB;
    set_disk_headroom_floor(&project, avail_gib + 50)?;

    // Two ticks under persistent shortage: tick 1 reclaims idle output, runs
    // ordinary maintenance, delivers the unrelated standing event, dispatches
    // prep, pauses only new work, records one stall and delivers one alert;
    // tick 2 stays silent.
    project.tick_at("2030-01-06T09:00:20Z").success();
    project.tick_at("2030-01-06T09:01:20Z").success();

    assert!(
        !idle_wt.join("build/out").exists(),
        "owned reclamation must still run on breach even when shortage persists"
    );
    assert!(
        staged_remnants_beside(&idle_wt)?.is_empty(),
        "no staging remnants may remain beside reclaimed idle worktree"
    );
    // In-flight worktree, protected active output, session state, and DB claim/binding
    // must all remain genuinely undisturbed on disk and in the store.
    assert!(
        inflight_wt.is_dir(),
        "in-flight worktree directory must remain present on disk"
    );
    assert!(
        active_blob.is_file(),
        "protected active output inside in-flight worktree must remain untouched"
    );
    let inflight_thread = fake_thread_json(&project, &inflight_sid)?;
    assert_eq!(
        inflight_thread["status"], "running",
        "in-flight session must stay running: {inflight_thread}"
    );
    assert_eq!(
        inflight_thread["archived"], false,
        "in-flight session must not be archived: {inflight_thread}"
    );
    assert_eq!(
        inflight_thread["settled"], false,
        "in-flight session must not be settled: {inflight_thread}"
    );
    assert!(
        todo_claim_session(&project, "inflight-work")?.is_some()
            && has_open_session_binding(&project, "inflight-work", &inflight_sid)?,
        "in-flight todo claim and open session binding must stay intact"
    );

    // Ordinary runner maintenance (canonical checkout fast-forward) must continue.
    assert_eq!(
        project.repo.head(),
        upstream_head,
        "ordinary canonical checkout maintenance must continue during disk shortage"
    );

    // Due authorized task and fresh work-phase todo remain paused.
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
    assert_eq!(
        todo_claim_session(&project, "paused-work")?,
        None,
        "paused-work must remain unclaimed while deferred"
    );

    // Exactly TWO new sessions should have started during the shortage:
    // `prep-allowed` (prep phase) and `watch-all` for `runner.attention.raised`
    // (unrelated standing delivery). Neither `paused-work` nor any disk-event
    // activation may start.
    assert_eq!(
        project.rt.started_count(),
        sessions_before_breach + 2,
        "only prep-allowed and the unrelated standing procedure may start during shortage: {:?}",
        project.rt.calls()
    );
    assert!(
        todo_claim_session(&project, "prep-allowed")?.is_some(),
        "prep-phase todo must dispatch normally while work-phase pickup is paused"
    );
    assert_eq!(
        event_activations_by_type(&project, "runner.attention.raised")?,
        1,
        "unrelated standing-agent event delivery must continue during disk shortage"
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

    let status = events_status_json(&project)?;
    assert_eq!(status["disk_headroom"]["standing"], "stalled");
    let latest = &status["disk_headroom"]["latest_stall"];
    assert_eq!(latest["occurrence_id"], occ_id.as_str());
    assert_eq!(latest["open"], true);
    assert_eq!(latest["volume"]["resolved"]["resolution"], "home");
    let dirs = latest["directories"]
        .as_array()
        .ok_or("expected directories array in events status")?;
    assert!(
        !dirs.is_empty() && dirs.len() <= 8,
        "events status must surface a bounded directory summary: {dirs:?}"
    );
    for entry in dirs {
        let label = entry["label"]
            .as_str()
            .ok_or("directory entry missing label")?;
        assert!(
            is_valid_root_label(label),
            "every ranked label must fit the opaque grammar: {label}"
        );
    }

    let alerts = project.rt.notifications();
    assert_eq!(
        alerts.len(),
        1,
        "repeated ticks under persistent shortage must deliver exactly one operator alert: {alerts:?}"
    );
    let alert = &alerts[0];
    assert!(
        alert.chars().count() <= MAX_ALERT_REFERENCE_CHARS,
        "alert must stay bounded: {alert}"
    );
    let expected_top = dirs
        .iter()
        .map(|entry| {
            format!(
                "{}:{}",
                entry["label"].as_str().unwrap_or_default(),
                entry["size_gib"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let dev_str = latest["volume"]["device"]
        .as_u64()
        .ok_or("missing volume device in status")?
        .to_string();
    let avail_gib_str = latest["available_gib"]
        .as_str()
        .ok_or("missing available_gib in status")?;
    let floor_gib_str = latest["floor_gib"]
        .as_str()
        .ok_or("missing floor_gib in status")?;
    let normalized_alert = alert
        .replace(occ_id, "[OCCURRENCE_ID]")
        .replace(&format!("dev={dev_str}"), "dev=[DEV]")
        .replace(&format!("avail={avail_gib_str}"), "avail=[AVAIL]")
        .replace(&format!("floor={floor_gib_str}"), "floor=[FLOOR]")
        .replace(&format!("top={expected_top}"), "top=[TOP]");
    insta::assert_snapshot!(
        normalized_alert,
        @"disk-headroom occ=[OCCURRENCE_ID] dev=[DEV] root=home avail=[AVAIL] floor=[FLOOR] top=[TOP] partial=false inspect=instrukt events status"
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
    assert!(
        has_open_session_binding(&project, "waiting-work", &resumed_sid)?,
        "resumed session must be bound to waiting-work"
    );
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

struct RunnerGuard(std::process::Child);

impl RunnerGuard {
    fn spawn(env: &crate::common::TestEnv) -> Result<Self, Box<dyn std::error::Error>> {
        let child = env
            .command(Path::new(env!("CARGO_BIN_EXE_instrukt")), env.home())
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        Ok(Self(child))
    }

    fn stop(mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for RunnerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct HostPressureEventRow {
    id: String,
    name: String,
    envelope: String,
}

fn host_pressure_events(
    project: &Tracked,
) -> Result<Vec<HostPressureEventRow>, Box<dyn std::error::Error>> {
    let db_path = project.env.instrukt_home().join("state/instrukt.db");
    if !db_path.exists() {
        return Ok(Vec::new());
    }
    let db = Connection::open(db_path)?;
    let mut stmt = db.prepare(
        "SELECT id, name, envelope FROM events \
         WHERE name IN ('instrukt.upkeep.host_pressure.stalled', 'instrukt.upkeep.host_pressure.recovered') \
         ORDER BY seq",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok(HostPressureEventRow {
                id: row.get(0)?,
                name: row.get(1)?,
                envelope: row.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

// spec: project/instrukt/spec/feature/runner/host-resource-admission UC-HRA4
#[test]
fn sustained_host_pressure_wakes_inspector_once_and_recovers_once()
-> Result<(), Box<dyn std::error::Error>> {
    use std::time::Duration;

    use crate::common::clock::OperatorClock;
    use crate::common::t3_readiness::_room;
    use crate::common::wait_until;

    /// Sequential happens-before barrier against `pressure-watch`:
    /// `stream_while_polling` sends `Ack` before invoking `on_event`, then
    /// reads the next chunk only after `on_event` finishes. Sending a follow-up
    /// `io` toggle (ignored by compute/disk pressure) and waiting for its `Ack`
    /// proves the preceding reading was fully observed and evaluated.
    struct PressureSync {
        io_high: bool,
    }

    impl PressureSync {
        fn barrier(&mut self, env: &crate::common::TestEnv, label: &str) {
            let before = _room::acked_count(env);
            self.io_high = !self.io_high;
            _room::grade(env, "io", if self.io_high { "elevated" } else { "none" });
            wait_until(label, Duration::from_secs(20), || {
                _room::acked_count(env) > before
            });
        }

        fn apply(&mut self, env: &crate::common::TestEnv, updates: &[(&str, &str)], label: &str) {
            let before = _room::acked_count(env);
            _room::grades(env, updates);
            wait_until(label, Duration::from_secs(20), || {
                _room::acked_count(env) > before
            });
            self.barrier(env, label);
        }

        fn evaluate_current_clock(&mut self, env: &crate::common::TestEnv, label: &str) {
            // First toggle triggers `evaluate_reading` at the new clock value;
            // second toggle's `Ack` proves that evaluation finished.
            self.barrier(env, label);
            self.barrier(env, label);
        }
    }

    let mut project = Tracked::new(false);
    let mut clock = OperatorClock::on(&mut project.env, "2030-05-01T10:00:00Z");
    project.env.place_platform_project();
    project.repo.write(
        "docs/domain/acme/procedure/inspect-pressure.md",
        &snippet(
            "procedure",
            "Inspect host pressure",
            "Diagnose sustained host processor or memory overload.",
            "role: installation-inspector\nsubscription_home: platform\nsubscriptions: [instrukt.upkeep.host_pressure.*]\n",
            &[],
            "Inspect live processes and sessions causing overload.\n",
        ),
    );
    project
        .repo
        .commit("docs: subscribe installation-inspector to host pressure");
    project.repo.git(["push", "--quiet", "origin", "main"]);
    sync(&project.env, &project.repo);

    // Before `instrukt run` creates `state/instrukt.db`, `events status` must
    // report healthy host-pressure standing without creating the state store.
    let state_dir = project.env.instrukt_home().join("state");
    std::fs::create_dir_all(&state_dir)?;
    std::fs::write(state_dir.join("machine-id"), "0011223344556677\n")?;
    let db_path = state_dir.join("instrukt.db");
    assert!(!db_path.exists());
    let initial_status = events_status_json(&project)?;
    assert_eq!(initial_status["host_pressure"]["standing"], "healthy");
    assert!(initial_status["host_pressure"]["latest_stall"].is_null());
    assert!(
        !db_path.exists(),
        "events status must not create state/instrukt.db when absent"
    );

    // Ensure the fake T3 readiness server is listening and starts calm before `run`.
    _room::grade(&project.env, "cpu", "none");
    let runner = RunnerGuard::spawn(&project.env)?;

    // Wait for `instrukt run` to initialize its state store AND for its
    // standing `pressure-watch` to open and acknowledge its initial reading.
    wait_until(
        "runner initial state and pressure watch stream open",
        Duration::from_secs(20),
        || db_path.exists() && _room::stream_count(&project.env) >= 1,
    );
    let mut sync_watch = PressureSync { io_high: false };
    sync_watch.barrier(&project.env, "initial calm reading processed");

    // 1. Brief `severe` below the 3-minute sustained threshold followed by calm
    //    must emit zero events and wake nobody.
    sync_watch.apply(&project.env, &[("cpu", "severe")], "step 1 cpu severe");
    clock.advance_seconds(120);
    sync_watch.evaluate_current_clock(&project.env, "step 1 evaluate at +120s");
    assert!(
        host_pressure_events(&project)?.is_empty(),
        "severe below 3 minutes must not open an episode"
    );
    assert_eq!(project.rt.started_count(), 0);
    sync_watch.apply(&project.env, &[("cpu", "none")], "step 1 cpu calm");
    clock.advance_seconds(120);
    sync_watch.evaluate_current_clock(&project.env, "step 1 evaluate calm at +240s");
    assert!(
        host_pressure_events(&project)?.is_empty(),
        "returning to calm before 3 minutes must reset the streak"
    );

    // 2. Sustained `disk` severe is excluded from `HostPressure` (disk keeps
    //    its own `disk_headroom` route).
    sync_watch.apply(&project.env, &[("disk", "severe")], "step 2 disk severe");
    clock.advance_seconds(240);
    sync_watch.evaluate_current_clock(&project.env, "step 2 evaluate disk severe at +240s");
    assert!(
        host_pressure_events(&project)?.is_empty(),
        "disk pressure must never open a host_pressure episode"
    );
    sync_watch.apply(&project.env, &[("disk", "none")], "step 2 disk calm");

    // 3. Sustained `cpu` severe past 3 minutes opens one `stalled` episode via
    //    the idle stream poll (no further grade change needed) and wakes
    //    `installation-inspector` once without alerting the operator.
    sync_watch.apply(&project.env, &[("cpu", "severe")], "step 3 cpu severe");
    clock.advance_seconds(185);
    wait_until(
        "host_pressure.stalled recorded and delivered to inspector",
        Duration::from_secs(20),
        || {
            host_pressure_events(&project).is_ok_and(|events| events.len() == 1)
                && project.rt.started_count() == 1
        },
    );
    let stalled_events = host_pressure_events(&project)?;
    assert_eq!(stalled_events.len(), 1);
    assert_eq!(
        stalled_events[0].name,
        "instrukt.upkeep.host_pressure.stalled"
    );
    let stalled_envelope: Value = serde_json::from_str(&stalled_events[0].envelope)?;
    let stalled_payload = &stalled_envelope["data"];
    assert_eq!(stalled_payload["strains"], serde_json::json!(["processor"]));
    assert!(stalled_payload["since"].is_string());
    assert!(stalled_payload["stuck_state"].is_string());

    let inspector = project
        .rt
        .fake()
        .threads()
        .into_iter()
        .next()
        .ok_or("expected installation-inspector thread")?;
    assert_eq!(project.rt.message_count(&inspector), 1);
    assert!(
        project.rt.notifications().is_empty(),
        "host_pressure.stalled must route to installation-inspector, never direct operator-alert"
    );
    let stalled_status = events_status_json(&project)?;
    assert_eq!(stalled_status["host_pressure"]["standing"], "stalled");
    assert_eq!(
        stalled_status["host_pressure"]["latest_stall"]["open"],
        true
    );
    assert_eq!(
        stalled_status["host_pressure"]["latest_stall"]["occurrence_id"],
        stalled_events[0].id.as_str()
    );

    // 4. Atomic strain shift (`cpu` -> `memory`), drop to `elevated`,
    //    re-escalation to `severe`, a broken stream, and a runner restart must
    //    neither emit a second `stalled` nor spuriously close the episode.
    sync_watch.apply(
        &project.env,
        &[("cpu", "none"), ("memory", "severe")],
        "step 4 atomic cpu->memory shift",
    );
    clock.advance_seconds(200);
    sync_watch.evaluate_current_clock(&project.env, "step 4 evaluate memory severe");
    assert_eq!(host_pressure_events(&project)?.len(), 1);
    assert_eq!(project.rt.message_count(&inspector), 1);

    sync_watch.apply(
        &project.env,
        &[("memory", "elevated")],
        "step 4 memory elevated",
    );
    clock.advance_seconds(200);
    sync_watch.evaluate_current_clock(&project.env, "step 4 evaluate memory elevated");
    assert_eq!(
        host_pressure_events(&project)?.len(),
        1,
        "elevated must keep the open episode active without emitting recovered"
    );
    assert_eq!(
        events_status_json(&project)?["host_pressure"]["standing"],
        "stalled"
    );

    sync_watch.apply(
        &project.env,
        &[("memory", "severe")],
        "step 4 memory re-escalated severe",
    );
    clock.advance_seconds(200);
    sync_watch.evaluate_current_clock(&project.env, "step 4 evaluate re-escalated severe");
    assert_eq!(host_pressure_events(&project)?.len(), 1);
    assert_eq!(project.rt.message_count(&inspector), 1);

    // Stream break during an open episode must leave standing unchanged and
    // surface the broken worker in `events status`.
    let drops_before = _room::dropped_count(&project.env);
    _room::stream_off(&project.env, true);
    wait_until(
        "pressure-watch observes broken stream",
        Duration::from_secs(20),
        || {
            _room::dropped_count(&project.env) > drops_before
                && events_status_json(&project).is_ok_and(|status| {
                    status["workers"].as_array().is_some_and(|workers| {
                        workers.iter().any(|w| w["worker"] == "pressure-watch")
                    })
                })
        },
    );
    assert_eq!(
        host_pressure_events(&project)?.len(),
        1,
        "broken pressure connection must neither open nor close an episode"
    );
    _room::stream_off(&project.env, false);

    // Restart `instrukt run` while still overloaded: wait for the new process's
    // pressure watch to connect, evaluate past 3m, and assert zero duplicates.
    let streams_before_restart = _room::stream_count(&project.env);
    runner.stop();
    let _restarted = RunnerGuard::spawn(&project.env)?;
    wait_until(
        "restarted runner pressure watch stream open",
        Duration::from_secs(20),
        || _room::stream_count(&project.env) > streams_before_restart,
    );
    sync_watch.barrier(&project.env, "step 4 restarted initial severe processed");
    clock.advance_seconds(200);
    sync_watch.evaluate_current_clock(&project.env, "step 4 evaluate restarted severe at +200s");
    assert_eq!(host_pressure_events(&project)?.len(), 1);
    assert_eq!(project.rt.message_count(&inspector), 1);

    // 5. Return to `none` on both processor and memory emits one `recovered`
    //    and wakes the inspector once more.
    _room::grades(&project.env, &[("memory", "none")]);
    wait_until(
        "host_pressure.recovered recorded and delivered to inspector",
        Duration::from_secs(20),
        || {
            host_pressure_events(&project).is_ok_and(|events| events.len() == 2)
                && project.rt.message_count(&inspector) == 2
        },
    );
    let final_events = host_pressure_events(&project)?;
    assert_eq!(final_events.len(), 2);
    assert_eq!(
        final_events[1].name,
        "instrukt.upkeep.host_pressure.recovered"
    );
    assert_eq!(project.rt.started_count(), 1);
    assert_eq!(project.rt.message_count(&inspector), 2);
    assert!(project.rt.notifications().is_empty());

    let recovered_status = events_status_json(&project)?;
    assert_eq!(recovered_status["host_pressure"]["standing"], "healthy");
    assert_eq!(
        recovered_status["host_pressure"]["latest_stall"]["open"],
        false
    );
    assert_eq!(
        recovered_status["host_pressure"]["latest_stall"]["occurrence_id"],
        final_events[0].id.as_str()
    );
    Ok(())
}

#[test]
fn tick_host_pressure_uses_severe_since_and_records_even_when_dispatch_lock_is_held()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::common::clock::OperatorClock;
    use crate::common::t3_readiness::_room;

    let mut project = Tracked::without_nats(false);
    let mut clock = OperatorClock::on(&mut project.env, "2030-05-01T12:00:00Z");

    // Hold the dispatch lock so `tick` cannot enter dispatch and returns busy.
    let home = instrukt_core::home::Home::at_user_home(project.env.home().to_path_buf());
    let _dispatch_lock = instrukt_runner::keyed::RuntimeInvocation::try_acquire(&home)?
        .ok_or("expected to acquire test dispatch lock")?;

    let since: jiff::Timestamp = "2030-05-01T11:55:00Z".parse()?;
    _room::grade_since(&project.env, "cpu", "severe", Some(since.as_millisecond()));

    // Tick evaluates host pressure before taking the dispatch lock.
    project.tick().success();
    let events = host_pressure_events(&project)?;
    assert_eq!(
        events.len(),
        1,
        "tick must record sustained host_pressure.stalled even while the dispatch lock is held"
    );
    assert_eq!(events[0].name, "instrukt.upkeep.host_pressure.stalled");

    // Recovery closes the episode once processor and memory return to `none`.
    clock.advance_seconds(60);
    _room::grade(&project.env, "cpu", "none");
    project.tick().success();
    let events = host_pressure_events(&project)?;
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].name, "instrukt.upkeep.host_pressure.recovered");
    Ok(())
}
