//! Safe retirement of superseded `backups/pre-migrate-*` recovery copies
//! (`project/instrukt/spec/feature/runner/module-installation`).
//!
//! Only a completed healthy writing upgrade (or a verified healthy post-install
//! self-update assessment) may retire strictly older installer-owned snapshots.
//! Lock order is always nonblocking `self-update.lock` -> `installation.lock`,
//! released before bulk reclamation of detached trees.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use instrukt_core::fsx::{self, LockGuard};
use instrukt_core::home::Home;
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::_upgrade::WriterLayout;
use super::{Report, Request};
use crate::self_update::{RecordedFailureStage, SelfUpdateState, UpdateOutcome, read_state};

/// Highest allocator attempt suffix accepted by both writer and retirement.
pub(super) const MAX_BACKUP_ATTEMPTS: u32 = 1000;
const SNAPSHOT_PREFIX: &str = "pre-migrate-";
const RETIRE_STAGING_PREFIX: &str = ".pre-migrate-retire-";

/// Exact installer-owned recovery generation identity ordered by UTC timestamp
/// then numeric attempt ordinal (`1` for unsuffixed, `2..=1000` for suffixed).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct BackupGeneration {
    timestamp: Timestamp,
    attempt: u32,
}

impl BackupGeneration {
    pub(super) fn new(timestamp: Timestamp, attempt: u32) -> Option<Self> {
        let whole = Timestamp::from_second(timestamp.as_second()).ok()?;
        (1..=MAX_BACKUP_ATTEMPTS)
            .contains(&attempt)
            .then_some(Self {
                timestamp: whole,
                attempt,
            })
    }

    pub(super) fn dir_name(&self) -> String {
        let stamp = self.timestamp.strftime("%Y%m%dT%H%M%SZ");
        if self.attempt == 1 {
            format!("{SNAPSHOT_PREFIX}{stamp}")
        } else {
            format!("{SNAPSHOT_PREFIX}{stamp}-{}", self.attempt)
        }
    }

    pub(super) fn parse_name(name: &str) -> Option<Self> {
        let rest = name.strip_prefix(SNAPSHOT_PREFIX)?;
        if rest.len() < 16 || !rest.is_ascii() {
            return None;
        }
        let (stamp, tail) = rest.split_at(16);
        let attempt = if tail.is_empty() {
            1
        } else {
            let digits = tail.strip_prefix('-')?;
            if digits.is_empty()
                || digits.starts_with('0')
                || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let parsed: u32 = digits.parse().ok()?;
            if !(2..=MAX_BACKUP_ATTEMPTS).contains(&parsed) {
                return None;
            }
            parsed
        };
        let bytes = stamp.as_bytes();
        if bytes[8] != b'T' || bytes[15] != b'Z' {
            return None;
        }
        let dt = jiff::civil::DateTime::new(
            stamp[0..4].parse().ok()?,
            stamp[4..6].parse().ok()?,
            stamp[6..8].parse().ok()?,
            stamp[9..11].parse().ok()?,
            stamp[11..13].parse().ok()?,
            stamp[13..15].parse().ok()?,
            0,
        )
        .ok()?;
        let generation = Self {
            timestamp: dt.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp(),
            attempt,
        };
        (generation.dir_name() == name).then_some(generation)
    }
}

