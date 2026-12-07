//! Attributed authoring-worktree commits retain caller provenance and run hooks.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use crate::common;
use std::io::{Read, Write as _};
use std::os::fd::AsFd;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use rustix::process::Signal;

use assert_cmd::assert::Assert;
use common::{Repo, TestEnv};
use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use sha2::{Digest, Sha256};

/// Emitted text with the test's temporary directory shown as `[TMP]`.
fn shown(env: &TestEnv, bytes: &[u8]) -> String {
    let base = env.path("").display().to_string();
    String::from_utf8_lossy(bytes).replace(base.trim_end_matches('/'), "[TMP]")
}

fn stderr(env: &TestEnv, assert: &Assert) -> String {
    shown(env, &assert.get_output().stderr)
}

/// The machine's selected adapter and configured agent author.
fn configure_machine(env: &TestEnv) {
    let path = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}
runner: {{runtime: t3}}
agents:
  claude:
    git_author: Claude Agent <${{AGENT_EMAIL}}>
"
        ),
    )
    .unwrap();
}

/// `text` with each stamp time (`at: <RFC 3339>`) shown as `<time N>`,
/// numbered in time order, so a snapshot keeps which stamp came first.
fn last_commit(repo: &Repo) -> String {
    repo.git([
        "log",
        "-1",
        "--format=author: %an <%ae>%ncommitter: %cn <%ce>%n%n%B",
    ])
}

fn commit_paths(repo: &Repo) -> String {
    repo.git(["show", "--name-only", "--format=", "HEAD"])
}

fn staged(repo: &Repo) -> String {
    repo.git(["diff", "--cached", "--name-only"])
}

/// How long, in real time, each step of a held commit may take before the
/// test fails.
const STEP_BOUND: Duration = Duration::from_secs(30);
/// The pause between two looks at instrukt while a step is awaited.
const LOOK: Duration = Duration::from_millis(20);

/// One of instrukt's output pipes, read to its end on a thread of its own.
/// The thread waits for its pipe at most one look at a time and stops when
/// asked, so it can always be stopped and joined. It is joined only once it
/// has finished, so looking at it never waits.
struct Reader {
    thread: Option<JoinHandle<std::io::Result<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    read: Option<Result<Vec<u8>, String>>,
}

impl Reader {
    fn start(mut pipe: impl Read + AsFd + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let asked = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; 4096];
            while !asked.load(Ordering::Acquire) {
                let mut look = [PollFd::new(pipe.as_fd(), PollFlags::POLLIN)];
                let timeout = PollTimeout::try_from(LOOK).map_err(std::io::Error::other)?;
                match poll(&mut look, timeout) {
                    Ok(0) | Err(nix::errno::Errno::EINTR) => continue,
                    Ok(_) => {}
                    Err(errno) => return Err(errno.into()),
                }
                // The pipe is ready: the read returns what it holds, or its end.
                match pipe.read(&mut chunk) {
                    Ok(0) => return Ok(bytes),
                    Ok(read) => bytes.extend_from_slice(&chunk[..read]),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            }
            Err(std::io::Error::other(
                "stopped before the end of instrukt's output",
            ))
        });
        Self {
            thread: Some(thread),
            stop,
            read: None,
        }
    }

    /// A reader that never started: finished, with nothing read.
    fn absent() -> Self {
        Self {
            thread: None,
            stop: Arc::new(AtomicBool::new(true)),
            read: Some(Err("instrukt's output was not read".to_owned())),
        }
    }

    /// Whether the reader has finished, joining it when it has.
    fn finished(&mut self) -> bool {
        if let Some(thread) = self.thread.take_if(|thread| thread.is_finished()) {
            self.read = Some(Self::joined(thread));
        }
        self.read.is_some()
    }

    /// Stops the reader if it still runs and joins it; its pipe closes as
    /// its thread ends. The thread sees the request within one look.
    fn retire(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.stop.store(true, Ordering::Release);
            self.read = Some(Self::joined(thread));
        }
    }

    fn joined(thread: JoinHandle<std::io::Result<Vec<u8>>>) -> Result<Vec<u8>, String> {
        match thread.join() {
            Ok(read) => read.map_err(|error| format!("cannot read instrukt's output: {error}")),
            Err(_) => Err("the reader of instrukt's output panicked".to_owned()),
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.retire();
    }
}

