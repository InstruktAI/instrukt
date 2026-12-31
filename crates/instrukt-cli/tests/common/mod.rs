//! The test harness for instrukt's command-line tests.
//!
//! Every test runs the real `instrukt` binary against temporary application roots
//! and real git repositories inside a temporary directory
//! (`docs/project/policy/testing.md`). [`TestEnv`] owns that directory:
//!
//! - subprocesses (instrukt and git) run with a cleared environment: `PATH`,
//!   the inherited `HOME`, explicit native roots, an isolated git configuration and whatever the
//!   test sets with [`TestEnv::set_env`] — no live session variable leaks in;
//! - `INSTRUKT_LOG_DIR` selects a per-test log directory independently of the
//!   fixture directory; it is created by the logger, never by setup;
//! - every subprocess carries the write fence
//!   (`instrukt_core::fsx::FENCE_VARIABLE`) over the live user's home — the
//!   whole home when the inherited temporary directory lies outside it,
//!   otherwise the locations instrukt is known to write there, each around
//!   the way down to that directory (`live_fence`): an
//!   instrukt process whose own file operation would land there, directly or
//!   through a symbolic link, refuses it before it happens and records the
//!   refusal in a record this test owns and names in the fence; on drop the
//!   test fails when a refusal was recorded, or when the record cannot be
//!   read. What other processes on the computer do to the live home is not
//!   the test's concern and is not looked at. The fence is not a sandbox:
//!   the programs instrukt starts and the test's own fixtures stay inside the
//!   fixture directory by construction.
//!
//! [`github::FakeGitHub`] (or [`TestEnv::with_fake_github`]) stands in for
//! GitHub's API at the network line for the work, workflow and runner
//! tests.
#![allow(
    dead_code,
    reason = "each test crate uses the part of the harness it needs"
)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test harness: a failed setup step fails the test"
)]

pub use instrukt_test_support::wait::DEFAULT_INTERVAL as DEFAULT_WAIT_INTERVAL;

pub fn wait_until(what: &str, bound: std::time::Duration, condition: impl FnMut() -> bool) {
    instrukt_test_support::wait::wait_until(what, bound, condition)
        .unwrap_or_else(|error| panic!("{error}"));
}

pub fn wait_until_with_context(
    what: &str,
    bound: std::time::Duration,
    interval: std::time::Duration,
    condition: impl FnMut() -> bool,
    on_timeout: impl Fn() -> String,
) {
    instrukt_test_support::wait::wait_until_with_context(
        what, bound, interval, condition, on_timeout,
    )
    .unwrap_or_else(|error| panic!("{error}"));
}

pub mod clock;
pub mod github;
pub mod nats;
pub mod nats_proxy;
pub mod stt_timings;
pub mod t3_readiness;

/// What a `docs get` reading delivers, without the lines the command opens
/// it with: for a test of another feature that reads its result this way.
pub fn delivered(reading: &str) -> &str {
    reading.split_once("\n\n").unwrap().1
}

/// The text of the one document a reading delivers, without its metadata.
pub fn delivered_text(reading: &str) -> &str {
    let document = delivered(reading).strip_prefix("---\n").unwrap();
    document.split_once("\n---\n").unwrap().1
}

/// `text` with every published commit a source line names
/// (`published commit <sha>`) shown as `[SHA]`: commits made in a test
/// differ from run to run.
pub fn mask_published_commits(text: &str) -> String {
    const MARK: &str = "published commit ";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        let after = at + MARK.len();
        out.push_str(&rest[..after]);
        let hex = rest[after..]
            .bytes()
            .take_while(u8::is_ascii_hexdigit)
            .count();
        if hex == 40 {
            out.push_str("[SHA]");
            rest = &rest[after + hex..];
        } else {
            rest = &rest[after..];
        }
    }
    out.push_str(rest);
    out
}

/// Select the procedure component regardless of the standing home or subject.
pub fn standing_procedure(key: &str, procedure: &str) -> bool {
    key.split_once('@').is_some_and(|(issued, _)| {
        issued
            == format!(
                "instrukt:standing:{}",
                instrukt_runner::keyed::encode(procedure)
            )
    })
}

pub fn stdout(assert: &Assert) -> String {
    std::str::from_utf8(&assert.get_output().stdout)
        .unwrap()
        .to_owned()
}

/// Parse one logfmt operator log line (`run.log`) into key/value fields,
/// decoding quoted values and backslash escapes.
pub fn parse_logfmt_fields(line: &str) -> std::collections::BTreeMap<String, String> {
    let mut fields = std::collections::BTreeMap::new();
    let mut rest = line.trim();
    while !rest.is_empty() {
        rest = rest.trim_start();
        let Some((key, after_eq)) = rest.split_once('=') else {
            break;
        };
        let key_token = key.rsplit_once(char::is_whitespace).map_or(key, |(_, k)| k);
        if let Some(quoted) = after_eq.strip_prefix('"') {
            let mut value = String::new();
            let mut chars = quoted.chars();
            let mut consumed = 0usize;
            while let Some(ch) = chars.next() {
                consumed += ch.len_utf8();
                if ch == '\\'
                    && let Some(escaped) = chars.next()
                {
                    consumed += escaped.len_utf8();
                    value.push(escaped);
                    continue;
                }
                if ch == '"' {
                    break;
                }
                value.push(ch);
            }
            fields.insert(key_token.to_owned(), value);
            rest = &quoted[consumed..];
        } else {
            let end = after_eq.find(char::is_whitespace).unwrap_or(after_eq.len());
            fields.insert(key_token.to_owned(), after_eq[..end].to_owned());
            rest = &after_eq[end..];
        }
    }
    fields
}

pub fn stderr(assert: &Assert) -> String {
    std::str::from_utf8(&assert.get_output().stderr)
        .unwrap()
        .to_owned()
}

pub fn lossy_stdout(assert: &Assert) -> String {
    String::from_utf8_lossy(&assert.get_output().stdout).into_owned()
}

pub fn lossy_stderr(assert: &Assert) -> String {
    String::from_utf8_lossy(&assert.get_output().stderr).into_owned()
}

pub struct Run {
    pub out: String,
    pub err: String,
    pub success: bool,
}

impl TestEnv {
    pub fn capture<I, S>(&self, cwd: &Path, args: I) -> Run
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let output = self.instrukt(cwd).args(args).output().unwrap();
        Run {
            out: String::from_utf8(output.stdout).unwrap(),
            err: String::from_utf8(output.stderr).unwrap(),
            success: output.status.success(),
        }
    }

    pub fn normalized_text(&self, text: &str) -> String {
        text.replace(self.base().to_string_lossy().trim_end_matches('/'), "[TMP]")
    }

    pub fn normalized_bytes(&self, bytes: &[u8]) -> String {
        self.normalized_text(&String::from_utf8_lossy(bytes))
    }

    pub fn normalized_stdout(&self, assert: &Assert) -> String {
        self.normalized_bytes(&assert.get_output().stdout)
    }

    pub fn normalized_stderr(&self, assert: &Assert) -> String {
        self.normalized_bytes(&assert.get_output().stderr)
    }
}