struct BackupsRoot {
    path: PathBuf,
    dev: u64,
    euid: u32,
    layout: WriterLayout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: Timestamp,
    ctime: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SnapshotFingerprint {
    dir_dev: u64,
    dir_ino: u64,
    dir_btime: Option<Timestamp>,
    dir_ctime: Timestamp,
    dir_mtime: Timestamp,
    state_db: Option<FileFingerprint>,
    payload_times: Vec<(Option<Timestamp>, Timestamp)>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Inventory {
    recognized: BTreeMap<BackupGeneration, SnapshotFingerprint>,
    ambiguous: BTreeSet<BackupGeneration>,
}

/// Pre-assessment retirement plan revalidated under `installation.lock` after
/// self-update persists a healthy settlement.
#[derive(Debug, Clone)]
pub(crate) struct RetirementPlan {
    keep: BackupGeneration,
    expected: Inventory,
    targets: Vec<(BackupGeneration, u64, u64)>,
}

/// Retires strictly older installer-owned recovery copies after a healthy
/// writing `instrukt install`, deferring whenever self-update holds its lock
/// or records pending/unhealthy/unreadable standing.
pub(super) fn retire_after_direct_install(
    request: &Request<'_>,
    pinned: &BackupGeneration,
    notices: &mut Vec<String>,
) {
    // Nonblocking self-update exclusion first: never block a child install
    // while an updating parent holds `self-update.lock` waiting for it.
    let su_lock = match LockGuard::try_acquire(&request.home.self_update_lock_file()) {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            tracing::debug!(
                event = "pre_migrate_backup_rotation_deferred",
                reason = "self_update_lock_busy"
            );
            return;
        }
        Err(err) => return log_skip("self_update_lock_error", &err.to_string()),
    };
    if let Err(reason) = try_direct_retire(request, pinned, su_lock, notices) {
        log_skip("direct_install_skipped", &reason);
    }
}

fn try_direct_retire(
    request: &Request<'_>,
    pinned: &BackupGeneration,
    su_lock: LockGuard,
    notices: &mut Vec<String>,
) -> Result<(), String> {
    match read_state(request.home) {
        Ok(None) => {}
        Ok(Some(state)) if direct_install_allowed(&state) => {}
        Ok(Some(_)) => return Err("self-update standing is not settled".into()),
        Err(err) => return Err(format!("self-update state unreadable: {err}")),
    }
    let inst_lock = LockGuard::try_acquire(&request.home.locks_dir().join("installation.lock"))
        .map_err(|err| format!("installation lock error: {err}"))?
        .ok_or_else(|| "installation lock busy".to_owned())?;

    // Reinspect under installation.lock so a stale result across locks cannot
    // authorize deletion when stores or configuration still have findings.
    let inspected = request
        .migrations
        .inspect(request.home, request.company, false)
        .map_err(|err| format!("post-converge reinspect failed: {err}"))?;
    let mut check_report = Report::default();
    inspected.findings(&mut check_report);
    if !check_report.healthy() {
        return Err(format!(
            "post-converge reinspect reported {} findings",
            check_report.findings.len()
        ));
    }

    let Some(root) = confined_backups_root(request.home)? else {
        return Ok(());
    };
    let inventory = scan_inventory(&root)?;
    if !inventory.recognized.contains_key(pinned) {
        return Err(format!(
            "pinned snapshot {} missing or ambiguous",
            pinned.dir_name()
        ));
    }
    let targets = older_targets(&inventory, |generation| generation < pinned);
    if !targets.is_empty() {
        detach_and_reclaim(
            &root,
            pinned,
            &targets,
            (inst_lock, Some(su_lock)),
            Some(notices),
        );
    }
    Ok(())
}

/// Captures ephemeral pre-convergence snapshot inventory before self-update
/// runs `invoke_install`. Logs and returns `None` if `backups/` is unsafe or unreadable.
pub(crate) fn capture_baseline(home: &Home) -> Option<Inventory> {
    scan_home_inventory(home, "self_update_baseline", true)
}

/// Compares pre- and post-`invoke_install` inventories to identify one unambiguous
/// new private snapshot while protecting any earlier state copy touched by repair.
pub(crate) fn identify_inline_successor(
    home: &Home,
    baseline: Option<Inventory>,
) -> Option<RetirementPlan> {
    let before = baseline?;
    let after = scan_home_inventory(home, "self_update_inline_select", false)?;
    if after.ambiguous != before.ambiguous {
        return None;
    }
    for (generation, prev) in &before.recognized {
        let curr = after.recognized.get(generation)?;
        if curr.dir_dev != prev.dir_dev
            || curr.dir_ino != prev.dir_ino
            || curr.state_db != prev.state_db
        {
            return None;
        }
    }
    let mut added = after
        .recognized
        .keys()
        .filter(|generation| !before.recognized.contains_key(*generation));
    let keep = added.next()?.clone();
    if added.next().is_some() {
        return None;
    }
    let targets = older_targets(&after, |generation| {
        before.recognized.contains_key(generation) && generation < &keep
    });
    (!targets.is_empty()).then_some(RetirementPlan {
        keep,
        expected: after,
        targets,
    })
}

/// Identifies one unambiguous recovery snapshot written during a restarted
/// `Assess` interval `[installed_at, now]`, corroborated by filesystem creation
/// and change evidence while retaining the entire start second and any repaired copy.
pub(crate) fn identify_restart_successor(
    home: &Home,
    installed_at: Timestamp,
    now: Timestamp,
) -> Option<RetirementPlan> {
    let start_sec = Timestamp::from_second(installed_at.as_second()).ok()?;
    let end_sec = Timestamp::from_second(now.as_second()).ok()?;
    if now < installed_at || end_sec < start_sec {
        return None;
    }
    let after = scan_home_inventory(home, "self_update_restart_select", false)?;
    if after.ambiguous.iter().any(|g| g.timestamp >= start_sec)
        || after.recognized.keys().any(|g| g.timestamp > end_sec)
    {
        return None;
    }
    let mut in_interval = after
        .recognized
        .iter()
        .filter(|(g, _)| g.timestamp >= start_sec && g.timestamp <= end_sec);
    let (keep, keep_fp) = in_interval.next()?;
    if in_interval.next().is_some() {
        return None;
    }
    let in_window = |ts: Timestamp| ts >= start_sec && ts <= now;
    let dir_corroborated = in_window(keep_fp.dir_ctime)
        && in_window(keep_fp.dir_mtime)
        && keep_fp.dir_btime.is_none_or(in_window);
    let payload_corroborated = keep_fp
        .payload_times
        .iter()
        .any(|(btime, ctime)| in_window(*ctime) && btime.is_none_or(in_window));
    if !dir_corroborated || !payload_corroborated {
        return None;
    }
    let repaired_earlier = after
        .recognized
        .iter()
        .filter(|(g, _)| g.timestamp < start_sec)
        .any(|(_, fp)| fp.state_db.as_ref().is_some_and(|db| db.mtime >= start_sec));
    if repaired_earlier {
        return None;
    }
    let targets = older_targets(&after, |g| g.timestamp < start_sec);
    (!targets.is_empty()).then_some(RetirementPlan {
        keep: keep.clone(),
        expected: after,
        targets,
    })
}

/// Revalidates `plan` under `installation.lock` (while caller holds
/// `self-update.lock`) after healthy settlement persisted, then detaches and
/// reclaims superseded snapshots after dropping `installation.lock`.
pub(crate) fn retire_after_self_update(home: &Home, plan: RetirementPlan) {
    let inst_lock = match LockGuard::try_acquire(&home.locks_dir().join("installation.lock")) {
        Ok(Some(guard)) => guard,
        Ok(None) => return log_skip("self_update_rotation_skipped", "installation lock busy"),
        Err(err) => return log_skip("self_update_rotation_skipped", &err.to_string()),
    };
    let root = match confined_backups_root(home) {
        Ok(Some(root)) => root,
        Ok(None) => return,
        Err(reason) => return log_skip("self_update_rotation_skipped", &reason),
    };
    match scan_inventory(&root) {
        Ok(current) if current == plan.expected => {
            detach_and_reclaim(&root, &plan.keep, &plan.targets, (inst_lock, None), None);
        }
        Ok(_) => log_skip(
            "self_update_rotation_skipped",
            "backups inventory changed during assessment",
        ),
        Err(reason) => log_skip("self_update_rotation_skipped", &reason),
    }
}

fn direct_install_allowed(state: &SelfUpdateState) -> bool {
    state.pending_convergence.is_none()
        && state
            .assessment
            .is_none_or(|a| a == UpdateAssessment::Healthy)
        && !(state.last_outcome == Some(UpdateOutcome::Failed)
            && matches!(
                state.failure_stage.map(RecordedFailureStage::stage),
                Some(UpdateFailureStage::Converge | UpdateFailureStage::Assessment)
            ))
}

fn older_targets(
    inventory: &Inventory,
    predicate: impl Fn(&BackupGeneration) -> bool,
) -> Vec<(BackupGeneration, u64, u64)> {
    inventory
        .recognized
        .iter()
        .filter(|(g, _)| predicate(g))
        .map(|(g, fp)| (g.clone(), fp.dir_dev, fp.dir_ino))
        .collect()
}

fn confined_backups_root(home: &Home) -> Result<Option<BackupsRoot>, String> {
    let path = fsx::confined(home.root(), Path::new("backups"))
        .map_err(|err| format!("backups root confinement failed: {err}"))?;
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("cannot inspect backups root: {err}")),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("backups root is not a real directory".into());
    }
    let euid = rustix::process::geteuid().as_raw();
    if meta.uid() != euid {
        return Err("backups root is not owned by the active user".into());
    }
    Ok(Some(BackupsRoot {
        path,
        dev: meta.dev(),
        euid,
        layout: WriterLayout::for_home(home),
    }))
}

