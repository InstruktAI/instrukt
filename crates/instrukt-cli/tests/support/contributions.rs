//! Shared CLI boundary fixture for outside contribution intake and adoption
//! (`UC-OC1`, `UC-OC2`, `UC-CA1`, `UC-CA2`, `UC-CA3`).
//!
//! Wires an isolated `TestEnv`, loopback `FakeGitHub`, loopback OpenAI-compatible
//! model server, `FakeRuntime`, bare Git remote (`origin`), and real `instrukt tick`
//! execution without touching live `~/.instrukt` or the installed binary.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use assert_cmd::assert::Assert;
use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use instrukt_core::home::Home;
use serde_json::{Value, json};

use crate::common::github::{FakeGitHub, PullSeed};
use crate::common::{Repo, TestEnv};
use crate::fixtures::documented::{snippet, sync};
use crate::fixtures::runtime::FakeRuntime;
use crate::fixtures::t3::FakeT3;

pub const REPOSITORY: &str = "acme/contrib-demo";
pub const PROJECT_APP: u64 = 1;

/// Queued reply served by [`StubModelServer`].
#[derive(Debug, Clone)]
pub enum ModelReply {
    Stop(String),
}

/// Loopback OpenAI-compatible model endpoint recording every received request
/// and serving queued responses (or HTTP 500 when the queue is empty).
pub struct StubModelServer {
    port: u16,
    requests: Arc<Mutex<Vec<Value>>>,
    replies: Arc<Mutex<VecDeque<ModelReply>>>,
    stop_tx: mpsc::Sender<()>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl StubModelServer {
    pub fn start() -> Result<Self, Box<dyn std::error::Error>> {
        let server = Arc::new(
            tiny_http::Server::http("127.0.0.1:0")
                .map_err(|err| format!("bind stub model server: {err}"))?,
        );
        let port = server
            .server_addr()
            .to_ip()
            .ok_or("stub model server missing IP")?
            .port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::<ModelReply>::new()));
        let reqs_bg = Arc::clone(&requests);
        let replies_bg = Arc::clone(&replies);
        let server_bg = Arc::clone(&server);
        let (stop_tx, stop_rx) = mpsc::channel::<()>();

