//! The harness's own guarantees: every command prints its contract on
//! `--help` without acting, subprocesses see only the environment the test
//! gives them, and an instrukt write outside the temporary home is refused
//! before it lands, directly or through a symbolic link.

#![allow(clippy::unwrap_used, reason = "isolated harness fixtures")]

use crate::common;
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use std::collections::BTreeMap;

use crate::fixtures::{documented, history};
use common::{Snapshot, TestEnv};
use instrukt_core::fsx::FENCE_EXIT;

const COMMANDS: [&str; 15] = [
    "config",
    "docs",
    "sync",
    "init",
    "hooks",
    "repo",
    "specs",
    "blueprint",
    "todo",
    "eval",
    "run",
    "tick",
    "ticks",
    "sessions",
    "install",
];

#[test]
fn every_command_prints_its_contract_with_help_and_does_nothing_else() {
    let env = TestEnv::new();
    let cwd = env.path("");
    for command in COMMANDS {
        let output = env.run(&cwd, [command, "--help"]).success();
        let help = String::from_utf8(output.get_output().stdout.clone()).unwrap();
        insta::assert_snapshot!(format!("help-{command}"), help);
    }
    assert!(
        !env.instrukt_home().exists(),
        "--help must not create the home"
    );
}

/// An environment variable the test process itself carries (cargo sets it
/// for every test run), which no child may inherit.
const AMBIENT: &str = "CARGO_MANIFEST_DIR";

/// A variable the test injects, and the value it injects.
const INJECTED: &str = "FAKE_SESSION_ID";
const SENTINEL: &str = "s-1";

#[test]
fn git_children_see_only_the_injected_environment() {
    assert!(
        std::env::var_os(AMBIENT).is_some(),
        "precondition: {AMBIENT} is ambient"
    );
    let mut env = TestEnv::new();
    env.set_env(INJECTED, SENTINEL);
    let repo = env.git_repo("demo");
    let dump = repo.git(["-c", "alias.envdump=!env", "envdump"]);
    let seen: BTreeMap<&str, &str> = dump
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    insta::assert_snapshot!(seen.get(INJECTED).copied().unwrap_or_default(), @"s-1");
    assert_eq!(
        seen.get("HOME").copied(),
        std::env::var("HOME").ok().as_deref()
    );
    assert!(!seen.contains_key(AMBIENT));
}

#[test]
fn instrukt_children_see_only_the_injected_environment() {
    assert!(
        std::env::var_os(AMBIENT).is_some(),
        "precondition: {AMBIENT} is ambient"
    );
    let mut env = TestEnv::new();
    env.set_env(INJECTED, SENTINEL);
    let repo = env.git_repo("demo");
    repo.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ngithub:\n  repository: \"${{{INJECTED}}}\"\n  approvers: [\"${{{AMBIENT}}}\"]\n"
        ),
    );
    let injected = env
        .run(repo.path(), ["config", "get", "github.repository"])
        .success();
    let value = String::from_utf8_lossy(&injected.get_output().stdout).into_owned();
    insta::assert_snapshot!(value, @"s-1");
    env.run(repo.path(), ["config", "get", "github.approvers"])
        .failure();
}

#[test]
fn commits_carry_the_isolated_git_identity() {
    let env = TestEnv::new();
    let repo = env.git_repo("demo");
    repo.write("README.md", "demo\n");
    let sha = repo.commit("feat: start");
    assert_eq!(sha.len(), 40);
    insta::assert_snapshot!(
        repo.git(["log", "-1", "--format=%an <%ae>"]),
        @"Test Developer <developer@example.test>"
    );
}

/// A directory standing in for the live user's home: the real one is never
/// written by these tests, not even to show it is protected.
struct Live {
    dir: tempfile::TempDir,
}
impl Live {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".instrukt")).unwrap();
        std::fs::write(dir.path().join(".instrukt/keep"), "live data\n").unwrap();
        Self { dir }
    }
    fn path(&self) -> std::path::PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// The test machine of a session that ran with this stand-in as its
    /// home and a temporary directory inside its fenced `.t3`, as a T3
    /// provider session does, with live data beside the way down to that
    /// directory at its top and at an intermediate level.
    fn session(&self) -> TestEnv {
        for sibling in [TOP_SIBLING, INNER_SIBLING] {
            let dir = self.path().join(sibling);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("keep"), "live data\n").unwrap();
        }
        let temp_dir = self.path().join(SESSION_TEMP_DIR);
        std::fs::create_dir_all(&temp_dir).unwrap();
        TestEnv::in_stand_in_session(&self.path(), &temp_dir)
    }

    /// The stand-in's live data beside the session's temporary directory;
    /// the rest of the stand-in holds the test's own fixture.
    fn untouched(&self) -> Snapshot {
        let trees = [".instrukt", TOP_SIBLING, INNER_SIBLING]
            .iter()
            .map(|tree| self.path().join(tree))
            .collect();
        Snapshot::over(Vec::new(), trees)
    }
}

