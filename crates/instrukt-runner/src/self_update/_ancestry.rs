//! Ancestry evidence for ordering local canonical `main` builds against
//! published `edge` releases (`project/instrukt/spec/domain/runner`).
//!
//! Provides:
//! - Exact Linux CI evidence before acquiring canonical source.
//! - Remote GitHub ref + compare proofs when no local canonical Git graph is
//!   fetched (e.g., an active local build after checkout removal).
//! - Local private-repository Git graph checks used by the host build path.

use std::path::Path;
use std::time::Duration;

use instrukt_core::git;
use instrukt_outside::http::{read_bounded_body, redact_url, send_metered};
use instrukt_outside::{
    Attempted, CallKey, CallMeter, ChargeRule, Extent, Gate, Key, Named, Reason, Settings, Tried,
    Unavailable,
};
use jiff::Timestamp;
use serde::Deserialize;

use super::_admit::Ancestry;
use super::_poll::{
    MIN_POLL_CADENCE, RELEASE_REPOSITORY, build_releases_client, check_download_url,
    compute_next_poll_at,
};
use super::_state::Sha1Commit;

/// Maximum JSON response body read for GitHub ancestry and workflow queries.
const MAX_EVIDENCE_JSON_BYTES: usize = 256 * 1024;

/// Caller identifier recorded in `CallMeter` for remote ref/compare queries.
pub(crate) const ANCESTRY_CALLER: &str = "runner.self_update.ancestry";

/// Verified remote ancestry evidence comparing a published `edge` manifest
/// against the active local canonical commit and canonical `main`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemotePublishedProof {
    pub published_sha40: Sha1Commit,
    pub published_on_main: bool,
    pub published_vs_active: Ancestry,
    pub next_poll_at: Timestamp,
}

/// Typed failure of a remote ancestry proof distinguishing transient outage /
/// publication refresh races from malformed or invalid API responses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RemoteAncestryError {
    TemporaryUnavailable {
        reason: String,
        next_poll_at: Timestamp,
    },
    Defect {
        reason: String,
        next_poll_at: Timestamp,
    },
}

#[derive(Debug, Deserialize)]
struct GitRefResponse {
    object: GitRefObject,
}

#[derive(Debug, Deserialize)]
struct GitRefObject {
    sha: String,
    #[serde(rename = "type")]
    object_type: String,
}

#[derive(Debug, Deserialize)]
struct GitCompareResponse {
    status: String,
}

#[derive(Deserialize)]
struct WorkflowRuns {
    total_count: usize,
    workflow_runs: Vec<WorkflowRun>,
}

#[derive(Clone, Deserialize)]
struct WorkflowRun {
    id: u64,
    run_attempt: u64,
    repository: Repository,
    head_repository: Repository,
    head_branch: String,
    head_sha: String,
    event: String,
    status: String,
    conclusion: Option<String>,
}

#[derive(Clone, Deserialize)]
struct Repository {
    full_name: String,
}

impl WorkflowRuns {
    // Match the exact-revision proof in scripts/ci-evidence.py. A successful
    // older run must not mask a pending or failed rerun.
    fn confirms(&self, tip: &Sha1Commit) -> bool {
        self.total_count == self.workflow_runs.len()
            && self
                .workflow_runs
                .iter()
                .max_by_key(|run| (run.id, run.run_attempt))
                .is_some_and(|run| {
                    run.repository.full_name == RELEASE_REPOSITORY
                        && run.head_repository.full_name == RELEASE_REPOSITORY
                        && run.head_branch == "main"
                        && run.event == "push"
                        && run.head_sha == tip.as_str()
                        && run.status == "completed"
                        && run.conclusion.as_deref() == Some("success")
                })
    }
}

