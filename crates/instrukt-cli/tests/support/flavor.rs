//! A developer's project that tracks its work with the todos module,
//! reflects it to a fake GitHub and selects a small published workflow
//! flavor, `acme`, whose lane orchestrators and task runner are procedures
//! declaring their roles. Sessions start on the fake runtime of
//! `support/runtime.rs`.
//!
//! The flavor: a change without an implementation plan owes the prepare
//! flow's planner, so its lane is preparation; a task owes its own
//! preparation until its task plan is approved, after which it runs.
#![allow(
    clippy::unwrap_used,
    dead_code,
    reason = "test setup: a failed step fails the test; each test crate uses what it needs"
)]

use std::ffi::OsStr;

use assert_cmd::assert::Assert;
use instrukt_todos::evidence::artifact_names;

use crate::common::github::FakeGitHub;
use crate::common::{Repo, TestEnv};
use crate::fixtures::documented::{snippet, sync};
use crate::fixtures::runtime::{FakeRuntime, global_layer, global_layer_without_nats};

/// The GitHub repository the project's work is reflected to.
pub const REPOSITORY: &str = "acme/demo";

const WORKFLOW: &str = "\
orchestrator: todo-owner
requires: []
roles:
  - todo-owner
  - planner
  - task-preparer
  - integrator
  - builder
  - finalizer
  - build-reviewer
  - verifier
";

/// Records an approved change `slug` in `project`.
pub fn change(project: &Tracked, slug: &str) {
    project.todo([
        "create",
        slug,
        "Improve the parser.",
        "--kind",
        "change",
        "--approved",
    ]);
}

/// The project, its fake GitHub and the machine's fake runtime.
pub struct Tracked {
    pub env: TestEnv,
    pub github: FakeGitHub,
    pub repo: Repo,
    pub rt: FakeRuntime,
    sweep_clock: std::sync::Mutex<Option<jiff::Timestamp>>,
}

fn procedure(name: &str, role: &str, parameters: bool) -> (String, String) {
    let extra = if parameters {
        format!("role: {role}\nparameters:\n  - name: slug\n    required: true\n")
    } else {
        format!("role: {role}\n")
    };
    (
        format!("docs/domain/acme/procedure/{name}.md"),
        snippet(
            "procedure",
            name,
            &format!("The {role}'s procedure."),
            &extra,
            &[],
            "Do the work.\n",
        ),
    )
}

impl Tracked {
    /// A published project whose `runner.autostart` is `autostart`.
    pub fn new(autostart: bool) -> Self {
        Self::with_global_modules(autostart, "")
    }

    /// As [`Tracked::new`], with the machine's global `modules` switches.
    /// The project's own layer always switches todos on.
    pub fn with_global_modules(autostart: bool, modules: &str) -> Self {
        Self::build(autostart, modules, "todos: true", false, true)
    }

    /// As [`Tracked::new`], with the project's own `modules` switches;
    /// the machine's global layer keeps its defaults.
    pub fn with_project_modules(autostart: bool, project_modules: &str) -> Self {
        Self::build(autostart, "", project_modules, false, true)
    }

    /// As [`Tracked::new`], but omitting `nats:` from the machine layer so
    /// runner event activation is withheld while todos remain admitted.
    pub fn without_nats(autostart: bool) -> Self {
        Self::build(autostart, "", "todos: true", false, false)
    }

    /// A project integrating through the standing integrator: work on and
    /// events active via `runner.runtime`, pickup deliberate, the flavor
    /// publishing an `integrator` procedure subscribed to `workflow.finalized`,
    /// `runner.ci_completed`, `workflow.finalized` and `runner.main_failing`,
    /// and `main` pushed to a bare `origin`.
    pub fn integrating() -> Self {
        Self::build(false, "", "todos: true", true, true)
    }

    /// As [`Tracked::integrating`], with todos picked up on their own.
    pub fn integrating_with_pickup() -> Self {
        Self::build(true, "", "todos: true", true, true)
    }