/// The temporary directory of a session under the stand-in home, inside
/// its fenced `.t3`, and the live data beside the way down to it.
const SESSION_TEMP_DIR: &str = ".t3/userdata/agent-tmp/run";
const TOP_SIBLING: &str = ".t3/worktrees";
const INNER_SIBLING: &str = ".t3/userdata/state";

/// Runs `instrukt config init --global` and returns its exit status and the
/// first line of its stderr, the fence's own refusal, with the stand-in live
/// home and the test's home named. The test's home is named first: in a
/// stand-in session it lies inside the stand-in.
fn initialize(env: &TestEnv, live: &Live) -> (Option<i32>, String) {
    let output = env
        .instrukt(env.home())
        .args(["config", "init", "--global"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr)
        .lines()
        .next()
        .unwrap_or_default()
        .replace(&env.home().display().to_string(), "[TEST HOME]")
        .replace(&live.path().display().to_string(), "[LIVE]");
    (output.status.code(), stderr)
}

#[test]
fn a_write_outside_the_temporary_home_is_refused_before_it_lands() {
    let live = Live::new();
    let untouched = Snapshot::over(Vec::new(), vec![live.path()]);
    let mut env = TestEnv::new();
    env.fence(&live.path());
    env.set_env(
        "INSTRUKT_HOME",
        &live.path().join(".instrukt").display().to_string(),
    );
    let (status, stderr) = initialize(&env, &live);
    assert_eq!(status, Some(i32::from(FENCE_EXIT)));
    insta::assert_snapshot!(stderr, @"instrukt: write refused at the fence: [LIVE]/.instrukt/locks resolves to [LIVE]/.instrukt/locks, under [LIVE] which INSTRUKT_WRITE_FENCE keeps off limits");
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert_eq!(env.refusals().len(), 1);
}

#[test]
fn a_write_through_a_symbolic_link_is_refused_before_it_lands() {
    let live = Live::new();
    let untouched = Snapshot::over(Vec::new(), vec![live.path()]);
    let mut env = TestEnv::new();
    env.fence(&live.path());
    std::os::unix::fs::symlink(live.path().join(".instrukt"), env.instrukt_home()).unwrap();
    let (status, stderr) = initialize(&env, &live);
    assert_eq!(status, Some(i32::from(FENCE_EXIT)));
    insta::assert_snapshot!(stderr, @"instrukt: write refused at the fence: [TEST HOME]/.instrukt/locks resolves to [LIVE]/.instrukt/locks, under [LIVE] which INSTRUKT_WRITE_FENCE keeps off limits");
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert_eq!(env.refusals().len(), 1);
}

#[test]
fn a_write_where_a_fenced_symbolic_link_leads_is_refused_before_it_lands() {
    let live = Live::new();
    let target = live.path().join("target");
    std::fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, live.path().join("link")).unwrap();
    let untouched = Snapshot::over(Vec::new(), vec![live.path()]);
    let mut env = TestEnv::new();
    env.fence(&live.path().join("link"));
    std::os::unix::fs::symlink(&target, env.instrukt_home()).unwrap();
    let (status, stderr) = initialize(&env, &live);
    assert_eq!(status, Some(i32::from(FENCE_EXIT)));
    insta::assert_snapshot!(stderr, @"instrukt: write refused at the fence: [TEST HOME]/.instrukt/locks resolves to [LIVE]/target/locks, under [LIVE]/link which INSTRUKT_WRITE_FENCE keeps off limits");
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert_eq!(env.refusals().len(), 1);
}

