//! Source acquisition through the real binary with isolated NATS servers as
//! the messaging endpoints.
#![allow(dead_code, clippy::unwrap_used, reason = "shared integration setup")]

use crate::common::nats::{NatsServer, Reader};
use crate::common::{Repo, TestEnv};
use crate::fixtures::documented::{project, sync};
use instrukt_core::state_db::rusqlite::Connection;

pub struct Computer {
    pub env: TestEnv,
    pub project: Repo,
    upstream: Option<Repo>,
}

impl Computer {
    pub fn new() -> Self {
        let env = TestEnv::new();
        let bare = env.bare_remote("upstream");
        let upstream = env.clone_repo(&bare, "upstream-work");
        upstream.write("README.md", "first\n");
        upstream.commit("feat: first release");
        upstream.git(["push", "--quiet", "origin", "main"]);
        let project = project(
            &env,
            "fork",
            &[(
                "instrukt.yaml",
                format!(
                    "schema_version: {}\nproject: fork\nmodules:\n  todos: false\nevents:\n  watch:\n    - {{remote: upstream, ref: refs/heads/main}}\n",
                    instrukt_core::config::PROJECT_SCHEMA_VERSION
                ),
            )],
        );
        project.git(["remote", "add", "upstream", bare.to_str().unwrap()]);
        sync(&env, &project);
        Self {
            env,
            project,
            upstream: Some(upstream),
        }
    }

    /// A computer with no registered project and no company.
    pub fn bare() -> Self {
        let env = TestEnv::new();
        let project = env.git_repo("unregistered");
        Self {
            env,
            project,
            upstream: None,
        }
    }

    /// A published project that only consumes events. There is no upstream
    /// checkout or watcher to initialize or scan on each tick, and no todo
    /// work to look for.
    pub fn without_upstream(files: &[(&str, String)]) -> Self {
        let env = TestEnv::new();
        let layer = format!(
            "schema_version: {}\nproject: fork\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        );
        let mut documents = vec![("instrukt.yaml", layer)];
        documents.extend_from_slice(files);
        let project = project(&env, "fork", &documents);
        sync(&env, &project);
        Self {
            env,
            project,
            upstream: None,
        }
    }

    /// Events on, carried by `cluster` as the cluster endpoint and `local`
    /// as this computer's server; without `local`, by `cluster` alone, which
    /// then carries both scopes.
    pub fn config(&self, cluster: &NatsServer, local: Option<&NatsServer>) {
        let declaration = match local {
            Some(local) => local.declaration(&self.env, Some(cluster)),
            None => cluster.declaration(&self.env, None),
        };
        std::fs::write(
            self.env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {}\nrunner: {{runtime: t3, disk_headroom_floor: 1}}\n{declaration}",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
    }

    pub fn tick(&self) {
        self.env.run(&self.env.path(""), ["tick"]).success();
    }

    pub fn change(&self) {
        let upstream = self.upstream.as_ref().unwrap();
        upstream.write("new.md", "changed\n");
        upstream.commit("feat: next release");
        upstream.git(["push", "--quiet", "origin", "main"]);
    }

    pub fn subscribe(&self, pattern: &str) {
        self.project.write(
            "docs/domain/reactions/procedure/respond.md",
            &crate::fixtures::documented::snippet(
                "procedure",
                "Respond",
                "Accept the selected facts.",
                &format!(
                    "subscription_home: project\nsubscriptions: ['{pattern}']\nrole: responder\n"
                ),
                &[],
                "Accept the selected occurrence.\n",
            ),
        );
        self.project.commit("docs: publish a reaction");
        crate::fixtures::documented::sync(&self.env, &self.project);
    }

    pub fn computer(&self) -> String {
        std::fs::read_to_string(self.env.instrukt_home().join("state/machine-id"))
            .unwrap()
            .trim()
            .to_owned()
    }

    pub fn accepted(&self) -> u64 {
        self.db()
            .query_row("SELECT count(*) FROM procedure_activations", [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    /// Has this computer reach the server at `url` through `via` instead.
    pub fn reroute(&self, url: &str, via: &str) {
        let global = self.env.instrukt_home().join("instrukt.yaml");
        let text = std::fs::read_to_string(&global).unwrap();
        std::fs::write(global, text.replace(url, via)).unwrap();
    }

    /// This computer's activation reader of `scope`'s stream on `server`.
    pub fn reader(
        &self,
        server: &NatsServer,
        scope: instrukt_runner::transport::EventScope,
    ) -> Reader {
        server.reader(scope.stream(), &self.group()).unwrap()
    }

    /// What `instrukt events status` shows of the retained consumers.
    pub fn consumers_status(&self) -> serde_json::Value {
        let shown = self
            .env
            .run(&self.env.path(""), ["events", "status", "--json"])
            .success();
        let status: serde_json::Value = serde_json::from_slice(&shown.get_output().stdout).unwrap();
        status["consumers"].clone()
    }

    /// The name of this computer's activation reader on each stream.
    pub fn group(&self) -> String {
        format!("procedure-activation-{}", self.computer())
    }

    pub fn db(&self) -> Connection {
        Connection::open(self.env.instrukt_home().join("state/instrukt.db")).unwrap()
    }
}

pub struct Running(std::process::Child);

impl Running {
    pub fn start(computer: &Computer) -> Self {
        Self(
            computer
                .env
                .instrukt_process(&computer.env.path(""))
                .arg("run")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
    pub fn kill(&mut self) {
        self.0.kill().unwrap();
        assert!(!self.0.wait().unwrap().success());
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
        }
        self.0.wait().unwrap();
    }
}

pub fn until(observed: impl FnMut() -> bool) {
    crate::common::wait_until(
        "the expected boundary",
        std::time::Duration::from_secs(30),
        observed,
    );
}
