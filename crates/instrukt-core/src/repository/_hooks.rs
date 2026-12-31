//! `instrukt hooks install|remove|status`: instrukt's section in each hook
//! file of the hooks directory, and nothing else.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::config::{Configuration, Module};
use crate::fsx;
use crate::home::Home;

use super::_contain::Bounds;
use super::_error::RepositoryError;
use super::_git::{self, HooksDir};
use super::_hook::Hook;
use super::_run::{self, HookRunRecord};
use super::_section::{self, Installed, MisplacedReason, SectionState};
use super::_shell::{EarlyExit, EarlyExitSite};

/// The mode of a hook file instrukt creates.
const NEW_HOOK_MODE: u32 = 0o755;

/// What an install or removal did to one hook file's section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionChange {
    /// The section was added (the file was created when it did not exist).
    Written,
    /// The section's content was replaced.
    Updated,
    /// The section was already current; nothing changed.
    AlreadyCurrent,
    /// The section was removed.
    Removed,
    /// There was no section to remove.
    Absent,
    /// The file is a script for another interpreter, which cannot run the
    /// section; nothing was written.
    NotShell { interpreter: String },
    /// The section is the sole command inside a nested shell block of a valid
    /// shell hook, so moving it out would leave invalid shell syntax; nothing
    /// was written.
    SoleBlockContent,
    /// The file is a shell script whose syntax could not be parsed safely, so
    /// nothing was written.
    Unparseable { reason: String },
}

/// One hook file and what happened to its section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookChange {
    pub hook: Hook,
    pub file: PathBuf,
    pub change: SectionChange,
    /// The 1-based line running `exec` or unconditional `exit` the section
    /// was placed before.
    pub before_early_exit: Option<EarlyExitSite>,
    /// The file exists without execute permission, so git does not run it;
    /// instrukt leaves its permissions as they are.
    pub not_executable: bool,
}

/// What `hooks install` or `hooks remove` did, per hook file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HooksReport {
    pub dir: HooksDir,
    pub hooks: Vec<HookChange>,
}

/// Where a hook file's section stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionStatus {
    Current,
    Outdated,
    /// An earlier unconditional top-level `exit` or `exec <command>` makes
    /// the section unreachable.
    Shadowed {
        line: usize,
        kind: EarlyExit,
    },
    /// The section sits inside a nested shell block (such as an `if` branch)
    /// or follows earlier commands in a hook that reads `PIPESTATUS` /
    /// `pipestatus`.
    Misplaced(MisplacedReason),
    /// Shell syntax in the hook file could not be parsed, so reachability
    /// cannot be verified.
    Unparseable {
        reason: String,
    },
    Absent,
    /// The file's markers do not delimit one section.
    Damaged {
        reason: String,
    },
}

/// One hook in use: its section and its last run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookStatus {
    pub hook: Hook,
    pub file: PathBuf,
    pub section: SectionStatus,
    pub not_executable: bool,
    /// The last recorded run; `None` before the first.
    pub last_run: Option<HookRunRecord>,
}

/// `hooks status`: the hooks directory and every hook in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HooksStatus {
    pub dir: HooksDir,
    /// The repository the runs belong to: its git common directory, shared
    /// by all its worktrees.
    pub repository: PathBuf,
    /// Why whether blueprint (enabled under `modules.todos`) is on could not be
    /// told, when it could not; its hook is then left out.
    pub blueprint_unknown: Option<String>,
    pub hooks: Vec<HookStatus>,
}

impl HooksStatus {
    /// Whether every hook in use has a current, reachable, executable instrukt
    /// section. Empty, absent, outdated, shadowed, misplaced, unparseable,
    /// damaged, or non-executable sections fail this check.
    pub fn all_current_and_executable(&self) -> bool {
        !self.hooks.is_empty()
            && self
                .hooks
                .iter()
                .all(|hook| hook.section == SectionStatus::Current && !hook.not_executable)
    }
}

/// Writes instrukt's section into each hook file it uses in the repository
/// containing `cwd`, and removes the pre-push section while `modules.todos`
/// (which enables blueprint) is off. Every edit is decided before any file is
/// written: a file whose markers are damaged refuses the whole install.
pub fn install_hooks(home: &Home, cwd: &Path) -> Result<HooksReport, RepositoryError> {
    let root = _git::root(cwd)?;
    install_at(home, &root)
}

/// [`install_hooks`] for the working tree rooted at `root`.
pub(crate) fn install_at(home: &Home, root: &Path) -> Result<HooksReport, RepositoryError> {
    plan_install_at(home, root)?.apply()
}