fn scan_inventory(root: &BackupsRoot) -> Result<Inventory, String> {
    let mut inventory = Inventory::default();
    let entries = std::fs::read_dir(&root.path)
        .map_err(|err| format!("cannot enumerate backups root: {err}"))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("incomplete backups enumeration: {err}"))?;
        let file_name = entry.file_name();
        let Some(generation) = file_name.to_str().and_then(BackupGeneration::parse_name) else {
            continue;
        };
        let path = root.path.join(&file_name);
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|err| format!("cannot inspect snapshot {}: {err}", generation.dir_name()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("refusing symbolic link {}", generation.dir_name()));
        }
        if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
            inventory.ambiguous.insert(generation);
            continue;
        }
        if meta.dev() != root.dev || meta.uid() != root.euid {
            return Err(format!(
                "refusing unsafe snapshot {}",
                generation.dir_name()
            ));
        }
        let mut scan = TreeScan {
            all_recognized: true,
            ..TreeScan::default()
        };
        inspect_tree(&path, Path::new(""), root, &mut scan)?;
        if scan.file_count == 0 || !scan.all_recognized {
            inventory.ambiguous.insert(generation);
            continue;
        }
        inventory.recognized.insert(
            generation,
            SnapshotFingerprint {
                dir_dev: meta.dev(),
                dir_ino: meta.ino(),
                dir_btime: meta.created().ok().and_then(system_time_to_timestamp),
                dir_ctime: meta_ctime(&meta)?,
                dir_mtime: meta_mtime(&meta)?,
                state_db: scan.state_db,
                payload_times: scan.payload_times,
            },
        );
    }
    Ok(inventory)
}