/// One bounded, metered read against the same API as the release poll.
pub(super) fn confirm_main_ci(
    api_base: &str,
    tip: &Sha1Commit,
    now: Timestamp,
    gate: Option<&Gate>,
    meter: Option<&CallMeter>,
) -> Result<(bool, Timestamp), RemoteAncestryError> {
    let fetch = || fetch_main_ci(api_base, tip, now, meter);
    let Some(gate) = gate else {
        return fetch();
    };
    let key = Key::new("github-actions", [RELEASE_REPOSITORY]).item("ci.yml");
    match gate.attempt(&key, &Settings::default(), || match fetch() {
        Ok(proof) => Tried::Done(proof),
        Err(err @ RemoteAncestryError::TemporaryUnavailable { next_poll_at, .. }) => {
            Tried::Unavailable(
                Unavailable {
                    reason: Reason::Unavailable { status: None },
                    extent: Extent::Scope,
                    named: Some(Named::At(next_poll_at)),
                },
                err,
            )
        }
        Err(err @ RemoteAncestryError::Defect { .. }) => Tried::Defect(err),
    }) {
        Attempted::Done(proof) => Ok(proof),
        Attempted::Defect(err) => Err(err),
        Attempted::Wait { wait, error } => {
            Err(
                error.unwrap_or_else(|| RemoteAncestryError::TemporaryUnavailable {
                    reason: format!("Linux CI check deferred: {}", wait.reason()),
                    next_poll_at: now + MIN_POLL_CADENCE,
                }),
            )
        }
    }
}

fn fetch_main_ci(
    api_base: &str,
    tip: &Sha1Commit,
    now: Timestamp,
    meter: Option<&CallMeter>,
) -> Result<(bool, Timestamp), RemoteAncestryError> {
    let client = build_releases_client().map_err(|reason| RemoteAncestryError::Defect {
        reason,
        next_poll_at: now + MIN_POLL_CADENCE,
    })?;
    let key = CallKey::new(
        "github",
        redact_url(api_base).trim_end_matches('/').to_owned(),
        "runner.self_update.ci",
    );
    let url = format!(
        "{api_base}/repos/{RELEASE_REPOSITORY}/actions/workflows/ci.yml/runs?branch=main&event=push&head_sha={tip}&per_page=10"
    );
    let (runs, deadline) = instrukt_outside::runtime::block_on(get_json::<WorkflowRuns>(
        &client, &url, &key, now, meter,
    ))
    .map_err(|err| RemoteAncestryError::TemporaryUnavailable {
        reason: format!("async runtime unavailable for Linux CI check: {err}"),
        next_poll_at: now + MIN_POLL_CADENCE,
    })??;
    Ok((runs.confirms(tip), deadline))
}

