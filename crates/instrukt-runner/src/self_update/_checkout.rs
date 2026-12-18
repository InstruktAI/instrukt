//! Adopted `InstruktAI/instrukt` checkout eligibility for local `edge`
//! self-updates (`project/instrukt/spec/domain/runner`, Preparing a local
//! candidate).
//!
//! Registration and adoption establish eligibility only — a local checkout
//! never supplies executable bytes or overrides the canonical remote source.

use std::path::{Path, PathBuf};
use std::time::Duration;

use instrukt_core::config::Admitted;
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::github::{self, ResolveError};
use instrukt_core::home::Home;
use instrukt_core::ids::CommitSha;
use instrukt_core::process::Limit;
use instrukt_core::repository;
use instrukt_outside::{
    Attempted, CallKey, CallMeter, Extent, Gate, Key, Reason, Settings, Tried, Unavailable,
};

use super::_admit::Ancestry;
use super::_ancestry::compare_local_commits;
use super::_poll::RELEASE_REPOSITORY;
use super::_state::parse_sha1_commit;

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
    /// No registered project qualifies (absent, different repository, or
    /// missing/outdated/damaged/non-executable hooks).
    NotEligible,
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
    let mut unreadable: Option<String> = None;
    for project in admitted.projects() {
        if !project.checkout.is_dir() {
            continue;
        }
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
            Ok(_) => {}
            Err(err) => {
                if unreadable.is_none() {
                    unreadable = Some(format!("cannot read checkout hook status: {err}"));
                }
            }
        }
    }
    match unreadable {
        Some(reason) => CheckoutEligibility::Unreadable(reason),
        None => CheckoutEligibility::NotEligible,
    }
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
    scratch_dir: &Path,
    gate: Option<&Gate>,
    meter: Option<&CallMeter>,
    timeout: Duration,
) -> Result<CommitSha, GitRemoteError> {
    let run_once = || -> Result<CommitSha, GitRemoteError> {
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
            scratch_dir,
            args,
            Some(path_env),
            timeout.min(LS_REMOTE_TIMEOUT),
        )
        .map_err(|err| classify_git_spawn_error("ls-remote", &err.to_string()))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return Err(classify_git_stderr("git ls-remote", &stderr));
        }
        parse_ls_remote_main(&String::from_utf8_lossy(&out.stdout))
    };

    run_gated_git(gate, "ls-remote", run_once)
}