    fn build(
        autostart: bool,
        modules: &str,
        project_modules: &str,
        integrator: bool,
        with_nats: bool,
    ) -> Self {
        let mut env = TestEnv::new();
        let github = crate::common::github::start();
        github
            .add_repo(REPOSITORY)
            .unwrap()
            .add_project("acme", 1)
            .unwrap();
        let rt = FakeRuntime::new(&env, "rt", false);
        if with_nats {
            global_layer(&env, modules, &[&rt]);
        } else {
            global_layer_without_nats(&env, modules, &[&rt], "");
        }
        env.configure_github(&github);
        env.set_env("GITHUB_TOKEN", "test-token");
        let repo = env.git_repo("demo");
        repo.write(
            "instrukt.yaml",
            &format!(
                "schema_version: {schema}\nproject: demo\nboard: acme/1\nmodules: {{{project_modules}}}\n\
                 runner: {{autostart: {{enabled: {autostart}}}}}\nworkflow: {{domain: acme}}\n\
                 github: {{repository: {REPOSITORY}}}\n",
                schema = instrukt_core::config::PROJECT_SCHEMA_VERSION
            ),
        );
        repo.write("docs/domain/acme/workflow/workflow.yaml", WORKFLOW);
        for (name, role, parameters) in [
            ("overview", "todo-owner", true),
            ("plan", "planner", true),
            ("prepare-task", "task-preparer", true),
            ("build", "builder", true),
            ("finalize", "finalizer", true),
            ("review-build", "build-reviewer", true),
            ("verify", "verifier", true),
        ] {
            let (path, text) = procedure(name, role, parameters);
            repo.write(&path, &text);
        }
        if integrator {
            repo.write(
                "docs/domain/acme/procedure/integrate.md",
                &snippet(
                    "procedure",
                    "Integrate",
                    "Integrate exact verified candidates.",
                    "role: integrator\nparameters:\n  - name: slug\nsubscription_home: project\ninterruptible: false\nsubscriptions:\n  - workflow.finalized\n  - runner.ci_completed\n  - runner.main_failing\n  - runner.dependency_update_waiting\n  - runner.dependency_failing\n",
                    &[],
                    "Integrate.\n",
                ),
            );
        }
        repo.commit("docs: the acme flavor");
        sync(&env, &repo);
        if !repo.git(["status", "--porcelain"]).is_empty() {
            repo.commit("fixture: include generated publication files");
        }
        let origin = env.bare_remote("demo-origin");
        repo.git(["remote", "add", "origin", origin.to_str().unwrap()]);
        repo.git(["push", "--quiet", "-u", "origin", "main"]);
        if integrator {
            github.set_branch(REPOSITORY, "main", &repo.head()).unwrap();
        }

        Self {
            env,
            github,
            repo,
            rt,
            sweep_clock: std::sync::Mutex::new(None),
        }
    }

    pub fn native_worker(
        &self,
        slug: &str,
        role: &str,
        procedure: &str,
        caller: &str,
        id: &str,
    ) -> serde_json::Value {
        let folder = self.env.path(&format!("native-{slug}"));
        if !folder.exists() {
            self.repo.git([
                "worktree",
                "add",
                "--quiet",
                "-b",
                &format!("{slug}/work"),
                folder.to_str().unwrap(),
                "main",
            ]);
        }
        let proof = crate::fixtures::runtime::placement_evidence(
            &self.env,
            &crate::fixtures::runtime::NativePlacement {
                cwd: &folder,
                slug,
                role: "todo-owner",
                session: caller,
            },
        );
        self.env
            .instrukt(&folder)
            .env("T3CODE_THREAD_ID", caller)
            .args(["todo", "work", slug, "--placement-evidence", "-"])
            .write_stdin(proof)
            .assert()
            .success();
        let out = self
            .env
            .instrukt(&folder)
            .env("T3CODE_THREAD_ID", caller)
            .args([
                "todo",
                "attempt",
                slug,
                "--role",
                role,
                "--procedure",
                procedure,
                "--args",
                slug,
                "--brief",
                "-",
            ])
            .write_stdin("Do the assigned role.")
            .assert()
            .success();
        let mut value: serde_json::Value =
            serde_json::from_slice(&out.get_output().stdout).unwrap();
        self.rt.open_session(id);
        self.env
            .instrukt(&folder)
            .env("T3CODE_THREAD_ID", caller)
            .args([
                "todo",
                "bind",
                slug,
                "--role",
                role,
                "--attempt",
                &value["attempt"].to_string(),
                "--session",
                &format!("t3:{id}"),
                "--worktree",
                folder.to_str().unwrap(),
                "--branch",
                value["branch"].as_str().unwrap(),
                "--base",
                value["base"].as_str().unwrap(),
            ])
            .assert()
            .success();
        value["session"] = format!("t3:{id}").into();
        value
    }

