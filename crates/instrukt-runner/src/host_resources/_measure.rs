//! Monitored volume sampling and bounded, symlink-safe, same-device directory
//! ranking (`project/instrukt/spec/feature/runner/host-resource-admission`).
//!
//! Directory traversal uses `rustix::fs` dirfd primitives (`O_NOFOLLOW`,
//! `AT_SYMLINK_NOFOLLOW`, `openat`, `statat`, `fstat`) without `unsafe`,
//! deduplicates hard links and overlapping roots via a shared `(dev, ino)` set,
//! and enforces strict candidate, entry, depth, and wall-clock budgets.

use std::collections::{BTreeSet, HashSet};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use instrukt_core::home::Home;
use instrukt_core::publication::PublishedRecord;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, open, openat, statat};

use crate::maintenance::{DiskDirectoryEstimate, MAX_DISK_DIRECTORIES};

use super::_directories::{HOME_ROOTS, project_root_label};

/// Default limits bounding directory ranking during a persistent disk breach.
pub(crate) const DEFAULT_MAX_RANK_CANDIDATES: usize = 32;
pub(crate) const DEFAULT_MAX_RANK_ENTRIES: usize = 20_000;
pub(crate) const DEFAULT_MAX_RANK_DEPTH: usize = 32;
pub(crate) const DEFAULT_RANK_TIME_BUDGET: Duration = Duration::from_secs(5);

/// Explicit budgets bounding one [`rank_directories_on_device`] call.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RankLimits {
    pub max_candidates: usize,
    pub max_entries: usize,
    pub max_depth: usize,
    pub time_budget: Duration,
}

impl Default for RankLimits {
    fn default() -> Self {
        Self {
            max_candidates: DEFAULT_MAX_RANK_CANDIDATES,
            max_entries: DEFAULT_MAX_RANK_ENTRIES,
            max_depth: DEFAULT_MAX_RANK_DEPTH,
            time_budget: DEFAULT_RANK_TIME_BUDGET,
        }
    }
}

/// One deduplicated volume measurement from a monitored root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VolumeReading {
    pub device: u64,
    /// Opaque root reference (`"home"` when home is on this device, else the
    /// first registered project's `project:<16-hex>` on this device).
    pub root: String,
    pub available_bytes: u64,
}

/// One candidate directory considered when ranking usage on a low volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CandidateDir {
    pub label: String,
    pub path: PathBuf,
    pub device: Option<u64>,
    /// Optional owned home subdirectories may not exist yet; missing them is
    /// normal rather than an incomplete walk.
    pub optional: bool,
}

/// Result of sampling available space across home and registered checkouts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct VolumeSample {
    pub volumes: Vec<VolumeReading>,
    pub candidates: Vec<CandidateDir>,
    pub incomplete: bool,
}

impl VolumeSample {
    /// Whether any confirmed volume reading is strictly below `floor_bytes`.
    pub(crate) fn has_confirmed_below(&self, floor_bytes: u64) -> bool {
        self.volumes.iter().any(|v| v.available_bytes < floor_bytes)
    }

    /// Least available confirmed volume strictly below `floor_bytes`, breaking
    /// ties by smallest device ID.
    pub(crate) fn least_available_below(&self, floor_bytes: u64) -> Option<&VolumeReading> {
        self.volumes
            .iter()
            .filter(|v| v.available_bytes < floor_bytes)
            .min_by_key(|v| (v.available_bytes, v.device))
    }

    /// Whether the sample is complete, non-empty, and every monitored volume
    /// has at least `mark_bytes` available.
    pub(crate) fn all_at_least(&self, mark_bytes: u64) -> bool {
        !self.incomplete
            && !self.volumes.is_empty()
            && self.volumes.iter().all(|v| v.available_bytes >= mark_bytes)
    }
}