#[test]
fn a_write_to_a_hard_link_beside_a_fenced_file_is_admitted() {
    let live = Live::new();
    let mut env = TestEnv::new();
    assert_eq!(initialize(&env, &live).0, Some(0));
    // The global configuration a patch rewrites, and a fenced second name
    // for the same file in the same directory.
    let config = env.instrukt_home().join("instrukt.yaml");
    let fenced = env.instrukt_home().join("fenced.yaml");
    std::fs::hard_link(&config, &fenced).unwrap();
    let kept = std::fs::read(&fenced).unwrap();
    env.fence(&fenced);
    let read = env
        .instrukt(env.home())
        .args(["config", "get", "--global", "--revision"])
        .output()
        .unwrap();
    assert!(read.status.success());
    let revision = String::from_utf8(read.stdout).unwrap();
    let patched = env
        .instrukt(env.home())
        .args(["config", "patch", "--global", "--revision", revision.trim()])
        .args(["--yaml", "ticks: 'off'"])
        .output()
        .unwrap();
    assert_eq!(patched.status.code(), Some(0));
    assert!(env.refusals().is_empty());
    assert_eq!(std::fs::read(&fenced).unwrap(), kept);
}

#[cfg(target_os = "macos")]
#[test]
fn a_write_inside_a_fenced_location_spelled_otherwise_than_stored_is_refused() {
    let live = Live::new();
    let composed = live.path().join("caf\u{e9}");
    std::fs::create_dir(&composed).unwrap();
    let untouched = Snapshot::over(Vec::new(), vec![live.path()]);
    let mut env = TestEnv::new();
    env.fence(&live.path().join("cafe\u{301}"));
    std::os::unix::fs::symlink(&composed, env.instrukt_home()).unwrap();
    let (status, stderr) = initialize(&env, &live);
    assert_eq!(status, Some(i32::from(FENCE_EXIT)));
    insta::assert_snapshot!(stderr, @"instrukt: write refused at the fence: [TEST HOME]/.instrukt/locks resolves to [LIVE]/caf\u{e9}/locks, under [LIVE]/cafe\u{301} which INSTRUKT_WRITE_FENCE keeps off limits");
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert_eq!(env.refusals().len(), 1);
}

#[test]
fn a_test_whose_temporary_directory_lies_under_a_fenced_location_runs() {
    let live = Live::new();
    let env = live.session();
    let untouched = live.untouched();
    let care = documented::snippet("policy", "Care", "Care.", "", &[], "First.\n");
    let repo = documented::project(
        &env,
        "platform",
        &[
            (
                "docs/system/index.yaml",
                "compression: off\nexpanded:\n  - system/policy/care\n".to_owned(),
            ),
            ("docs/system/policy/care.md", care),
        ],
    );
    // Publishing works in a temporary checkout under the session's
    // temporary directory.
    documented::sync(&env, &repo);
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert!(env.refusals().is_empty());
}

#[test]
fn a_write_beside_the_temporary_directory_at_the_top_of_a_fenced_location_is_refused() {
    let live = Live::new();
    let env = live.session();
    let untouched = live.untouched();
    std::os::unix::fs::symlink(live.path().join(TOP_SIBLING), env.instrukt_home()).unwrap();
    let (status, stderr) = initialize(&env, &live);
    assert_eq!(status, Some(i32::from(FENCE_EXIT)));
    insta::assert_snapshot!(stderr, @"instrukt: write refused at the fence: [TEST HOME]/.instrukt/locks resolves to [LIVE]/.t3/worktrees/locks, under [LIVE]/.t3/worktrees which INSTRUKT_WRITE_FENCE keeps off limits");
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert_eq!(env.refusals().len(), 1);
}

#[test]
fn a_write_beside_the_temporary_directory_inside_a_fenced_location_is_refused() {
    let live = Live::new();
    let env = live.session();
    let untouched = live.untouched();
    std::os::unix::fs::symlink(live.path().join(INNER_SIBLING), env.instrukt_home()).unwrap();
    let (status, stderr) = initialize(&env, &live);
    assert_eq!(status, Some(i32::from(FENCE_EXIT)));
    insta::assert_snapshot!(stderr, @"instrukt: write refused at the fence: [TEST HOME]/.instrukt/locks resolves to [LIVE]/.t3/userdata/state/locks, under [LIVE]/.t3/userdata/state which INSTRUKT_WRITE_FENCE keeps off limits");
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert_eq!(env.refusals().len(), 1);
}