/// Every hook file's edit, decided and checked before anything is written.
pub(crate) struct InstallPlan {
    dir: HooksDir,
    planned: Vec<(HookFile, Plan)>,
}

/// Decides the install in the working tree rooted at `root`: reads every
/// hook file and refuses one whose markers are damaged or that resolves
/// outside the repository, writing nothing.
pub(crate) fn plan_install_at(home: &Home, root: &Path) -> Result<InstallPlan, RepositoryError> {
    let blueprint = Configuration::load(home, Some(root))?.module_enabled(Module::Todos)?;
    plan_install_for_blueprint(root, blueprint)
}

/// Like [`plan_install_at`], given whether blueprint (implied by
/// `modules.todos`) will be active once adoption completes. Used by
/// [`super::_adoption::init`] before writing `instrukt.yaml` so pre-write hook
/// validation stays intact while first-time adoption installs `pre-push`
/// atomically.
pub(crate) fn plan_install_for_blueprint(
    root: &Path,
    blueprint: bool,
) -> Result<InstallPlan, RepositoryError> {
    let (dir, common) = _git::hooks_dir(root)?;
    let bounds = hook_bounds(root, &common, &dir)?;
    let mut planned = Vec::new();
    for hook in Hook::ALL {
        let file = HookFile::read(&dir.path, hook, &bounds)?;
        let wanted = !hook.needs_blueprint() || blueprint;
        let plan = if wanted {
            plan_install(&file, hook)?
        } else {
            match plan_removal(&file)? {
                Some(plan) => plan,
                None => continue,
            }
        };
        planned.push((file, plan));
    }
    Ok(InstallPlan { dir, planned })
}

impl InstallPlan {
    /// Writes the decided edits.
    pub(crate) fn apply(self) -> Result<HooksReport, RepositoryError> {
        let started = Instant::now();
        let mut hooks = Vec::new();
        for (file, plan) in self.planned {
            if let Some(text) = &plan.text {
                file.write(text)?;
            }
            hooks.push(HookChange {
                hook: file.hook,
                file: file.path.clone(),
                change: plan.change,
                before_early_exit: plan.before_early_exit,
                not_executable: file.not_executable(),
            });
        }
        tracing::debug!(
            event = "hooks_installed",
            hooks_dir = %self.dir.path.display(),
            changed = hooks.iter().filter(|h| matches!(h.change, SectionChange::Written | SectionChange::Updated | SectionChange::Removed)).count(),
            duration_ms = started.elapsed().as_millis() as u64,
        );
        Ok(HooksReport {
            dir: self.dir,
            hooks,
        })
    }
}

/// Where hook files may resolve: the working tree, the repository's git
/// directory and the hooks directory git runs them from.
fn hook_bounds(root: &Path, common: &Path, dir: &HooksDir) -> Result<Bounds, RepositoryError> {
    crate::fsx::create_dir_all(&dir.path).map_err(|source| RepositoryError::Create {
        path: dir.path.clone(),
        source,
    })?;
    Bounds::of(&[root, common, &dir.path])
}

/// Removes instrukt's section from every hook file holding one; every other
/// line, and the files themselves, remain.
pub fn remove_hooks(cwd: &Path) -> Result<HooksReport, RepositoryError> {
    let started = Instant::now();
    let root = _git::root(cwd)?;
    let (dir, common) = _git::hooks_dir(&root)?;
    let bounds = hook_bounds(&root, &common, &dir)?;
    let mut planned = Vec::new();
    for hook in Hook::ALL {
        let file = HookFile::read(&dir.path, hook, &bounds)?;
        let plan = plan_removal(&file)?.unwrap_or(Plan {
            text: None,
            change: SectionChange::Absent,
            before_early_exit: None,
        });
        planned.push((file, plan));
    }
    let mut hooks = Vec::new();
    for (file, plan) in planned {
        if let Some(text) = &plan.text {
            file.write(text)?;
        }
        hooks.push(HookChange {
            hook: file.hook,
            file: file.path.clone(),
            change: plan.change,
            before_early_exit: None,
            not_executable: file.not_executable(),
        });
    }
    tracing::debug!(
        event = "hooks_removed",
        hooks_dir = %dir.path.display(),
        removed = hooks.iter().filter(|h| h.change == SectionChange::Removed).count(),
        duration_ms = started.elapsed().as_millis() as u64,
    );
    Ok(HooksReport { dir, hooks })
}

