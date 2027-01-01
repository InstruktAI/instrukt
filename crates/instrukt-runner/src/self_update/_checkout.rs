//! Adopted `InstruktAI/instrukt` checkout eligibility for local `edge`
//! self-updates (`project/instrukt/spec/domain/runner`, Preparing a local
//! candidate).
//!
//! Registration and adoption establish eligibility only — a local checkout
//! never supplies executable bytes or overrides the canonical remote source.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use instrukt_core::config::Admitted;
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::github::{self, ResolveError};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::process::Limit;
use instrukt_core::repository::{self, HooksStatus, SectionStatus};
use instrukt_outside::{
    Attempted, CallKey, CallMeter, Extent, Gate, Key, Reason, Settings, Tried, Unavailable,
};

use super::_admit::Ancestry;
use super::_ancestry::compare_local_commits;
use super::_poll::RELEASE_REPOSITORY;
use super::_state::Sha1Commit;

/// Fixed canonical HTTPS repository URL fetched for local `edge` builds.
pub(crate) const CANONICAL_REMOTE_URL: &str = "https://github.com/InstruktAI/instrukt.git";

/// Caller identifier recorded on `CallMeter` for canonical Git remote operations.
pub(crate) const GIT_CALLER: &str = "runner.self_update.git";

/// Per-operation cap for lightweight remote `git ls-remote` queries.
const LS_REMOTE_TIMEOUT: Duration = Duration::from_secs(60);

/// Per-operation cap for local working-tree materialization from private bare repo.
const LOCAL_MATERIALIZE_TIMEOUT: Duration = Duration::from_secs(120);

/// Typed failure for canonical remote Git operations distinguishing transient
/// network/service unavailability from malformed or non-transient defects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GitRemoteError {
    TemporaryUnavailable(String),
    Defect(String),
}

/// Whether this home currently has a registered, adopted `InstruktAI/instrukt`
/// checkout qualifying it for local `edge` builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CheckoutEligibility {
    /// At least one registered project resolves to `InstruktAI/instrukt` and
    /// its repository hooks are all current and executable.
    Eligible,
    /// No registered `InstruktAI/instrukt` checkout is present on disk.
    NotEligible,
    /// At least one present registered `InstruktAI/instrukt` checkout failed
    /// local-build eligibility only because one or more required hook sections
    /// are absent, outdated, damaged, or non-executable (and no other matching
    /// checkout is eligible).
    HooksBlocked(String),
    /// A registered `InstruktAI/instrukt` project could not be inspected cleanly.
    Unreadable(String),
}

/// Cheap local-only hint used on `instrukt tick` to decide whether the due
/// `edge` self-update pass should be handed off to the finite maintenance
/// worker. Never runs Git or network I/O.
pub(crate) fn may_have_adopted_checkout(admitted: &Admitted) -> bool {
    !admitted.projects().is_empty()
}

/// Evaluates actual adopted-checkout eligibility across `admitted.projects()`
/// (including registered projects outside `considered`) without running any
/// remote Git fetch or trusting project slug alone.
pub(crate) fn check_adopted_checkout(
    home: &Home,
    admitted: &Admitted,
    api_url: &str,
) -> CheckoutEligibility {
    let mut hooks_blocked: Option<String> = None;
    let mut unreadable: Option<String> = None;
    for project in admitted.projects() {
        if !project.checkout.is_dir() {
            continue;
        }
        // The setting alone, on purpose: where the repository cannot be
        // derived, it still says that this checkout was meant.
        let configured_matches = project
            .config
            .github_repository()
            .ok()
            .flatten()
            .is_some_and(|repo| repo.eq_ignore_ascii_case(RELEASE_REPOSITORY));
        let repo = match github::repository(&project.config, api_url, &project.checkout) {
            Ok(repo) => repo,
            Err(ResolveError::NoRepository { .. }) => continue,
            Err(err) => {
                if configured_matches && unreadable.is_none() {
                    unreadable = Some(format!("cannot verify checkout repository identity: {err}"));
                }
                continue;
            }
        };
        if !repo.eq_ignore_ascii_case(RELEASE_REPOSITORY) {
            continue;
        }
        match repository::hooks_status(home, &project.checkout) {
            Ok(status) if status.all_current_and_executable() => {
                return CheckoutEligibility::Eligible;
            }
            Ok(status) => {
                if hooks_blocked.is_none() {
                    hooks_blocked = Some(format_ineligible_hooks_reason(&project.slug, &status));
                }
            }
            Err(err) => {
                if unreadable.is_none() {
                    unreadable = Some(format!("cannot read checkout hook status: {err}"));
                }
            }
        }
    }
    if let Some(reason) = hooks_blocked {
        CheckoutEligibility::HooksBlocked(reason)
    } else if let Some(reason) = unreadable {
        CheckoutEligibility::Unreadable(reason)
    } else {
        CheckoutEligibility::NotEligible
    }
}