#[test]
fn the_loggers_own_files_are_refused_before_they_land() {
    let live = Live::new();
    let untouched = Snapshot::over(Vec::new(), vec![live.path()]);
    let mut env = TestEnv::new();
    env.fence(&live.path());
    // The selected log directory leads into the fenced live fixture.
    let logs = env.home().join("logs");
    env.set_env("INSTRUKT_LOG_DIR", logs.to_str().unwrap());
    std::os::unix::fs::symlink(live.path(), logs).unwrap();
    let (status, stderr) = initialize(&env, &live);
    assert_eq!(status, Some(i32::from(FENCE_EXIT)));
    insta::assert_snapshot!(stderr, @"instrukt: write refused at the fence: [TEST HOME]/logs resolves to [LIVE], under [LIVE] which INSTRUKT_WRITE_FENCE keeps off limits");
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert_eq!(env.refusals().len(), 1);
}

/// A live T3 database where the runtime locates it under the live home,
/// which keeps a write-ahead log; closed, it has no sidecars.
fn live_database(live: &Live) -> std::path::PathBuf {
    let database = live.path().join("userdata/statev2.sqlite");
    std::fs::create_dir_all(database.parent().unwrap()).unwrap();
    let db = instrukt_core::state_db::rusqlite::Connection::open(&database).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.execute_batch("CREATE TABLE kept(id INTEGER)").unwrap();
    drop(db);
    database
}

/// Runs history maintenance from T3 on a computer whose runtime is T3, and
/// returns the exit status. Maintenance opens T3's database read-only.
fn extract(env: &TestEnv) -> Option<i32> {
    history::computer(env, "aaaaaaaaaaaaaaaa");
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        "schema_version: 18\nrunner: {runtime: t3}\n",
    )
    .unwrap();
    env.instrukt(env.home())
        .args(["history", "maintain"])
        .output()
        .unwrap()
        .status
        .code()
}

#[test]
fn a_read_that_would_write_beside_a_live_database_is_refused_before_it_lands() {
    let live = Live::new();
    live_database(&live);
    let untouched = Snapshot::over(Vec::new(), vec![live.path()]);
    let mut env = TestEnv::new();
    env.fence(&live.path());
    env.set_env("T3CODE_HOME", live.path().to_str().unwrap());
    assert_eq!(extract(&env), Some(i32::from(FENCE_EXIT)));
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert_eq!(env.refusals().len(), 1);
}

#[test]
fn a_read_through_a_link_to_a_live_database_is_refused_before_it_lands() {
    let live = Live::new();
    let database = live_database(&live);
    let untouched = Snapshot::over(Vec::new(), vec![live.path()]);
    let mut env = TestEnv::new();
    env.fence(&live.path());
    // A link in the test's own T3 home, which SQLite follows to the live
    // file and keeps its side files beside.
    let link =
        std::path::Path::new(env.injected("T3CODE_HOME").unwrap()).join("userdata/statev2.sqlite");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&database, &link).unwrap();
    assert_eq!(extract(&env), Some(i32::from(FENCE_EXIT)));
    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
    assert_eq!(env.refusals().len(), 1);
}

/// A project published once while the Claude CLI is installed, then
/// changed, with the CLI's entrypoint fenced: publishing it again writes the
/// home's own publication before it reaches the entrypoint, and is refused
/// there.
struct Republication {
    repo: common::Repo,
    roots: Vec<std::path::PathBuf>,
    previous: BTreeMap<std::path::PathBuf, Vec<u8>>,
}

fn republication(env: &mut TestEnv) -> Republication {
    let claude = env.home().join(".claude");
    crate::fixtures::t3::FakeT3::create(env);
    common::t3_readiness::configure(
        env,
        vec![common::t3_readiness::provider(
            "claudeAgent",
            "claudeAgent",
            true,
        )],
        serde_json::json!({}),
    );
    let care = |body: &str| documented::snippet("policy", "Care", "Care.", "", &[], body);
    let repo = documented::project(
        env,
        "platform",
        &[
            (
                "docs/system/index.yaml",
                "compression: off\nexpanded:\n  - system/policy/care\n".to_owned(),
            ),
            ("docs/system/policy/care.md", care("First.\n")),
        ],
    );
    documented::sync(env, &repo);
    let home = instrukt_core::home::Home::at_user_home(env.home().to_path_buf());
    let roots = vec![
        home.index_file(),
        home.docs_dir(),
        home.claims_dir(),
        home.publication_state_dir(),
        home.publication_outputs_dir(),
        claude.clone(),
    ];
    let previous = published_files(&roots);
    repo.write("docs/system/policy/care.md", &care("Second.\n"));
    repo.commit("docs: change the care policy");
    env.fence(&claude);
    Republication {
        repo,
        roots,
        previous,
    }
}

