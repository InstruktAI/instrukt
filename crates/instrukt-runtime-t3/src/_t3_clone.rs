//! Bringing a repository to a finished, registered project in T3's own
//! projects folder (`newProjectsRoot`), via `subscribeProjectClones`,
//! `projectClone.start`, and `projectClone.retry`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use instrukt_core::{git, github};
use instrukt_runtime::{
    ExecutionRootMode, NativeCause, ProjectClone, RuntimeAdapter as _, RuntimeError,
};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::_t3::T3;
use crate::_t3_readiness::{Access, Admission, RpcFailure, canonical_root, stream_while};

const RPC_TIMEOUT: Duration = Duration::from_secs(3);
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
    keep_going: &dyn Fn() -> bool,
) -> Result<Option<ProjectClone>, RuntimeError> {
    let Some(slug) = github::owner_repo(repository.trim()) else {
        return Err(RuntimeError::Refused(
            "repository must be named <owner>/<name>".into(),
        ));
    };
    let folder = slug.split_once('/').map_or(slug.as_str(), |(_, name)| name);
    let remote_url = format!("git@github.com:{slug}.git");

    let read = access.admit("orchestration:read", LABEL)?;
    let cloned = ensure_cloned(access, &read, folder, &remote_url, keep_going);
    read.finish(CLEANUP);
    let Some(destination) = cloned? else {
        return Ok(None);
    };
    let project_id = adapter
        .execution_root(&destination, ExecutionRootMode::Ensure)?
        .project_id
        .ok_or_else(|| unavailable("T3 did not register the cloned project"))?;
    Ok(Some(ProjectClone {
        project_id,
        root: destination,
    }))
}

fn ensure_cloned(
    access: Access<'_>,
    read: &Admission,
    folder: &str,
    remote_url: &str,
    keep_going: &dyn Fn() -> bool,
) -> Result<Option<PathBuf>, RuntimeError> {
    let config = read
        .call(
            "server.getConfig",
            "project clone config",
            json!({}),
            RPC_TIMEOUT,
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

    let deadline = Instant::now() + RPC_TIMEOUT;
    let initial = match watch_clone(
        read,
        &wanted,
        &|| keep_going() && Instant::now() < deadline,
        Some,
    )? {
        Some(snap) => snap,
        None if !keep_going() => return Ok(None),
        None => return Err(unavailable("the server reports no project clones")),
    };

    let running = initial
        .as_ref()
        .is_some_and(|c| c.phase == ClonePhase::Running);
    if !running && is_complete_clone(&destination) {
        return Ok(Some(destination));
    }
    if !running {
        start_or_retry(access, initial.as_ref(), folder, remote_url, &destination)?;
    }

    match watch_clone(read, &wanted, keep_going, |found| match found {
        Some(snap) if snap.phase == ClonePhase::Running => None,
        Some(snap) if snap.phase == ClonePhase::Done => Some(Ok(())),
        Some(snap) => {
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
            Some(Err(RuntimeError::Refused(reason)))
        }
        // T3 drops finished clones after 30 seconds; verify on disk below.
        None => Some(Ok(())),
    })? {
        None => Ok(None),
        Some(Err(err)) => Err(err),
        Some(Ok(())) if is_complete_clone(&destination) => Ok(Some(destination)),
        Some(Ok(())) => Err(RuntimeError::Refused(
            "the clone did not leave a complete repository".into(),
        )),
    }
}

fn watch_clone<T>(
    read: &Admission,
    wanted: &Path,
    keep_going: &dyn Fn() -> bool,
    mut decide: impl FnMut(Option<CloneSnapshot>) -> Option<T>,
) -> Result<Option<T>, RuntimeError> {
    let outcome = RefCell::new(None);
    let result = stream_while(
        &read.endpoint,
        read.secret(),
        "subscribeProjectClones",
        &json!({}),
        &|| outcome.borrow().is_none() && keep_going(),
        &mut |event| {
            let clones = Vec::<CloneSnapshot>::deserialize(event)
                .map_err(|_| unavailable("unrecognized project clone snapshot"))?;
            let found = clones.into_iter().find(|c| {
                canonical_root(Path::new(&c.destination_path)).as_deref() == Some(wanted)
            });
            if let Some(done) = decide(found) {
                *outcome.borrow_mut() = Some(done);
            }
            Ok(())
        },
    );
    match result {
        Ok(()) => Ok(outcome.into_inner()),
        Err(_) if !keep_going() => Ok(None),
        Err(err) => Err(err.into_dispatch().into_inner()),
    }
}

fn start_or_retry(
    access: Access<'_>,
    existing: Option<&CloneSnapshot>,
    folder: &str,
    remote_url: &str,
    destination: &Path,
) -> Result<(), RuntimeError> {
    let write = access.admit("source-control:write", LABEL)?;
    let started = (|| {
        if let Some(snap) = existing
            && matches!(snap.phase, ClonePhase::Failed | ClonePhase::Cancelled)
        {
            match write.call(
                "projectClone.retry",
                "project clone retry",
                json!({ "projectId": snap.project_id }),
                RPC_TIMEOUT,
                &mut || Ok(()),
            ) {
                Ok(v) if v["applied"].as_bool() == Some(true) => return Ok(()),
                Ok(v) if v["applied"].as_bool() == Some(false) => {}
                Ok(_) => return Err(unavailable("unrecognized project clone retry receipt")),
                Err(RpcFailure::ServerExit(RuntimeError::Failed { detail, .. })) => {
                    return Err(RuntimeError::Refused(detail));
                }
                Err(other) => return Err(other.into_dispatch().into_inner()),
            }
        }
        let candidate = format!(
            "project-{}",
            hex::encode(&Sha256::digest(destination.to_string_lossy().as_bytes())[..16])
        );
        match write.call(
            "projectClone.start",
            "project clone start",
            json!({
                "projectId": candidate,
                "title": folder,
                "createdAt": Timestamp::now().to_string(),
                "remoteUrl": remote_url,
                "destinationPath": destination.to_string_lossy(),
                "protocol": "auto",
            }),
            RPC_TIMEOUT,
            &mut || Ok(()),
        ) {
            Ok(v) if v["projectId"].as_str().is_some_and(|id| !id.is_empty()) => Ok(()),
            Ok(_) => Err(unavailable("unrecognized project clone start receipt")),
            Err(RpcFailure::ServerExit(RuntimeError::Failed { detail, .. }))
                if detail.contains("already in progress") =>
            {
                Ok(())
            }
            Err(RpcFailure::ServerExit(RuntimeError::Failed { detail, .. })) => {
                Err(RuntimeError::Refused(detail))
            }
            Err(other) => Err(other.into_dispatch().into_inner()),
        }
    })();
    write.finish(CLEANUP);
    started
}

fn is_complete_clone(dir: &Path) -> bool {
    dir.is_dir()
        && dir.join(".git").exists()
        && git::run(dir, ["rev-parse", "--is-inside-work-tree"]).is_ok_and(|s| s.trim() == "true")
        && git::run(dir, ["rev-parse", "--verify", "HEAD"]).is_ok()
}