/// The repository root of the published position `domain` addresses:
/// `docs/system` for `system`, `docs/domain/<domain>` for any other.
pub fn position_dir(domain: &str) -> String {
    if domain == "system" {
        "docs/system".to_owned()
    } else {
        format!("docs/domain/{domain}")
    }
}

use anyhow::{Context as _, Result as ProbeResult};
use instrukt_core::repository::{Hook, HookRunRecord, SyncOutcome};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::{Duration, Instant, SystemTime};

use assert_cmd::Command;
use assert_cmd::assert::Assert;
use tempfile::TempDir;

/// The git identity every test's git configuration carries.
const DEVELOPER_NAME: &str = "Test Developer";
const DEVELOPER_EMAIL: &str = "developer@example.test";

/// A temporary machine: a user home, a place for repositories, and the
/// environment every subprocess of the test runs with.
pub struct TestEnv {
    _snapshot_settings: insta::internals::SettingsBindDropGuard,
    home: PathBuf,
    vars: BTreeMap<String, String>,
    nats: std::sync::Mutex<Option<nats::NatsServer>>,
    readiness: std::sync::Mutex<Option<t3_readiness::Server>>,
    /// The processes that ran before the fixture directory had a name.
    #[cfg(target_os = "macos")]
    older: std::collections::BTreeSet<Process>,
    /// Last, so any servers above are stopped before the directory they write
    /// into is removed; taken explicitly in [`Drop`] so removal errors surface.
    root: Option<TempDir>,
}

/// What a test inherits from the session that runs it: the live home its
/// children run with and the fence protects, the temporary directory its
/// fixture is created in and the fence is computed around, and the `TMPDIR`
/// value its children are given, verbatim, when there is one.
struct Session {
    home: String,
    temp_dir: PathBuf,
    tmpdir: Option<String>,
}

impl TestEnv {
    /// A test machine in the session that runs the test: children get the
    /// inherited `HOME`, and `TMPDIR` only when the host sets it, as set.
    pub fn new() -> Self {
        Self::in_session(
            &Session {
                home: std::env::var("HOME").unwrap(),
                temp_dir: std::env::temp_dir(),
                tmpdir: std::env::var("TMPDIR").ok(),
            },
            Vec::new(),
        )
    }

    /// A test machine in a session that inherited `home` and `temp_dir`,
    /// for a fence self-test that models one: the fixture is created in
    /// `temp_dir`, children get `home` as their `HOME` and `temp_dir` as
    /// their `TMPDIR`, and the fence covers `home` computed around
    /// `temp_dir` — and also the live home of the session running the test,
    /// so no child runs unfenced against it.
    pub fn in_stand_in_session(home: &Path, temp_dir: &Path) -> Self {
        let real = live_fence(
            Path::new(&std::env::var("HOME").unwrap()),
            &std::env::temp_dir(),
        );
        Self::in_session(
            &Session {
                home: home.display().to_string(),
                temp_dir: temp_dir.to_path_buf(),
                tmpdir: Some(temp_dir.display().to_string()),
            },
            real,
        )
    }

    /// The test machine of `session`; `also_fenced` is appended to the
    /// session's own live fence.
    fn in_session(session: &Session, also_fenced: Vec<PathBuf>) -> Self {
        #[cfg(target_os = "macos")]
        let older = processes().unwrap();
        let root = tempfile::Builder::new()
            .prefix("instrukt-test-")
            .tempdir_in(&session.temp_dir)
            .unwrap();
        // Canonical path: macOS's /var → /private/var would otherwise make
        // paths the binary reports differ from the ones the test built.
        let base = root.path().canonicalize().unwrap();
        let home = base.join("home");
        let tmp = base.join("tmp");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&tmp).unwrap();
        // Disable automatic background git maintenance/gc so commits and pushes
        // in ephemeral test repos never spawn a detached `git maintenance run
        // --auto` that races with repository snapshots
        // (`.git/objects/maintenance.lock`) or fixture teardown.
        std::fs::write(
            home.join(".gitconfig"),
            format!(
                "[user]\n\tname = {DEVELOPER_NAME}\n\temail = {DEVELOPER_EMAIL}\n\
                 [init]\n\tdefaultBranch = main\n[commit]\n\tgpgsign = false\n\
                 [tag]\n\tgpgsign = false\n\
                 [maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n"
            ),
        )
        .unwrap();
        // Every isolated test shadows the live runtime, including tests that
        // only request model provenance for an otherwise unknown caller.
        let runtime_bin = base.join("runtime-bin");
        std::fs::create_dir_all(&runtime_bin).unwrap();
        let t3 = runtime_bin.join("t3");
        std::fs::write(
            &t3,
            "#!/bin/sh\necho 'test runtime is not configured' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&t3, std::fs::Permissions::from_mode(0o755)).unwrap();
        let tools = base.join("system-tools");
        std::fs::create_dir_all(&tools).unwrap();
        for tool in [
            "git", "sh", "bash", "env", "python3", "cat", "rm", "mkdir", "mktemp", "dirname", "ps",
            "tr", "touch", "kill", "chmod", "cp", "mv", "ln", "uname", "head", "wc", "readlink",
            "sed", "tar", "gzip", "find", "sort", "grep", "id", "awk", "shasum",
        ] {
            std::os::unix::fs::symlink(tool_executable(tool), tools.join(tool)).unwrap();
        }
        let mut vars = BTreeMap::new();
        vars.insert(
            "PATH".into(),
            format!("{}:{}", base.join("runtime-bin").display(), tools.display()),
        );
        vars.insert("HOME".into(), session.home.clone());
        for (key, relative) in [
            ("INSTRUKT_HOME", ".instrukt"),
            ("T3CODE_HOME", ".t3"),
            ("CODEX_HOME", ".codex"),
            ("CLAUDE_CONFIG_DIR", ".claude"),
            ("OPENCODE_CONFIG_DIR", ".config/opencode"),
            ("FX_HOME", ".fx"),
            ("KIRO_HOME", ".kiro"),
            ("PI_CODING_AGENT_DIR", ".pi/agent"),
            ("SYSTEMD_UNIT_PATH", ".config/systemd/user"),
            ("INSTRUKT_LAUNCH_AGENTS_DIR", "Library/LaunchAgents"),
            ("INSTRUKT_CRONTAB_FILE", ".instrukt-crontab"),
        ] {
            vars.insert(key.into(), home.join(relative).display().to_string());
        }
        vars.insert(
            "INSTRUKT_LOG_DIR".into(),
            base.join("logs").display().to_string(),
        );

        if let Some(tmpdir) = &session.tmpdir {
            vars.insert("TMPDIR".into(), tmpdir.clone());
        }
        for key in ["XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"] {
            if let Ok(value) = std::env::var(key) {
                vars.insert(key.into(), value);
            }
        }
        vars.insert(
            "GIT_CONFIG_GLOBAL".into(),
            home.join(".gitconfig").display().to_string(),
        );
        vars.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
        vars.insert("LANG".into(), "C.UTF-8".into());
        // The record lives in the test's own directory, where no command's
        // settings point; the fence names it, and instrukt only appends to it.
        let record = base.join("fence");
        std::fs::create_dir_all(&record).unwrap();
        std::fs::write(record.join(instrukt_core::fsx::FENCE_RECORD), "").unwrap();
        let mut fence = live_fence(Path::new(&session.home), &session.temp_dir);
        fence.extend(also_fenced);
        fence.push(PathBuf::from(format!(
            "{}{}",
            instrukt_core::fsx::FENCE_RECORD_ENTRY,
            record.display()
        )));
        vars.insert(
            instrukt_core::fsx::FENCE_VARIABLE.into(),
            std::env::join_paths(fence).unwrap().into_string().unwrap(),
        );
        let mut snapshots = insta::Settings::clone_current();
        snapshots.add_filter(
            r"(ai\.instrukt\.[a-zA-Z0-9_-]+)\.[0-9a-f]{8}\b",
            "$1.[HOME]",
        );
        snapshots.add_filter(r"(instrukt-[a-zA-Z0-9_-]+)-[0-9a-f]{8}(\b)", "$1-[HOME]$2");
        // A reading's size follows the length of this run's temporary paths.
        snapshots.add_filter(
            r"# This text is [\d,]+ characters",
            "# This text is [SIZE] characters",
        );
        let inherited = session
            .home
            .chars()
            .map(|c| {
                if ".+*?()|[]{}^$\\".contains(c) {
                    format!("\\{c}")
                } else {
                    c.to_string()
                }
            })
            .collect::<String>();
        snapshots.add_filter(&inherited, "[INHERITED HOME]");
        let snapshot_settings = snapshots.bind_to_scope();
        Self {
            root: Some(root),
            _snapshot_settings: snapshot_settings,
            home,
            vars,
            nats: std::sync::Mutex::new(None),
            readiness: std::sync::Mutex::new(None),
            #[cfg(target_os = "macos")]
            older,
        }
    }