/// The held commit's instrukt and the readers of its output. Its status is
/// kept apart from its output, so looking for its end collects nothing.
/// Left running when the test fails, it is interrupted, which stops the
/// groups it owns, git and the hook among them, then reaped, and its
/// readers are retired; what cannot be done is reported, and the test's own
/// failure stands.
struct Running {
    child: Child,
    status: Option<ExitStatus>,
    stdout: Reader,
    stderr: Reader,
}

impl Running {
    fn spawn(mut command: std::process::Command) -> Self {
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        // Owned before any reader starts, so a failure from here on still
        // interrupts and reaps instrukt.
        let mut running = Self {
            child,
            status: None,
            stdout: Reader::absent(),
            stderr: Reader::absent(),
        };
        running.stdout = Reader::start(stdout.unwrap());
        running.stderr = Reader::start(stderr.unwrap());
        running
    }

    fn pid(&self) -> rustix::process::Pid {
        rustix::process::Pid::from_child(&self.child)
    }

    /// instrukt's status, once it has ended.
    fn exited(&mut self) -> std::io::Result<Option<ExitStatus>> {
        if self.status.is_none() {
            self.status = self.child.try_wait()?;
        }
        Ok(self.status)
    }

    /// Whether instrukt has ended and both its readers have finished.
    fn retired(&mut self) -> std::io::Result<bool> {
        let exited = self.exited()?.is_some();
        let stdout = self.stdout.finished();
        let stderr = self.stderr.finished();
        Ok(exited && stdout && stderr)
    }