    /// Runs `instrukt todo <args>` in the project; it must succeed.
    pub fn todo<I, S>(&self, args: I) -> String
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let run = self
            .env
            .instrukt(self.repo.path())
            .arg("todo")
            .args(args)
            .assert();
        let output = run.get_output();
        assert!(
            output.status.success(),
            "todo failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout.clone()).unwrap().replace(
            self.env.path("").to_str().unwrap().trim_end_matches('/'),
            "[TMP]",
        )
    }

    /// Runs `instrukt todo <args>` inside the fake runtime's session `id`,
    /// as that session's agent; it must succeed.
    pub fn todo_in_session<I, S>(&mut self, id: &str, args: I) -> String
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.env.set_env("T3CODE_THREAD_ID", id);
        let out = self.todo(args);
        self.env.remove_env("T3CODE_THREAD_ID");
        out
    }

    /// A wake-up, as the OS scheduler gives it, from the user's home.
    pub fn tick(&self) -> Assert {
        let run = self.env.run(self.env.home(), ["tick"]);
        let output = run.get_output();
        assert!(
            output.status.success(),
            "tick failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        run
    }

    /// A wake-up whose clock reads `at` (`INSTRUKT_NOW`), as the OS
    /// scheduler would give it at that time.
    pub fn tick_at(&mut self, at: &str) -> Assert {
        self.env.set_env("INSTRUKT_NOW", at);
        let run = self.tick();
        self.env.remove_env("INSTRUKT_NOW");
        run
    }

    /// A safety-sweep wake-up reached through the real sweep cadence by
    /// advancing the controlled clock (`INSTRUKT_NOW`) by 31 minutes past the
    /// prior sweep and syncing FakeGitHub's auth clock to match.
    pub fn tick_sweep(&self) -> Assert {
        let next = {
            let mut guard = self.sweep_clock.lock().unwrap();
            let next =
                guard.unwrap_or_else(jiff::Timestamp::now) + jiff::SignedDuration::from_mins(31);
            *guard = Some(next);
            next
        };
        let at = next.to_string();
        let mut cmd = self.env.instrukt(self.env.home());
        cmd.env("INSTRUKT_NOW", &at).arg("tick");
        crate::common::github::sync_auth_clock(self.env.home(), Some(&at));
        let run = cmd.assert();
        crate::common::github::sync_auth_clock(self.env.home(), None);
        let output = run.get_output();
        assert!(
            output.status.success(),
            "tick failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        run
    }

    /// Runs `instrukt status --json` at the controlled timestamp `at` in the
    /// project checkout and returns the parsed JSON report.
    pub fn status_json_at(&self, at: &str) -> serde_json::Value {
        let out = self
            .env
            .instrukt(self.repo.path())
            .env("INSTRUKT_NOW", at)
            .args(["status", "--json"])
            .assert()
            .success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    }

    /// Reads `(charged, uncharged)` outside-call counts for `caller` under
    /// `service` at the controlled timestamp `at`.
    pub fn outside_call_counts_at(&self, at: &str, service: &str, caller: &str) -> (u64, u64) {
        let report = self.status_json_at(at);
        outside_service(&report, service)
            .map_or((0, 0), |entry| outside_caller_counts(entry, caller))
    }

    /// Runs `instrukt todo <args>` in `session_id` without mutating `self.env`.
    pub fn todo_as<I, S>(&self, session_id: &str, args: I) -> String
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let run = self
            .env
            .instrukt(self.repo.path())
            .env("T3CODE_THREAD_ID", session_id)
            .arg("todo")
            .args(args)
            .assert();
        let output = run.get_output();
        assert!(
            output.status.success(),
            "todo (as {session_id}) failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout.clone()).unwrap().replace(
            self.env.path("").to_str().unwrap().trim_end_matches('/'),
            "[TMP]",
        )
    }

    /// Opens and settles a projected thread in this project's checkout.
    pub fn open_settled_thread(&self) -> String {
        let id = self.rt.fake().developer_starts_in(self.repo.path());
        self.rt.fake().settle_at(&id, "2030-01-06T08:00:00Z");
        id
    }

    /// Creates a task and drafts its `task-plan` inside a real projected,
    /// settled thread in this project's checkout, without approving it yet.
    /// Returns the preparer's native thread id.
    pub fn prepare_task(&self, slug: &str, schedule: Option<&str>, extra: &[&str]) -> String {
        let preparer = self.open_settled_thread();
        let mut args = vec![
            "create",
            slug,
            "Post the weekly status summary.",
            "--kind",
            "task",
            "--approved",
        ];
        if let Some(schedule) = schedule {
            args.extend_from_slice(&["--schedule", schedule]);
        }
        args.extend_from_slice(extra);
        self.todo(args);
        self.todo_as(
            &preparer,
            [
                "artifacts",
                "write",
                slug,
                artifact_names::TASK_PLAN,
                "Collect the week's merged work and post a summary.",
            ],
        );
        preparer
    }

    /// An authorized task prepared in a settled projected thread, with human
    /// approval recorded distinctly from authorship. Returns the preparer's
    /// native thread id.
    pub fn authorized_task_in(&self, slug: &str, schedule: Option<&str>, extra: &[&str]) -> String {
        let preparer = self.prepare_task(slug, schedule, extra);
        self.todo(["stamp", slug, "--task-approved", "--by", "human"]);
        preparer
    }

    /// An authorized scheduled task with `schedule` and `extra` creation flags.
    /// Returns the preparer's native thread id.
    pub fn authorized_task(&self, slug: &str, schedule: &str, extra: &[&str]) -> String {
        self.authorized_task_in(slug, Some(schedule), extra)
    }

    /// An authorized task prepared via a delegated worktree-less `task-preparer`
    /// child attempt (`attempt` → `bind` → `artifacts write` → `--role-complete`),
    /// then unclaimed by its lead and approved distinctly by a human.
    /// Returns `(lead_id, child_id)`.
    pub fn authorized_delegated_task(
        &self,
        slug: &str,
        schedule: Option<&str>,
        extra: &[&str],
    ) -> (String, String) {
        let lead = self.open_settled_thread();
        let child = self.open_settled_thread();
        let mut args = vec![
            "create",
            slug,
            "Post the weekly status summary.",
            "--kind",
            "task",
            "--approved",
        ];
        if let Some(schedule) = schedule {
            args.extend_from_slice(&["--schedule", schedule]);
        }
        args.extend_from_slice(extra);
        self.todo(args);
        self.todo_as(&lead, ["work", slug]);
        let reserved = self
            .env
            .instrukt(self.repo.path())
            .env("T3CODE_THREAD_ID", &lead)
            .args([
                "todo",
                "attempt",
                slug,
                "--role",
                "task-preparer",
                "--procedure",
                "acme/procedure/prepare-task",
                "--args",
                slug,
                "--brief",
                "-",
                "--json",
            ])
            .write_stdin("Draft task-plan.")
            .assert()
            .success();
        let assignment: serde_json::Value =
            serde_json::from_slice(&reserved.get_output().stdout).unwrap();
        let attempt_num = assignment["attempt"].as_u64().unwrap().to_string();
        self.todo_as(
            &lead,
            [
                "bind",
                slug,
                "--role",
                "task-preparer",
                "--attempt",
                &attempt_num,
                "--session",
                &format!("t3:{child}"),
            ],
        );
        self.todo_as(
            &child,
            [
                "artifacts",
                "write",
                slug,
                artifact_names::TASK_PLAN,
                "Collect the week's merged work and post a summary.",
            ],
        );
        self.todo_as(&child, ["stamp", slug, "--role-complete"]);
        self.rt.fake().settle_at(&child, "2030-01-06T08:05:00Z");
        self.todo_as(&lead, ["update", slug, "--unclaim"]);
        self.rt.fake().settle_at(&lead, "2030-01-06T08:06:00Z");
        self.todo(["stamp", slug, "--task-approved", "--by", "human"]);
        (lead, child)
    }
}

/// Finds one `outside_calls.services[]` entry by service name in an
/// `instrukt status --json` report.
pub fn outside_service<'a>(
    report: &'a serde_json::Value,
    service: &str,
) -> Option<&'a serde_json::Value> {
    report["outside_calls"]["services"]
        .as_array()
        .and_then(|services| {
            services
                .iter()
                .find(|entry| entry["service"].as_str() == Some(service))
        })
}

/// Extracts `(charged, uncharged)` call counts for `caller` from one
/// `outside_calls.services[]` entry in `instrukt status --json`.
pub fn outside_caller_counts(service: &serde_json::Value, caller: &str) -> (u64, u64) {
    service["top_callers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["caller"].as_str() == Some(caller))
        .map_or((0, 0), |entry| {
            (
                entry["charged"].as_u64().unwrap_or(0),
                entry["uncharged"].as_u64().unwrap_or(0),
            )
        })
}