    pub fn readiness_server(&self) {
        let mut server = self.readiness.lock().unwrap();
        server.get_or_insert_with(|| t3_readiness::Server::new(self));
    }

    /// Stops T3's endpoint: its descriptor stays and names a port no one
    /// listens on, so T3 cannot be asked until it starts again.
    pub fn stop_readiness_server(&self) {
        drop(self.readiness.lock().unwrap().take());
    }

    /// The global layer's `nats` declaration of this environment's own NATS
    /// server, started on first use, as the messaging endpoint of both scopes.
    pub fn nats_declaration(&self) -> String {
        let mut server = self.nats.lock().unwrap();
        server
            .get_or_insert_with(nats::NatsServer::new)
            .declaration(self, None)
    }

    /// The readers of the activation consumer on this environment's NATS
    /// server: its local and cluster stream readers, when prepared.
    pub fn nats_readers(&self) -> (Option<nats::Reader>, Option<nats::Reader>) {
        let machine = std::fs::read_to_string(self.instrukt_home().join("state/machine-id"))
            .unwrap_or_default();
        let name = format!("procedure-activation-{}", machine.trim());
        let server = self.nats.lock().unwrap();
        let server = server
            .as_ref()
            .expect("this environment's NATS server is declared");
        (
            server.reader("INSTRUKT_LOCAL", &name),
            server.reader("INSTRUKT_EVENTS", &name),
        )
    }

    /// The messages the cluster event stream on this environment's NATS
    /// server holds.
    pub fn nats_cluster_events(&self) -> usize {
        let server = self.nats.lock().unwrap();
        server
            .as_ref()
            .expect("this environment's NATS server is declared")
            .messages("INSTRUKT_EVENTS")
            .len()
    }

    /// The temporary fixture directory; subprocess HOME stays inherited.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The configured app log directory, including a case-specific override.
    pub fn log_dir(&self) -> PathBuf {
        PathBuf::from(self.injected("INSTRUKT_LOG_DIR").unwrap())
    }

    /// The explicitly selected Instrukt root of this fixture.
    pub fn instrukt_home(&self) -> PathBuf {
        PathBuf::from(
            self.vars
                .get("INSTRUKT_HOME")
                .expect("fixture selects an Instrukt root"),
        )
    }

    /// Where the last run of `hook` in the repository at `repo` is recorded:
    /// `state/hook-runs/<key>/<hook>.yaml`, the key computed as the product
    /// computes it from the repository's git common directory.
    pub fn hook_record_path(&self, repo: &Path, hook: instrukt_core::repository::Hook) -> PathBuf {
        let common = self.git(
            repo,
            ["rev-parse", "--path-format=absolute", "--git-common-dir"],
        );
        let common = PathBuf::from(common.trim()).canonicalize().unwrap();
        self.instrukt_home()
            .join("state/hook-runs")
            .join(instrukt_core::repository::repository_key(&common))
            .join(format!("{}.yaml", hook.name()))
    }

    /// The last run of `hook` in the repository at `repo` once its detached
    /// sync has ended: waits, failing the test after a bound.
    pub fn finished_hook_run(
        &self,
        repo: &Path,
        hook: instrukt_core::repository::Hook,
    ) -> instrukt_core::repository::HookRunRecord {
        let path = self.hook_record_path(repo, hook);
        let mut finished = None;
        wait_until(
            &format!("{hook} sync in {}", repo.display()),
            std::time::Duration::from_secs(60),
            || {
                finished = hook_record(&path)
                    .unwrap()
                    .filter(|record| !sync_running(record));
                finished.is_some()
            },
        );
        finished.unwrap()
    }

    /// A path inside the test's directory, outside `HOME`.
    pub fn service_name(&self, name: &str) -> String {
        use sha2::{Digest, Sha256};
        let root = self.instrukt_home();
        let root = root.canonicalize().unwrap_or(root);
        let digest = hex::encode(Sha256::digest(root.as_os_str().as_encoded_bytes()));
        let (stem, extension) = name.rsplit_once('.').unwrap();
        let separator = if name.starts_with("ai.") { "." } else { "-" };
        format!("{stem}{separator}{}.{extension}", &digest[..8])
    }

    pub fn environment(&self) -> &BTreeMap<String, String> {
        &self.vars
    }

    pub fn injected(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.base().join(relative)
    }

    /// Routes git's `https://<host of api_url>/` to the test's own
    /// `remotes/` folder, in the test's own git configuration, so a
    /// repository the fake GitHub creates there is reached as GitHub's.
    /// Returns that folder.
    pub fn route_github_remotes(&self, api_url: &str) -> PathBuf {
        let remotes = self.path("remotes");
        std::fs::create_dir_all(&remotes).unwrap();
        let host = instrukt_core::github::api_host(api_url);
        let config = self.home.join(".gitconfig");
        let key = format!("url.file://{}/.insteadOf", remotes.display());
        let value = format!("https://{host}/");
        instrukt_test_support::repo::git(
            &self.home,
            [
                OsStr::new("config"),
                OsStr::new("--file"),
                config.as_os_str(),
                OsStr::new("--add"),
                OsStr::new(&key),
                OsStr::new(&value),
            ],
        )
        .unwrap();
        remotes
    }