#[test]
fn a_publication_refused_part_way_keeps_the_previous_one() {
    let mut env = TestEnv::new();
    let republication = republication(&mut env);
    let output = env
        .instrukt(republication.repo.path())
        .arg("sync")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(i32::from(FENCE_EXIT)));
    assert_eq!(
        published_files(&republication.roots),
        republication.previous
    );
    assert_eq!(env.refusals().len(), 1);
}

#[test]
fn a_refusal_the_record_cannot_keep_fails_the_test_and_is_rolled_back() {
    let mut env = TestEnv::new();
    let republication = republication(&mut env);
    // The record cannot grow: it is made as long as the file system lets a
    // file be, found by halving the gap between a length it accepts and one
    // it refuses. The file stays sparse, so this takes no room on the volume.
    let record = env.path("fence").join(instrukt_core::fsx::FENCE_RECORD);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&record)
        .unwrap();
    let (mut accepted, mut refused) = (0_u64, 1_u64 << 63);
    while refused - accepted > 1 {
        let length = accepted + (refused - accepted) / 2;
        if file.set_len(length).is_ok() {
            accepted = length;
        } else {
            refused = length;
        }
    }
    file.set_len(accepted).unwrap();
    drop(file);
    // An append of the test's own fails before instrukt starts.
    let appended = std::io::Write::write_all(
        &mut std::fs::OpenOptions::new()
            .append(true)
            .open(&record)
            .unwrap(),
        b"\n",
    );
    assert!(appended.is_err());
    let output = env
        .instrukt(republication.repo.path())
        .arg("sync")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(i32::from(FENCE_EXIT)));
    assert_eq!(
        published_files(&republication.roots),
        republication.previous
    );
    // The refusal removed the record it could not append to, which fails
    // the test as an unreadable record does.
    assert!(!record.exists());
    let verdict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| env.refusals()));
    assert!(verdict.is_err());
    // This test of the fence lets its own verdict pass.
    std::fs::write(&record, "").unwrap();
}