    /// What instrukt left, once it has ended and its output is read, looked
    /// for until `deadline`; otherwise what had not happened by then.
    fn output_by(&mut self, deadline: Instant) -> Result<Output, String> {
        while !self.retired().map_err(|error| error.to_string())? {
            if Instant::now() >= deadline {
                return Err(match self.status {
                    None => "instrukt had not ended".to_owned(),
                    Some(_) => {
                        "instrukt had ended, but its output was not read to its end".to_owned()
                    }
                });
            }
            std::thread::sleep(LOOK);
        }
        let read = |reader: &Reader| {
            reader
                .read
                .clone()
                .unwrap_or_else(|| Err("instrukt's output was not read".to_owned()))
        };
        Ok(Output {
            status: self.status.unwrap_or_default(),
            stdout: read(&self.stdout)?,
            stderr: read(&self.stderr)?,
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let deadline = Instant::now() + STEP_BOUND;
        // Unless it is known to have ended.
        if !matches!(self.exited(), Ok(Some(_))) {
            let pid = rustix::process::Pid::from_child(&self.child);
            if let Err(error) = rustix::process::kill_process(pid, rustix::process::Signal::TERM) {
                eprintln!("cannot interrupt the held commit's instrukt: {error}");
            }
        }
        if let Err(missing) = self.output_by(deadline) {
            eprintln!("cleanup of the held commit: {missing}");
        }
        // Unless it is known to have ended.
        if !matches!(self.exited(), Ok(Some(_))) {
            if let Err(error) = self.child.kill() {
                eprintln!("cannot kill the held commit's instrukt: {error}");
            }
            if let Err(missing) = self.output_by(Instant::now() + STEP_BOUND) {
                eprintln!("cleanup of the held commit after killing it: {missing}");
            }
        }
        // Whatever was collected, no reader outlives the cleanup.
        self.stdout.retire();
        self.stderr.retire();
    }
}

/// A running `instrukt repo commit` paused inside the project's pre-commit hook.
struct HeldCommit {
    running: Running,
    release: std::fs::File,
    hook: PathBuf,
}

/// Installs a FIFO-held `pre-commit` hook in `repo`, starts
/// `instrukt repo commit <args>`, and waits until the hook signals entry.
/// When `lock` is given, the hook creates it before signalling entry and
/// removes it before exiting on `SIGINT`/`SIGTERM`.
///
/// The hook uses a self-pipe (`signal.set_wakeup_fd` + `select`) rather than
/// a `/bin/sh` `trap` + `read` because POSIX shells (`dash`, macOS `bash 3.2`)
/// defer trapped signals to a pending flag without re-checking it before
/// entering `read(0, ...)`, causing a lost wakeup when a signal arrives
/// between signalling entry and blocking on `release`.
fn start_commit_with_a_held_project_hook(
    env: &TestEnv,
    repo: &Repo,
    args: &[&str],
    lock: Option<&Path>,
) -> HeldCommit {
    let held = env.path("held");
    std::fs::create_dir_all(&held).unwrap();
    let entered = held.join("entered");
    let release = held.join("release");
    for fifo in [&entered, &release] {
        nix::unistd::mkfifo(fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();
    }
    let hook = repo.path().join(".git/hooks/pre-commit");
    let py_str = |path: &Path| serde_json::to_string(&path.display().to_string()).unwrap();
    let lock_literal = lock.map_or_else(|| "None".to_owned(), py_str);
    let entered_literal = py_str(&entered);
    let release_literal = py_str(&release);
    std::fs::write(
        &hook,
        format!(
            "#!/usr/bin/env python3\n\
             from __future__ import annotations\n\
             import os\n\
             import select\n\
             import signal\n\
             from types import FrameType\n\
             from typing import NoReturn\n\
             LOCK: str | None = {lock_literal}\n\
             ENTERED = {entered_literal}\n\
             RELEASE = {release_literal}\n\
             wake_r, wake_w = os.pipe()\n\
             os.set_blocking(wake_r, False)\n\
             os.set_blocking(wake_w, False)\n\
             signal.set_wakeup_fd(wake_w, warn_on_full_buffer=False)\n\
             def cleanup(signum: int, _frame: FrameType | None = None) -> NoReturn:\n\
             \x20   if LOCK is not None:\n\
             \x20       try:\n\
             \x20           os.unlink(LOCK)\n\
             \x20       except FileNotFoundError:\n\
             \x20           pass\n\
             \x20   os._exit(128 + signum)\n\
             signal.signal(signal.SIGINT, cleanup)\n\
             signal.signal(signal.SIGTERM, cleanup)\n\
             if LOCK is not None:\n\
             \x20   with open(LOCK, 'wb'):\n\
             \x20       pass\n\
             rel_fd = os.open(RELEASE, os.O_RDONLY)\n\
             ent_fd = os.open(ENTERED, os.O_WRONLY)\n\
             os.write(ent_fd, b'entered\\n')\n\
             os.close(ent_fd)\n\
             while True:\n\
             \x20   readable, _, _ = select.select([rel_fd, wake_r], [], [])\n\
             \x20   if wake_r in readable:\n\
             \x20       cleanup(os.read(wake_r, 1)[0])\n\
             \x20   if rel_fd in readable:\n\
             \x20       os.read(rel_fd, 1)\n\
             \x20       break\n",
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Each pipe is opened for reading and writing: opening waits for no
    // one, reading the entry sees no end before the hook writes, and the
    // release pipe stays open so the hook blocks in `read` until released.
    let open = |fifo: &Path| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(fifo)
            .unwrap()
    };
    let mut entry = open(&entered);
    let release = open(&release);

    let mut command = env.instrukt_process(repo.path());
    command.args(["repo", "commit"]).args(args);
    let mut running = Running::spawn(command);
    let deadline = Instant::now() + STEP_BOUND;
    loop {
        let mut look = [PollFd::new(entry.as_fd(), PollFlags::POLLIN)];
        if poll(&mut look, PollTimeout::try_from(LOOK).unwrap()).unwrap() > 0 {
            break;
        }
        let early = running
            .exited()
            .unwrap()
            .map(|status| match running.output_by(deadline) {
                Ok(output) => format!("{status}: {}", String::from_utf8_lossy(&output.stderr)),
                Err(missing) => format!("{status}; {missing}"),
            });
        assert!(
            early.is_none(),
            "instrukt ended before the hook was entered ({early:?})"
        );
        assert!(
            Instant::now() < deadline,
            "the hook was not entered within {STEP_BOUND:?}"
        );
    }
    let mut arrival = [0_u8; 64];
    assert!(
        entry.read(&mut arrival).unwrap() > 0,
        "the hook's entry arrived"
    );

    HeldCommit {
        running,
        release,
        hook,
    }
}

/// Runs `instrukt repo commit <args>` in `repo` while the project's
/// pre-commit hook holds the commit: once the hook's entry arrives, the
/// hook is released to end.
fn commit_with_a_held_project_hook(env: &TestEnv, repo: &Repo, args: &[&str]) -> Assert {
    let mut held = start_commit_with_a_held_project_hook(env, repo, args, None);
    held.release.write_all(b"go\n").unwrap();
    let output = held
        .running
        .output_by(Instant::now() + STEP_BOUND)
        .map_err(|missing| format!("{STEP_BOUND:?} after the hook was released, {missing}"))
        .unwrap();
    std::fs::remove_file(&held.hook).unwrap();
    Assert::new(output)
}

const MESSAGE: &str =
    "Teach the parser nested lists\n\nNested lists were flattened; they now keep their depth.";

// spec: project/instrukt/spec/feature/repository/attributed-commit UC-RC1
#[test]
fn an_assigned_agent_commits_with_its_author_and_session() {
    let mut env = TestEnv::new();
    let github = env.with_fake_github();
    let config = env.instrukt_home().join("instrukt.yaml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(config, format!("{text}runner: {{runtime: t3}}\n")).unwrap();
    common::agent_profiles(
        &env,
        "roles: {local-author: {class: agent, can: [all], github_app: author}}",
    );
    env.set_env("T3CODE_THREAD_ID", "thread-7");
    let repo = env.git_repo("demo");
    repo.write("README.md", "# demo\n");
    repo.commit("the developer's first commit");
    repo.git(["switch", "-c", "ad-hoc"]);
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let mut db = instrukt_core::state_db::StateDb::open(&home).unwrap();
    db.write::<_,instrukt_core::state_db::StateDbError>(|tx|{
        tx.execute("INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('local','sdlc/procedure/local','platform',1,'local',?1,?2,'{}','t3:thread-7')",instrukt_core::state_db::rusqlite::params![repo.path().to_string_lossy(),r#"{"role":"local-author"}"#]).unwrap(); Ok(())
    }).unwrap();
    drop(db);
    // Local attribution has no repository-installation credential dependency.
    std::fs::remove_file(env.instrukt_home().join("secrets.env")).unwrap();
    repo.write(
        "unstaged-by-developer.md",
        "unstaged, not part of the agent's work\n",
    );
    repo.write("parser.rs", "fn parse() {}\n");
    repo.git(["add", "parser.rs"]);

    let committed = commit_with_a_held_project_hook(
        &env,
        &repo,
        &[
            "--message",
            MESSAGE,
            "--human-involved",
            "true",
            "--todo",
            "nested-lists",
        ],
    )
    .success();
    let printed = String::from_utf8(committed.get_output().stdout.clone()).unwrap();
    assert_eq!(printed.trim_end(), repo.head(), "prints the commit's id");
    insta::assert_snapshot!("agent-commit", last_commit(&repo));
    insta::assert_snapshot!(commit_paths(&repo), @"parser.rs");
    assert!(staged(&repo).is_empty(), "nothing else was staged");

    let head = repo.head();
    repo.write("parser.rs", "fn parse() { todo }\n");
    repo.git(["add", "parser.rs"]);
    let staged_before = staged(&repo);
    let refused = env
        .run(
            repo.path(),
            [
                "repo",
                "commit",
                "--message",
                "Follow-up\n\nsession: t3:thread-7",
            ],
        )
        .failure();
    insta::assert_snapshot!("session-line-refused", stderr(&env, &refused));
    assert_eq!(repo.head(), head, "nothing was committed");
    assert_eq!(staged(&repo), staged_before, "the index is untouched");
    assert!(github.requests().is_empty());
}

// spec: project/instrukt/spec/feature/repository/attributed-commit UC-RC2
#[test]
fn a_developer_outside_any_session_commits_as_themselves() {
    let env = TestEnv::new();
    configure_machine(&env);
    let repo = env.git_repo("plain");
    repo.write("README.md", "# plain\n");
    repo.commit("the developer's first commit");
    repo.git(["switch", "-c", "ad-hoc"]);

    let refusing = repo.path().join(".git/hooks/pre-commit");
    std::fs::write(&refusing, "#!/bin/sh\necho 'lint failed' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&refusing, std::fs::Permissions::from_mode(0o755)).unwrap();
    repo.write("notes.md", "a new file\n");
    repo.git(["add", "notes.md"]);
    let head = repo.head();
    env.run(repo.path(), ["repo", "commit", "--message", MESSAGE])
        .failure();
    assert_eq!(
        repo.head(),
        head,
        "the project's hook refused: nothing committed"
    );
    insta::assert_snapshot!(
        repo.git(["status", "--porcelain", "--untracked-files=all"]),
        @"A  notes.md"
    );
    std::fs::remove_file(&refusing).unwrap();

    commit_with_a_held_project_hook(&env, &repo, &["--message", MESSAGE]).success();
    insta::assert_snapshot!("developer-commit", last_commit(&repo));
    insta::assert_snapshot!(commit_paths(&repo), @"notes.md");
}

// spec: project/instrukt/spec/feature/repository/attributed-commit UC-RC4
#[test]
fn an_interrupted_commit_leaves_the_repository_as_it_was() {
    let signal = Signal::INT;
    let env = TestEnv::new();
    configure_machine(&env);
    let repo = env.git_repo("interrupted");
    repo.write("README.md", "# interrupted\n");
    repo.commit("the developer's first commit");
    repo.git(["switch", "-c", "ad-hoc"]);

    repo.write("new.rs", "pub fn staged() {}\n");
    repo.git(["add", "new.rs"]);
    let head = repo.head();
    let staged_before = staged(&repo);

    let lock = env.path("held").join("hook.lock");
    let mut held =
        start_commit_with_a_held_project_hook(&env, &repo, &["--message", MESSAGE], Some(&lock));
    assert!(
        lock.exists(),
        "the hook holds its lock while waiting for release"
    );

    rustix::process::kill_process(held.running.pid(), signal).unwrap();
    let output = held
        .running
        .output_by(Instant::now() + STEP_BOUND)
        .map_err(|missing| format!("{STEP_BOUND:?} after {signal:?}, {missing}"))
        .unwrap();
    assert_eq!(
        output.status.signal(),
        Some(signal.as_raw()),
        "instrukt ends with the signal it received ({signal:?}); stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        !lock.exists(),
        "forwarded {signal:?} let the hook remove its lock before exit"
    );
    assert_eq!(repo.head(), head, "nothing was committed");
    assert!(
        !repo.path().join(".git/index.lock").exists(),
        "no git index.lock remains"
    );
    assert_eq!(
        staged(&repo),
        staged_before,
        "the staged change remains cleanly staged in the index"
    );

    std::fs::remove_file(&held.hook).unwrap();
    env.run(repo.path(), ["repo", "commit", "--message", MESSAGE])
        .success();
    insta::assert_snapshot!(commit_paths(&repo), @"new.rs");
}

// spec: project/instrukt/spec/feature/repository/attributed-commit UC-RC5
#[test]
fn canonical_branch_commits_follow_the_projects_todos_switch() {
    let mut env = TestEnv::new();
    configure_machine(&env);
    env.set_env("T3CODE_THREAD_ID", "thread-9");
    env.set_env("AGENT_EMAIL", "claude-agent@example.test");

    // 1. Adopted project on canonical branch with default-on modules.todos: refused.
    let adopted = env.git_repo("adopted");
    adopted.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: adopted\n"),
    );
    adopted.commit("chore: adopt");
    let head_before = adopted.head();
    adopted.write("change.txt", "on main with todos on\n");
    adopted.git(["add", "change.txt"]);
    let refused = env
        .run(
            adopted.path(),
            ["repo", "commit", "--message", MESSAGE, "--review"],
        )
        .failure();
    assert_eq!(adopted.head(), head_before, "nothing was committed");
    insta::assert_snapshot!(
        stderr(&env, &refused),
        @"instrukt: main is integrator-only while modules.todos is enabled; commit in the todo worktree or a short-lived ad hoc worktree, then review its head before integration (or set modules.todos: false when this repository does not use an integrator)"
    );

    // 2. Adopted project with modules.todos: false on canonical branch: succeeds with
    //    normal attribution and review-routing enforcement.
    adopted.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: adopted\nmodules:\n  todos: false\n"
        ),
    );
    adopted.git(["add", "instrukt.yaml"]);
    // Review-routing choice is still required in an adopted project.
    env.run(adopted.path(), ["repo", "commit", "--message", MESSAGE])
        .failure();
    assert_eq!(
        adopted.head(),
        head_before,
        "missing review routing still refuses commit"
    );
    let committed = env
        .run(
            adopted.path(),
            ["repo", "commit", "--message", MESSAGE, "--review"],
        )
        .success();
    let sha = String::from_utf8(committed.get_output().stdout.clone()).unwrap();
    assert_eq!(sha.trim_end(), adopted.head());
    assert_ne!(adopted.head(), head_before);
    insta::assert_snapshot!(
        last_commit(&adopted),
        @"
    author: Test Developer <developer@example.test>
    committer: Test Developer <developer@example.test>

    Teach the parser nested lists

    Nested lists were flattened; they now keep their depth.

    Session: t3:thread-9
    Human-Involved: false
    "
    );

    // 3. Unadopted repository on canonical branch even with global modules.todos: true:
    //    no integrator restriction blocks the commit.
    let global_path = env.instrukt_home().join("instrukt.yaml");
    std::fs::write(
        &global_path,
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nmodules:\n  todos: true\n"
        ),
    )
    .unwrap();
    let unadopted = env.git_repo("unadopted");
    unadopted.write("README.md", "# unadopted\n");
    unadopted.commit("init");
    let unadopted_before = unadopted.head();
    unadopted.write("work.txt", "direct on main\n");
    unadopted.git(["add", "work.txt"]);
    let unadopted_committed = env
        .run(unadopted.path(), ["repo", "commit", "--message", MESSAGE])
        .success();
    let unadopted_sha = String::from_utf8(unadopted_committed.get_output().stdout.clone()).unwrap();
    assert_eq!(unadopted_sha.trim_end(), unadopted.head());
    assert_ne!(unadopted.head(), unadopted_before);
}

// spec: project/instrukt/spec/feature/repository/attributed-commit UC-RC6
#[test]
fn doc_commits_fail_fast_on_validation_units_and_budget_while_non_doc_commits_skip_the_gate() {
    let unit_for = |doc: &str, body: &str| {
        let prose = doc.split_once("\n---\n").unwrap().1;
        let digest = hex::encode(Sha256::digest(prose.as_bytes()));
        format!("---\nsource_sha256: {digest}\nmodel: test-model\n---\n{body}")
    };
    let policy = |title: &str, rule: &str| {
        format!(
            "---\ndescription: About {title}.\n---\n\n# {title} — Policy\n\n## Rules\n\n{rule}\n\n## Rationale\n\nWhy.\n\n## Scope\n\nAll.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n"
        )
    };

    let mut env = TestEnv::new();
    configure_machine(&env);
    env.set_env("T3CODE_THREAD_ID", "thread-9")
        .set_env("AGENT_EMAIL", "agent@example.test");

    let repo = env.git_repo("demo");
    let care = policy("Care", "Take care.");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: false\n"
        ),
    )
    .write("README.md", "# demo\n")
    .write(
        "docs/general/index.yaml",
        "expanded:\n  - general/policy/care\n",
    )
    .write("docs/general/policy/care.md", &care)
    .write(
        "docs/_compressed/general/policy/care.md",
        &unit_for(&care, "- MUST take care\n"),
    );
    repo.commit("initial valid docs");
    repo.git(["checkout", "--quiet", "-b", "feat/docs-gate"]);

    // 1. Staged doc change introducing validation finding, stale unit, orphaned
    //    unit, and over-cap entrypoint is refused in one aggregated pass.
    let head_before = repo.head();
    let huge = policy("Huge", &"Stay within cap.\n".repeat(2500));
    let stale_care = policy("Care", "Changed without unit renewal.");
    let broken_side = "---\ndescription: About Side.\n---\n\n# Side — Policy\n\n## Required reads\n\n- general/policy/does-not-exist\n\n## Rules\n\nKeep side clean.\n\n## Rationale\n\nWhy.\n\n## Scope\n\nAll.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n";
    repo.write(
        "docs/general/index.yaml",
        "expanded:\n  - general/policy/care\n  - general/policy/huge\n",
    )
    .write("docs/general/policy/care.md", &stale_care)
    .write("docs/general/policy/side.md", broken_side)
    .write("docs/general/policy/huge.md", &huge)
    .write(
        "docs/_compressed/general/policy/huge.md",
        &unit_for(&huge, &"- MUST stay within cap\n".repeat(1500)),
    )
    .write(
        "docs/_compressed/general/policy/orphan.md",
        &unit_for(&care, "- orphan\n"),
    );
    repo.git(["add", "docs"]);
    let refused = env
        .run(
            repo.path(),
            [
                "repo",
                "commit",
                "--review",
                "--message",
                "docs: broken change\n\nShould be refused by the commit gate.",
            ],
        )
        .failure();
    assert_eq!(repo.head(), head_before, "failed gate must commit nothing");
    let refused_stderr = stderr(&env, &refused);

    // 2. Staged index is evaluated independently of unstaged working-tree edits,
    //    and --exempt continues recording exemptions via commit_wiring.
    repo.git(["reset", "--quiet", "--hard", "HEAD"]);
    let updated_care = policy("Care", "Take care every day.");
    repo.write("docs/general/policy/care.md", &updated_care)
        .write(
            "docs/_compressed/general/policy/care.md",
            &unit_for(&updated_care, "- MUST take care every day\n"),
        );
    repo.git(["add", "docs"]);
    // Corrupt working tree AFTER staging; gate reads the staged index only.
    repo.write("docs/general/policy/care.md", "broken unstaged edit\n");
    env.run(
        repo.path(),
        [
            "repo",
            "commit",
            "--exempt",
            "typo fix",
            "--message",
            "docs: clarify care\n\nStaged docs and units are valid.",
        ],
    )
    .success();
    assert_ne!(repo.head(), head_before);
    repo.git(["checkout", "--quiet", "--", "docs/general/policy/care.md"]);

    // 3. On a todo's pre-fold work branch `<slug>/work`, the doc gate evaluates
    //    pending documentation and its target compressed unit under that todo's
    //    delivered view without false positives.
    repo.git(["checkout", "--quiet", "-b", "doc-wave/work"]);
    let pending_care = "---\ndescription: About Care.\n---\n\n# Care — Policy\n\n## Rules\n\n<!-- planned-change:doc-wave -->\nTake care every day.\n<!-- change:doc-wave -->\nTake care every single day.\n<!-- /planned-change:doc-wave -->\n\n## Rationale\n\nWhy.\n\n## Scope\n\nAll.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n";
    let target_body = "\n# Care — Policy\n\n## Rules\n\nTake care every single day.\n\n## Rationale\n\nWhy.\n\n## Scope\n\nAll.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n";
    let target_digest = hex::encode(Sha256::digest(target_body.as_bytes()));
    let pending_proc = "---\ndescription: Pending procedure.\nactivation_trigger: When doc-wave runs.\ndelivered_by:\n  - doc-wave\n---\n\n# Wave — Procedure\n\n## Goal\n\nRun.\n\n## Preconditions\n\nNone.\n\n## Steps\n\n1. Go.\n\n## Outputs\n\nDone.\n\n## Recovery\n\nRetry.\n";
    repo.write("docs/general/policy/care.md", pending_care)
        .write(
            "docs/_compressed/general/policy/care.md",
            &format!("---\nsource_sha256: {target_digest}\nmodel: test-model\n---\n- MUST take care every single day\n"),
        )
        .write("docs/general/procedure/wave.md", pending_proc);
    repo.git(["add", "docs"]);
    env.run(
        repo.path(),
        [
            "repo",
            "commit",
            "--review",
            "--todo",
            "doc-wave",
            "--message",
            "docs: stage pending doc-wave update\n\nIncludes target-current unit.",
        ],
    )
    .success();

    // 4. Non-doc commits skip the documentation gate even when an unrelated
    //    doc defect exists outside the staged diff.
    repo.write(
        "docs/general/policy/care.md",
        "broken doc outside staged diff\n",
    );
    repo.write("README.md", "# demo updated\n");
    repo.git(["add", "README.md"]);
    let head_before_nondoc = repo.head();
    env.run(
        repo.path(),
        [
            "repo",
            "commit",
            "--review",
            "--message",
            "chore: update readme\n\nNon-doc commit bypasses the doc gate.",
        ],
    )
    .success();
    assert_ne!(repo.head(), head_before_nondoc);
    assert_eq!(commit_paths(&repo), "README.md");

    insta::assert_snapshot!("doc_gate_aggregated_refusal", refused_stderr);
}

// spec: project/instrukt/spec/feature/repository/attributed-commit UC-RC7
#[test]
fn written_ahead_pending_docs_on_ad_hoc_branch_use_current_lens() {
    let unit_for = |doc: &str, body: &str| {
        let prose = doc.split_once("\n---\n").unwrap().1;
        let digest = hex::encode(Sha256::digest(prose.as_bytes()));
        format!("---\nsource_sha256: {digest}\nmodel: test-model\n---\n{body}")
    };

    let mut env = TestEnv::new();
    configure_machine(&env);
    env.set_env("T3CODE_THREAD_ID", "thread-9")
        .set_env("AGENT_EMAIL", "agent@example.test");

    let repo = env.git_repo("demo");
    let care = "---\ndescription: About Care.\n---\n\n# Care — Policy\n\n## Rules\n\nTake care.\n\n## Rationale\n\nWhy.\n\n## Scope\n\nAll.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n";
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: false\n"
        ),
    )
    .write("README.md", "# demo\n")
    .write(
        "docs/domain/acme/index.yaml",
        "description: Acme domain rules.\ncompression: everything\nexpanded:\n  - acme/policy/care\n",
    )
    .write("docs/domain/acme/policy/care.md", care)
    .write(
        "docs/_compressed/domain/acme/policy/care.md",
        &unit_for(care, "- MUST take care\n"),
    );
    repo.commit("initial valid acme domain docs");
    repo.git(["checkout", "--quiet", "-b", "docs/wave"]);