        let handle = std::thread::spawn(move || {
            loop {
                if stop_rx.try_recv().is_ok() {
                    break;
                }
                match server_bg.recv_timeout(Duration::from_millis(25)) {
                    Ok(Some(mut req)) => {
                        let mut raw = String::new();
                        let _ = req.as_reader().read_to_string(&mut raw);
                        let body = serde_json::from_str(&raw).unwrap_or(Value::Null);
                        if let Ok(mut guard) = reqs_bg.lock() {
                            guard.push(body);
                        }
                        let next = replies_bg.lock().ok().and_then(|mut q| q.pop_front());
                        let resp = match next {
                            Some(ModelReply::Stop(content)) => {
                                let payload = json!({
                                    "choices": [{
                                        "finish_reason": "stop",
                                        "message": { "role": "assistant", "content": content }
                                    }]
                                })
                                .to_string()
                                .into_bytes();
                                tiny_http::Response::from_data(payload).with_status_code(200)
                            }
                            None => {
                                tiny_http::Response::from_data(Vec::new()).with_status_code(500)
                            }
                        };
                        let _ = req.respond(resp);
                    }
                    Ok(None) => continue,
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            port,
            requests,
            replies,
            stop_tx,
            handle: Some(handle),
        })
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    pub fn enqueue(&self, reply: ModelReply) {
        if let Ok(mut guard) = self.replies.lock() {
            guard.push_back(reply);
        }
    }

    pub fn request_count(&self) -> usize {
        self.requests.lock().map(|r| r.len()).unwrap_or(0)
    }

    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().map(|r| r.clone()).unwrap_or_default()
    }
}

impl Drop for StubModelServer {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Shared opted-in project fixture for outside contributions (`UC-OC1`, `UC-OC2`,
/// `UC-CA1`, `UC-CA2`, `UC-CA3`).
pub struct ContributionProject {
    pub env: TestEnv,
    pub github: FakeGitHub,
    pub model: StubModelServer,
    pub repo: Repo,
    pub rt: FakeRuntime,
}

impl ContributionProject {
    /// Creates an opted-in project with a synthetic contribution bar, bare Git
    /// `origin`, project App grants, loopback model endpoint, and `FakeRuntime`.
    pub fn opted_in(
        todos: bool,
        max_changed_bytes: u64,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut env = TestEnv::new();
        let github = crate::common::github::start();
        github.add_repo(REPOSITORY)?;
        github.set_installation_permissions(
            PROJECT_APP,
            json!({
                "contents": "read",
                "checks": "write",
                "statuses": "read",
                "issues": "write",
                "pull_requests": "write",
                "metadata": "read"
            }),
        )?;
        let model = StubModelServer::start()?;
        let rt = FakeRuntime::new(&env, "rt", false);

        let home = Home::at_user_home(env.home().to_path_buf());
        let local_machine = instrukt_core::machine::machine_id(&home)?;
        let notify = format!(
            "  notify: >-\n    sh -c 'printf \"%s\\n\" \"$1\" >> \"$0\"' '{}'\n",
            rt.state_dir().join("notifications").display()
        );
        let nats = env.nats_declaration();
        let global_yaml = format!(
            concat!(
                "schema_version: {schema}\n",
                "ticks: off\n",
                "runner:\n",
                "  runtime: t3\n",
                "  contribution_hosts:\n",
                "    demo: {machine}\n",
                "{notify}",
                "{nats}",
                "llm:\n",
                "  screening:\n",
                "    - url: {model_url}\n",
                "      model: test-screener\n",
            ),
            schema = GLOBAL_SCHEMA_VERSION,
            machine = local_machine.as_str(),
            notify = notify,
            nats = nats,
            model_url = model.base_url(),
        );
        let global_path = env.instrukt_home().join("instrukt.yaml");
        if let Some(parent) = global_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&global_path, global_yaml)?;
        env.configure_github(&github);
        env.set_env("GITHUB_TOKEN", "test-token");

        let repo = env.git_repo("demo");
        let project_yaml = format!(
            concat!(
                "schema_version: {schema}\n",
                "project: demo\n",
                "modules:\n",
                "  todos: {todos}\n",
                "github:\n",
                "  repository: {repo_name}\n",
                "  contribution_bar:\n",
                "    max_changed_bytes: {max_bytes}\n",
                "    required_headings:\n",
                "      - \"## Problem\"\n",
                "      - \"## Verification\"\n",
                "    protected_paths:\n",
                "      - .github/workflows/\n",
                "      - instrukt.yaml\n",
                "    judged_requirements:\n",
                "      - Problem statement matches the change\n",
                "      - Verification evidence is concrete\n",
                "    dependency_bots: []\n",
            ),
            schema = PROJECT_SCHEMA_VERSION,
            todos = todos,
            repo_name = REPOSITORY,
            max_bytes = max_changed_bytes,
        );
        repo.write("instrukt.yaml", &project_yaml);
        repo.write("src.txt", "baseline line\n");
        repo.commit("init: project with contribution bar");
        sync(&env, &repo);
        if !repo.git(["status", "--porcelain"]).is_empty() {
            repo.commit("fixture: include generated publication files");
        }
        let origin = env.bare_remote("contrib-origin");
        let origin_str = origin.to_str().ok_or("origin path not UTF-8")?;
        repo.git(["remote", "add", "origin", origin_str]);
        repo.git(["push", "--quiet", "-u", "origin", "main"]);
        let main_head = repo.head();
        github.set_branch(REPOSITORY, "main", &main_head)?;

        Ok(Self {
            env,
            github,
            model,
            repo,
            rt,
        })
    }

    /// Creates an opted-in project with the `acme` workflow flavor, `FakeT3`,
    /// configured agent order, and `runner.autostart.enabled = autostart` for
    /// adoption/placement/lifecycle integration scenarios (`UC-CA1`, `UC-CA2`,
    /// `UC-CA3`).
    pub fn opted_in_for_adoption(
        autostart: bool,
        max_changed_bytes: u64,
    ) -> Result<(Self, FakeT3), Box<dyn std::error::Error>> {
        let mut project = Self::opted_in(true, max_changed_bytes)?;
        let t3 = FakeT3::create(&project.env);
        t3.add_project(project.repo.path());

        let project_yaml = format!(
            concat!(
                "schema_version: {schema}\n",
                "project: demo\n",
                "modules:\n",
                "  todos: true\n",
                "workflow:\n",
                "  domain: acme\n",
                "runner:\n",
                "  autostart:\n",
                "    enabled: {autostart}\n",
                "github:\n",
                "  repository: {repo_name}\n",
                "  contribution_bar:\n",
                "    max_changed_bytes: {max_bytes}\n",
                "    required_headings:\n",
                "      - \"## Problem\"\n",
                "      - \"## Verification\"\n",
                "    protected_paths:\n",
                "      - .github/workflows/\n",
                "      - instrukt.yaml\n",
                "    judged_requirements:\n",
                "      - Problem statement matches the change\n",
                "      - Verification evidence is concrete\n",
                "    dependency_bots: []\n",
            ),
            schema = PROJECT_SCHEMA_VERSION,
            autostart = autostart,
            repo_name = REPOSITORY,
            max_bytes = max_changed_bytes,
        );
        project.repo.write("instrukt.yaml", &project_yaml);
        project.repo.write(
            "docs/domain/acme/workflow/workflow.yaml",
            concat!(
                "orchestrator: todo-orchestrator\n",
                "requires: []\n",
                "roles:\n",
                "  - todo-orchestrator\n",
                "  - planner\n",
                "  - task-preparer\n",
                "  - integrator\n",
                "  - builder\n",
                "  - finalizer\n",
                "  - build-reviewer\n",
                "  - verifier\n",
            ),
        );
        for (name, role) in [
            ("overview", "todo-orchestrator"),
            ("plan", "planner"),
            ("build", "builder"),
            ("finalize", "finalizer"),
            ("review-build", "build-reviewer"),
            ("verify", "verifier"),
        ] {
            let extra = format!("role: {role}\nparameters:\n  - name: slug\n    required: true\n");
            let text = snippet(
                "procedure",
                name,
                &format!("The {role}'s procedure."),
                &extra,
                &[],
                "Do the work.\n",
            );
            project
                .repo
                .write(&format!("docs/domain/acme/procedure/{name}.md"), &text);
        }
        project.repo.commit("docs: add acme workflow flavor");
        sync(&project.env, &project.repo);
        if !project.repo.git(["status", "--porcelain"]).is_empty() {
            project
                .repo
                .commit("fixture: include generated publication files");
        }
        project.repo.git(["push", "--quiet", "origin", "main"]);
        let main_head = project.repo.head();
        project.github.set_branch(REPOSITORY, "main", &main_head)?;
        project.env.set_env("GITHUB_TOKEN", "test-token");

        Ok((project, t3))
    }

    /// Commits `files` onto a temporary branch from `main` with a distinct
    /// contributor author identity, pushes it directly to
    /// `refs/pull/<number>/head` on bare `origin`, removes the temporary local
    /// branch, seeds the outside PR on `FakeGitHub`, and returns
    /// `(pr_number, head_sha)`.
    pub fn open_outside_pr(
        &self,
        branch: &str,
        files: &[(&str, &str)],
        commit_message: &str,
        title: &str,
        body: &str,
        contributor_login: &str,
    ) -> Result<(u64, String), Box<dyn std::error::Error>> {
        self.repo.git(["checkout", "--quiet", "-B", branch, "main"]);
        for (path, content) in files {
            self.repo.write(path, content);
        }
        let author =
            format!("{contributor_login} <{contributor_login}@users.noreply.example.test>");
        self.repo.git(["add", "-A"]);
        self.repo.git([
            "commit",
            "--quiet",
            "--author",
            &author,
            "-m",
            commit_message,
        ]);
        let sha = self.repo.head();
        self.repo.git(["checkout", "--quiet", "main"]);
        self.repo.git(["branch", "-D", branch]);

        self.github.set_branch(REPOSITORY, branch, &sha)?;
        let number = self.github.seed_pull(
            REPOSITORY,
            PullSeed {
                title: title.to_owned(),
                head: branch.to_owned(),
                base: "main".to_owned(),
                draft: false,
                login: Some(contributor_login.to_owned()),
                association: Some("FIRST_TIME_CONTRIBUTOR".to_owned()),
                fork: Some(format!("{contributor_login}/contrib-demo")),
            },
        )?;
        self.github.set_issue_body(REPOSITORY, number, body)?;
        let refspec = format!("{sha}:refs/pull/{number}/head");
        self.repo
            .git(["push", "--quiet", "--force", "origin", &refspec]);
        Ok((number, sha))
    }

    /// Pushes a replacement head commit onto an existing outside PR's
    /// `refs/pull/<number>/head`, updates `FakeGitHub`'s branch and PR body,
    /// and returns the new head SHA.
    pub fn push_replacement_head(
        &self,
        number: u64,
        branch: &str,
        files: &[(&str, &str)],
        commit_message: &str,
        new_body: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        self.push_replacement_head_as(
            number,
            branch,
            files,
            commit_message,
            new_body,
            "outsider-dev",
        )
    }

    /// Pushes a replacement head commit authored by `contributor_login`.
    pub fn push_replacement_head_as(
        &self,
        number: u64,
        branch: &str,
        files: &[(&str, &str)],
        commit_message: &str,
        new_body: &str,
        contributor_login: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        self.repo.git(["checkout", "--quiet", "-B", branch, "main"]);
        for (path, content) in files {
            self.repo.write(path, content);
        }
        let author =
            format!("{contributor_login} <{contributor_login}@users.noreply.example.test>");
        self.repo.git(["add", "-A"]);
        self.repo.git([
            "commit",
            "--quiet",
            "--author",
            &author,
            "-m",
            commit_message,
        ]);
        let sha = self.repo.head();
        self.repo.git(["checkout", "--quiet", "main"]);
        self.repo.git(["branch", "-D", branch]);

        self.github.set_branch(REPOSITORY, branch, &sha)?;
        self.github.set_issue_body(REPOSITORY, number, new_body)?;
        let refspec = format!("{sha}:refs/pull/{number}/head");
        self.repo
            .git(["push", "--quiet", "--force", "origin", &refspec]);
        Ok(sha)
    }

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

    pub fn tick_at(&mut self, at: jiff::Timestamp) -> Assert {
        self.env.set_env("INSTRUKT_NOW", &at.to_string());
        let run = self.tick();
        self.env.remove_env("INSTRUKT_NOW");
        run
    }
}

/// Parsed offer marker extracted by CLI integration tests from a published
/// project-App offer comment using the production marker delimiters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedOfferMarker {
    pub head_sha: instrukt_core::ids::CommitSha,
    pub comparison_digest: instrukt_core::ids::ComparisonDigest,
    pub offer_id: instrukt_core::ids::OfferId,
}

pub fn parse_offer_marker(body: &str) -> Option<ParsedOfferMarker> {
    use instrukt_runner::contributions::{OFFER_MARKER_PREFIX, OFFER_MARKER_SUFFIX};

    let start = body.find(OFFER_MARKER_PREFIX)?;
    let rest = &body[start + OFFER_MARKER_PREFIX.len()..];
    let end = rest.find(OFFER_MARKER_SUFFIX)?;
    let inner = &rest[..end];

    let mut head_sha = None;
    let mut comparison_digest = None;
    let mut offer_id = None;
    for part in inner.split_whitespace() {
        if let Some(v) = part.strip_prefix("head=") {
            head_sha = instrukt_core::ids::CommitSha::parse(v).ok();
        } else if let Some(v) = part.strip_prefix("digest=") {
            comparison_digest = instrukt_core::ids::ComparisonDigest::parse(v).ok();
        } else if let Some(v) = part.strip_prefix("offer=") {
            offer_id = instrukt_core::ids::OfferId::parse(v).ok();
        }
    }
    Some(ParsedOfferMarker {
        head_sha: head_sha?,
        comparison_digest: comparison_digest?,
        offer_id: offer_id?,
    })
}
