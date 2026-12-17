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

use instrukt_core::fsx::{self, LockGuard};
use instrukt_core::home::Home;
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::{Report, Request};
use crate::self_update::{SelfUpdateState, UpdateOutcome, read_state};

/// Highest allocator attempt suffix accepted by both writer and retirement.
pub(super) const MAX_BACKUP_ATTEMPTS: u32 = 1000;
const SNAPSHOT_PREFIX: &str = "pre-migrate-";
const RETIRE_STAGING_PREFIX: &str = ".pre-migrate-retire-";

/// Exact installer-owned recovery generation identity ordered by UTC timestamp
/// then numeric attempt ordinal (`1` for unsuffixed, `2..=1000` for suffixed).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct BackupGeneration {
    pub(super) timestamp: Timestamp,
    pub(super) attempt: u32,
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
        let timestamp = parse_utc_compact(stamp)?;
        let generation = Self { timestamp, attempt };
        (generation.dir_name() == name).then_some(generation)
    }
}

fn parse_utc_compact(stamp: &str) -> Option<Timestamp> {
    let bytes = stamp.as_bytes();
    if bytes.len() != 16 || bytes[8] != b'T' || bytes[15] != b'Z' {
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
    dt.to_zoned(TimeZone::UTC).ok().map(|z| z.timestamp())
}

pub(super) struct BackupsRoot {
    pub(super) path: PathBuf,
    pub(super) dev: u64,
    pub(super) euid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SnapshotFingerprint {
    pub(super) dir_dev: u64,
    pub(super) dir_ino: u64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Inventory {
    pub(super) recognized: BTreeMap<BackupGeneration, SnapshotFingerprint>,
    pub(super) ambiguous: BTreeSet<BackupGeneration>,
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
                reason = "self_update_lock_busy",
            );
            return;
        }
        Err(error) => {
            tracing::warn!(
                event = "pre_migrate_backup_rotation_skipped",
                reason = "self_update_lock_error",
                %error,
            );
            return;
        }
    };
    match read_state(request.home) {
        Ok(None) => {}
        Ok(Some(state)) if direct_install_allowed(&state) => {}
        Ok(Some(_)) => {
            tracing::info!(
                event = "pre_migrate_backup_rotation_skipped",
                reason = "self_update_standing_not_settled",
            );
            return;
        }
        Err(error) => {
            tracing::warn!(
                event = "pre_migrate_backup_rotation_skipped",
                reason = "self_update_state_unreadable",
                %error,
            );
            return;
        }
    }

    let inst_lock =
        match LockGuard::try_acquire(&request.home.locks_dir().join("installation.lock")) {
            Ok(Some(guard)) => guard,
            Ok(None) => {
                tracing::info!(
                    event = "pre_migrate_backup_rotation_skipped",
                    reason = "installation_lock_busy",
                );
                return;
            }
            Err(error) => {
                tracing::warn!(
                    event = "pre_migrate_backup_rotation_skipped",
                    reason = "installation_lock_error",
                    %error,
                );
                return;
            }
        };

    // Reinspect under installation.lock so a stale result across locks cannot
    // authorize deletion when stores or configuration still have findings.
    let inspected = match request
        .migrations
        .inspect(request.home, request.company, false)
    {
        Ok(inspected) => inspected,
        Err(error) => {
            tracing::warn!(
                event = "pre_migrate_backup_rotation_skipped",
                reason = "post_converge_reinspect_error",
                %error,
            );
            return;
        }
    };
    let mut reinspect_report = Report::default();
    inspected.findings(&mut reinspect_report);
    if !reinspect_report.healthy() {
        tracing::warn!(
            event = "pre_migrate_backup_rotation_skipped",
            reason = "post_converge_reinspect_findings",
            findings = reinspect_report.findings.len(),
        );
        return;
    }

    let root = match confined_backups_root(request.home) {
        Ok(Some(root)) => root,
        Ok(None) => return,
        Err(reason) => {
            tracing::warn!(event = "pre_migrate_backup_rotation_skipped", %reason);
            return;
        }
    };
    let inventory = match scan_inventory(&root) {
        Ok(inv) => inv,
        Err(reason) => {
            tracing::warn!(event = "pre_migrate_backup_rotation_skipped", %reason);
            return;
        }
    };
    if !inventory.recognized.contains_key(pinned) {
        tracing::warn!(
            event = "pre_migrate_backup_rotation_skipped",
            reason = "pinned_snapshot_missing_or_ambiguous",
            kept = %pinned.dir_name(),
        );
        return;
    }
    let targets: Vec<(BackupGeneration, u64, u64)> = inventory
        .recognized
        .iter()
        .filter(|(generation, _)| *generation < pinned)
        .map(|(generation, fp)| (generation.clone(), fp.dir_dev, fp.dir_ino))
        .collect();
    if targets.is_empty() {
        return;
    }
    detach_and_reclaim(
        &root,
        pinned,
        &targets,
        (inst_lock, Some(su_lock)),
        Some(notices),
    );
}