/// Formats a bounded, path-free diagnostic explaining why a matching checkout's
/// hooks failed eligibility and naming the accurate repair remedy.
pub(crate) fn format_ineligible_hooks_reason(slug: &ProjectSlug, status: &HooksStatus) -> String {
    let mut issues = Vec::new();
    let mut needs_install = false;
    let mut has_damaged = false;
    let mut has_sole_block = false;
    let mut has_unparseable = false;
    let mut has_not_executable = false;

    for hook in &status.hooks {
        let mut states = Vec::new();
        match &hook.section {
            SectionStatus::Current => {}
            SectionStatus::Absent => {
                states.push("absent");
                needs_install = true;
            }
            SectionStatus::Outdated => {
                states.push("outdated");
                needs_install = true;
            }
            SectionStatus::Shadowed { .. } => {
                states.push("shadowed");
                needs_install = true;
            }
            SectionStatus::Misplaced(
                instrukt_core::repository::MisplacedReason::SoleBlockContent,
            ) => {
                states.push("misplaced");
                has_sole_block = true;
            }
            SectionStatus::Misplaced(_) => {
                states.push("misplaced");
                needs_install = true;
            }
            SectionStatus::Unparseable { .. } => {
                states.push("unparseable");
                has_unparseable = true;
            }
            SectionStatus::Damaged { .. } => {
                states.push("damaged");
                has_damaged = true;
            }
        }
        if hook.not_executable {
            states.push("not executable");
            has_not_executable = true;
        }
        if !states.is_empty() {
            issues.push(format!("{}: {}", hook.hook.name(), states.join(", ")));
        }
    }

    let detail = if issues.is_empty() {
        needs_install = true;
        "no hooks configured".to_owned()
    } else {
        issues.join(", ")
    };

    let mut actions = Vec::new();
    if has_damaged {
        actions.push("inspect `instrukt hooks status`, repair damaged hook markers");
    }
    if has_sole_block {
        actions.push(
            "inspect `instrukt hooks status`, remove or fill the empty shell block around the instrukt section",
        );
    }
    if has_unparseable {
        actions.push("inspect `instrukt hooks status`, fix unparseable hook shell syntax");
    }
    if has_not_executable {
        actions.push("restore execute permissions (`chmod +x`)");
    }
    if needs_install || has_damaged || has_sole_block || has_unparseable {
        actions.push("run `instrukt hooks install` in the checkout");
    }
    let remedy = if actions.is_empty() {
        "inspect `instrukt hooks status` and run `instrukt hooks install` in the checkout"
            .to_owned()
    } else {
        actions.join(" and ")
    };

    let mut message = format!(
        "local edge build blocked: checkout `{slug}` has ineligible hooks ({detail}); {remedy}"
    );
    if status.dir.from_hooks_path {
        message.push_str(
            "; hooks under `core.hooksPath` are repository files that must be reviewed and committed so canonical checkout sync stays clean",
        );
    }
    message
}