/// Samples unprivileged available bytes once per unique device across `home`
/// and every currently present registered project checkout directory.
///
/// Confirmed missing checkouts or non-directory paths are logged locally and
/// skipped without probing ancestor paths; unexpected metadata, registry, or
/// `statvfs` failures mark the sample incomplete so admission fails closed.
pub(crate) fn sample_volumes(home: &Home) -> VolumeSample {
    let mut sample = VolumeSample::default();
    let mut seen_devices = BTreeSet::new();

    match std::fs::metadata(home.root()) {
        Ok(meta) if meta.is_dir() => {
            let home_dev = meta.dev();
            seen_devices.insert(home_dev);
            match crate::capacity::available_bytes(home.root()) {
                Ok(available_bytes) => {
                    sample.volumes.push(VolumeReading {
                        device: home_dev,
                        root: "home".into(),
                        available_bytes,
                    });
                }
                Err(error) => {
                    tracing::warn!(
                        event = "disk_headroom_home_probe_failed",
                        path = %home.root().display(),
                        %error,
                    );
                    sample.incomplete = true;
                }
            }
        }
        Ok(_) => {
            tracing::warn!(
                event = "disk_headroom_home_not_directory",
                path = %home.root().display(),
            );
            sample.incomplete = true;
        }
        Err(error) => {
            tracing::warn!(
                event = "disk_headroom_home_metadata_failed",
                path = %home.root().display(),
                %error,
            );
            sample.incomplete = true;
        }
    }

    match PublishedRecord::load_all(home) {
        Ok(records) => {
            for record in records {
                match std::fs::metadata(&record.checkout) {
                    Ok(meta) if meta.is_dir() => {
                        let dev = meta.dev();
                        let label =
                            project_root_label(&record.project, &record.checkout, dev, meta.ino());
                        sample.candidates.push(CandidateDir {
                            label: label.clone(),
                            path: record.checkout.clone(),
                            device: Some(dev),
                            optional: false,
                        });
                        if seen_devices.insert(dev) {
                            match crate::capacity::available_bytes(&record.checkout) {
                                Ok(available_bytes) => {
                                    sample.volumes.push(VolumeReading {
                                        device: dev,
                                        root: label,
                                        available_bytes,
                                    });
                                }
                                Err(error) => {
                                    tracing::warn!(
                                        event = "disk_headroom_volume_probe_failed",
                                        project = %record.project,
                                        %error,
                                    );
                                    sample.incomplete = true;
                                }
                            }
                        }
                    }
                    Ok(_) => {
                        tracing::warn!(
                            event = "disk_headroom_checkout_not_directory",
                            project = %record.project,
                        );
                    }
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) =>
                    {
                        tracing::warn!(
                            event = "disk_headroom_checkout_missing",
                            project = %record.project,
                        );
                    }
                    Err(error) => {
                        tracing::warn!(
                            event = "disk_headroom_checkout_unreadable",
                            project = %record.project,
                            %error,
                        );
                        sample.incomplete = true;
                    }
                }
            }
        }
        Err(error) => {
            tracing::warn!(event = "disk_headroom_registry_unreadable", %error);
            sample.incomplete = true;
        }
    }

    // Order candidates for shared-inode deduplication across overlapping roots:
    // registered project checkouts first, then owned `home:*` subdirectories,
    // and finally the `"home"` catch-all root last.
    for (label, resolver) in HOME_ROOTS {
        if *label != "home" {
            sample.candidates.push(CandidateDir {
                label: (*label).to_owned(),
                path: resolver(home),
                device: None,
                optional: true,
            });
        }
    }
    sample.candidates.push(CandidateDir {
        label: "home".into(),
        path: home.root().to_path_buf(),
        device: None,
        optional: false,
    });

    sample
}

/// Ranks monitored owned and project directories residing on `target_device`
/// by allocated bytes (descending, tie-breaking ascending by opaque label),
/// capped at [`MAX_DISK_DIRECTORIES`].
///
/// Returns `(estimates, partial)` where `partial` is true if any candidate,
/// entry, depth, or time budget was exceeded or any readable-directory error or
/// size-arithmetic overflow occurred.
pub(crate) fn rank_directories_on_device(
    candidates: &[CandidateDir],
    target_device: u64,
    limits: RankLimits,
) -> (Vec<DiskDirectoryEstimate>, bool) {
    let mut partial = false;
    let deadline = Instant::now() + limits.time_budget;

    let mut unique_labels = HashSet::new();
    let mut matching: Vec<&CandidateDir> = Vec::new();
    for candidate in candidates {
        if candidate.device.is_some_and(|dev| dev != target_device) {
            continue;
        }
        if unique_labels.insert(candidate.label.as_str()) {
            matching.push(candidate);
        }
    }
    if matching.len() > limits.max_candidates {
        partial = true;
        matching.truncate(limits.max_candidates);
    }

    let mut state = WalkBudget {
        target_device,
        max_entries: limits.max_entries,
        max_depth: limits.max_depth,
        deadline,
        entries_visited: 0,
        seen_inodes: HashSet::new(),
        partial: &mut partial,
    };

    let mut estimates = Vec::new();
    for candidate in matching {
        if state.exhausted() {
            *state.partial = true;
            break;
        }
        if let Some(size_bytes) =
            measure_candidate_dir(&candidate.path, candidate.optional, &mut state)
            && size_bytes > 0
        {
            estimates.push(DiskDirectoryEstimate {
                label: candidate.label.clone(),
                size_bytes,
            });
        }
    }

    estimates.sort_by(|a, b| {
        b.size_bytes
            .cmp(&a.size_bytes)
            .then_with(|| a.label.cmp(&b.label))
    });
    estimates.truncate(MAX_DISK_DIRECTORIES);
    (estimates, partial)
}