fn direct_install_allowed(state: &SelfUpdateState) -> bool {
    if state.pending_convergence.is_some() {
        return false;
    }
    if state
        .assessment
        .is_some_and(|assessment| assessment != UpdateAssessment::Healthy)
    {
        return false;
    }
    !(state.last_outcome == Some(UpdateOutcome::Failed)
        && matches!(
            state.failure_stage,
            Some(UpdateFailureStage::Converge | UpdateFailureStage::Assessment)
        ))
}

pub(super) fn confined_backups_root(home: &Home) -> Result<Option<BackupsRoot>, String> {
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
    }))
}

pub(super) fn scan_inventory(root: &BackupsRoot) -> Result<Inventory, String> {
    let mut inventory = Inventory::default();
    let entries = std::fs::read_dir(&root.path)
        .map_err(|err| format!("cannot enumerate backups root: {err}"))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("incomplete backups enumeration: {err}"))?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(generation) = BackupGeneration::parse_name(name) else {
            continue;
        };
        let path = root.path.join(name);
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|err| format!("cannot inspect snapshot {name}: {err}"))?;
        if meta.file_type().is_symlink() {
            return Err(format!("refusing symbolic link candidate {name}"));
        }
        if !meta.is_dir() {
            inventory.ambiguous.insert(generation);
            continue;
        }
        if meta.dev() != root.dev {
            return Err(format!("refusing cross-mount snapshot {name}"));
        }
        if meta.uid() != root.euid {
            return Err(format!("refusing foreign-owned snapshot {name}"));
        }
        if meta.permissions().mode() & 0o077 != 0 {
            inventory.ambiguous.insert(generation);
            continue;
        }
        let mut scan = TreeScan::default();
        inspect_tree(&path, Path::new(""), root.dev, root.euid, &mut scan)?;
        if scan.file_count == 0 || !scan.all_recognized {
            inventory.ambiguous.insert(generation);
            continue;
        }
        inventory.recognized.insert(
            generation,
            SnapshotFingerprint {
                dir_dev: meta.dev(),
                dir_ino: meta.ino(),
            },
        );
    }
    Ok(inventory)
}

#[derive(Default)]
struct TreeScan {
    file_count: usize,
    all_recognized: bool,
}

