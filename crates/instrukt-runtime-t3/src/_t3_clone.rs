//! Making sure a repository is cloned and registered as a project in T3's own
//! projects folder (`newProjectsRoot`), via `subscribeProjectClones`,
//! `projectClone.start`, and `projectClone.retry`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use instrukt_core::{git, github};
use instrukt_runtime::{
    ExecutionRootMode, NativeCause, ProjectFetch, RuntimeAdapter as _, RuntimeError,
};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::_t3::T3;
use crate::_t3_readiness::{Access, Admission, RpcFailure, canonical_root, stream_while};

const CLONE_TIMEOUT: Duration = Duration::from_secs(3);
const RETRY_AFTER: SignedDuration = SignedDuration::from_mins(15);
const LABEL: &str = "instrukt-project-clone";
const CLEANUP: &str = "t3_project_clone_token_cleanup_failed";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ClonePhase {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloneSnapshot {
    project_id: String,
    destination_path: String,
    phase: ClonePhase,
    error: Option<String>,
    ended_at: Option<String>,
}

fn unavailable(cause: &'static str) -> RuntimeError {
    RuntimeError::Unavailable {
        cause: NativeCause::Refused { cause },
    }
}

pub(crate) fn ensure(
    adapter: &T3,
    access: Access<'_>,
    repository: &str,
    now: Timestamp,
) -> Result<ProjectFetch, RuntimeError> {
    let Some(slug) = github::owner_repo(repository.trim()) else {
        return Err(RuntimeError::Refused(
            "repository must be named <owner>/<name>".into(),
        ));
    };
    let folder = slug.split_once('/').map_or(slug.as_str(), |(_, name)| name);
    let remote_url = format!("git@github.com:{slug}.git");

    let read = access.admit("orchestration:read", LABEL)?;
    let observed = observe(&read, folder);
    read.finish(CLEANUP);
    let (destination, clone) = observed?;

    if let Some(snap) = clone {
        match snap.phase {
            ClonePhase::Running => {
                return Ok(ProjectFetch::Fetching {
                    project_id: snap.project_id,
                });
            }
            ClonePhase::Failed | ClonePhase::Cancelled => {
                let ended_at: Option<Timestamp> =
                    snap.ended_at.as_deref().and_then(|s| s.parse().ok());
                let reason = snap
                    .error
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| match snap.phase {
                        ClonePhase::Cancelled => "the clone was cancelled".into(),
                        _ => "the repository could not be cloned".into(),
                    });
                if ended_at.is_some_and(|at| now.duration_since(at) < RETRY_AFTER) {
                    return Ok(ProjectFetch::Failed { reason });
                }
                let write = access.admit("source-control:write", LABEL)?;
                let retried = write.call(
                    "projectClone.retry",
                    "project clone retry",
                    json!({ "projectId": snap.project_id }),
                    CLONE_TIMEOUT,
                    &mut || Ok(()),
                );
                write.finish(CLEANUP);
                match retried {
                    Ok(v) if v["applied"].as_bool() == Some(true) => {
                        return Ok(ProjectFetch::Fetching {
                            project_id: snap.project_id,
                        });
                    }
                    Ok(v) if v["applied"].as_bool() == Some(false) => {}
                    Ok(_) => return Err(unavailable("unrecognized project clone retry receipt")),
                    Err(RpcFailure::ServerExit(RuntimeError::Failed { detail, .. })) => {
                        return Ok(ProjectFetch::Failed { reason: detail });
                    }
                    Err(other) => return Err(other.into_dispatch().into_inner()),
                }
            }
            ClonePhase::Done => {}
        }
    }

    if is_complete_clone(&destination) {
        let project_id = adapter
            .execution_root(&destination, ExecutionRootMode::Ensure)?
            .project_id
            .ok_or_else(|| unavailable("T3 did not register the cloned project"))?;
        return Ok(ProjectFetch::Ready {
            project_id,
            root: destination,
        });
    }

    let candidate = format!(
        "project-{}",
        hex::encode(&Sha256::digest(destination.to_string_lossy().as_bytes())[..16])
    );
    let write = access.admit("source-control:write", LABEL)?;
    let answer = write.call(
        "projectClone.start",
        "project clone start",
        json!({
            "projectId": candidate,
            "title": folder,
            "createdAt": now.to_string(),
            "remoteUrl": remote_url,
            "destinationPath": destination.to_string_lossy(),
            "protocol": "auto",
        }),
        CLONE_TIMEOUT,
        &mut || Ok(()),
    );
    write.finish(CLEANUP);
    match answer {
        Ok(value) => Ok(ProjectFetch::Fetching {
            project_id: value["projectId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| unavailable("unrecognized project clone start receipt"))?
                .to_owned(),
        }),
        Err(RpcFailure::ServerExit(RuntimeError::Failed { detail, .. }))
            if detail.contains("already in progress") =>
        {
            Ok(ProjectFetch::Fetching {
                project_id: candidate,
            })
        }
        Err(RpcFailure::ServerExit(RuntimeError::Failed { detail, .. })) => {
            Ok(ProjectFetch::Failed { reason: detail })
        }
        Err(other) => Err(other.into_dispatch().into_inner()),
    }
}

fn observe(
    read: &Admission,
    folder: &str,
) -> Result<(PathBuf, Option<CloneSnapshot>), RuntimeError> {
    let config = read
        .call(
            "server.getConfig",
            "project clone config",
            json!({}),
            CLONE_TIMEOUT,
            &mut || Ok(()),
        )
        .map_err(|err| err.into_dispatch().into_inner())?;
    let root = config["newProjectsRoot"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| unavailable("the server reports no folder for new projects"))?;
    let destination = PathBuf::from(root).join(folder);
    let wanted = canonical_root(&destination)
        .ok_or_else(|| unavailable("cannot resolve the runtime's project destination"))?;
    let deadline = Instant::now() + CLONE_TIMEOUT;
    let seen = RefCell::new(None);
    stream_while(
        &read.endpoint,
        read.secret(),
        "subscribeProjectClones",
        &json!({}),
        &|| seen.borrow().is_none() && Instant::now() < deadline,
        &mut |event| {
            *seen.borrow_mut() = Some(
                Vec::<CloneSnapshot>::deserialize(event)
                    .map_err(|_| unavailable("unrecognized project clone snapshot"))?,
            );
            Ok(())
        },
    )
    .map_err(|err| err.into_dispatch().into_inner())?;
    let clones = seen
        .into_inner()
        .ok_or_else(|| unavailable("the server reports no project clones"))?;
    let clone = clones
        .into_iter()
        .find(|c| canonical_root(Path::new(&c.destination_path)) == Some(wanted.clone()));
    Ok((destination, clone))
}

fn is_complete_clone(dir: &Path) -> bool {
    dir.is_dir()
        && dir.join(".git").exists()
        && git::run(dir, ["rev-parse", "--is-inside-work-tree"]).is_ok_and(|s| s.trim() == "true")
        && git::run(dir, ["rev-parse", "--verify", "HEAD"]).is_ok()
}
