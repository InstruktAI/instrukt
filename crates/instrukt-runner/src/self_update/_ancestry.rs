//! Ancestry evidence for ordering local canonical `main` builds against
//! published `edge` releases (`project/instrukt/spec/domain/runner`).
//!
//! Provides both:
//! - Remote GitHub ref + compare proofs when no local canonical Git graph is
//!   fetched (e.g., an active local build after checkout removal).
//! - Local private-repository Git graph checks used by Task 5's host build path.

use std::path::Path;
use std::time::Duration;

use instrukt_core::git;
use instrukt_outside::http::{read_bounded_body, redact_url, send_metered};
use instrukt_outside::{CallKey, CallMeter, ChargeRule};
use jiff::Timestamp;
use serde::Deserialize;

use super::_admit::Ancestry;
use super::_poll::{
    MIN_POLL_CADENCE, RELEASE_REPOSITORY, build_releases_client, check_download_url,
    compute_next_poll_at,
};
use super::_state::is_full_commit_sha;

/// Maximum JSON response body read for GitHub ref/compare ancestry queries.
const MAX_ANCESTRY_JSON_BYTES: usize = 256 * 1024;

/// Caller identifier recorded in `CallMeter` for remote ref/compare queries.
pub(crate) const ANCESTRY_CALLER: &str = "runner.self_update.ancestry";

/// Verified remote ancestry evidence comparing a published `edge` manifest
/// against the active local canonical commit and canonical `main`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemotePublishedProof {
    pub published_sha40: String,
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