/// Proves whether the published `edge` release (`published_sha12`) sits on
/// canonical `main` and how it orders against `active_sha40`, using only
/// bounded metered GitHub ref and compare endpoints (skipping any compare
/// where both sides are already equal).
pub(crate) fn prove_published_against_local_remote(
    api_base: &str,
    active_sha40: &Sha1Commit,
    published_sha12: &str,
    now: Timestamp,
    meter: Option<&CallMeter>,
) -> Result<RemotePublishedProof, RemoteAncestryError> {
    let api_base = api_base.trim().trim_end_matches('/');
    if let Err(reason) = check_download_url(api_base, api_base) {
        return Err(RemoteAncestryError::Defect {
            reason,
            next_poll_at: now + MIN_POLL_CADENCE,
        });
    }
    let client = build_releases_client().map_err(|reason| RemoteAncestryError::Defect {
        reason,
        next_poll_at: now + MIN_POLL_CADENCE,
    })?;
    let call_key = CallKey::new(
        "github",
        redact_url(api_base).trim_end_matches('/').to_owned(),
        ANCESTRY_CALLER,
    );

    let res = instrukt_outside::runtime::block_on(async {
        let mut next_poll_at = now + MIN_POLL_CADENCE;

        // 1. Resolve lightweight (or annotated) `tags/edge` ref and confirm
        //    its full 40-char commit SHA matches the manifest's 12-char prefix.
        let edge_ref_url = format!("{api_base}/repos/{RELEASE_REPOSITORY}/git/ref/tags/edge");
        let (edge_ref, deadline) =
            get_json::<GitRefResponse>(&client, &edge_ref_url, &call_key, now, meter).await?;
        next_poll_at = next_poll_at.max(deadline);

        let published_raw = match edge_ref.object.object_type.as_str() {
            "commit" => edge_ref.object.sha,
            "tag" => {
                let tag_sha = Sha1Commit::parse(&edge_ref.object.sha).map_err(|_| {
                    RemoteAncestryError::Defect {
                        reason: "GitHub edge tag ref carries malformed object SHA".into(),
                        next_poll_at,
                    }
                })?;
                let tag_url = format!("{api_base}/repos/{RELEASE_REPOSITORY}/git/tags/{tag_sha}");
                let (tag_obj, tag_deadline) =
                    get_json::<GitRefResponse>(&client, &tag_url, &call_key, now, meter).await?;
                next_poll_at = next_poll_at.max(tag_deadline);
                if tag_obj.object.object_type != "commit" {
                    return Err(RemoteAncestryError::Defect {
                        reason: format!(
                            "GitHub edge tag peeled to non-commit object `{}`",
                            tag_obj.object.object_type
                        ),
                        next_poll_at,
                    });
                }
                tag_obj.object.sha
            }
            other => {
                return Err(RemoteAncestryError::Defect {
                    reason: format!("GitHub edge ref points to non-commit type `{other}`"),
                    next_poll_at,
                });
            }
        };
        let published_sha40 =
            Sha1Commit::parse(&published_raw).map_err(|_| RemoteAncestryError::Defect {
                reason: "GitHub edge ref commit SHA is malformed".into(),
                next_poll_at,
            })?;
        if !published_sha40.as_str().starts_with(published_sha12) {
            // Tag and release asset updates are not atomic on GitHub; treat a
            // prefix mismatch as transient unavailability without caching ETag.
            return Err(RemoteAncestryError::TemporaryUnavailable {
                reason: format!(
                    "edge tag commit does not match SHA256SUMS prefix `{published_sha12}`"
                ),
                next_poll_at,
            });
        }

        // 2. Resolve canonical `heads/main` ref.
        let main_ref_url = format!("{api_base}/repos/{RELEASE_REPOSITORY}/git/ref/heads/main");
        let (main_ref, main_deadline) =
            get_json::<GitRefResponse>(&client, &main_ref_url, &call_key, now, meter).await?;
        next_poll_at = next_poll_at.max(main_deadline);
        if main_ref.object.object_type != "commit" {
            return Err(RemoteAncestryError::Defect {
                reason: "GitHub main ref does not point to a valid commit SHA".into(),
                next_poll_at,
            });
        }
        let main_sha40 =
            Sha1Commit::parse(&main_ref.object.sha).map_err(|_| RemoteAncestryError::Defect {
                reason: "GitHub main ref does not point to a valid commit SHA".into(),
                next_poll_at,
            })?;

        // 3. Prove positive membership of published commit on canonical `main`
        //    (eliding the compare when `published == main`).
        let published_on_main = if published_sha40 == main_sha40 {
            true
        } else {
            let cmp_url = format!(
                "{api_base}/repos/{RELEASE_REPOSITORY}/compare/{published_sha40}...{main_sha40}?per_page=1"
            );
            let (cmp, cmp_deadline) =
                get_json::<GitCompareResponse>(&client, &cmp_url, &call_key, now, meter).await?;
            next_poll_at = next_poll_at.max(cmp_deadline);
            compare_status_on_main(&cmp.status).ok_or_else(|| RemoteAncestryError::Defect {
                reason: format!("unexpected GitHub compare status `{}`", cmp.status),
                next_poll_at,
            })?
        };

        // 4. Compare active local commit against published commit (eliding when equal).
        let published_vs_active = if published_sha40 == *active_sha40 {
            Ancestry::Equal
        } else {
            let cmp_url = format!(
                "{api_base}/repos/{RELEASE_REPOSITORY}/compare/{active_sha40}...{published_sha40}?per_page=1"
            );
            let (cmp, cmp_deadline) =
                get_json::<GitCompareResponse>(&client, &cmp_url, &call_key, now, meter).await?;
            next_poll_at = next_poll_at.max(cmp_deadline);
            compare_status_to_ancestry(&cmp.status).ok_or_else(|| RemoteAncestryError::Defect {
                reason: format!("unexpected GitHub compare status `{}`", cmp.status),
                next_poll_at,
            })?
        };

        Ok(RemotePublishedProof {
            published_sha40,
            published_on_main,
            published_vs_active,
            next_poll_at,
        })
    });

    match res {
        Ok(inner) => inner,
        Err(err) => Err(RemoteAncestryError::TemporaryUnavailable {
            reason: format!("async runtime unavailable for ancestry proof: {err}"),
            next_poll_at: now + MIN_POLL_CADENCE,
        }),
    }
}