#[derive(Default)]
struct TreeScan {
    file_count: usize,
    all_recognized: bool,
    state_db: Option<FileFingerprint>,
    payload_times: Vec<(Option<Timestamp>, Timestamp)>,
}

fn inspect_tree(
    dir: &Path,
    rel_dir: &Path,
    root: &BackupsRoot,
    scan: &mut TreeScan,
) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|err| format!("cannot read snapshot directory: {err}"))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("incomplete snapshot enumeration: {err}"))?;
        let name = entry.file_name();
        let rel = rel_dir.join(&name);
        let path = dir.join(&name);
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|err| format!("cannot inspect snapshot entry: {err}"))?;
        if meta.file_type().is_symlink() || meta.dev() != root.dev || meta.uid() != root.euid {
            return Err("refusing unsafe entry inside snapshot".into());
        }
        if meta.is_dir() {
            if rel_dir.as_os_str().is_empty()
                && !name
                    .to_str()
                    .is_some_and(|n| root.layout.recognizes_top_dir(n))
            {
                scan.all_recognized = false;
            }
            inspect_tree(&path, &rel, root, scan)?;
        } else if meta.is_file() {
            // Confirm readability without reading multi-GB database payloads.
            let _ = std::fs::File::open(&path)
                .map_err(|err| format!("snapshot payload unreadable: {err}"))?;
            scan.file_count += 1;
            if !root.layout.recognizes_file(&rel) {
                scan.all_recognized = false;
            } else {
                let ctime = meta_ctime(&meta)?;
                let btime = meta.created().ok().and_then(system_time_to_timestamp);
                scan.payload_times.push((btime, ctime));
                if root.layout.is_state_db(&rel) {
                    scan.state_db = Some(FileFingerprint {
                        dev: meta.dev(),
                        ino: meta.ino(),
                        len: meta.len(),
                        mtime: meta_mtime(&meta)?,
                        ctime,
                    });
                }
            }
        } else {
            return Err("refusing non-regular entry inside snapshot".into());
        }
    }
    Ok(())
}