/// Proves whether the published `edge` release (`published_sha12`) sits on
/// canonical `main` and how it orders against `active_sha40`, using only
/// bounded metered GitHub ref and compare endpoints (skipping any compare
/// where both sides are already equal).
pub(crate) fn prove_published_against_local_remote(
    api_base: &str,
    active_sha40: &str,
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
    if !is_full_commit_sha(active_sha40) {
        return Err(RemoteAncestryError::Defect {
            reason: format!("invalid active local commit SHA `{active_sha40}`"),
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

        let published_sha40 = match edge_ref.object.object_type.as_str() {
            "commit" => edge_ref.object.sha,
            "tag" => {
                if !is_full_commit_sha(&edge_ref.object.sha) {
                    return Err(RemoteAncestryError::Defect {
                        reason: "GitHub edge tag ref carries malformed object SHA".into(),
                        next_poll_at,
                    });
                }
                let tag_url = format!(
                    "{api_base}/repos/{RELEASE_REPOSITORY}/git/tags/{}",
                    edge_ref.object.sha
                );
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
        if !is_full_commit_sha(&published_sha40) {
            return Err(RemoteAncestryError::Defect {
                reason: "GitHub edge ref commit SHA is malformed".into(),
                next_poll_at,
            });
        }
        if !published_sha40.starts_with(published_sha12) {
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
        if main_ref.object.object_type != "commit" || !is_full_commit_sha(&main_ref.object.sha) {
            return Err(RemoteAncestryError::Defect {
                reason: "GitHub main ref does not point to a valid commit SHA".into(),
                next_poll_at,
            });
        }
        let main_sha40 = main_ref.object.sha;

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
            match cmp.status.as_str() {
                "identical" | "ahead" => true,
                "behind" | "diverged" => false,
                other => {
                    return Err(RemoteAncestryError::Defect {
                        reason: format!("unexpected GitHub compare status `{other}`"),
                        next_poll_at,
                    });
                }
            }
        };

        // 4. Compare active local commit against published commit (eliding when equal).
        let published_vs_active = if published_sha40 == active_sha40 {
            Ancestry::Equal
        } else {
            let cmp_url = format!(
                "{api_base}/repos/{RELEASE_REPOSITORY}/compare/{active_sha40}...{published_sha40}?per_page=1"
            );
            let (cmp, cmp_deadline) =
                get_json::<GitCompareResponse>(&client, &cmp_url, &call_key, now, meter).await?;
            next_poll_at = next_poll_at.max(cmp_deadline);
            match cmp.status.as_str() {
                "identical" => Ancestry::Equal,
                "ahead" => Ancestry::CandidateNewer,
                "behind" => Ancestry::CandidateOlder,
                "diverged" => Ancestry::Unrelated,
                other => {
                    return Err(RemoteAncestryError::Defect {
                        reason: format!("unexpected GitHub compare status `{other}`"),
                        next_poll_at,
                    });
                }
            }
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
        reason: format!("GitHub ancestry transport failure: {}", err.without_url()),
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
            reason: format!("GitHub ancestry endpoint returned HTTP {}", status.as_u16()),
            next_poll_at,
        });
    }
    if !status.is_success() {
        return Err(RemoteAncestryError::Defect {
            reason: format!(
                "GitHub ancestry endpoint returned unexpected HTTP {}",
                status.as_u16()
            ),
            next_poll_at,
        });
    }

    let body = read_bounded_body(response, MAX_ANCESTRY_JSON_BYTES)
        .await
        .map_err(|err| RemoteAncestryError::TemporaryUnavailable {
            reason: format!("reading GitHub ancestry body failed: {err}"),
            next_poll_at,
        })?;
    let parsed = serde_json::from_slice::<T>(&body).map_err(|err| RemoteAncestryError::Defect {
        reason: format!("malformed GitHub ancestry JSON: {err}"),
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
    baseline: &str,
    candidate: &str,
) -> Result<Ancestry, String> {
    if !is_full_commit_sha(baseline) || !is_full_commit_sha(candidate) {
        return Err("commit ancestry comparison requires full 40-char commit SHAs".into());
    }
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
) -> Result<Option<String>, String> {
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
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if is_full_commit_sha(&sha) {
            return Ok(Some(sha));
        }
        return Err(format!("unexpected rev-parse commit output `{sha}`"));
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
) -> Result<Option<String>, String> {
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
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if is_full_commit_sha(&sha) {
            return Ok(Some(sha));
        }
        return Err(format!("unexpected peeled tag commit `{sha}`"));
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
    sha: &str,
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
    ancestor: &str,
    descendant: &str,
) -> Result<bool, String> {
    let out = git::run_isolated_output(
        git_bin,
        repo_dir,
        ["merge-base", "--is-ancestor", ancestor, descendant],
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
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use jiff::SignedDuration;

    use super::*;

    fn spawn_mock_api(
        responses: Vec<(&'static str, String)>,
    ) -> (String, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let paths = Arc::new(Mutex::new(Vec::new()));
        let paths_bg = Arc::clone(&paths);
        let handle = std::thread::spawn(move || {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("").to_owned();
                paths_bg.lock().unwrap().push(path);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });
        (format!("http://{addr}"), paths, handle)
    }

    #[test]
    fn remote_proof_orders_older_published_and_meters_ancestry_caller() {
        let pub_sha = "1".repeat(40);
        let active_sha = "2".repeat(40);
        let main_sha = "3".repeat(40);
        let (base, paths, server) = spawn_mock_api(vec![
            (
                "200 OK",
                serde_json::json!({"object":{"sha": pub_sha, "type": "commit"}}).to_string(),
            ),
            (
                "200 OK",
                serde_json::json!({"object":{"sha": main_sha, "type": "commit"}}).to_string(),
            ),
            ("200 OK", serde_json::json!({"status": "ahead"}).to_string()),
            (
                "200 OK",
                serde_json::json!({"status": "behind"}).to_string(),
            ),
        ]);
        let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        let meter = CallMeter::new();

        let proof = prove_published_against_local_remote(
            &base,
            &active_sha,
            &pub_sha[..12],
            now,
            Some(&meter),
        )
        .unwrap();
        server.join().unwrap();

        assert_eq!(proof.published_sha40, pub_sha);
        assert!(proof.published_on_main);
        assert_eq!(proof.published_vs_active, Ancestry::CandidateOlder);
        assert_eq!(paths.lock().unwrap().len(), 4);

        let snap = meter.drain();
        assert_eq!(snap.counts.len(), 1);
        assert_eq!(snap.counts[0].caller, ANCESTRY_CALLER);
        assert!(snap.counts[0].charged);
        assert_eq!(snap.counts[0].count, 4);
    }

    #[test]
    fn remote_proof_elides_compares_on_equality_and_handles_tag_mismatch_and_429() {
        let sha = "a".repeat(40);
        let (base, paths, server) = spawn_mock_api(vec![
            (
                "200 OK",
                serde_json::json!({"object":{"sha": sha, "type": "commit"}}).to_string(),
            ),
            (
                "200 OK",
                serde_json::json!({"object":{"sha": sha, "type": "commit"}}).to_string(),
            ),
        ]);
        let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        let proof =
            prove_published_against_local_remote(&base, &sha, &sha[..12], now, None).unwrap();
        server.join().unwrap();
        assert!(proof.published_on_main);
        assert_eq!(proof.published_vs_active, Ancestry::Equal);
        assert_eq!(paths.lock().unwrap().len(), 2);

        // Tag prefix mismatch -> TemporaryUnavailable (no replacement authorized).
        let other = "b".repeat(40);
        let (base2, _p2, server2) = spawn_mock_api(vec![(
            "200 OK",
            serde_json::json!({"object":{"sha": other, "type": "commit"}}).to_string(),
        )]);
        let err =
            prove_published_against_local_remote(&base2, &sha, &sha[..12], now, None).unwrap_err();
        server2.join().unwrap();
        assert!(matches!(
            err,
            RemoteAncestryError::TemporaryUnavailable { .. }
        ));

        // Rate limit preserves Retry-After deadline.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let server3 = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 900\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            stream.write_all(resp.as_bytes()).unwrap();
        });
        let err = prove_published_against_local_remote(
            &format!("http://{addr}"),
            &sha,
            &sha[..12],
            now,
            None,
        )
        .unwrap_err();
        server3.join().unwrap();
        match err {
            RemoteAncestryError::TemporaryUnavailable { next_poll_at, .. } => {
                assert_eq!(next_poll_at, now + SignedDuration::from_secs(900));
            }
            other => panic!("expected TemporaryUnavailable, got {other:?}"),
        }
    }

    #[test]
    fn local_git_ancestry_classifies_linear_diverged_missing_and_tags() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let git_bin = Path::new("git");
        let path_env = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
        let run = |args: &[&str]| {
            let mut cmd = std::process::Command::new(git_bin);
            git::strip_repository_env(&mut cmd);
            let out = cmd
                .current_dir(repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        run(&["init", "-b", "main"]);
        std::fs::write(repo.join("f"), "1\n").unwrap();
        run(&["add", "f"]);
        run(&["commit", "-m", "a"]);
        let sha_a = run(&["rev-parse", "HEAD"]);
        run(&["tag", "-a", "v0.1.0", "-m", "release v0.1.0"]);

        std::fs::write(repo.join("f"), "2\n").unwrap();
        run(&["add", "f"]);
        run(&["commit", "-m", "b"]);
        let sha_b = run(&["rev-parse", "HEAD"]);

        run(&["checkout", "-b", "side", &sha_a]);
        std::fs::write(repo.join("g"), "side\n").unwrap();
        run(&["add", "g"]);
        run(&["commit", "-m", "side"]);
        let sha_side = run(&["rev-parse", "HEAD"]);

        assert_eq!(
            compare_local_commits(repo, git_bin, &path_env, &sha_a, &sha_a).unwrap(),
            Ancestry::Equal
        );
        assert_eq!(
            compare_local_commits(repo, git_bin, &path_env, &sha_a, &sha_b).unwrap(),
            Ancestry::CandidateNewer
        );
        assert_eq!(
            compare_local_commits(repo, git_bin, &path_env, &sha_b, &sha_a).unwrap(),
            Ancestry::CandidateOlder
        );
        assert_eq!(
            compare_local_commits(repo, git_bin, &path_env, &sha_b, &sha_side).unwrap(),
            Ancestry::Unrelated
        );
        assert_eq!(
            compare_local_commits(repo, git_bin, &path_env, &sha_a, &"0".repeat(40)).unwrap(),
            Ancestry::Unresolved
        );
        assert_eq!(
            resolve_unique_short_commit(repo, git_bin, &path_env, &sha_b[..12]).unwrap(),
            Some(sha_b)
        );
        assert_eq!(
            peel_tag_commit(repo, git_bin, &path_env, "v0.1.0").unwrap(),
            Some(sha_a)
        );
        assert_eq!(
            peel_tag_commit(repo, git_bin, &path_env, "v9.9.9").unwrap(),
            None
        );
    }
}
