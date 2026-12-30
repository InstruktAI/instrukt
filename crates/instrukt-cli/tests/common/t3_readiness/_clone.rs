//! T3's `projectClone.start`, `projectClone.retry`, and `subscribeProjectClones`
//! endpoints in the local test server, matching T3 v0.1.12's `ProjectCloneTracker`.

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use super::{TestEnv, edit_projects, now};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct TrackedClone {
    snapshot: Value,
    clone_url: String,
}

/// Holds any background clone in `env`'s fake T3 while the test observes the
/// in-progress state, until [`release`] is called.
pub fn hold(env: &TestEnv) {
    env.readiness_server();
    let dir = env.path("t3-readiness");
    let _ = std::fs::remove_file(dir.join("release-clone"));
    std::fs::write(dir.join("hold-clone"), "yes").unwrap();
}

/// Releases any held clone in `env`'s fake T3.
pub fn release(env: &TestEnv) {
    let dir = env.path("t3-readiness");
    let _ = std::fs::remove_file(dir.join("hold-clone"));
    std::fs::write(dir.join("release-clone"), "yes").unwrap();
}

/// Current clone snapshots tracked by `env`'s fake T3.
pub fn snapshots(dir: &Path) -> Vec<Value> {
    read_clones(dir)
        .into_iter()
        .map(|tracked| tracked.snapshot)
        .collect()
}

fn clones_file(dir: &Path) -> PathBuf {
    dir.join("clones.json")
}