    /// Adds `location` to the write fence every later instrukt process
    /// carries.
    pub fn fence(&mut self, location: &Path) -> &mut Self {
        let current = self
            .vars
            .get(instrukt_core::fsx::FENCE_VARIABLE)
            .cloned()
            .unwrap_or_default();
        let mut fenced: Vec<PathBuf> = std::env::split_paths(&current).collect();
        fenced.push(location.to_path_buf());
        let joined = std::env::join_paths(fenced).unwrap().into_string().unwrap();
        self.vars
            .insert(instrukt_core::fsx::FENCE_VARIABLE.into(), joined);
        self
    }

    /// The writes instrukt processes of this test refused at the fence, one
    /// line each; taking them empties the record. A record that cannot be
    /// read fails the test: it is never taken for no refusal.
    pub fn refusals(&self) -> Vec<String> {
        let record = self.path("fence").join(instrukt_core::fsx::FENCE_RECORD);
        let text = std::fs::read_to_string(&record).unwrap_or_else(|error| {
            panic!(
                "the write fence's record {} cannot be read: {error}",
                record.display()
            )
        });
        std::fs::write(&record, "").unwrap();
        text.lines().map(str::to_owned).collect()
    }

    /// Sets an environment variable for every later subprocess, e.g. a
    /// runtime's session variable.
    pub fn set_env(&mut self, key: &str, value: &str) -> &mut Self {
        let value = if key == "PATH" {
            format!("{}:{value}", self.path("runtime-bin").display())
        } else if key == "T3CODE_THREAD_ID" {
            std::fs::read_to_string(self.path(&format!("t3-state/{value}.alias")))
                .unwrap_or_else(|_| value.to_owned())
        } else {
            value.to_owned()
        };
        self.vars.insert(key.to_owned(), value);
        self
    }

    pub fn remove_env(&mut self, key: &str) -> &mut Self {
        self.vars.remove(key);
        self
    }

    /// A new git repository at `<test dir>/<name>` on branch `main`, with
    /// no commits. A developer's repository on this computer is a project T3
    /// holds, so the fixture places its runtime project too.
    pub fn git_repo(&self, name: &str) -> Repo {
        let path = self.base().join(name);
        std::fs::create_dir_all(&path).unwrap();
        let repo = Repo {
            path,
            vars: self.vars.clone(),
        };
        repo.git(["init", "--quiet", "--initial-branch=main"]);
        self.place_runtime_project(&repo.path);
        repo
    }

    /// Places a live T3 project rooted exactly at `checkout`, as T3 holds
    /// one for a folder a person added.
    pub fn place_runtime_project(&self, checkout: &Path) {
        t3_readiness::place_project(
            &self.base(),
            checkout,
            &t3_readiness::default_project_id(checkout),
        );
    }

    /// Places the runtime project of company home `name`, as `instrukt
    /// install` leaves it for an onboarded company.
    pub fn place_company_project(&self, name: &str) {
        let home = instrukt_core::home::Home::at_user_home(self.home().into());
        let company = home.company_dir(&instrukt_core::ids::ProjectSlug::parse(name).unwrap());
        std::fs::create_dir_all(&company).unwrap();
        self.place_runtime_project(&company);
    }

    pub fn place_platform_project(&self) {
        let home = instrukt_core::home::Home::at_user_home(self.home().into());
        let platform = home.platform_dir();
        std::fs::create_dir_all(&platform).unwrap();
        std::fs::set_permissions(&platform, std::fs::Permissions::from_mode(0o700)).unwrap();
        self.place_runtime_project(&platform);
    }

    /// Removes the T3 project rooted exactly at `checkout`, as `t3 project
    /// remove` leaves it: deleted.
    pub fn withdraw_runtime_project(&self, checkout: &Path) {
        t3_readiness::withdraw_project(&self.base(), checkout);
    }

    /// A new bare repository at `<test dir>/<name>.git`, to push to and
    /// clone from.
    pub fn bare_remote(&self, name: &str) -> PathBuf {
        let path = self.base().join(format!("{name}.git"));
        std::fs::create_dir_all(&path).unwrap();
        run_git(
            &self.vars,
            &path,
            ["init", "--quiet", "--bare", "--initial-branch=main"],
        );
        path
    }

    /// Clones `remote` into `<test dir>/<name>`.
    pub fn clone_repo(&self, remote: &Path, name: &str) -> Repo {
        let path = self.base().join(name);
        run_git(
            &self.vars,
            &self.base(),
            [
                OsStr::new("clone"),
                OsStr::new("--quiet"),
                remote.as_os_str(),
                path.as_os_str(),
            ],
        );
        self.place_runtime_project(&path);
        Repo {
            path,
            vars: self.vars.clone(),
        }
    }

    pub fn command(&self, program: &Path, cwd: &Path) -> StdCommand {
        let mut command = StdCommand::new(program);
        command.env_clear().envs(&self.vars).current_dir(cwd);
        command
    }

    /// Run a command copied from an instrukt diagnostic using the test binary.
    pub fn recovery_shell(&self, cwd: &Path, command: &str) -> StdCommand {
        let binary = self.path("runtime-bin/instrukt");
        if !binary.exists() {
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_instrukt"), binary).unwrap();
        }
        let mut shell = self.command(&tool_executable("sh"), cwd);
        shell.args(["-c", command]);
        shell
    }

    /// The built `instrukt` binary, ready to run in `cwd` with this test's
    /// environment.
    pub fn instrukt(&self, cwd: &Path) -> Command {
        github::sync_auth_clock(self.home(), self.injected("INSTRUKT_NOW"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_instrukt"));
        cmd.env_clear().envs(&self.vars).current_dir(cwd);
        cmd
    }

    /// The built `instrukt` binary as a plain process, for a test that
    /// runs it in the background and stops it part-way.
    pub fn instrukt_process(&self, cwd: &Path) -> StdCommand {
        github::sync_auth_clock(self.home(), self.injected("INSTRUKT_NOW"));
        let mut cmd = StdCommand::new(env!("CARGO_BIN_EXE_instrukt"));
        cmd.env_clear().envs(&self.vars).current_dir(cwd);
        cmd
    }

    /// `git` ready to run in `dir` with this test's environment, for a test
    /// that bounds how long git may take (`.timeout(…)`).
    pub fn git_command(&self, dir: &Path) -> Command {
        let mut cmd = Command::new(tool_executable("git"));
        cmd.env_clear().envs(&self.vars).current_dir(dir);
        cmd
    }

    /// `instrukt install`, the upgrade boundary, limited to a scope whose
    /// infrastructure no test home demands, so it converges nothing else.
    pub fn upgrade(&self) -> Assert {
        self.run(self.home(), ["install", "--module", "conversations"])
    }

    /// Runs `instrukt <args>` in `cwd` and returns the assertion handle.
    pub fn run<I, S>(&self, cwd: &Path, args: I) -> Assert
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<std::ffi::OsString> = args
            .into_iter()
            .map(|arg| arg.as_ref().to_os_string())
            .collect();
        let mut guard = if args.first().is_some_and(|first| first == "install") {
            stt_timings::time_install(&args)
        } else {
            None
        };
        let assert = self.instrukt(cwd).args(&args).assert();
        if let Some(guard) = guard.as_mut() {
            guard.set_status(assert.get_output().status);
        }
        assert
    }

    /// Runs `git <args>` in `dir` with this test's environment; returns
    /// trimmed stdout and fails the test on a non-zero exit.
    pub fn git<I, S>(&self, dir: &Path, args: I) -> String
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_git(&self.vars, dir, args)
    }