fn system_time_to_timestamp(time: SystemTime) -> Option<Timestamp> {
    Timestamp::try_from(time).ok()
}

fn meta_mtime(meta: &std::fs::Metadata) -> Result<Timestamp, String> {
    meta.modified()
        .ok()
        .and_then(system_time_to_timestamp)
        .ok_or_else(|| "snapshot entry modification time unreadable".to_owned())
}

fn meta_ctime(meta: &std::fs::Metadata) -> Result<Timestamp, String> {
    let nanos = i32::try_from(meta.ctime_nsec()).map_err(|_| "invalid ctime nanos".to_owned())?;
    Timestamp::new(meta.ctime(), nanos).map_err(|err| format!("invalid ctime: {err}"))
}

fn detach_and_reclaim(
    root: &BackupsRoot,
    kept: &BackupGeneration,
    targets: &[(BackupGeneration, u64, u64)],
    locks: (LockGuard, Option<LockGuard>),
    mut notices: Option<&mut Vec<String>>,
) {
    let mut staging = match crate::backup::StagingDir::create(&root.path, RETIRE_STAGING_PREFIX) {
        Ok(staging) => staging,
        Err(err) => return report_error("detach", &kept.dir_name(), &err.to_string(), notices),
    };
    let mut detached = Vec::new();
    let mut detach_err = None;
    for (generation, expected_dev, expected_ino) in targets {
        let name = generation.dir_name();
        let src = root.path.join(&name);
        let dest = staging.path().join(&name);
        let valid_src = std::fs::symlink_metadata(&src).is_ok_and(|m| {
            !m.file_type().is_symlink()
                && m.is_dir()
                && m.dev() == root.dev
                && m.uid() == root.euid
                && m.dev() == *expected_dev
                && m.ino() == *expected_ino
                && m.permissions().mode() & 0o077 == 0
        });
        let free_dest = std::fs::symlink_metadata(&dest)
            .err()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if !valid_src || !free_dest {
            detach_err = Some((
                name,
                "snapshot or staging slot changed before detach".into(),
            ));
            break;
        }
        if let Err(err) = fsx::rename(&src, &dest) {
            detach_err = Some((name, err.to_string()));
            break;
        }
        detached.push((name, dest));
    }
    // Release locks before bulk recursive reclamation of detached trees.
    drop(locks);

    let mut retired = 0usize;
    let mut reclaim_err = None;
    for (name, dest) in &detached {
        match fsx::remove_dir_all(dest) {
            Ok(()) => retired += 1,
            Err(err) => {
                reclaim_err = Some((name.clone(), err.to_string()));
                break;
            }
        }
    }
    if reclaim_err.is_none()
        && let Err(err) = fsx::remove_dir(staging.path())
        && err.kind() != std::io::ErrorKind::NotFound
    {
        reclaim_err = Some((RETIRE_STAGING_PREFIX.to_owned(), err.to_string()));
    }
    // Always suppress Drop removal: on error partial remains stay in private
    // staging for inspection; on success the empty staging dir is already gone.
    staging.keep();

    if let Some((id, err)) = detach_err {
        report_error("detach", &id, &err, notices.as_deref_mut());
    }
    if let Some((id, err)) = reclaim_err {
        report_error("reclaim", &id, &err, notices);
    }
    if retired > 0 {
        tracing::info!(event = "pre_migrate_backups_rotated", retired, kept = %kept.dir_name());
    }
}