/// The hooks directory in use and, per hook instrukt uses, whether its
/// section is current, outdated or absent, with its last run.
pub fn hooks_status(home: &Home, cwd: &Path) -> Result<HooksStatus, RepositoryError> {
    let root = _git::root(cwd)?;
    let (dir, common) = _git::hooks_dir(&root)?;
    let repository = _run::repository_at(common)?;
    // The runs are the repository's, read without its configuration; only
    // whether pre-push is in use asks it, and an answer it cannot give is
    // shown, never a failure.
    let (blueprint, blueprint_unknown) = match Configuration::load(home, Some(&root))
        .and_then(|config| config.module_enabled(Module::Todos))
    {
        Ok(on) => (on, None),
        Err(error) => (false, Some(error.to_string())),
    };
    let mut hooks = Vec::new();
    for hook in Hook::ALL {
        if hook.needs_blueprint() && !blueprint {
            continue;
        }
        let file = HookFile::read_only(&dir.path, hook)?;
        let section = match file.text.as_deref() {
            None => SectionStatus::Absent,
            Some(text) => match _section::state(text, hook) {
                Ok(SectionState::Current) => SectionStatus::Current,
                Ok(SectionState::Outdated) => SectionStatus::Outdated,
                Ok(SectionState::Shadowed(site)) => SectionStatus::Shadowed {
                    line: site.line,
                    kind: site.kind,
                },
                Ok(SectionState::Misplaced(reason)) => SectionStatus::Misplaced(reason),
                Ok(SectionState::Unparseable { reason }) => SectionStatus::Unparseable { reason },
                Ok(SectionState::Absent) => SectionStatus::Absent,
                Err(err) => SectionStatus::Damaged {
                    reason: err.to_string(),
                },
            },
        };
        let last_run = _run::last_run(home, &repository, hook)?;
        hooks.push(HookStatus {
            hook,
            file: file.path.clone(),
            section,
            not_executable: file.not_executable(),
            last_run,
        });
    }
    Ok(HooksStatus {
        dir,
        repository,
        blueprint_unknown,
        hooks,
    })
}

/// A decided edit of one hook file; `text` is `None` when nothing is
/// written.
struct Plan {
    text: Option<String>,
    change: SectionChange,
    before_early_exit: Option<EarlyExitSite>,
}

fn plan_install(file: &HookFile, hook: Hook) -> Result<Plan, RepositoryError> {
    let Some(text) = file.text.as_deref() else {
        return Ok(Plan {
            text: Some(_section::new_file(hook)),
            change: SectionChange::Written,
            before_early_exit: None,
        });
    };
    let installed = _section::install(text, hook).map_err(|source| file.damaged(source))?;
    if matches!(
        installed,
        Installed::Appended(_) | Installed::BeforeEarlyExit { .. }
    ) && let Some(interpreter) = _section::foreign_interpreter(text)
    {
        return Ok(Plan {
            text: None,
            change: SectionChange::NotShell { interpreter },
            before_early_exit: None,
        });
    }
    Ok(match installed {
        Installed::Unchanged => Plan {
            text: None,
            change: SectionChange::AlreadyCurrent,
            before_early_exit: None,
        },
        Installed::Replaced(text) => Plan {
            text: Some(text),
            change: SectionChange::Updated,
            before_early_exit: None,
        },
        Installed::Relocated { text, before } => Plan {
            text: Some(text),
            change: SectionChange::Updated,
            before_early_exit: before,
        },
        Installed::Appended(text) => Plan {
            text: Some(text),
            change: SectionChange::Written,
            before_early_exit: None,
        },
        Installed::BeforeEarlyExit { text, before } => Plan {
            text: Some(text),
            change: SectionChange::Written,
            before_early_exit: before,
        },
        Installed::SoleBlockContent => Plan {
            text: None,
            change: SectionChange::SoleBlockContent,
            before_early_exit: None,
        },
        Installed::Unparseable { reason } => Plan {
            text: None,
            change: SectionChange::Unparseable { reason },
            before_early_exit: None,
        },
    })
}

/// The removal of the file's section; `None` when it holds none.
fn plan_removal(file: &HookFile) -> Result<Option<Plan>, RepositoryError> {
    let Some(text) = file.text.as_deref() else {
        return Ok(None);
    };
    let removed = _section::remove(text).map_err(|source| file.damaged(source))?;
    Ok(removed.map(|text| Plan {
        text: Some(text),
        change: SectionChange::Removed,
        before_early_exit: None,
    }))
}