    // 1. On an ad-hoc branch, staging a brand-new `delivered_by` snippet without
    //    a unit and a `planned-change` block on the live snippet with its
    //    current compressed unit intact passes under Lens::Current and writes
    //    the todo attribution trailer.
    let pending_care = "---\ndescription: About Care.\n---\n\n# Care — Policy\n\n## Rules\n\n<!-- planned-change:wave -->\nTake care.\n<!-- change:wave -->\nTake care every day.\n<!-- /planned-change:wave -->\n\n## Rationale\n\nWhy.\n\n## Scope\n\nAll.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n";
    let pending_new = "---\ndescription: Pending new policy.\ndelivered_by:\n  - wave\n---\n\n# Guard — Policy\n\n## Rules\n\nGuard everything.\n\n## Rationale\n\nWhy.\n\n## Scope\n\nAll.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n";
    repo.write("docs/domain/acme/policy/care.md", pending_care)
        .write("docs/domain/acme/policy/guard.md", pending_new);
    repo.git(["add", "docs"]);
    env.run(
        repo.path(),
        [
            "repo",
            "commit",
            "--review",
            "--todo",
            "wave",
            "--message",
            "docs: write wave carriers ahead\n\nCurrent-lens units stay valid for main.",
        ],
    )
    .success();
    insta::assert_snapshot!(
        last_commit(&repo),
        @"
    author: Test Developer <developer@example.test>
    committer: Test Developer <developer@example.test>

    docs: write wave carriers ahead

    Current-lens units stay valid for main.

    Session: t3:thread-9
    Human-Involved: false
    Todo: wave
    "
    );