fn inspect_tree(
    dir: &Path,
    rel_dir: &Path,
    root_dev: u64,
    euid: u32,
    scan: &mut TreeScan,
) -> Result<(), String> {
    if rel_dir.as_os_str().is_empty() {
        scan.all_recognized = true;
    }
    let entries =
        std::fs::read_dir(dir).map_err(|err| format!("cannot read snapshot directory: {err}"))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("incomplete snapshot enumeration: {err}"))?;
        let name = entry.file_name();
        let rel = rel_dir.join(&name);
        let path = dir.join(&name);
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|err| format!("cannot inspect snapshot entry: {err}"))?;
        if meta.file_type().is_symlink() {
            return Err("refusing symbolic link inside snapshot".into());
        }
        if meta.dev() != root_dev {
            return Err("refusing cross-mount entry inside snapshot".into());
        }
        if meta.uid() != euid {
            return Err("refusing foreign-owned entry inside snapshot".into());
        }
        if meta.is_dir() {
            if rel_dir.as_os_str().is_empty()
                && !matches!(name.to_str(), Some("state" | "companies" | "workspaces"))
            {
                scan.all_recognized = false;
            }
            inspect_tree(&path, &rel, root_dev, euid, scan)?;
        } else if meta.is_file() {
            // Confirm readability without reading multi-GB database payloads.
            let _ = std::fs::File::open(&path)
                .map_err(|err| format!("snapshot payload unreadable: {err}"))?;
            scan.file_count += 1;
            if !is_recognized_backup_file(&rel) {
                scan.all_recognized = false;
            }
        } else {
            return Err("refusing non-regular entry inside snapshot".into());
        }
    }
    Ok(())
}

fn is_recognized_backup_file(rel: &Path) -> bool {
    let mut comps = rel.components();
    let Some(std::path::Component::Normal(first)) = comps.next() else {
        return false;
    };
    let Some(first_str) = first.to_str() else {
        return false;
    };
    if comps.next().is_none() {
        return matches!(
            first_str,
            "instrukt.yaml" | "agents.yaml" | "agents.deployment.yaml"
        );
    }
    let Some(file_name) = rel.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    match first_str {
        "state" | "companies" => file_name.ends_with(".db"),
        "workspaces" => file_name == ".meta.yaml",
        _ => false,
    }
}

pub(super) fn detach_and_reclaim(
    root: &BackupsRoot,
    kept: &BackupGeneration,
    targets: &[(BackupGeneration, u64, u64)],
    locks: (LockGuard, Option<LockGuard>),
    mut notices: Option<&mut Vec<String>>,
) {
    let mut staging = match crate::backup::StagingDir::create(&root.path, RETIRE_STAGING_PREFIX) {
        Ok(staging) => staging,
        Err(error) => {
            report_cleanup_error("detach", &kept.dir_name(), &error.to_string(), notices);
            return;
        }
    };
    let mut detached: Vec<(String, PathBuf)> = Vec::new();
    let mut detach_error: Option<(String, String)> = None;
    for (generation, expected_dev, expected_ino) in targets {
        let name = generation.dir_name();
        let src = root.path.join(&name);
        let dest = staging.path().join(&name);
        let unchanged = std::fs::symlink_metadata(&src).is_ok_and(|meta| {
            !meta.file_type().is_symlink()
                && meta.is_dir()
                && meta.dev() == root.dev
                && meta.uid() == root.euid
                && meta.dev() == *expected_dev
                && meta.ino() == *expected_ino
                && meta.permissions().mode() & 0o077 == 0
        });
        if !unchanged {
            detach_error = Some((name, "snapshot changed before withdrawal".into()));
            break;
        }
        let dest_free = std::fs::symlink_metadata(&dest)
            .err()
            .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound);
        if !dest_free {
            detach_error = Some((name, "staging destination already occupied".into()));
            break;
        }
        if let Err(error) = fsx::rename(&src, &dest) {
            detach_error = Some((name, error.to_string()));
            break;
        }
        detached.push((name, dest));
    }

    // Release locks before bulk recursive reclamation of detached trees.
    drop(locks);

    let mut retired = 0usize;
    let mut reclaim_error: Option<(String, String)> = None;
    for (name, dest) in &detached {
        match fsx::remove_dir_all(dest) {
            Ok(()) => retired += 1,
            Err(error) => {
                reclaim_error = Some((name.clone(), error.to_string()));
                break;
            }
        }
    }
    if reclaim_error.is_some() {
        // Leave partial detached remains in private staging for operator inspection.
        staging.keep();
    } else if let Err(error) = fsx::remove_dir(staging.path())
        && error.kind() != std::io::ErrorKind::NotFound
    {
        staging.keep();
        reclaim_error = Some((RETIRE_STAGING_PREFIX.to_owned(), error.to_string()));
    } else {
        staging.keep();
    }

    if let Some((id, err)) = detach_error {
        report_cleanup_error("detach", &id, &err, notices.as_deref_mut());
    }
    if let Some((id, err)) = reclaim_error {
        report_cleanup_error("reclaim", &id, &err, notices);
    }
    if retired > 0 {
        tracing::info!(
            event = "pre_migrate_backups_rotated",
            retired,
            kept = %kept.dir_name(),
        );
    }
}