/// Observes the canonical `refs/heads/main` commit SHA from
/// [`CANONICAL_REMOTE_URL`] using isolated supervised Git without touching any
/// adopted developer checkout.
///
/// External `git` is required to speak Git's smart transport and ref discovery
/// protocol. Records one opaque operation on `meter` at send (including failed
/// sends) under [`GIT_CALLER`].
pub(crate) fn observe_canonical_main_tip(
    git_bin: &Path,
    path_env: &str,
    gate: Option<&Gate>,
    meter: Option<&CallMeter>,
    timeout: Duration,
) -> Result<Sha1Commit, GitRemoteError> {
    let run_once = || -> Result<Sha1Commit, GitRemoteError> {
        let scratch =
            fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-git-tip-")).map_err(|err| {
                GitRemoteError::Defect(format!("failed to create tip scratch directory: {err}"))
            })?;
        fsx::set_permissions(scratch.path(), std::fs::Permissions::from_mode(0o700)).map_err(
            |err| {
                GitRemoteError::Defect(format!(
                    "failed to restrict tip scratch directory permissions: {err}"
                ))
            },
        )?;
        if let Some(meter) = meter {
            let key = CallKey::new("git", CANONICAL_REMOTE_URL, GIT_CALLER);
            meter.record_call(&key, "", true, meter.now());
        }
        let args = [
            "-c",
            "credential.helper=",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "submodule.recurse=false",
            "ls-remote",
            "--refs",
            CANONICAL_REMOTE_URL,
            "refs/heads/main",
        ];
        let out = git::run_isolated_output(
            git_bin,
            scratch.path(),
            args,
            Some(path_env),
            timeout.min(LS_REMOTE_TIMEOUT),
        )
        .map_err(|err| classify_git_spawn_error("ls-remote", &err))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return Err(classify_git_stderr("git ls-remote", &stderr));
        }
        parse_ls_remote_main(&String::from_utf8_lossy(&out.stdout))
    };

    run_gated_git(gate, "ls-remote", run_once)
}

fn parse_ls_remote_main(stdout: &str) -> Result<Sha1Commit, GitRemoteError> {
    let mut matched: Option<Sha1Commit> = None;
    for raw in stdout.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((sha, ref_name)) = line.split_once('\t') else {
            continue;
        };
        if ref_name == "refs/heads/main" {
            let parsed = Sha1Commit::parse(sha).map_err(|_| {
                GitRemoteError::Defect(format!(
                    "canonical main ref reported malformed commit `{sha}`"
                ))
            })?;
            if matched.is_some() {
                return Err(GitRemoteError::Defect(
                    "canonical remote returned duplicate refs/heads/main entries".into(),
                ));
            }
            matched = Some(parsed);
        }
    }
    matched.ok_or_else(|| {
        GitRemoteError::Defect("canonical remote did not advertise refs/heads/main".into())
    })
}

/// Private bare Git repository fetched exclusively from [`CANONICAL_REMOTE_URL`]
/// for commit-graph verification and clean detached source materializations.
pub(crate) struct PrivateCanonicalRepo {
    git_dir: PathBuf,
    empty_template: PathBuf,
    git_bin: PathBuf,
    path_env: String,
}