struct WalkBudget<'a> {
    target_device: u64,
    max_entries: usize,
    max_depth: usize,
    deadline: Instant,
    entries_visited: usize,
    seen_inodes: HashSet<(u64, u64)>,
    partial: &'a mut bool,
}

impl WalkBudget<'_> {
    fn exhausted(&self) -> bool {
        self.entries_visited >= self.max_entries || Instant::now() >= self.deadline
    }

    fn record_blocks(&mut self, st: &Stat, total: &mut u64) {
        match allocated_bytes(st) {
            Some(bytes) => match total.checked_add(bytes) {
                Some(sum) => *total = sum,
                None => {
                    *self.partial = true;
                    *total = u64::MAX;
                }
            },
            None => {
                *self.partial = true;
            }
        }
    }
}

fn dir_open_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn measure_candidate_dir(path: &Path, optional: bool, budget: &mut WalkBudget<'_>) -> Option<u64> {
    let root_fd = match open(path, dir_open_flags(), Mode::empty()) {
        Ok(fd) => fd,
        Err(err)
            if optional && matches!(err, rustix::io::Errno::NOENT | rustix::io::Errno::NOTDIR) =>
        {
            return None;
        }
        Err(_) => {
            *budget.partial = true;
            return None;
        }
    };
    let Ok(root_stat) = fstat(&root_fd) else {
        *budget.partial = true;
        return None;
    };
    let Some(root_dev) = stat_dev(&root_stat) else {
        *budget.partial = true;
        return None;
    };
    if root_dev != budget.target_device {
        return None;
    }
    let root_key = (root_dev, root_stat.st_ino);
    if !budget.seen_inodes.insert(root_key) {
        return Some(0);
    }

    let mut total: u64 = 0;
    budget.record_blocks(&root_stat, &mut total);

    let mut stack = vec![(root_fd, 0usize)];
    while let Some((fd, depth)) = stack.pop() {
        if budget.exhausted() {
            *budget.partial = true;
            break;
        }
        let Ok(mut dir) = Dir::new(fd) else {
            *budget.partial = true;
            continue;
        };
        while let Some(entry_res) = dir.next() {
            if budget.exhausted() {
                *budget.partial = true;
                break;
            }
            let Ok(entry) = entry_res else {
                *budget.partial = true;
                continue;
            };
            let name = entry.file_name();
            if name.to_bytes() == b"." || name.to_bytes() == b".." {
                continue;
            }
            budget.entries_visited = budget.entries_visited.saturating_add(1);
            let Ok(dir_fd) = dir.fd() else {
                *budget.partial = true;
                break;
            };
            let Ok(st) = statat(dir_fd, name, AtFlags::SYMLINK_NOFOLLOW) else {
                *budget.partial = true;
                continue;
            };
            let Some(dev) = stat_dev(&st) else {
                *budget.partial = true;
                continue;
            };
            if dev != budget.target_device {
                continue;
            }
            let file_type = FileType::from_raw_mode(st.st_mode);
            if file_type == FileType::Symlink {
                continue;
            }
            let inode_key = (dev, st.st_ino);
            if !budget.seen_inodes.insert(inode_key) {
                continue;
            }
            budget.record_blocks(&st, &mut total);
            if file_type == FileType::Directory {
                if depth >= budget.max_depth {
                    *budget.partial = true;
                    continue;
                }
                match openat(dir_fd, name, dir_open_flags(), Mode::empty()) {
                    Ok(child_fd) => match fstat(&child_fd) {
                        Ok(child_stat)
                            if stat_dev(&child_stat) == Some(dev)
                                && child_stat.st_ino == st.st_ino =>
                        {
                            stack.push((child_fd, depth + 1));
                        }
                        Ok(_) | Err(_) => {
                            *budget.partial = true;
                        }
                    },
                    Err(_) => {
                        *budget.partial = true;
                    }
                }
            }
        }
    }
    Some(total)
}