fn parse_ls_remote_main(stdout: &str) -> Result<CommitSha, GitRemoteError> {
    let mut matched: Option<CommitSha> = None;
    for raw in stdout.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Some((sha, ref_name)) = line.split_once('\t') else {
            continue;
        };
        if ref_name == "refs/heads/main" {
            let parsed = parse_sha1_commit(sha).map_err(|_| {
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
    ) -> Result<(Self, CommitSha), GitRemoteError> {
        let empty_template = scratch_root.join("empty-template");
        let git_dir = scratch_root.join("canonical.git");
        fsx::create_dir_all(&empty_template).map_err(|err| {
            GitRemoteError::Defect(format!("failed to create empty git template dir: {err}"))
        })?;
        fsx::create_dir_all(&git_dir).map_err(|err| {
            GitRemoteError::Defect(format!("failed to create private git repo dir: {err}"))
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
        repo.fetch_refspec(
            "+refs/heads/main:refs/remotes/canonical/main",
            gate,
            meter,
            limit,
        )?;
        let fetched_main = repo.resolve_ref("refs/remotes/canonical/main^{commit}")?;

        if let Some(tag) = stable_tag {
            let refspec = format!("+refs/tags/{tag}:refs/tags/{tag}");
            // Missing remote tag is tolerated here so ancestry fails closed
            // without misreporting an outage.
            if let Err(err @ GitRemoteError::TemporaryUnavailable(_)) =
                repo.fetch_refspec(&refspec, gate, meter, limit)
            {
                return Err(err);
            }
        }

        Ok((repo, fetched_main))
    }

    pub(crate) fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// Materializes a fresh clean detached working tree at `commit` in
    /// `dest_dir` from this private repository (zero external network traffic,
    /// empty template, hooks/filters/submodules disabled).
    pub(crate) fn materialize_detached_checkout(
        &self,
        commit: &CommitSha,
        dest_dir: &Path,
        limit: Limit,
    ) -> Result<(), String> {
        let commit = parse_sha1_commit(commit.as_str())
            .map_err(|_| format!("refusing to materialize malformed commit `{commit}`"))?;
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
        pinned_commit: &CommitSha,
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
        let current_tip = observe_canonical_main_tip(
            &self.git_bin,
            &self.path_env,
            &self.git_dir,
            gate,
            meter,
            timeout,
        )?;
        if &current_tip == pinned_commit {
            return Ok(true);
        }
        self.fetch_refspec(
            "+refs/heads/main:refs/remotes/canonical/main",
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

    fn fetch_refspec(
        &self,
        refspec: &str,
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
            let out = git::run_isolated_output(
                &self.git_bin,
                &self.git_dir,
                [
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
                    refspec,
                ],
                Some(&self.path_env),
                timeout,
            )
            .map_err(|err| classify_git_spawn_error("fetch", &err.to_string()))?;
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                return Err(classify_git_stderr("git fetch", &stderr));
            }
            Ok(())
        };
        run_gated_git(gate, "fetch", run_once)
    }

    fn resolve_ref(&self, spec: &str) -> Result<CommitSha, GitRemoteError> {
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
        parse_sha1_commit(&sha).map_err(|_| {
            GitRemoteError::Defect(format!(
                "fetched ref `{spec}` resolved to malformed commit `{sha}`"
            ))
        })
    }
}

fn classify_git_spawn_error(op: &str, detail: &str) -> GitRemoteError {
    if detail.contains("did not finish within") || detail.contains("timed out") {
        GitRemoteError::TemporaryUnavailable(format!("git {op} timed out"))
    } else {
        GitRemoteError::Defect(format!("git {op} failed to run: {detail}"))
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
    use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
    use instrukt_core::{fsx, git};

    fn make_home() -> (tempfile::TempDir, Home) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let yaml = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: edge\n");
        fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
        (dir, home)
    }

    fn init_repo(dir: &std::path::Path, project_slug: &str, github_repo: &str) {
        std::fs::create_dir_all(dir).unwrap();
        git::run(dir, ["init", "-q", "--initial-branch=main"]).unwrap();
        git::run(dir, ["config", "user.name", "Test"]).unwrap();
        git::run(dir, ["config", "user.email", "test@example.test"]).unwrap();
        git::run(dir, ["config", "commit.gpgsign", "false"]).unwrap();
        let yaml = format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: {project_slug}\ngithub:\n  repository: {github_repo}\n"
        );
        std::fs::write(dir.join("instrukt.yaml"), yaml).unwrap();
        git::run(dir, ["add", "."]).unwrap();
        git::run(dir, ["commit", "-q", "-m", "seed"]).unwrap();
    }

    fn register_project(home: &Home, slug: &str, checkout: &std::path::Path) {
        let commit = git::run(checkout, ["rev-parse", "HEAD"]).unwrap();
        let pub_dir = home.publication_state_dir();
        std::fs::create_dir_all(&pub_dir).unwrap();
        let yaml = format!(
            "project: {slug}\ncommit: {}\ncheckout: {}\n",
            commit.trim(),
            checkout.display()
        );
        std::fs::write(pub_dir.join(format!("{slug}.yaml")), yaml).unwrap();
    }

    #[test]
    fn eligibility_requires_registered_repo_match_and_current_executable_hooks() {
        let (dir, home) = make_home();

        // Matching slug alone with unrelated GitHub repo does not qualify.
        let wrong_repo = dir.path().join("wrong");
        init_repo(&wrong_repo, "instrukt", "OtherOrg/instrukt");
        repository::install_hooks(&home, &wrong_repo).unwrap();
        register_project(&home, "instrukt", &wrong_repo);
        let admitted = Admitted::load(&home).unwrap().generation;
        assert!(may_have_adopted_checkout(&admitted));
        assert_eq!(
            check_adopted_checkout(&home, &admitted, "https://api.github.com"),
            CheckoutEligibility::NotEligible
        );

        // Matching canonical repo with incomplete/removed hooks does not qualify.
        let real_repo = dir.path().join("real");
        init_repo(&real_repo, "my-alias", RELEASE_REPOSITORY);
        register_project(&home, "my-alias", &real_repo);
        let admitted = Admitted::load(&home).unwrap().generation;
        assert_eq!(
            check_adopted_checkout(&home, &admitted, "https://api.github.com"),
            CheckoutEligibility::NotEligible
        );

        // Installing current executable hooks qualifies even with a non-matching slug
        // and with todos/events switched off (outside `considered`).
        repository::install_hooks(&home, &real_repo).unwrap();
        let admitted = Admitted::load(&home).unwrap().generation;
        assert_eq!(
            check_adopted_checkout(&home, &admitted, "https://api.github.com"),
            CheckoutEligibility::Eligible
        );

        // Removing the checkout loses eligibility cleanly.
        std::fs::remove_dir_all(&real_repo).unwrap();
        let admitted = Admitted::load(&home).unwrap().generation;
        assert_eq!(
            check_adopted_checkout(&home, &admitted, "https://api.github.com"),
            CheckoutEligibility::NotEligible
        );
    }
}