    fn base(&self) -> PathBuf {
        self.home.parent().unwrap().to_path_buf()
    }
}

impl Default for TestEnv {
    fn default() -> Self {
        Self::new()
    }
}

fn hook_record(path: &Path) -> ProbeResult<Option<HookRunRecord>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_yaml_ng::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("decode hook record {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read hook record {}", path.display())),
    }
}

fn sync_running(record: &HookRunRecord) -> bool {
    record.sync == Some(SyncOutcome::Running)
}

#[derive(Clone, Copy)]
enum ProcessMatch {
    Cwd,
    Argv,
    Environ,
    ArgvOrEnviron,
}

impl std::fmt::Display for ProcessMatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cwd => f.write_str("cwd"),
            Self::Argv => f.write_str("argv"),
            Self::Environ => f.write_str("environ"),
            Self::ArgvOrEnviron => f.write_str("argv/env"),
        }
    }
}

/// Reason a fixture is still busy during teardown; carries only structured
/// identifiers and categories so timeout diagnostics never emit commands,
/// environment values, process names, or absolute fixture paths.
#[derive(Clone, Copy)]
enum BusyReason {
    Deadline,
    HookSync(Hook),
    Process { pid: u32, kind: ProcessMatch },
}

impl std::fmt::Display for BusyReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Deadline => f.write_str("deadline elapsed before two quiet polls"),
            Self::HookSync(hook) => write!(f, "hook sync still running ({})", hook.name()),
            Self::Process { pid, kind } => write!(f, "pid {pid} ({kind})"),
        }
    }
}

fn hooks_busy(root: &Path, deadline: Instant) -> ProbeResult<Option<BusyReason>> {
    for entry in walkdir::WalkDir::new(root)
        .follow_root_links(false)
        .min_depth(2)
        .max_depth(2)
    {
        if Instant::now() >= deadline {
            return Ok(Some(BusyReason::Deadline));
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(error)
                if error
                    .io_error()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("inspect hook runs {}", root.display()));
            }
        };
        let path = entry.path();
        if entry.file_type().is_file()
            && path.extension() == Some(OsStr::new("yaml"))
            && let Some(hook) = path
                .file_stem()
                .and_then(OsStr::to_str)
                .and_then(Hook::parse)
            && hook_record(path)?.as_ref().is_some_and(sync_running)
        {
            return Ok(Some(BusyReason::HookSync(hook)));
        }
    }
    Ok(None)
}

#[cfg(target_os = "linux")]
fn processes_busy(root: &Path, deadline: Instant) -> ProbeResult<Option<BusyReason>> {
    use std::os::unix::ffi::OsStrExt as _;
    let gone_or_private = |e: &std::io::Error| {
        matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
        ) || e.raw_os_error() == Some(nix::errno::Errno::ESRCH as i32)
    };
    let name_bytes = root
        .file_name()
        .context("fixture root has no name")?
        .as_bytes();
    let contains_name = |haystack: &[u8]| {
        !name_bytes.is_empty() && haystack.windows(name_bytes.len()).any(|w| w == name_bytes)
    };
    let this = std::process::id();
    for entry in std::fs::read_dir("/proc").context("enumerate processes")? {
        if Instant::now() >= deadline {
            return Ok(Some(BusyReason::Deadline));
        }
        let entry = entry.context("read process entry")?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == this {
            continue;
        }
        let dir = entry.path();
        match std::fs::read_link(dir.join("cwd")) {
            Ok(path) if path.starts_with(root) => {
                return Ok(Some(BusyReason::Process {
                    pid,
                    kind: ProcessMatch::Cwd,
                }));
            }
            Ok(_) => (),
            Err(e) if gone_or_private(&e) => (),
            Err(e) => return Err(e).with_context(|| format!("read cwd of {pid}")),
        }
        if Instant::now() >= deadline {
            return Ok(Some(BusyReason::Deadline));
        }
        let args = match std::fs::read(dir.join("cmdline")) {
            Ok(args) => args,
            Err(e) if gone_or_private(&e) => continue,
            Err(e) => return Err(e).with_context(|| format!("read arguments of {pid}")),
        };
        if contains_name(&args) {
            return Ok(Some(BusyReason::Process {
                pid,
                kind: ProcessMatch::Argv,
            }));
        }
        if Instant::now() >= deadline {
            return Ok(Some(BusyReason::Deadline));
        }
        let environ = match std::fs::read(dir.join("environ")) {
            Ok(environ) => environ,
            Err(e) if gone_or_private(&e) => continue,
            Err(e) => return Err(e).with_context(|| format!("read environment of {pid}")),
        };
        if contains_name(&environ) {
            return Ok(Some(BusyReason::Process {
                pid,
                kind: ProcessMatch::Environ,
            }));
        }
    }
    Ok(None)
}

/// A process by its id and, where the system tells it, its start time: an id
/// the system gives to another process later is another entry. The start time
/// of another user's process is not told, a setuid program's included.
#[cfg(target_os = "macos")]
type Process = (i32, Option<(u64, u64)>);

/// Every process on this computer.
#[cfg(target_os = "macos")]
fn processes() -> std::io::Result<std::collections::BTreeSet<Process>> {
    Ok(darwin_libproc::all_pids()?
        .into_iter()
        .map(|pid| {
            let started = darwin_libproc::task_all_info(pid)
                .ok()
                .map(|info| (info.pbsd.pbi_start_tvsec, info.pbsd.pbi_start_tvusec));
            (pid, started)
        })
        .collect())
}