fn compare_status_on_main(status: &str) -> Option<bool> {
    match status {
        "identical" | "ahead" => Some(true),
        "behind" | "diverged" => Some(false),
        _ => None,
    }
}

fn compare_status_to_ancestry(status: &str) -> Option<Ancestry> {
    match status {
        "identical" => Some(Ancestry::Equal),
        "ahead" => Some(Ancestry::CandidateNewer),
        "behind" => Some(Ancestry::CandidateOlder),
        "diverged" => Some(Ancestry::Unrelated),
        _ => None,
    }
}

async fn get_json<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    url: &str,
    call_key: &CallKey,
    now: Timestamp,
    meter: Option<&CallMeter>,
) -> Result<(T, Timestamp), RemoteAncestryError> {
    let req = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    let response = match meter {
        Some(meter) => send_metered(req, meter, call_key, ChargeRule::GitHubUnauthenticated).await,
        None => req.send().await,
    }
    .map_err(|err| RemoteAncestryError::TemporaryUnavailable {
        reason: format!("GitHub evidence transport failure: {}", err.without_url()),
        next_poll_at: now + MIN_POLL_CADENCE,
    })?;

    let status = response.status();
    let headers = response.headers().clone();
    let next_poll_at = compute_next_poll_at(&headers, now);

    if status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status == reqwest::StatusCode::FORBIDDEN
        || status == reqwest::StatusCode::NOT_FOUND
        || status.is_server_error()
    {
        return Err(RemoteAncestryError::TemporaryUnavailable {
            reason: format!("GitHub evidence endpoint returned HTTP {}", status.as_u16()),
            next_poll_at,
        });
    }
    if !status.is_success() {
        return Err(RemoteAncestryError::Defect {
            reason: format!(
                "GitHub evidence endpoint returned unexpected HTTP {}",
                status.as_u16()
            ),
            next_poll_at,
        });
    }

    let body = read_bounded_body(response, MAX_EVIDENCE_JSON_BYTES)
        .await
        .map_err(|err| RemoteAncestryError::TemporaryUnavailable {
            reason: format!("reading GitHub evidence body failed: {err}"),
            next_poll_at,
        })?;
    let parsed = serde_json::from_slice::<T>(&body).map_err(|err| RemoteAncestryError::Defect {
        reason: format!("malformed GitHub evidence JSON: {err}"),
        next_poll_at,
    })?;
    Ok((parsed, next_poll_at))
}