impl PrivateCanonicalRepo {
    /// Initializes a private bare repository under `scratch_root` with an empty
    /// template (no hooks) and fetches canonical `refs/heads/main` (plus
    /// `refs/tags/<tag>` only when `stable_tag` is needed for a stable baseline).
    /// Returns the repo handle and the verified 40-char fetched `main` commit.
    pub(crate) fn init_and_fetch_main(
        git_bin: &Path,
        path_env: &str,
        scratch_root: &Path,
        stable_tag: Option<&str>,
        gate: Option<&Gate>,
        meter: Option<&CallMeter>,
        limit: Limit,
    ) -> Result<(Self, Sha1Commit), GitRemoteError> {
        let empty_template = scratch_root.join("empty-template");
        let git_dir = scratch_root.join("canonical.git");
        fsx::create_dir_all(&empty_template).map_err(|err| {
            GitRemoteError::Defect(format!("failed to create empty git template dir: {err}"))
        })?;
        fsx::set_permissions(&empty_template, std::fs::Permissions::from_mode(0o700)).map_err(
            |err| {
                GitRemoteError::Defect(format!("failed to restrict empty git template dir: {err}"))
            },
        )?;
        fsx::create_dir_all(&git_dir).map_err(|err| {
            GitRemoteError::Defect(format!("failed to create private git repo dir: {err}"))
        })?;
        fsx::set_permissions(&git_dir, std::fs::Permissions::from_mode(0o700)).map_err(|err| {
            GitRemoteError::Defect(format!("failed to restrict private git repo dir: {err}"))
        })?;

        let template_arg = format!("--template={}", empty_template.display());
        let init_out = git::run_isolated_output(
            git_bin,
            &git_dir,
            ["init", "--bare", "--quiet", &template_arg],
            Some(path_env),
            limit.remaining().min(LOCAL_MATERIALIZE_TIMEOUT),
        )
        .map_err(|err| GitRemoteError::Defect(format!("git init --bare failed: {err}")))?;
        if !init_out.status.success() {
            return Err(GitRemoteError::Defect(format!(
                "git init --bare failed: {}",
                String::from_utf8_lossy(&init_out.stderr).trim()
            )));
        }

        let repo = Self {
            git_dir,
            empty_template,
            git_bin: git_bin.to_path_buf(),
            path_env: path_env.to_owned(),
        };
        repo.fetch_refspecs(
            &[
                "+refs/heads/main:refs/remotes/canonical/main",
                "+refs/tags/v*:refs/tags/v*",
            ],
            gate,
            meter,
            limit,
        )?;
        let fetched_main = repo.resolve_ref("refs/remotes/canonical/main^{commit}")?;

        if let Some(tag) = stable_tag
            && !tag.starts_with('v')
        {
            let refspec = format!("+refs/tags/{tag}:refs/tags/{tag}");
            // Missing remote tag is tolerated here so ancestry fails closed
            // without misreporting an outage.
            if let Err(err @ GitRemoteError::TemporaryUnavailable(_)) =
                repo.fetch_refspecs(&[&refspec], gate, meter, limit)
            {
                return Err(err);
            }
        }

        Ok((repo, fetched_main))
    }