#[cfg(target_os = "macos")]
fn processes_busy(
    root: &Path,
    older: &std::collections::BTreeSet<Process>,
    deadline: Instant,
) -> ProbeResult<Option<BusyReason>> {
    // Check working directories via darwin-libproc (covers SIP-protected system
    // binaries whose environment `ps -E` hides, as well as cleared-env helpers)
    // and check argv + environment via `ps -E` (covers processes whose cwd
    // lies outside the fixture or that reference the fixture only via env/argv).
    // A process gets both as its program starts, and the fixture's name is made
    // up when the fixture is, so `ps` is asked about the processes started since:
    // listing every process of the computer takes it most of a test's ending.
    let this = std::process::id();
    let uid = rustix::process::getuid().as_raw();
    let gone_or_private = |e: &std::io::Error| {
        matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
        ) || matches!(
            e.raw_os_error(),
            Some(code)
                if code == nix::errno::Errno::ESRCH as i32
                    || code == nix::errno::Errno::EPERM as i32
                    || code == 0
        )
    };
    let pids = darwin_libproc::uid_only_pids(uid).context("enumerate processes for current uid")?;
    for raw_pid in pids {
        if Instant::now() >= deadline {
            return Ok(Some(BusyReason::Deadline));
        }
        let Ok(pid) = u32::try_from(raw_pid) else {
            continue;
        };
        if pid == 0 || pid == this {
            continue;
        }
        match darwin_libproc::pid_cwd(raw_pid) {
            Ok(cwd) if cwd.starts_with(root) => {
                return Ok(Some(BusyReason::Process {
                    pid,
                    kind: ProcessMatch::Cwd,
                }));
            }
            Ok(_) => (),
            Err(error) if gone_or_private(&error) => (),
            Err(error) => return Err(error).with_context(|| format!("read cwd of pid {pid}")),
        }
    }
    let younger: Vec<String> = processes()
        .context("enumerate processes")?
        .difference(older)
        .filter(|(pid, _)| *pid != 0 && u32::try_from(*pid) != Ok(this))
        .map(|(pid, _)| pid.to_string())
        .collect();
    if younger.is_empty() {
        return Ok(None);
    }
    ps_processes_busy(root, deadline, this, &["-p", &younger.join(",")])
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn processes_busy(root: &Path, deadline: Instant) -> ProbeResult<Option<BusyReason>> {
    ps_processes_busy(root, deadline, std::process::id(), &["-ax"])
}

#[cfg(not(target_os = "linux"))]
fn ps_processes_busy(
    root: &Path,
    deadline: Instant,
    this: u32,
    which: &[&str],
) -> ProbeResult<Option<BusyReason>> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Ok(Some(BusyReason::Deadline));
    }
    // Clear `ps`'s own environment so it can never match its own process line.
    let output = Command::new(tool_executable("ps"))
        .env_clear()
        .args(["-wwE", "-o", "pid=,command="])
        .args(which)
        .timeout(remaining)
        .output();
    let table = match output {
        Ok(table) => table,
        Err(_) if Instant::now() >= deadline => return Ok(Some(BusyReason::Deadline)),
        Err(error) => {
            return Err(error).context("list process arguments and environment");
        }
    };
    if Instant::now() >= deadline {
        return Ok(Some(BusyReason::Deadline));
    }
    // Asked about processes that have all ended, `ps` fails and says nothing.
    let none_left = table.stdout.is_empty() && table.stderr.is_empty();
    anyhow::ensure!(
        table.status.success() || none_left && table.status.code() == Some(1),
        "ps failed with {}",
        table.status
    );
    let name = root
        .file_name()
        .context("fixture root has no name")?
        .to_string_lossy();
    let stdout = String::from_utf8_lossy(&table.stdout);
    for line in stdout.lines() {
        let trimmed = line.trim_start();
        let Some((pid_str, command)) = trimmed.split_once(char::is_whitespace) else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid == this {
            continue;
        }
        if command.contains(name.as_ref()) {
            return Ok(Some(BusyReason::Process {
                pid,
                kind: ProcessMatch::ArgvOrEnviron,
            }));
        }
    }
    Ok(None)
}

impl TestEnv {
    /// Confirm two quiet observations before checking the fence and releasing the root.
    fn settle_children(&self) -> ProbeResult<()> {
        let root = self.base();
        let hooks = self.instrukt_home().join("state/hook-runs");
        let timeout = Duration::from_secs(30);
        let deadline = Instant::now() + timeout;
        let mut quiet = false;
        let mut last_busy: Option<BusyReason> = None;
        while Instant::now() < deadline {
            #[cfg(target_os = "macos")]
            let running = processes_busy(&root, &self.older, deadline)?;
            #[cfg(not(target_os = "macos"))]
            let running = processes_busy(&root, deadline)?;
            let busy = match running {
                Some(reason) => Some(reason),
                None => hooks_busy(&hooks, deadline)?,
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if let Some(reason) = busy
                    && !matches!(reason, BusyReason::Deadline)
                {
                    last_busy = Some(reason);
                }
                break;
            }
            if busy.is_none() && quiet {
                return Ok(());
            }
            quiet = busy.is_none();
            if let Some(reason) = busy {
                if !matches!(reason, BusyReason::Deadline) {
                    last_busy = Some(reason);
                }
                std::thread::sleep(Duration::from_millis(50).min(remaining));
            }
        }
        let reason = last_busy.unwrap_or(BusyReason::Deadline);
        anyhow::bail!("fixture still busy after {timeout:?} ({reason})");
    }
}

/// Formats a directory-removal `io::Error` without any wrapped filesystem path
/// (such as `tempfile::TempDir::close`'s `at path "..."` suffix).
fn format_removal_error(error: &std::io::Error) -> String {
    match error.raw_os_error() {
        Some(code) => std::io::Error::from_raw_os_error(code).to_string(),
        None => std::io::Error::from(error.kind()).to_string(),
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        // Stop servers owned by this fixture before settling children, because
        // Rust runs `Drop::drop` before dropping struct fields.
        drop(
            self.readiness
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
        );
        drop(
            self.nats
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
        );

        let base = self.base();
        let settled = self.settle_children();
        if std::thread::panicking() {
            if let Err(error) = settled {
                eprintln!("fixture teardown failed: {error:#}");
            }
            if let Some(root) = self.root.take()
                && let Err(error) = root.close()
            {
                eprintln!(
                    "fixture directory could not be removed: {}",
                    format_removal_error(&error)
                );
            }
            return;
        }
        let refused = self.refusals();
        let removed = self.root.take().map(TempDir::close).transpose();
        if let Err(error) = settled {
            panic!("fixture teardown failed: {error:#}, refusals: {refused:#?}");
        }
        assert!(
            refused.is_empty(),
            "the test tried to write outside its fixture directory ({}): {refused:#?}",
            base.display()
        );
        if let Err(error) = removed {
            panic!(
                "fixture directory could not be removed: {}",
                format_removal_error(&error)
            );
        }
        assert!(
            !base.exists(),
            "fixture directory still exists after removal"
        );
    }
}

/// A git repository created by the harness.
pub struct Repo {
    path: PathBuf,
    vars: BTreeMap<String, String>,
}

impl Repo {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes `contents` to `relative`, creating parent directories.
    pub fn write(&self, relative: &str, contents: &str) -> &Self {
        let target = self.path.join(relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, contents).unwrap();
        self
    }

    pub fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.path.join(relative)).unwrap()
    }

    /// Stages everything and commits it; returns the new commit's SHA.
    pub fn commit(&self, message: &str) -> String {
        self.git(["add", "--all"]);
        self.git(["commit", "--quiet", "--allow-empty", "-m", message]);
        self.head()
    }

    pub fn head(&self) -> String {
        self.git(["rev-parse", "HEAD"])
    }

    /// Publishes `main` to the empty `remote` as `origin`, and leaves the
    /// repository as a clone of it is: knowing the remote's default branch.
    pub fn publish_to(&self, remote: &Path) {
        self.git([
            OsStr::new("remote"),
            OsStr::new("add"),
            OsStr::new("origin"),
            remote.as_os_str(),
        ]);
        self.git(["push", "--quiet", "-u", "origin", "main"]);
        self.git(["remote", "set-head", "origin", "main"]);
    }

    /// Runs `git <args>` in the repository; returns trimmed stdout.
    pub fn git<I, S>(&self, args: I) -> String
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_git(&self.vars, &self.path, args)
    }
}