    // 2. Staging a compressed unit for that pending snippet and renewing the
    //    live snippet's unit to wave's delivered digest on the ad-hoc branch
    //    is refused under Lens::Current with both orphaned and stale units.
    let delivered_care_body = "\n# Care — Policy\n\n## Rules\n\nTake care every day.\n\n## Rationale\n\nWhy.\n\n## Scope\n\nAll.\n\n## Enforcement\n\nReview.\n\n## Exceptions\n\nNone.\n";
    let delivered_care_digest = hex::encode(Sha256::digest(delivered_care_body.as_bytes()));
    repo.write(
        "docs/_compressed/domain/acme/policy/guard.md",
        &unit_for(pending_new, "- MUST guard everything\n"),
    )
    .write(
        "docs/_compressed/domain/acme/policy/care.md",
        &format!(
            "---\nsource_sha256: {delivered_care_digest}\nmodel: test-model\n---\n- MUST take care every day\n"
        ),
    );
    repo.git(["add", "docs"]);
    let head_before = repo.head();
    let refused = env
        .run(
            repo.path(),
            [
                "repo",
                "commit",
                "--review",
                "--todo",
                "wave",
                "--message",
                "docs: premature target units\n\nShould be refused on ad-hoc branch.",
            ],
        )
        .failure();
    assert_eq!(repo.head(), head_before, "failed gate must commit nothing");
    insta::assert_snapshot!(
        stderr(&env, &refused),
        @"instrukt: nothing was committed: staged documentation failed the commit gate (2 issue(s)): units: stale acme/policy/care (docs/domain/acme/policy/care.md): renew docs/_compressed/domain/acme/policy/care.md declaring source_sha256 1efe7bcf16fb8b433cc521e9c602dc9c8b36d462dd845e63e4aaf297de785a3c; units: orphaned docs/_compressed/domain/acme/policy/guard.md: its source no longer exists or is outside compression scope; remove it"
    );
}