#[cfg(target_vendor = "apple")]
fn stat_dev(st: &Stat) -> Option<u64> {
    u64::try_from(st.st_dev).ok()
}

#[cfg(not(target_vendor = "apple"))]
fn stat_dev(st: &Stat) -> Option<u64> {
    Some(st.st_dev)
}

fn allocated_bytes(st: &Stat) -> Option<u64> {
    u64::try_from(st.st_blocks).ok()?.checked_mul(512)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    fn write_allocated_file(path: &Path, bytes: usize) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let payload = vec![0x5Au8; bytes];
        std::fs::write(path, payload)?;
        Ok(())
    }

    #[test]
    fn rank_deduplicates_hard_links_overlapping_roots_and_skips_symlinks()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir())?;
        let project_dir = home.workspaces_dir().join("nested-proj");
        std::fs::create_dir_all(&project_dir)?;
        let outside_dir = tempfile::tempdir()?;

        // Project file + hard link inside the same directory (must be counted once).
        let proj_file = project_dir.join("blob.bin");
        write_allocated_file(&proj_file, 128 * 1024)?;
        std::fs::hard_link(&proj_file, project_dir.join("blob-hardlink.bin"))?;

        // Symlink inside project pointing to a huge file outside (must never be followed).
        let outside_file = outside_dir.path().join("huge.bin");
        write_allocated_file(&outside_file, 1024 * 1024)?;
        symlink(&outside_file, project_dir.join("escape-link"))?;
        symlink(outside_dir.path(), project_dir.join("escape-dir-link"))?;

        // Owned state file inside home:state (must attribute to home:state, not double-counted in home).
        write_allocated_file(&home.state_dir().join("state.bin"), 64 * 1024)?;
        // Direct catch-all file under home root.
        write_allocated_file(&home.root().join("loose.bin"), 32 * 1024)?;

        let dev = std::fs::metadata(home.root())?.dev();
        let proj_label = "project:0123456789abcdef".to_owned();
        let candidates = vec![
            CandidateDir {
                label: proj_label.clone(),
                path: project_dir.clone(),
                device: Some(dev),
                optional: false,
            },
            CandidateDir {
                label: "home:state".into(),
                path: home.state_dir(),
                device: None,
                optional: true,
            },
            CandidateDir {
                label: "home:workspaces".into(),
                path: home.workspaces_dir(),
                device: None,
                optional: true,
            },
            CandidateDir {
                label: "home".into(),
                path: home.root().to_path_buf(),
                device: None,
                optional: false,
            },
        ];

        let (ranked, partial) = rank_directories_on_device(&candidates, dev, RankLimits::default());
        assert!(!partial, "clean bounded walk must not report partial");
        let by_label = |name: &str| {
            ranked
                .iter()
                .find(|entry| entry.label == name)
                .map(|entry| entry.size_bytes)
        };
        let proj_size = by_label(&proj_label).ok_or("missing project estimate")?;
        let state_size = by_label("home:state").ok_or("missing home:state estimate")?;
        let home_size = by_label("home").ok_or("missing home catch-all estimate")?;

        // Hard link counted once and outside 1 MiB symlink target NOT followed.
        assert!(
            (128 * 1024..256 * 1024).contains(&proj_size),
            "proj_size={proj_size}"
        );
        assert!(
            (64 * 1024..128 * 1024).contains(&state_size),
            "state_size={state_size}"
        );
        // Overlapping home:state and nested project are excluded from home catch-all.
        assert!(
            (32 * 1024..96 * 1024).contains(&home_size),
            "home_size={home_size}"
        );
        // Sorted descending by size_bytes.
        assert!(ranked.windows(2).all(|w| {
            w[0].size_bytes > w[1].size_bytes
                || (w[0].size_bytes == w[1].size_bytes && w[0].label < w[1].label)
        }));
        Ok(())
    }

    #[test]
    fn rank_marks_partial_when_depth_limit_exceeded() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("deep");
        write_allocated_file(&root.join("a/b/c/d/file.bin"), 16 * 1024)?;
        let dev = std::fs::metadata(&root)?.dev();
        let candidates = vec![CandidateDir {
            label: "home".into(),
            path: root,
            device: Some(dev),
            optional: false,
        }];
        let (_, partial) = rank_directories_on_device(
            &candidates,
            dev,
            RankLimits {
                max_depth: 1,
                ..RankLimits::default()
            },
        );
        assert!(partial, "exceeding max_depth must set partial");
        Ok(())
    }

    #[test]
    fn rank_marks_partial_when_entry_limit_exceeded() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("entries");
        write_allocated_file(&root.join("a/b/file.bin"), 16 * 1024)?;
        let dev = std::fs::metadata(&root)?.dev();
        let candidates = vec![CandidateDir {
            label: "home".into(),
            path: root,
            device: Some(dev),
            optional: false,
        }];
        let (_, partial) = rank_directories_on_device(
            &candidates,
            dev,
            RankLimits {
                max_entries: 1,
                ..RankLimits::default()
            },
        );
        assert!(partial, "exceeding max_entries must set partial");
        Ok(())
    }

    #[test]
    fn rank_marks_partial_when_candidate_limit_exceeded() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("many");
        write_allocated_file(&root.join("file.bin"), 16 * 1024)?;
        let dev = std::fs::metadata(&root)?.dev();
        let many: Vec<CandidateDir> = (0..3)
            .map(|i| CandidateDir {
                label: format!("project:{i:016x}"),
                path: root.clone(),
                device: Some(dev),
                optional: false,
            })
            .collect();
        let (_, partial) = rank_directories_on_device(
            &many,
            dev,
            RankLimits {
                max_candidates: 2,
                ..RankLimits::default()
            },
        );
        assert!(partial, "exceeding max_candidates must set partial");
        Ok(())
    }

    #[test]
    fn rank_marks_partial_when_subdirectory_is_unreadable() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let locked = dir.path().join("locked");
        let sub = locked.join("secret");
        write_allocated_file(&sub.join("data.bin"), 16 * 1024)?;
        let dev = std::fs::metadata(&locked)?.dev();
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o000))?;
        let locked_candidates = vec![CandidateDir {
            label: "home".into(),
            path: locked,
            device: Some(dev),
            optional: false,
        }];
        let unreadable = std::fs::read_dir(&sub).is_err();
        let (_, perm_partial) =
            rank_directories_on_device(&locked_candidates, dev, RankLimits::default());
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755))?;
        if unreadable {
            assert!(perm_partial, "unreadable subdir must set partial");
        }
        Ok(())
    }

    #[test]
    fn sample_volumes_skips_confirmed_missing_checkouts_and_deduplicates_devices()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root())?;

        let present = dir.path().join("present-repo");
        std::fs::create_dir_all(&present)?;
        let missing = dir.path().join("missing-repo");
        let not_a_dir = dir.path().join("file-not-dir");
        std::fs::write(&not_a_dir, "plain file")?;

        let pub_dir = home.state_dir().join("publication");
        std::fs::create_dir_all(&pub_dir)?;
        let sha = "a".repeat(40);
        for (slug, path) in [
            ("present", &present),
            ("missing", &missing),
            ("fileproj", &not_a_dir),
        ] {
            let record = PublishedRecord {
                project: instrukt_core::ids::ProjectSlug::parse(slug)?,
                commit: instrukt_core::ids::CommitSha::parse(&sha)?,
                checkout: path.clone(),
                remote: None,
            };
            std::fs::write(
                pub_dir.join(format!("{slug}.yaml")),
                serde_yaml_ng::to_string(&record)?,
            )?;
        }

        let sample = sample_volumes(&home);
        assert!(
            !sample.incomplete,
            "confirmed missing/non-dir checkouts must skip cleanly without marking incomplete"
        );
        assert_eq!(
            sample.volumes.len(),
            1,
            "home and present checkout on the same device must deduplicate to one volume"
        );
        assert_eq!(sample.volumes[0].root, "home");
        assert!(
            sample
                .candidates
                .iter()
                .any(|c| c.label.starts_with("project:") && c.path == present),
            "present checkout should remain a ranking candidate"
        );
        Ok(())
    }
}