const LOCAL_GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// Compares `candidate` relative to `baseline` inside a private canonical Git
/// repository.
///
/// Only exit status 1 with empty stderr is treated as negative ancestry;
/// missing objects return `Ok(Ancestry::Unresolved)` and Git failures return `Err`.
pub(crate) fn compare_local_commits(
    repo_dir: &Path,
    git_bin: &Path,
    path_env: &str,
    baseline: &Sha1Commit,
    candidate: &Sha1Commit,
) -> Result<Ancestry, String> {
    if baseline == candidate {
        return Ok(Ancestry::Equal);
    }
    if !commit_exists(repo_dir, git_bin, path_env, baseline)?
        || !commit_exists(repo_dir, git_bin, path_env, candidate)?
    {
        return Ok(Ancestry::Unresolved);
    }
    if is_ancestor(repo_dir, git_bin, path_env, baseline, candidate)? {
        return Ok(Ancestry::CandidateNewer);
    }
    if is_ancestor(repo_dir, git_bin, path_env, candidate, baseline)? {
        return Ok(Ancestry::CandidateOlder);
    }
    Ok(Ancestry::Unrelated)
}

/// Resolves a 12-char commit prefix to a unique full 40-char commit SHA inside
/// `repo_dir`. Returns `Ok(None)` when absent; returns `Err` on ambiguity or
/// Git error.
pub(crate) fn resolve_unique_short_commit(
    repo_dir: &Path,
    git_bin: &Path,
    path_env: &str,
    short_sha: &str,
) -> Result<Option<Sha1Commit>, String> {
    if short_sha.len() < 7
        || !short_sha
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(format!("invalid short commit prefix `{short_sha}`"));
    }
    let spec = format!("{short_sha}^{{commit}}");
    let out = git::run_isolated_output(
        git_bin,
        repo_dir,
        ["rev-parse", "--verify", &spec],
        Some(path_env),
        LOCAL_GIT_TIMEOUT,
    )
    .map_err(|err| format!("git rev-parse failed for `{short_sha}`: {err}"))?;
    if out.status.success() {
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let sha = Sha1Commit::parse(&raw)
            .map_err(|_| format!("unexpected rev-parse commit output `{raw}`"))?;
        return Ok(Some(sha));
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stderr.contains("ambiguous") {
        return Err(format!(
            "short commit prefix `{short_sha}` is ambiguous in local history"
        ));
    }
    if out.status.code() == Some(128) && stderr.contains("Needed a single revision") {
        return Ok(None);
    }
    Err(format!(
        "git rev-parse failed for `{short_sha}`: {}",
        stderr.trim()
    ))
}