fn run_git<I, S>(vars: &BTreeMap<String, String>, dir: &Path, args: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    let output = StdCommand::new(tool_executable("git"))
        .env_clear()
        .envs(vars)
        .args(&args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

/// The live user's locations every instrukt process of a test is fenced
/// from, computed around the test's temporary directory: the whole live
/// home when that directory lies outside it, and in every case the files and
/// trees instrukt is known to write there (through a symbolic link, these may
/// resolve outside the home).
///
/// A named location that contains the temporary directory, such as a T3
/// session's under `.t3`, is replaced by its entries off the way down to
/// that directory, at each level: the record the test owns and instrukt's
/// own temporary files lie there, and the fence would refuse them. Not
/// fenced then are the directories on that way themselves, names created in
/// them after the test starts, and entries that link onto the way or into
/// the temporary directory.
fn live_fence(home: &Path, temp_dir: &Path) -> Vec<PathBuf> {
    let scratch = temp_dir.canonicalize().unwrap_or_else(|error| {
        panic!(
            "the temporary directory {} cannot be resolved: {error}",
            temp_dir.display()
        )
    });
    let named: Vec<PathBuf> = [
        ".instrukt",
        ".t3",
        ".gitconfig",
        ".config/git",
        ".claude",
        ".codex",
        ".gemini",
        ".dsh",
        "Library/LaunchAgents",
        ".config/systemd",
    ]
    .iter()
    .map(|rel| home.join(rel))
    .collect();
    let mut fenced = Vec::new();
    let real = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    if !scratch.starts_with(&real) {
        fenced.push(home.to_path_buf());
    }
    for entry in named {
        // A location that does not exist cannot contain the temporary
        // directory; it stays fenced as written.
        match entry.canonicalize() {
            Ok(location) if scratch.starts_with(&location) => {
                fenced.extend(off_the_way(&location, &scratch));
            }
            _ => fenced.push(entry),
        }
    }
    fenced
}

/// The entries of each directory from `location` down to the parent of
/// `scratch` that lead neither onto that way nor into `scratch`, each by its
/// own path. A directory on the way that cannot be listed fails setup: the
/// location is never left unfenced. An entry that vanishes or links nowhere
/// stays fenced: another program changing live data never fails a test.
fn off_the_way(location: &Path, scratch: &Path) -> Vec<PathBuf> {
    let mut fenced = Vec::new();
    let mut dir = location.to_path_buf();
    for step in scratch.strip_prefix(location).unwrap().components() {
        let unlisted = |error: std::io::Error| -> ! {
            panic!(
                "the fenced directory {} cannot be listed: {error}",
                dir.display()
            )
        };
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap_or_else(|error| unlisted(error)) {
            let path = entry.unwrap_or_else(|error| unlisted(error)).path();
            let onto_the_way = path
                .canonicalize()
                .is_ok_and(|leads| scratch.starts_with(&leads) || leads.starts_with(scratch));
            if !onto_the_way {
                entries.push(path);
            }
        }
        entries.sort();
        fenced.extend(entries);
        dir.push(step);
    }
    fenced
}

/// What a snapshot compares for one path: the path itself (a symlink's own
/// identity and where it points) and, followed, what it resolves to.
/// `None` parts do not exist.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stat {
    link: Option<(u64, Option<SystemTime>, Option<PathBuf>)>,
    target: Option<(u64, Option<SystemTime>)>,
}

/// Whether `path` is one of the governed-activity store files (`state/activity.db*`
/// or `state/activity.lock`) under `instrukt_home`.
pub fn is_activity_store_path(instrukt_home: &Path, path: &Path) -> bool {
    let state = instrukt_home.join("state");
    [
        state.join("activity.db"),
        state.join("activity.db-wal"),
        state.join("activity.db-shm"),
        state.join("activity.db-journal"),
        state.join("activity.lock"),
    ]
    .iter()
    .any(|allowed| allowed == path)
}

/// A snapshot of files and directory trees of a test's own directory,
/// compared later to show a command left them as they were. Symlinks are
/// compared both as links and through their targets; any inspection
/// failure other than a missing path fails the test.
pub struct Snapshot {
    entries: BTreeMap<PathBuf, Stat>,
    trees: Vec<PathBuf>,
}

impl Snapshot {
    /// Snapshots the given files and directory trees.
    pub fn over(files: Vec<PathBuf>, trees: Vec<PathBuf>) -> Self {
        let mut snapshot = Self {
            entries: BTreeMap::new(),
            trees,
        };
        for file in files {
            let state = stat(&file);
            snapshot.entries.insert(file, state);
        }
        for (path, state) in snapshot.walk_trees() {
            snapshot.entries.insert(path, state);
        }
        snapshot
    }

    /// Paths that appeared, disappeared or changed since the snapshot.
    pub fn changed(&self) -> Vec<PathBuf> {
        let mut now: BTreeMap<PathBuf, Stat> = self
            .entries
            .keys()
            .map(|path| (path.clone(), stat(path)))
            .collect();
        for (path, state) in self.walk_trees() {
            now.insert(path, state);
        }
        let absent = Stat {
            link: None,
            target: None,
        };
        now.into_iter()
            .filter(|(path, state)| self.entries.get(path).unwrap_or(&absent) != state)
            .map(|(path, _)| path)
            .collect()
    }

    /// Paths that appeared, disappeared or changed since the snapshot,
    /// excluding `state/activity.db*`, `state/activity.lock`, and directory
    /// mtime/creation entries on `home` / `home/state` caused by recording
    /// governed activity. Every other file (owned config, `state/instrukt.db`,
    /// `state/writer.lock`, `log_dir`, `.t3`) remains strictly checked.
    pub fn changed_excluding_activity(&self, instrukt_home: &Path) -> Vec<PathBuf> {
        let state = instrukt_home.join("state");
        self.changed()
            .into_iter()
            .filter(|path| {
                if is_activity_store_path(instrukt_home, path) {
                    return false;
                }
                if (path == instrukt_home || path == &state) && path.is_dir() {
                    return false;
                }
                true
            })
            .collect()
    }

    /// Paths that appeared, disappeared or changed since the snapshot,
    /// excluding transient WAL sidecars created or touched by SQLite's native
    /// `SQLITE_OPEN_READ_ONLY` on an already-existing database:
    /// - `<db>-shm` (regular file) beside a `<db>` that existed before,
    /// - a 0-byte `<db>-wal` (regular file) beside a `<db>` that existed
    ///   before when `<db>-wal` was previously absent or 0-byte, and
    /// - the pre-existing parent directory whose mtime changed solely because
    ///   one of those sibling sidecars appeared.
    ///
    /// Durable database files, non-zero WAL files, lock files, newly created
    /// directories, configs, logs, and repository files remain strictly checked.
    pub fn changed_excluding_sqlite_read_sidecars(&self) -> Vec<PathBuf> {
        let changed = self.changed();
        let mut sidecar_parents = std::collections::BTreeSet::new();
        let mut remaining = Vec::new();
        for path in changed {
            if self.is_transient_sqlite_read_sidecar(&path) {
                if let Some(parent) = path.parent() {
                    sidecar_parents.insert(parent.to_path_buf());
                }
                continue;
            }
            remaining.push(path);
        }
        remaining
            .into_iter()
            .filter(|path| {
                let preexisted = self
                    .entries
                    .get(path)
                    .is_some_and(|prior| prior.link.is_some());
                !(preexisted && path.is_dir() && sidecar_parents.contains(path))
            })
            .collect()
    }

    fn is_transient_sqlite_read_sidecar(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let Some((stem, suffix)) = name
            .strip_suffix("-shm")
            .map(|stem| (stem, "-shm"))
            .or_else(|| name.strip_suffix("-wal").map(|stem| (stem, "-wal")))
        else {
            return false;
        };
        if !stem.ends_with(".db") {
            return false;
        }
        let sibling_db = path.with_file_name(stem);
        if !self
            .entries
            .get(&sibling_db)
            .is_some_and(|prior| prior.link.is_some())
        {
            return false;
        }
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return false;
        };
        if !meta.file_type().is_file() {
            return false;
        }
        if suffix == "-shm" {
            return true;
        }
        // Only a 0-byte WAL file that was previously absent or 0-byte is
        // excused; any committed WAL frame or modification to a live WAL fails.
        meta.len() == 0
            && self
                .entries
                .get(path)
                .is_none_or(|prior| prior.link.as_ref().is_none_or(|(len, _, _)| *len == 0))
    }

    fn walk_trees(&self) -> Vec<(PathBuf, Stat)> {
        let mut found = Vec::new();
        for tree in &self.trees {
            if stat(tree).link.is_none() {
                continue;
            }
            for entry in walkdir::WalkDir::new(tree).follow_links(true) {
                match entry {
                    Ok(entry) => found.push((entry.path().to_path_buf(), stat(entry.path()))),
                    Err(err) if is_not_found(err.io_error()) => {}
                    Err(err) => panic!("snapshot cannot inspect {}: {err}", tree.display()),
                }
            }
        }
        found
    }
}