fn scan_home_inventory(home: &Home, stage: &'static str, allow_missing: bool) -> Option<Inventory> {
    let result = confined_backups_root(home).and_then(|opt| match opt {
        Some(root) => scan_inventory(&root).map(Some),
        None => Ok(allow_missing.then(Inventory::default)),
    });
    match result {
        Ok(inventory) => inventory,
        Err(reason) => {
            log_skip(stage, &reason);
            None
        }
    }
}

fn log_skip(stage: &'static str, reason: &str) {
    tracing::warn!(event = "pre_migrate_backup_rotation_skipped", stage, reason);
}

fn report_error(
    stage: &'static str,
    snapshot: &str,
    error: &str,
    notices: Option<&mut Vec<String>>,
) {
    tracing::warn!(
        event = "pre_migrate_backup_rotation_failed",
        stage,
        snapshot,
        error
    );
    if let Some(notices) = notices {
        notices.push(format!(
            "pre-migration backup cleanup failed at {stage} for {snapshot}: {error}"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_private_snapshot(root: &Path, name: &str, with_db: bool) -> PathBuf {
        std::fs::create_dir_all(root).unwrap();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(dir.join("instrukt.yaml"), "schema_version: 9\n").unwrap();
        if with_db {
            let state = dir.join("state");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::write(state.join("instrukt.db"), b"sqlite-bytes").unwrap();
        }
        dir
    }

    #[test]
    fn generation_name_round_trips_and_orders_attempts_numerically() {
        let base = BackupGeneration::parse_name("pre-migrate-20261217T030000Z").unwrap();
        let second = BackupGeneration::parse_name("pre-migrate-20261217T030000Z-2").unwrap();
        let tenth = BackupGeneration::parse_name("pre-migrate-20261217T030000Z-10").unwrap();
        let max = BackupGeneration::parse_name("pre-migrate-20261217T030000Z-1000").unwrap();
        assert_eq!(base.dir_name(), "pre-migrate-20261217T030000Z");
        assert_eq!(second.dir_name(), "pre-migrate-20261217T030000Z-2");
        assert_eq!(tenth.dir_name(), "pre-migrate-20261217T030000Z-10");
        assert!(base < second && second < tenth && tenth < max);
    }

    #[test]
    fn generation_parser_rejects_invalid_calendar_date() {
        assert!(BackupGeneration::parse_name("pre-migrate-20260230T000000Z").is_none());
    }

    #[test]
    fn generation_parser_rejects_leading_zero_attempt_suffix() {
        assert!(BackupGeneration::parse_name("pre-migrate-20261217T030000Z-02").is_none());
    }

    #[test]
    fn generation_parser_rejects_attempt_suffix_outside_allocator_range() {
        assert!(BackupGeneration::parse_name("pre-migrate-20261217T030000Z-1").is_none());
        assert!(BackupGeneration::parse_name("pre-migrate-20261217T030000Z-1001").is_none());
    }

    #[test]
    fn generation_parser_rejects_non_numeric_suffix() {
        assert!(BackupGeneration::parse_name("pre-migrate-20261217T030000Z-extra").is_none());
    }

    #[test]
    fn generation_parser_rejects_missing_timestamp() {
        assert!(BackupGeneration::parse_name("pre-migrate-backup").is_none());
    }

    #[test]
    fn inventory_recognizes_writer_machine_deployment_and_sqlite_payloads() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let root_dir = home.root().join("backups");
        let snap = write_private_snapshot(&root_dir, "pre-migrate-20260101T000000Z", true);
        std::fs::write(snap.join("state/agents-deployment.json"), "{}\n").unwrap();
        std::fs::write(snap.join("state/connector-read-back.sqlite"), b"db").unwrap();

        let root = confined_backups_root(&home).unwrap().unwrap();
        let inv = scan_inventory(&root).unwrap();
        assert_eq!(inv.recognized.len(), 1);
        assert!(inv.ambiguous.is_empty());
    }

    #[test]
    fn inventory_marks_empty_and_unrecognized_payload_dirs_ambiguous() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let root_dir = home.root().join("backups");
        let empty = root_dir.join("pre-migrate-20260102T000000Z");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::set_permissions(&empty, std::fs::Permissions::from_mode(0o700)).unwrap();
        let unknown = write_private_snapshot(&root_dir, "pre-migrate-20260103T000000Z", false);
        std::fs::write(unknown.join("notes.txt"), "operator\n").unwrap();

        let root = confined_backups_root(&home).unwrap().unwrap();
        let inv = scan_inventory(&root).unwrap();
        assert!(inv.recognized.is_empty());
        assert_eq!(inv.ambiguous.len(), 2);
    }

    #[test]
    fn inventory_aborts_on_symlink_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let root_dir = home.root().join("backups");
        let valid = write_private_snapshot(&root_dir, "pre-migrate-20260101T000000Z", false);
        std::os::unix::fs::symlink(&valid, root_dir.join("pre-migrate-20260104T000000Z")).unwrap();

        let root = confined_backups_root(&home).unwrap().unwrap();
        assert!(scan_inventory(&root).is_err());
    }

    #[test]
    fn inline_selection_protects_snapshot_whose_state_db_changed() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let root_dir = home.root().join("backups");
        let older = write_private_snapshot(&root_dir, "pre-migrate-20250101T000000Z", true);

        let baseline = capture_baseline(&home);
        write_private_snapshot(&root_dir, "pre-migrate-20260101T000000Z", false);
        std::fs::write(
            older.join("state/instrukt.db"),
            b"encrypted-credential-repair",
        )
        .unwrap();
        assert!(identify_inline_successor(&home, baseline).is_none());
    }

    #[test]
    fn restart_selection_skips_when_product_and_filesystem_clocks_diverge() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let root_dir = home.root().join("backups");
        write_private_snapshot(&root_dir, "pre-migrate-20250101T000000Z", false);
        write_private_snapshot(&root_dir, "pre-migrate-20300101T120030Z", false);

        let installed: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        let assess: Timestamp = "2030-01-01T12:01:00Z".parse().unwrap();
        assert!(identify_restart_successor(&home, installed, assess).is_none());
    }

    #[test]
    fn restart_selection_protects_earlier_state_copy_modified_in_interval() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let root_dir = home.root().join("backups");
        let real_now = Timestamp::now();
        let start = real_now - jiff::SignedDuration::from_secs(30);
        let end = real_now + jiff::SignedDuration::from_secs(30);
        let old_name = format!(
            "pre-migrate-{}",
            (real_now - jiff::SignedDuration::from_secs(3600)).strftime("%Y%m%dT%H%M%SZ")
        );
        let cur_name = format!("pre-migrate-{}", real_now.strftime("%Y%m%dT%H%M%SZ"));
        write_private_snapshot(&root_dir, &old_name, true);
        write_private_snapshot(&root_dir, &cur_name, false);

        assert!(identify_restart_successor(&home, start, end).is_none());
    }
}
