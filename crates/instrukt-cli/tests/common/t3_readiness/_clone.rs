//! T3's `projectClone.start`, `projectClone.retry`, and `subscribeProjectClones`
//! endpoints in the local test server, matching T3 v0.1.12's `ProjectCloneTracker`.

use std::collections::BTreeMap;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use super::{TestEnv, edit_projects, now};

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
    std::fs::read(dir.join("clones.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn edit_clones<T>(dir: &Path, edit: impl FnOnce(&mut Vec<Value>) -> T) -> T {
    std::fs::create_dir_all(dir).unwrap();
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("clones.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let mut clones = snapshots(dir);
    let result = edit(&mut clones);
    let temp = dir.join("clones.json.tmp");
    std::fs::write(&temp, serde_json::to_vec(&clones).unwrap()).unwrap();
    std::fs::rename(temp, dir.join("clones.json")).unwrap();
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
    let _ = socket
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(25)));
    let mut last: Option<Vec<u8>> = None;
    loop {
        let raw = std::fs::read(dir.join("clones.json")).unwrap_or_default();
        if last.as_ref() != Some(&raw) {
            let list: Vec<Value> = serde_json::from_slice(&raw).unwrap_or_default();
            let chunk = json!({
                "_tag": "Chunk",
                "requestId": request["id"],
                "values": [list]
            });
            if socket
                .send(tungstenite::Message::Text(chunk.to_string().into()))
                .is_err()
            {
                return;
            }
            last = Some(raw);
        }
        match socket.read() {
            Ok(tungstenite::Message::Close(_)) => return,
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return,
        }
    }
}

pub fn start(dir: &Path, payload: &Value) -> Value {
    let field = |name| {
        payload[name]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let (Some(requested_id), Some(remote_url), Some(dest_raw)) = (
        field("projectId"),
        field("remoteUrl"),
        field("destinationPath"),
    ) else {
        return repo_error(
            "cloneRepository",
            "Missing projectId, remoteUrl, or destinationPath.",
        );
    };

    let destination = PathBuf::from(dest_raw);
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

    let _ = std::fs::create_dir_all(&destination);
    let dest = canonical(&destination);
    let mut actual_id = requested_id.to_owned();
    edit_projects(dir.parent().unwrap(), |projects| {
        if let Some(id) = projects.iter().find_map(|p| {
            (p["deletedAt"].is_null()
                && p["workspaceRoot"]
                    .as_str()
                    .is_some_and(|ws| canonical(Path::new(ws)) == dest))
            .then(|| p["id"].as_str())
            .flatten()
        }) {
            actual_id = id.to_owned();
        } else {
            projects.push(json!({"id": actual_id, "workspaceRoot": dest, "deletedAt": null}));
        }
    });

    let started_at = now(dir).to_string();
    let claimed = edit_clones(dir, |clones| {
        let same = |s: &Value| {
            s["projectId"].as_str() == Some(actual_id.as_str())
                || s["destinationPath"]
                    .as_str()
                    .is_some_and(|p| canonical(Path::new(p)) == dest)
        };
        if clones.iter().any(|s| s["phase"] == "running" && same(s)) {
            return false;
        }
        clones.retain(|s| !same(s));
        let seq = clones.len() as u64 + 1;
        clones.push(json!({
            "projectId": actual_id,
            "remoteUrl": remote_url,
            "destinationPath": dest,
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
        }));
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
        dest.clone(),
    );
    json!({
        "_tag": "Success",
        "value": {
            "projectId": actual_id,
            "cwd": dest,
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
            .find(|s| s["projectId"].as_str() == Some(project_id))?;
        if !matches!(entry["phase"].as_str(), Some("failed" | "cancelled")) {
            return None;
        }
        let dest = PathBuf::from(entry["destinationPath"].as_str()?);
        let url = entry["remoteUrl"].as_str()?.to_owned();
        entry["phase"] = json!("running");
        entry["stage"] = json!("connecting");
        entry["percent"] = Value::Null;
        entry["detail"] = Value::Null;
        entry["stalled"] = json!(false);
        entry["error"] = Value::Null;
        entry["startedAt"] = json!(started_at);
        entry["endedAt"] = Value::Null;
        Some((url, dest))
    });
    let Some((url, destination)) = target else {
        return json!({"_tag": "Success", "value": {"applied": false}});
    };
    if destination.exists() {
        let _ = std::fs::remove_dir_all(&destination);
        let _ = std::fs::create_dir_all(&destination);
    }
    spawn_clone(dir.to_path_buf(), project_id.to_owned(), url, destination);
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
        if let Ok(bytes) = std::fs::read(dir.join("fixture-environment.json"))
            && let Ok(vars) = serde_json::from_slice::<BTreeMap<String, String>>(&bytes)
        {
            cmd.envs(vars);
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
                .find(|s| s["projectId"].as_str() == Some(project_id.as_str()))
            else {
                return;
            };
            match outcome {
                Ok(out) if out.status.success() => {
                    entry["phase"] = json!("done");
                    entry["percent"] = json!(100);
                    entry["endedAt"] = json!(ended_at);
                    entry["error"] = Value::Null;
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                    entry["phase"] = json!("failed");
                    entry["endedAt"] = json!(ended_at);
                    entry["error"] = json!(if stderr.is_empty() {
                        "The repository could not be cloned.".to_owned()
                    } else {
                        stderr
                    });
                }
                Err(error) => {
                    entry["phase"] = json!("failed");
                    entry["endedAt"] = json!(ended_at);
                    entry["error"] = json!(error.to_string());
                }
            }
        });
    });
}