/// Peels a fetched tag `refs/tags/<tag_name>` to its 40-char commit SHA.
/// Returns `Ok(None)` if the tag ref is absent.
pub(crate) fn peel_tag_commit(
    repo_dir: &Path,
    git_bin: &Path,
    path_env: &str,
    tag_name: &str,
) -> Result<Option<Sha1Commit>, String> {
    if tag_name.is_empty()
        || tag_name.contains("..")
        || tag_name.starts_with('-')
        || tag_name.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err(format!("invalid tag name `{tag_name}`"));
    }
    let spec = format!("refs/tags/{tag_name}^{{commit}}");
    let out = git::run_isolated_output(
        git_bin,
        repo_dir,
        ["rev-parse", "--verify", "--quiet", &spec],
        Some(path_env),
        LOCAL_GIT_TIMEOUT,
    )
    .map_err(|err| format!("git rev-parse failed for tag `{tag_name}`: {err}"))?;
    if out.status.success() {
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let sha =
            Sha1Commit::parse(&raw).map_err(|_| format!("unexpected peeled tag commit `{raw}`"))?;
        return Ok(Some(sha));
    }
    if out.status.code() == Some(1) && out.stderr.is_empty() {
        return Ok(None);
    }
    Err(format!(
        "git rev-parse failed for tag `{tag_name}`: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

fn commit_exists(
    repo_dir: &Path,
    git_bin: &Path,
    path_env: &str,
    sha: &Sha1Commit,
) -> Result<bool, String> {
    let spec = format!("{sha}^{{commit}}");
    let out = git::run_isolated_output(
        git_bin,
        repo_dir,
        ["rev-parse", "--verify", "--quiet", &spec],
        Some(path_env),
        LOCAL_GIT_TIMEOUT,
    )
    .map_err(|err| format!("git rev-parse failed checking commit `{sha}`: {err}"))?;
    if out.status.success() {
        return Ok(true);
    }
    if out.status.code() == Some(1) && out.stderr.is_empty() {
        return Ok(false);
    }
    Err(format!(
        "git rev-parse failed checking commit `{sha}`: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

fn is_ancestor(
    repo_dir: &Path,
    git_bin: &Path,
    path_env: &str,
    ancestor: &Sha1Commit,
    descendant: &Sha1Commit,
) -> Result<bool, String> {
    let out = git::run_isolated_output(
        git_bin,
        repo_dir,
        [
            "merge-base",
            "--is-ancestor",
            ancestor.as_str(),
            descendant.as_str(),
        ],
        Some(path_env),
        LOCAL_GIT_TIMEOUT,
    )
    .map_err(|err| format!("git merge-base --is-ancestor failed: {err}"))?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) if out.stderr.is_empty() => Ok(false),
        other => Err(format!(
            "git merge-base --is-ancestor exited with {other:?}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_latest_success_on_the_exact_main_push_authorizes_a_build() {
        let tip = Sha1Commit::parse(&"1".repeat(40)).unwrap();
        let green = WorkflowRun {
            id: 1,
            run_attempt: 1,
            repository: Repository {
                full_name: RELEASE_REPOSITORY.into(),
            },
            head_repository: Repository {
                full_name: RELEASE_REPOSITORY.into(),
            },
            head_branch: "main".into(),
            head_sha: tip.to_string(),
            event: "push".into(),
            status: "completed".into(),
            conclusion: Some("success".into()),
        };
        let mut runs = WorkflowRuns {
            total_count: 1,
            workflow_runs: vec![green],
        };
        assert!(runs.confirms(&tip));
        assert!(!runs.confirms(&Sha1Commit::parse(&"2".repeat(40)).unwrap()));
        runs.total_count = 2;
        assert!(!runs.confirms(&tip));
        let mut rerun = runs.workflow_runs[0].clone();
        rerun.run_attempt = 2;
        rerun.status = "in_progress".into();
        rerun.conclusion = None;
        runs.workflow_runs.insert(0, rerun);
        assert!(!runs.confirms(&tip));
        let rerun = &mut runs.workflow_runs[0];
        rerun.status = "completed".into();
        rerun.conclusion = Some("success".into());
        rerun.event = "pull_request".into();
        assert!(!runs.confirms(&tip));
    }

    #[test]
    fn compare_status_maps_ahead_to_candidate_newer() {
        assert_eq!(
            compare_status_to_ancestry("ahead"),
            Some(Ancestry::CandidateNewer)
        );
    }

    #[test]
    fn compare_status_maps_identical_to_equal() {
        assert_eq!(
            compare_status_to_ancestry("identical"),
            Some(Ancestry::Equal)
        );
    }

    #[test]
    fn compare_status_maps_behind_to_candidate_older() {
        assert_eq!(
            compare_status_to_ancestry("behind"),
            Some(Ancestry::CandidateOlder)
        );
    }

    #[test]
    fn compare_status_maps_diverged_to_unrelated() {
        assert_eq!(
            compare_status_to_ancestry("diverged"),
            Some(Ancestry::Unrelated)
        );
    }

    #[test]
    fn compare_status_rejects_unknown_value() {
        assert_eq!(compare_status_to_ancestry("unknown"), None);
    }

    #[test]
    fn compare_status_on_main_accepts_ahead_and_identical() {
        assert_eq!(compare_status_on_main("ahead"), Some(true));
        assert_eq!(compare_status_on_main("identical"), Some(true));
    }

    #[test]
    fn compare_status_on_main_maps_behind_to_false() {
        assert_eq!(compare_status_on_main("behind"), Some(false));
    }

    #[test]
    fn compare_status_on_main_maps_diverged_to_false() {
        assert_eq!(compare_status_on_main("diverged"), Some(false));
    }

    #[test]
    fn compare_status_on_main_maps_unknown_to_none() {
        assert_eq!(compare_status_on_main("unknown"), None);
    }
}