#[test]
fn development_build_auto_fences_live_home_and_installed_binary_without_env_fence() {
    let live = Live::new();
    let installed_bin = live.path().join(".local/bin/instrukt");
    std::fs::create_dir_all(installed_bin.parent().unwrap()).unwrap();
    std::fs::write(&installed_bin, b"installed-binary").unwrap();
    let untouched = Snapshot::over(Vec::new(), vec![live.path()]);

    let mut env = TestEnv::new();
    env.set_env("HOME", &live.path().display().to_string());
    env.remove_env(instrukt_core::fsx::FENCE_VARIABLE);

    // Log directory pointing into `$HOME/.instrukt` is stopped by the automatic dev fence.
    let logs = env.path("logs-to-live");
    std::os::unix::fs::symlink(live.path().join(".instrukt"), &logs).unwrap();
    env.set_env("INSTRUKT_LOG_DIR", &logs.display().to_string());
    let output = env
        .instrukt(env.home())
        .args(["config", "init", "--global"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(i32::from(FENCE_EXIT)));
    insta::assert_snapshot!(first_line(&output.stderr, &env, &live), @"instrukt: write refused at the fence: [TEST]/logs-to-live resolves to [LIVE]/.instrukt, under [LIVE]/.instrukt which development builds keep off limits");

    // Log directory pointing to `$HOME/.local/bin/instrukt` is stopped by the automatic dev fence.
    let bin_logs = env.path("logs-to-bin");
    std::os::unix::fs::symlink(&installed_bin, &bin_logs).unwrap();
    env.set_env("INSTRUKT_LOG_DIR", &bin_logs.display().to_string());
    let output = env
        .instrukt(env.home())
        .args(["config", "init", "--global"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(i32::from(FENCE_EXIT)));
    insta::assert_snapshot!(first_line(&output.stderr, &env, &live), @"instrukt: write refused at the fence: [TEST]/logs-to-bin resolves to [LIVE]/.local/bin/instrukt, under [LIVE]/.local/bin/instrukt which development builds keep off limits");

    assert!(untouched.changed().is_empty(), "{:?}", untouched.changed());
}

/// The first line of `stderr`, with the test's directory and the live
/// stand-in shown as placeholders.
fn first_line(stderr: &[u8], env: &TestEnv, live: &Live) -> String {
    String::from_utf8_lossy(stderr)
        .lines()
        .next()
        .unwrap_or_default()
        .replace(&live.path().display().to_string(), "[LIVE]")
        .replace(
            env.path("").to_str().unwrap().trim_end_matches('/'),
            "[TEST]",
        )
}

/// Every file under `roots`, with its content.
fn published_files(roots: &[std::path::PathBuf]) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    roots
        .iter()
        .flat_map(|root| walkdir::WalkDir::new(root).follow_links(true))
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            (
                entry.path().to_path_buf(),
                std::fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn teardown_waits_for_detached_process_with_fixture_only_in_env() {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let env = TestEnv::new();
    let root = env.path("");
    let mut child = Command::new(common::tool_executable("python3"))
        .env_clear()
        .env("INSTRUKT_HOME", env.instrukt_home())
        .current_dir("/")
        .args([
            "-c",
            "import os, pathlib, time; time.sleep(0.35); \
             p = pathlib.Path(os.environ['INSTRUKT_HOME']) / 'state' / 'late-env-write'; \
             p.parent.mkdir(parents=True, exist_ok=True); \
             p.write_text('done')",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let reaper = std::thread::spawn(move || child.wait().unwrap());

    let started = Instant::now();
    drop(env);
    let elapsed = started.elapsed();

    let status = reaper.join().unwrap();
    assert!(status.success(), "detached env helper failed: {status}");
    assert!(
        elapsed >= Duration::from_millis(250),
        "teardown returned before env-only detached child exited ({elapsed:?})"
    );
    assert!(
        !root.exists(),
        "fixture directory {} remained after teardown",
        root.display()
    );
}

#[test]
fn teardown_waits_for_detached_process_with_fixture_only_in_cwd() {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let env = TestEnv::new();
    let root = env.path("");
    let mut child = Command::new(common::tool_executable("sh"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir(env.home())
        .args([
            "-c",
            "sleep 0.35 && mkdir -p .instrukt/state && : > .instrukt/state/late-cwd-write",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let reaper = std::thread::spawn(move || child.wait().unwrap());

    let started = Instant::now();
    drop(env);
    let elapsed = started.elapsed();

    let status = reaper.join().unwrap();
    assert!(status.success(), "detached cwd helper failed: {status}");
    assert!(
        elapsed >= Duration::from_millis(250),
        "teardown returned before cwd-only detached child exited ({elapsed:?})"
    );
    assert!(
        !root.exists(),
        "fixture directory {} remained after teardown",
        root.display()
    );
}

#[test]
fn teardown_fails_visibly_when_process_outlives_bound() {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    let mut env = TestEnv::new();
    env.set_settle_timeout(Duration::from_secs(1));
    let root = env.path("");
    let mut command = Command::new(common::tool_executable("python3"));
    command
        .env_clear()
        .env("INSTRUKT_HOME", env.instrukt_home())
        .current_dir("/")
        .args(["-c", "import time; time.sleep(60)"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let child = crate::fixtures::conversing::Running::spawn(&mut command);

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        drop(env);
    }));
    drop(child);
    if root.exists() {
        let _ = std::fs::remove_dir_all(&root);
    }

    let payload = outcome.expect_err("teardown must fail visibly when a fixture process lingers");
    let message = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("<non-string panic>");
    assert!(
        message.contains("fixture still busy"),
        "expected busy-fixture panic message, got: {message}"
    );
    assert!(
        message.contains("pid "),
        "expected lingering pid in panic message, got: {message}"
    );
}

#[test]
fn teardown_after_tick_leaves_no_fixture_directory_behind() {
    use std::time::Duration;

    let env = TestEnv::new();
    let root = env.path("");
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: true}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let repo = documented::project(
        &env,
        "demo",
        &[(
            "docs/project/concept/note.md",
            documented::snippet("concept", "Note", "A note.", "", &[], "Body.\n"),
        )],
    );
    documented::sync(&env, &repo);

    // `tick` spawns detached `history maintain` and `tick --activity-capture`
    // workers without the fixture path in their argv; teardown must settle them
    // before removing the temporary home so none recreates `home/`.
    env.run(env.home(), ["tick"]).success();
    drop(env);
    assert!(
        !root.exists(),
        "fixture directory {} remained immediately after teardown",
        root.display()
    );
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !root.exists(),
        "fixture directory {} was recreated after teardown",
        root.display()
    );
}