/// One hook file as found: its path in the hooks directory, the file its
/// writes go to (a symlink's target), its text and permissions.
struct HookFile {
    hook: Hook,
    path: PathBuf,
    target: PathBuf,
    text: Option<String>,
    permissions: Option<std::fs::Permissions>,
}

impl HookFile {
    /// The hook file for an edit: its target resolved within `bounds`.
    fn read(dir: &Path, hook: Hook, bounds: &Bounds) -> Result<Self, RepositoryError> {
        let path = dir.join(hook.name());
        let target = bounds.resolve(&path)?;
        Self::load(hook, path, target)
    }

    /// The hook file for reporting only; nothing is written through it.
    fn read_only(dir: &Path, hook: Hook) -> Result<Self, RepositoryError> {
        let path = dir.join(hook.name());
        Self::load(hook, path.clone(), path)
    }

    fn load(hook: Hook, path: PathBuf, target: PathBuf) -> Result<Self, RepositoryError> {
        let read_error = |source| RepositoryError::Read {
            path: path.clone(),
            source,
        };
        let bytes = match std::fs::read(&target) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    hook,
                    path,
                    target,
                    text: None,
                    permissions: None,
                });
            }
            Err(source) => return Err(read_error(source)),
        };
        let permissions = std::fs::metadata(&target)
            .map_err(read_error)?
            .permissions();
        let text = String::from_utf8(bytes)
            .map_err(|_| RepositoryError::NotText { path: path.clone() })?;
        Ok(Self {
            hook,
            path,
            target,
            text: Some(text),
            permissions: Some(permissions),
        })
    }

    fn not_executable(&self) -> bool {
        self.permissions
            .as_ref()
            .is_some_and(|permissions| permissions.mode() & 0o111 == 0)
    }

    fn damaged(&self, source: _section::SectionError) -> RepositoryError {
        RepositoryError::Section {
            path: self.path.clone(),
            source,
        }
    }

    fn write(&self, text: &str) -> Result<(), RepositoryError> {
        let permissions = self
            .permissions
            .clone()
            .unwrap_or_else(|| std::fs::Permissions::from_mode(NEW_HOOK_MODE));
        fsx::atomic_write_with_permissions(&self.target, text.as_bytes(), permissions)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status_with(hooks: Vec<HookStatus>) -> HooksStatus {
        HooksStatus {
            dir: HooksDir {
                path: PathBuf::from("/unused/hooks"),
                from_hooks_path: false,
            },
            repository: PathBuf::from("/unused/.git"),
            blueprint_unknown: None,
            hooks,
        }
    }

    fn hook(section: SectionStatus, not_executable: bool) -> HookStatus {
        HookStatus {
            hook: Hook::PostCommit,
            file: PathBuf::from("/unused/hooks/post-commit"),
            section,
            not_executable,
            last_run: None,
        }
    }

    #[test]
    fn all_current_and_executable_requires_nonempty_current_executable_sections() {
        assert!(!status_with(vec![]).all_current_and_executable());
        assert!(
            status_with(vec![hook(SectionStatus::Current, false)]).all_current_and_executable()
        );
        assert!(
            !status_with(vec![hook(SectionStatus::Current, true)]).all_current_and_executable()
        );
        assert!(
            !status_with(vec![hook(SectionStatus::Absent, false)]).all_current_and_executable()
        );
        assert!(
            !status_with(vec![hook(SectionStatus::Outdated, false)]).all_current_and_executable()
        );
        assert!(
            !status_with(vec![hook(
                SectionStatus::Shadowed {
                    line: 3,
                    kind: EarlyExit::Exit,
                },
                false
            )])
            .all_current_and_executable()
        );
        assert!(
            !status_with(vec![hook(
                SectionStatus::Misplaced(MisplacedReason::NestedBlock),
                false,
            )])
            .all_current_and_executable()
        );
        assert!(
            !status_with(vec![hook(
                SectionStatus::Misplaced(MisplacedReason::SoleBlockContent),
                false,
            )])
            .all_current_and_executable()
        );
        assert!(
            !status_with(vec![hook(
                SectionStatus::Unparseable {
                    reason: "unexpected EOF".into(),
                },
                false
            )])
            .all_current_and_executable()
        );
        assert!(
            !status_with(vec![hook(
                SectionStatus::Damaged {
                    reason: "missing end marker".into()
                },
                false
            )])
            .all_current_and_executable()
        );
        assert!(
            !status_with(vec![
                hook(SectionStatus::Current, false),
                hook(SectionStatus::Absent, false),
            ])
            .all_current_and_executable()
        );
    }
}