fn read_clones(dir: &Path) -> Vec<TrackedClone> {
    std::fs::read(clones_file(dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn edit_clones<T>(dir: &Path, edit: impl FnOnce(&mut Vec<TrackedClone>) -> T) -> T {
    let file = clones_file(dir);
    std::fs::create_dir_all(dir).unwrap();
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("clones.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let mut clones = read_clones(dir);
    let result = edit(&mut clones);
    let temp = dir.join("clones.json.tmp");
    std::fs::write(&temp, serde_json::to_vec(&clones).unwrap()).unwrap();
    std::fs::rename(temp, file).unwrap();
    drop(lock);
    result
}

fn canonical(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    abs.canonicalize().unwrap_or(abs)
}

fn repo_error(operation: &str, detail: &str) -> Value {
    json!({
        "_tag": "Failure",
        "cause": [{
            "_tag": "Fail",
            "error": {
                "_tag": "SourceControlRepositoryError",
                "operation": operation,
                "provider": "unknown",
                "detail": detail,
            }
        }]
    })
}

pub fn unauthorized(scope: &str) -> Value {
    json!({
        "_tag": "Failure",
        "cause": [{
            "_tag": "Fail",
            "error": {
                "_tag": "EnvironmentAuthorizationError",
                "message": format!("Missing required scope: {scope}"),
            }
        }]
    })
}

pub fn stream(dir: &Path, socket: &mut tungstenite::WebSocket<TcpStream>, request: &Value) {
    let list = snapshots(dir);
    let chunk = json!({
        "_tag": "Chunk",
        "requestId": request["id"],
        "values": [list]
    });
    let _ = socket.send(tungstenite::Message::Text(chunk.to_string().into()));
    while socket.read().is_ok() {}
}

pub fn start(dir: &Path, payload: &Value) -> Value {
    let Some(requested_id) = payload["projectId"].as_str().filter(|s| !s.is_empty()) else {
        return repo_error("cloneRepository", "Missing projectId.");
    };
    let Some(remote_url) = payload["remoteUrl"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return repo_error(
            "cloneRepository",
            "Enter a repository path or clone URL before cloning.",
        );
    };
    let Some(destination_raw) = payload["destinationPath"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return repo_error(
            "cloneRepository",
            "Choose a destination path before cloning.",
        );
    };

    let destination = PathBuf::from(destination_raw);
    if destination.exists() {
        let Ok(mut entries) = std::fs::read_dir(&destination) else {
            return repo_error(
                "cloneRepository",
                "Destination path already exists and is not a directory.",
            );
        };
        if entries.next().is_some() {
            return repo_error(
                "cloneRepository",
                "Destination path already exists and is not empty.",
            );
        }
    } else if let Some(parent) = destination.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let wanted = canonical(&destination);
    let started_at = now(dir).to_string();

    // Register or reuse any existing live project at `destination`, matching
    // T3's `ProjectConflictError` -> `moveClaim` behavior.
    let root = dir.parent().unwrap();
    let _ = std::fs::create_dir_all(&destination);
    let normalized_dest = canonical(&destination);
    let mut actual_id = requested_id.to_owned();
    edit_projects(root, |projects| {
        if let Some(existing) = projects.iter().find(|project| {
            project["deletedAt"].is_null()
                && project["workspaceRoot"]
                    .as_str()
                    .is_some_and(|ws| canonical(Path::new(ws)) == normalized_dest)
        }) {
            if let Some(id) = existing["id"].as_str() {
                actual_id = id.to_owned();
            }
        } else {
            projects.push(json!({
                "id": actual_id,
                "workspaceRoot": normalized_dest,
                "deletedAt": null,
            }));
        }
    });

    let claimed = edit_clones(dir, |clones| {
        let running_overlap = clones.iter().any(|entry| {
            entry.snapshot["phase"] == "running"
                && (entry.snapshot["projectId"].as_str() == Some(actual_id.as_str())
                    || entry.snapshot["destinationPath"]
                        .as_str()
                        .is_some_and(|p| canonical(Path::new(p)) == wanted))
        });
        if running_overlap {
            return false;
        }
        clones.retain(|entry| {
            entry.snapshot["projectId"].as_str() != Some(actual_id.as_str())
                && !entry.snapshot["destinationPath"]
                    .as_str()
                    .is_some_and(|p| canonical(Path::new(p)) == wanted)
        });
        let seq = clones.len() as u64 + 1;
        clones.push(TrackedClone {
            snapshot: json!({
                "projectId": actual_id,
                "remoteUrl": remote_url,
                "destinationPath": normalized_dest,
                "repository": null,
                "phase": "running",
                "stage": "connecting",
                "percent": null,
                "detail": null,
                "stalled": false,
                "error": null,
                "startedAt": started_at,
                "endedAt": null,
                "sequence": seq,
            }),
            clone_url: remote_url.to_owned(),
        });
        true
    });

    if !claimed {
        return repo_error(
            "cloneRepository",
            "A clone into this destination is already in progress.",
        );
    }

    spawn_clone(
        dir.to_path_buf(),
        actual_id.clone(),
        remote_url.to_owned(),
        normalized_dest.clone(),
    );

    json!({
        "_tag": "Success",
        "value": {
            "projectId": actual_id,
            "cwd": normalized_dest,
            "remoteUrl": remote_url,
            "repository": null,
        }
    })
}

pub fn retry(dir: &Path, payload: &Value) -> Value {
    let Some(project_id) = payload["projectId"].as_str().filter(|s| !s.is_empty()) else {
        return json!({"_tag": "Success", "value": {"applied": false}});
    };
    let started_at = now(dir).to_string();
    let target = edit_clones(dir, |clones| {
        let entry = clones
            .iter_mut()
            .find(|entry| entry.snapshot["projectId"].as_str() == Some(project_id))?;
        let phase = entry.snapshot["phase"].as_str()?;
        if phase != "failed" && phase != "cancelled" {
            return None;
        }
        let dest = PathBuf::from(entry.snapshot["destinationPath"].as_str()?);
        let clone_url = entry.clone_url.clone();
        entry.snapshot["phase"] = json!("running");
        entry.snapshot["stage"] = json!("connecting");
        entry.snapshot["percent"] = Value::Null;
        entry.snapshot["detail"] = Value::Null;
        entry.snapshot["stalled"] = json!(false);
        entry.snapshot["error"] = Value::Null;
        entry.snapshot["startedAt"] = json!(started_at);
        entry.snapshot["endedAt"] = Value::Null;
        Some((clone_url, dest))
    });
    let Some((clone_url, destination)) = target else {
        return json!({"_tag": "Success", "value": {"applied": false}});
    };
    if destination.exists() {
        if let Ok(entries) = std::fs::read_dir(&destination) {
            let names: Vec<_> = entries
                .filter_map(|e| e.ok().map(|e| e.file_name()))
                .collect();
            if !names.is_empty() && !names.iter().any(|n| n == ".git") {
                return repo_error(
                    "discardClone",
                    "Destination path contains files that are not from the clone.",
                );
            }
        }
        let _ = std::fs::remove_dir_all(&destination);
        let _ = std::fs::create_dir_all(&destination);
    }
    spawn_clone(
        dir.to_path_buf(),
        project_id.to_owned(),
        clone_url,
        destination,
    );
    json!({"_tag": "Success", "value": {"applied": true}})
}

fn spawn_clone(dir: PathBuf, project_id: String, clone_url: String, destination: PathBuf) {
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while dir.join("hold-clone").exists()
            && !dir.join("release-clone").exists()
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }

        let mut cmd = Command::new("git");
        for var in [
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_CONFIG",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
            "GIT_OBJECT_DIRECTORY",
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_IMPLICIT_WORK_TREE",
            "GIT_GRAFT_FILE",
            "GIT_INDEX_FILE",
            "GIT_NO_REPLACE_OBJECTS",
            "GIT_REPLACE_REF_BASE",
            "GIT_PREFIX",
            "GIT_SHALLOW_FILE",
            "GIT_COMMON_DIR",
        ] {
            cmd.env_remove(var);
        }
        cmd.env("GIT_TERMINAL_PROMPT", "0")
            .env("LANGUAGE", "C")
            .args(["clone", "--quiet", "--"])
            .arg(&clone_url)
            .arg(&destination);

        let outcome = cmd.output();
        let ended_at = now(&dir).to_string();
        edit_clones(&dir, |clones| {
            let Some(entry) = clones
                .iter_mut()
                .find(|entry| entry.snapshot["projectId"].as_str() == Some(project_id.as_str()))
            else {
                return;
            };
            match outcome {
                Ok(out) if out.status.success() => {
                    entry.snapshot["phase"] = json!("done");
                    entry.snapshot["percent"] = json!(100);
                    entry.snapshot["endedAt"] = json!(ended_at);
                    entry.snapshot["error"] = Value::Null;
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                    let detail = if stderr.is_empty() {
                        "The repository could not be cloned.".to_owned()
                    } else {
                        stderr
                    };
                    entry.snapshot["phase"] = json!("failed");
                    entry.snapshot["endedAt"] = json!(ended_at);
                    entry.snapshot["error"] = json!(detail);
                }
                Err(error) => {
                    entry.snapshot["phase"] = json!("failed");
                    entry.snapshot["endedAt"] = json!(ended_at);
                    entry.snapshot["error"] = json!(error.to_string());
                }
            }
        });
    });
}