    pub(crate) fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// Returns the highest canonical `v<major>.<minor>.<patch>` release tag
    /// reachable from `commit` in this private canonical repository.
    pub(crate) fn highest_reachable_stable_version(
        &self,
        commit: &Sha1Commit,
        limit: Limit,
    ) -> Result<Option<semver::Version>, String> {
        let timeout = limit.remaining().min(LOCAL_MATERIALIZE_TIMEOUT);
        if timeout.is_zero() {
            return Err("local build time limit expired before inspecting release tags".into());
        }
        let out = git::run_isolated_output(
            &self.git_bin,
            &self.git_dir,
            ["tag", "--merged", commit.as_str(), "--list", "v*"],
            Some(&self.path_env),
            timeout,
        )
        .map_err(|err| format!("git tag --merged failed: {err}"))?;
        if !out.status.success() {
            return Err(format!(
                "git tag --merged failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let mut best: Option<semver::Version> = None;
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let Some(ver) = super::_admit::parse_stable_tag(line.trim()) else {
                continue;
            };
            if best.as_ref().is_none_or(|cur| ver > *cur) {
                best = Some(ver);
            }
        }
        Ok(best)
    }

    /// Materializes a fresh clean detached working tree at `commit` in
    /// `dest_dir` from this private repository (zero external network traffic,
    /// empty template, hooks/filters/submodules disabled).
    pub(crate) fn materialize_detached_checkout(
        &self,
        commit: &Sha1Commit,
        dest_dir: &Path,
        limit: Limit,
    ) -> Result<(), String> {
        fsx::create_dir_all(dest_dir)
            .map_err(|err| format!("failed to create clean source directory: {err}"))?;
        let template_arg = format!("--template={}", self.empty_template.display());
        let timeout = limit.remaining().min(LOCAL_MATERIALIZE_TIMEOUT);
        if timeout.is_zero() {
            return Err("local build time limit expired before source materialization".into());
        }

        let run_local = |args: &[&str]| -> Result<std::process::Output, String> {
            let out = git::run_isolated_output(
                &self.git_bin,
                dest_dir,
                args,
                Some(&self.path_env),
                limit.remaining().min(LOCAL_MATERIALIZE_TIMEOUT),
            )
            .map_err(|err| format!("git {} failed: {err}", args.join(" ")))?;
            if !out.status.success() {
                return Err(format!(
                    "git {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            Ok(out)
        };

        run_local(&["init", "--quiet", &template_arg])?;
        let git_dir_str = self.git_dir.to_string_lossy().into_owned();
        run_local(&[
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "submodule.recurse=false",
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            &git_dir_str,
            commit.as_str(),
        ])?;
        run_local(&[
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "submodule.recurse=false",
            "-c",
            "advice.detachedHead=false",
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.clean=",
            "checkout",
            "--quiet",
            "--detach",
            "FETCH_HEAD",
        ])?;

        // Confirm detached HEAD matches exact pinned commit and working tree is clean.
        let head_out = run_local(&["rev-parse", "--verify", "HEAD^{commit}"])?;
        let head = String::from_utf8_lossy(&head_out.stdout).trim().to_owned();
        if head != commit.as_str() {
            return Err(format!(
                "materialized HEAD `{head}` does not match pinned commit `{commit}`"
            ));
        }
        let status_out = run_local(&["status", "--porcelain", "--untracked-files=all"])?;
        if !status_out.stdout.is_empty() {
            return Err("freshly materialized source tree is not clean".into());
        }
        Ok(())
    }

    /// Re-verifies that `pinned_commit` still lies on canonical `refs/heads/main`:
    /// queries the remote tip once and fetches only a delta when `main` moved.
    /// Descendant-only advancement authorizes the pinned ancestor; a rewritten
    /// or side-branch tip returns `Ok(false)`.
    pub(crate) fn recheck_canonical_main_membership(
        &self,
        pinned_commit: &Sha1Commit,
        gate: Option<&Gate>,
        meter: Option<&CallMeter>,
        limit: Limit,
    ) -> Result<bool, GitRemoteError> {
        let timeout = limit.remaining();
        if timeout.is_zero() {
            return Err(GitRemoteError::TemporaryUnavailable(
                "local build time limit expired before canonical ancestry recheck".into(),
            ));
        }
        let current_tip =
            observe_canonical_main_tip(&self.git_bin, &self.path_env, gate, meter, timeout)?;
        if &current_tip == pinned_commit {
            return Ok(true);
        }
        self.fetch_refspecs(
            &["+refs/heads/main:refs/remotes/canonical/main"],
            gate,
            meter,
            limit,
        )?;
        let fetched_tip = self.resolve_ref("refs/remotes/canonical/main^{commit}")?;
        match compare_local_commits(
            &self.git_dir,
            &self.git_bin,
            &self.path_env,
            pinned_commit,
            &fetched_tip,
        ) {
            Ok(Ancestry::Equal | Ancestry::CandidateNewer) => Ok(true),
            Ok(Ancestry::CandidateOlder | Ancestry::Unrelated | Ancestry::Unresolved) => Ok(false),
            Err(err) => Err(GitRemoteError::Defect(err)),
        }
    }

    fn fetch_refspecs(
        &self,
        refspecs: &[&str],
        gate: Option<&Gate>,
        meter: Option<&CallMeter>,
        limit: Limit,
    ) -> Result<(), GitRemoteError> {
        let run_once = || -> Result<(), GitRemoteError> {
            let timeout = limit.remaining();
            if timeout.is_zero() {
                return Err(GitRemoteError::TemporaryUnavailable(
                    "local build time limit expired before git fetch".into(),
                ));
            }
            if let Some(meter) = meter {
                let key = CallKey::new("git", CANONICAL_REMOTE_URL, GIT_CALLER);
                meter.record_call(&key, "", true, meter.now());
            }
            let mut args = vec![
                "-c",
                "credential.helper=",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "submodule.recurse=false",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                CANONICAL_REMOTE_URL,
            ];
            args.extend_from_slice(refspecs);
            let out = git::run_isolated_output(
                &self.git_bin,
                &self.git_dir,
                args,
                Some(&self.path_env),
                timeout,
            )
            .map_err(|err| classify_git_spawn_error("fetch", &err))?;
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                return Err(classify_git_stderr("git fetch", &stderr));
            }
            Ok(())
        };
        run_gated_git(gate, "fetch", run_once)
    }

    fn resolve_ref(&self, spec: &str) -> Result<Sha1Commit, GitRemoteError> {
        let out = git::run_isolated_output(
            &self.git_bin,
            &self.git_dir,
            ["rev-parse", "--verify", spec],
            Some(&self.path_env),
            Duration::from_secs(30),
        )
        .map_err(|err| GitRemoteError::Defect(format!("git rev-parse {spec} failed: {err}")))?;
        if !out.status.success() {
            return Err(GitRemoteError::Defect(format!(
                "git rev-parse {spec} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        Sha1Commit::parse(&sha).map_err(|_| {
            GitRemoteError::Defect(format!(
                "fetched ref `{spec}` resolved to malformed commit `{sha}`"
            ))
        })
    }
}

fn classify_git_spawn_error(op: &str, err: &git::GitError) -> GitRemoteError {
    if matches!(
        err,
        git::GitError::Spawn { source, .. } if source.kind() == std::io::ErrorKind::TimedOut
    ) {
        GitRemoteError::TemporaryUnavailable(format!("git {op} timed out"))
    } else {
        GitRemoteError::Defect(format!("git {op} failed to run: {err}"))
    }
}

fn classify_git_stderr(op: &str, stderr: &str) -> GitRemoteError {
    if crate::sources::classify_git_remote_stderr(stderr).is_some() {
        GitRemoteError::TemporaryUnavailable(format!("{op} temporarily unavailable: {stderr}"))
    } else {
        GitRemoteError::Defect(format!("{op} failed: {stderr}"))
    }
}

fn run_gated_git<T, F>(
    gate: Option<&Gate>,
    op: &'static str,
    run_once: F,
) -> Result<T, GitRemoteError>
where
    F: FnOnce() -> Result<T, GitRemoteError>,
{
    let Some(gate) = gate else {
        return run_once();
    };
    let key = Key::new("git", [CANONICAL_REMOTE_URL]).item(op);
    let settings = Settings::default();
    match gate.attempt(&key, &settings, || match run_once() {
        Ok(val) => Tried::Done(val),
        Err(GitRemoteError::TemporaryUnavailable(reason)) => {
            let reason_kind = crate::sources::classify_git_remote_stderr(&reason)
                .unwrap_or(Reason::Unavailable { status: None });
            Tried::Unavailable(
                Unavailable {
                    reason: reason_kind,
                    extent: Extent::Scope,
                    named: None,
                },
                GitRemoteError::TemporaryUnavailable(reason),
            )
        }
        Err(defect @ GitRemoteError::Defect(_)) => Tried::Defect(defect),
    }) {
        Attempted::Done(val) => Ok(val),
        Attempted::Wait { wait, error } => Err(error.unwrap_or_else(|| {
            GitRemoteError::TemporaryUnavailable(format!("git gate waiting: {}", wait.reason()))
        })),
        Attempted::Defect(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ls_remote_main_extracts_exact_main_commit_sha() {
        let sha = "a".repeat(40);
        let stdout = format!(
            "{}\trefs/heads/other\n{sha}\trefs/heads/main\n",
            "b".repeat(40)
        );
        assert_eq!(parse_ls_remote_main(&stdout).unwrap().as_str(), sha);
    }

    #[test]
    fn parse_ls_remote_main_rejects_malformed_sha() {
        assert!(matches!(
            parse_ls_remote_main("short\trefs/heads/main\n"),
            Err(GitRemoteError::Defect(_))
        ));
    }

    #[test]
    fn parse_ls_remote_main_rejects_missing_main_ref() {
        assert!(matches!(
            parse_ls_remote_main(&format!("{}\trefs/heads/other\n", "a".repeat(40))),
            Err(GitRemoteError::Defect(_))
        ));
    }

    #[test]
    fn parse_ls_remote_main_rejects_duplicate_main_ref() {
        let sha = "a".repeat(40);
        let dup = format!("{sha}\trefs/heads/main\n{sha}\trefs/heads/main\n");
        assert!(matches!(
            parse_ls_remote_main(&dup),
            Err(GitRemoteError::Defect(_))
        ));
    }

    #[test]
    fn classify_git_spawn_error_maps_typed_timeout_to_temporary_unavailable() {
        let timeout = git::GitError::Spawn {
            dir: PathBuf::from("/tmp"),
            source: std::io::Error::new(std::io::ErrorKind::TimedOut, "deadline"),
        };
        assert!(matches!(
            classify_git_spawn_error("ls-remote", &timeout),
            GitRemoteError::TemporaryUnavailable(_)
        ));
    }

    #[test]
    fn classify_git_spawn_error_maps_non_timeout_to_defect() {
        let other = git::GitError::Spawn {
            dir: PathBuf::from("/tmp"),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "missing binary"),
        };
        assert!(matches!(
            classify_git_spawn_error("ls-remote", &other),
            GitRemoteError::Defect(_)
        ));
    }

    #[test]
    fn format_ineligible_hooks_reason_names_states_and_remedies_without_paths() {
        use instrukt_core::repository::{EarlyExit, Hook, HookStatus, HooksDir};

        let slug = ProjectSlug::parse("instrukt").unwrap();
        let make_status = |from_hooks_path: bool, hooks: Vec<HookStatus>| HooksStatus {
            dir: HooksDir {
                path: PathBuf::from("/private/machine/checkout/.githooks"),
                from_hooks_path,
            },
            repository: PathBuf::from("/private/machine/checkout/.git"),
            blueprint_unknown: None,
            hooks,
        };
        let make_hook = |hook: Hook, section: SectionStatus, not_executable: bool| HookStatus {
            hook,
            file: PathBuf::from(format!("/private/machine/checkout/.githooks/{hook}")),
            section,
            not_executable,
            last_run: None,
        };

        let absent = format_ineligible_hooks_reason(
            &slug,
            &make_status(
                false,
                vec![
                    make_hook(Hook::PreCommit, SectionStatus::Current, false),
                    make_hook(Hook::PrePush, SectionStatus::Absent, false),
                ],
            ),
        );
        assert!(absent.contains("pre-push: absent"), "{absent}");
        assert!(absent.contains("instrukt hooks install"), "{absent}");
        assert!(!absent.contains("/private/machine"), "{absent}");
        assert!(!absent.contains("core.hooksPath"), "{absent}");

        let tracked = format_ineligible_hooks_reason(
            &slug,
            &make_status(
                true,
                vec![make_hook(Hook::PrePush, SectionStatus::Absent, false)],
            ),
        );
        assert!(tracked.contains("pre-push: absent"), "{tracked}");
        assert!(tracked.contains("core.hooksPath"), "{tracked}");
        assert!(!tracked.contains("/private/machine"), "{tracked}");

        let mixed = format_ineligible_hooks_reason(
            &slug,
            &make_status(
                false,
                vec![
                    make_hook(Hook::PostCommit, SectionStatus::Outdated, true),
                    make_hook(
                        Hook::PrePush,
                        SectionStatus::Damaged {
                            reason: "secret marker text at line 9".into(),
                        },
                        false,
                    ),
                ],
            ),
        );
        assert!(
            mixed.contains("post-commit: outdated, not executable"),
            "{mixed}"
        );
        assert!(mixed.contains("pre-push: damaged"), "{mixed}");
        assert!(mixed.contains("chmod +x"), "{mixed}");
        assert!(mixed.contains("repair damaged hook markers"), "{mixed}");
        assert!(mixed.contains("instrukt hooks install"), "{mixed}");
        assert!(!mixed.contains("secret marker text"), "{mixed}");

        let empty = format_ineligible_hooks_reason(&slug, &make_status(false, vec![]));
        assert!(empty.contains("no hooks configured"), "{empty}");
        assert!(empty.contains("instrukt hooks install"), "{empty}");

        let shadowed = format_ineligible_hooks_reason(
            &slug,
            &make_status(
                false,
                vec![make_hook(
                    Hook::PrePush,
                    SectionStatus::Shadowed {
                        line: 4,
                        kind: EarlyExit::Exit,
                    },
                    false,
                )],
            ),
        );
        assert!(shadowed.contains("pre-push: shadowed"), "{shadowed}");
        assert!(shadowed.contains("instrukt hooks install"), "{shadowed}");
        assert!(!shadowed.contains("/private/machine"), "{shadowed}");

        let misplaced = format_ineligible_hooks_reason(
            &slug,
            &make_status(
                false,
                vec![make_hook(
                    Hook::PreCommit,
                    SectionStatus::Misplaced(
                        instrukt_core::repository::MisplacedReason::NestedBlock,
                    ),
                    false,
                )],
            ),
        );
        assert!(misplaced.contains("pre-commit: misplaced"), "{misplaced}");
        assert!(misplaced.contains("instrukt hooks install"), "{misplaced}");
        assert!(!misplaced.contains("syntax"), "{misplaced}");
        assert!(!misplaced.contains("/private/machine"), "{misplaced}");

        let sole_block = format_ineligible_hooks_reason(
            &slug,
            &make_status(
                false,
                vec![make_hook(
                    Hook::PreCommit,
                    SectionStatus::Misplaced(
                        instrukt_core::repository::MisplacedReason::SoleBlockContent,
                    ),
                    false,
                )],
            ),
        );
        assert!(sole_block.contains("pre-commit: misplaced"), "{sole_block}");
        assert!(
            sole_block.contains("remove or fill the empty shell block around the instrukt section"),
            "{sole_block}"
        );
        assert!(
            !sole_block.contains("move the instrukt section out"),
            "{sole_block}"
        );
        assert!(
            sole_block.contains("instrukt hooks install"),
            "{sole_block}"
        );
        assert!(!sole_block.contains("unparseable"), "{sole_block}");
        assert!(!sole_block.contains("syntax"), "{sole_block}");
        assert!(!sole_block.contains("/private/machine"), "{sole_block}");

        let unparseable = format_ineligible_hooks_reason(
            &slug,
            &make_status(
                false,
                vec![make_hook(
                    Hook::PrePush,
                    SectionStatus::Unparseable {
                        reason: "secret syntax text".into(),
                    },
                    false,
                )],
            ),
        );
        assert!(
            unparseable.contains("pre-push: unparseable"),
            "{unparseable}"
        );
        assert!(
            unparseable.contains("fix unparseable hook shell syntax"),
            "{unparseable}"
        );
        assert!(
            unparseable.contains("instrukt hooks install"),
            "{unparseable}"
        );
        assert!(!unparseable.contains("secret syntax text"), "{unparseable}");
    }
}