fn report_cleanup_error(
    stage: &'static str,
    snapshot: &str,
    error: &str,
    notices: Option<&mut Vec<String>>,
) {
    tracing::warn!(
        event = "pre_migrate_backup_rotation_failed",
        stage,
        snapshot,
        error,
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

    #[test]
    fn backup_generation_grammar_round_trips_and_orders_numerically() {
        let base = BackupGeneration::parse_name("pre-migrate-20261217T030000Z").unwrap();
        let second = BackupGeneration::parse_name("pre-migrate-20261217T030000Z-2").unwrap();
        let tenth = BackupGeneration::parse_name("pre-migrate-20261217T030000Z-10").unwrap();
        let max = BackupGeneration::parse_name("pre-migrate-20261217T030000Z-1000").unwrap();
        assert_eq!(base.dir_name(), "pre-migrate-20261217T030000Z");
        assert_eq!(second.dir_name(), "pre-migrate-20261217T030000Z-2");
        assert_eq!(tenth.dir_name(), "pre-migrate-20261217T030000Z-10");
        assert!(base < second);
        assert!(second < tenth);
        assert!(tenth < max);

        for rejected in [
            "pre-migrate-20260230T000000Z",
            "pre-migrate-20261217T240000Z",
            "pre-migrate-20261217T030000Z-0",
            "pre-migrate-20261217T030000Z-1",
            "pre-migrate-20261217T030000Z-02",
            "pre-migrate-20261217T030000Z-1001",
            "pre-migrate-20261217T030000Z-extra",
            "pre-migrate-backup",
            "operator-notes",
        ] {
            assert!(
                BackupGeneration::parse_name(rejected).is_none(),
                "expected {rejected} rejected"
            );
        }
    }

    #[test]
    fn inventory_distinguishes_recognized_ambiguous_and_unsafe_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let root_dir = home.root().join("backups");
        std::fs::create_dir_all(&root_dir).unwrap();
        std::fs::set_permissions(&root_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        let valid = root_dir.join("pre-migrate-20260101T000000Z");
        std::fs::create_dir_all(&valid).unwrap();
        std::fs::set_permissions(&valid, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(valid.join("instrukt.yaml"), "schema_version: 9\n").unwrap();

        let empty = root_dir.join("pre-migrate-20260102T000000Z");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::set_permissions(&empty, std::fs::Permissions::from_mode(0o700)).unwrap();

        let unknown_payload = root_dir.join("pre-migrate-20260103T000000Z");
        std::fs::create_dir_all(&unknown_payload).unwrap();
        std::fs::set_permissions(&unknown_payload, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(unknown_payload.join("notes.txt"), "operator\n").unwrap();

        let root = confined_backups_root(&home).unwrap().unwrap();
        let inv = scan_inventory(&root).unwrap();
        assert_eq!(inv.recognized.len(), 1);
        assert!(
            inv.recognized.contains_key(
                &BackupGeneration::parse_name("pre-migrate-20260101T000000Z").unwrap()
            )
        );
        assert_eq!(inv.ambiguous.len(), 2);

        // A symlink candidate aborts the entire inventory scan.
        let link = root_dir.join("pre-migrate-20260104T000000Z");
        std::os::unix::fs::symlink(&valid, &link).unwrap();
        assert!(scan_inventory(&root).is_err());
    }
}