fn stat(path: &Path) -> Stat {
    let link = match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            let points_to = if meta.file_type().is_symlink() {
                Some(std::fs::read_link(path).unwrap_or_else(|err| {
                    panic!("snapshot cannot read link {}: {err}", path.display())
                }))
            } else {
                None
            };
            Some((meta.len(), meta.modified().ok(), points_to))
        }
        Err(err) if is_not_found(Some(&err)) => None,
        Err(err) => panic!("snapshot cannot inspect {}: {err}", path.display()),
    };
    let target = match std::fs::metadata(path) {
        Ok(meta) => Some((meta.len(), meta.modified().ok())),
        Err(err) if is_not_found(Some(&err)) => None,
        Err(err) => panic!("snapshot cannot inspect {}: {err}", path.display()),
    };
    Stat { link, target }
}

fn is_not_found(err: Option<&std::io::Error>) -> bool {
    err.is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound)
}

/// The assignment `framed` as a brief recorded before launches used one
/// envelope: the paragraph starting with `second` stands in its own.
pub fn in_two_envelopes(framed: &str, second: &str) -> String {
    let boundary = format!("\n\n{second}");
    assert_eq!(framed.matches(&boundary).count(), 1, "{framed}");
    framed.replace(
        &boundary,
        &format!("\n[/Instrukt Assignment]\n[Instrukt Assignment]\n{second}"),
    )
}

/// Edit a complete current agents fixture, inheriting the shipped native
/// shapes. Every shipped role the patch does not name resolves to the
/// fixture's `default` entry; one it names takes its omitted class and grants
/// from its shipped entry and its omitted order and tier from `default`.
pub fn agent_profiles(env: &TestEnv, patch: &str) {
    fn merge(value: &mut serde_yaml_ng::Value, patch: serde_yaml_ng::Value) {
        if let (Some(target), Some(source)) = (value.as_mapping_mut(), patch.as_mapping()) {
            for (key, child) in source {
                merge(
                    target
                        .entry(key.clone())
                        .or_insert(serde_yaml_ng::Value::Null),
                    child.clone(),
                );
            }
        } else {
            *value = patch;
        }
    }
    let mut agents: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(instrukt_core::config::SHIPPED_AGENTS).unwrap();
    let shipped = std::mem::replace(
        &mut agents["roles"],
        serde_yaml_ng::Value::Mapping(Default::default()),
    );
    merge(&mut agents, serde_yaml_ng::from_str(patch).unwrap());
    let default = agents["default"].clone();
    for (name, shipped) in shipped.as_mapping().unwrap() {
        let named = agents["roles"].get(name).cloned();
        let capabilities = if named.is_some() { shipped } else { &default };
        let mut entry = named
            .and_then(|entry| entry.as_mapping().cloned())
            .unwrap_or_default();
        for (field, source) in [
            ("class", capabilities),
            ("can", capabilities),
            ("candidates", &default),
        ] {
            if !entry.contains_key(field) {
                entry.insert(field.into(), source[field].clone());
            }
        }
        entry
            .entry("github_app".into())
            .or_insert(serde_yaml_ng::Value::Null);
        agents["roles"][name] = serde_yaml_ng::Value::Mapping(entry);
    }
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("agents.yaml"),
        serde_yaml_ng::to_string(&agents).unwrap(),
    )
    .unwrap();
    let Ok(profiles) =
        instrukt_core::config::Agents::parse(&serde_yaml_ng::to_string(&agents).unwrap())
    else {
        return;
    };
    t3_readiness::update(env, |snapshot| {
        let providers = snapshot["providers"].as_array_mut().unwrap();
        for (name, models) in profiles.inventory() {
            let profile = &profiles.profiles[name];
            if providers
                .iter()
                .any(|provider| provider["instanceId"] == profile.instance.as_str())
            {
                continue;
            }
            let kind = serde_json::to_value(profile.kind).unwrap();
            let driver = if kind == "claude" {
                "claudeAgent"
            } else {
                kind.as_str().unwrap()
            };
            let mut provider = t3_readiness::provider(profile.instance.as_str(), driver, true);
            provider["models"] = serde_json::json!(
                models
                    .into_iter()
                    .map(|model| serde_json::json!({"slug":model}))
                    .collect::<Vec<_>>()
            );
            providers.push(provider);
        }
    });
}

/// Locate a declared prerequisite; subprocesses never search ambient PATH.
pub fn tool_executable(program: &str) -> PathBuf {
    let ambient = std::env::var_os("PATH").unwrap();
    let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
    // Package-installed prerequisites may live outside the base system.
    let directories = if matches!(program, "git" | "python3" | "nats-server" | "uv") {
        std::env::split_paths(&ambient).collect::<Vec<_>>()
    } else {
        system.into_iter().map(PathBuf::from).collect::<Vec<_>>()
    };
    directories
        .into_iter()
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("required test tool {program} is not installed"))
}
