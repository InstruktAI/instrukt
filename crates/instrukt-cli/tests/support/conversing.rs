//! A company whose people address its agent through Slack: a company home
//! with members and a declared Slack connector, the fake T3 host and its
//! durable source, the Slack stand-in at the network line, and the real
//! long-lived `instrukt run`.
#![allow(dead_code, clippy::unwrap_used, reason = "shared test setup")]
use std::time::{Duration, Instant};

use anyhow::Context as _;
use instrukt_company::conversations::envelopes::{self, Span};
use instrukt_company::conversations::{ConnectorStatus, ConversationStatus};
use instrukt_core::home::{Home, Opening};
use instrukt_core::ids::{ProjectSlug, SessionRef};

use crate::common::{self, TestEnv};
use crate::fixtures::conversing_evidence;
use crate::fixtures::documented;
use crate::fixtures::history::T3Store;
use crate::fixtures::slack::{APP_TOKEN, BOT_TOKEN, FakeSlack};
use crate::fixtures::t3::FakeT3;

const CONVERSATION_WAIT: Duration = Duration::from_secs(45);

/// The company the scenarios address.
pub const COMPANY: &str = "acme";

/// The members the company lists, with their own tool logins.
pub const MEMBERS: &str = "{steven: {name: Steven Example, email: steven@example.com}}";

/// What one accepted runtime input carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivered {
    /// How many member envelopes it carries.
    pub members: usize,
    /// How many messages accompany it.
    pub accompanying: usize,
    /// How many of the addressed message and its accompanying messages
    /// arrived with no text.
    pub empty: usize,
    /// Whether the context says earlier messages were left out.
    pub left_out: bool,
}

/// A child process the test owns: ended and reaped when dropped, also when
/// the test fails.
pub struct Running {
    child: std::process::Child,
    /// How it ended, when a native wait already reaped it.
    reaped: Option<std::process::ExitStatus>,
}
impl Running {
    pub fn spawn(command: &mut std::process::Command) -> Self {
        Self {
            child: command.spawn().unwrap(),
            reaped: None,
        }
    }
    fn pid(&self) -> rustix::process::Pid {
        rustix::process::Pid::from_raw(i32::try_from(self.child.id()).unwrap()).unwrap()
    }
    /// How it ended, once it has.
    pub fn exited(&mut self) -> Option<std::process::ExitStatus> {
        if self.reaped.is_none() {
            return self.child.try_wait().unwrap();
        }
        self.reaped
    }
    /// Sends it `signal`.
    pub fn signal(&self, signal: rustix::process::Signal) {
        rustix::process::kill_process(self.pid(), signal).unwrap();
    }
    /// Stop the runner through its installed signal handler and wait for exit.
    pub fn stop(&mut self) {
        self.signal(rustix::process::Signal::TERM);
        wait("the runner's end", || self.exited().is_some());
    }
    /// Whether it has stopped since it was last asked, as a native wait
    /// reports without blocking. An end it reports is kept as its exit.
    pub fn stopped(&mut self) -> bool {
        if self.reaped.is_some() {
            return false;
        }
        let options = rustix::process::WaitOptions::UNTRACED | rustix::process::WaitOptions::NOHANG;
        match rustix::process::waitpid(Some(self.pid()), options).unwrap() {
            Some((_, status)) if status.stopped() => true,
            Some((_, status)) => {
                use std::os::unix::process::ExitStatusExt as _;
                self.reaped = Some(std::process::ExitStatus::from_raw(status.as_raw()));
                false
            }
            None => false,
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.reaped.is_some() {
            return;
        }
        if self.child.try_wait().unwrap().is_none() {
            self.child.kill().unwrap();
        }
        self.child.wait().unwrap();
    }
}

pub struct Company {
    /// Withdrawn first: what the fixture shows of a stalled wait is read only
    /// while the runner it describes is this fixture's.
    evidence: Option<conversing_evidence::Registration>,
    /// Next, so the runner stops before NATS and before the directory it
    /// writes into is removed with `env`: fields drop in declaration order.
    runner: Option<Running>,
    pub nats: Option<common::nats::NatsServer>,
    pub env: TestEnv,
    pub store: T3Store,
    pub runtime: FakeT3,
    pub slack: FakeSlack,
    turns: u64,
}

/// Waits for `condition`, longer than the connector's own bound on a Web API
/// call (30 seconds), so a post slow under load is never taken for one that
/// did not come. A wait that runs out fails with what the fixtures on this
/// thread show of how far their runner got.
pub fn wait(what: &str, condition: impl FnMut() -> bool) {
    wait_until(what, CONVERSATION_WAIT, condition);
}

/// Waits up to `bound` at the default polling interval, failing with what the
/// fixtures on this thread show of how far their runner got.
pub fn wait_until(what: &str, bound: Duration, condition: impl FnMut() -> bool) {
    wait_until_with_interval(what, bound, common::DEFAULT_WAIT_INTERVAL, condition);
}

/// Waits up to `bound` at `interval`, failing with what the fixtures on this
/// thread show of how far their runner got.
pub fn wait_until_with_interval(
    what: &str,
    bound: Duration,
    interval: Duration,
    condition: impl FnMut() -> bool,
) {
    let _guard = crate::common::stt_timings::time_wait(what);
    common::wait_until_with_context(
        what,
        bound,
        interval,
        condition,
        conversing_evidence::collect,
    );
}

/// Waits until the runner has recorded `session` as its conversation's:
/// its start is done and the turn under way. The assignment itself answers
/// from the binding made before the start.
pub fn wait_for_binding(
    env: &TestEnv,
    session: &str,
) -> instrukt_company::conversations::ConversationBinding {
    let deadline = Instant::now() + CONVERSATION_WAIT;
    let caller = format!("t3:{session}")
        .parse::<SessionRef>()
        .with_context(|| format!("parse binding session {session}"))
        .unwrap();
    let home = Home::at_user_home(env.home().to_owned()).opened(Opening::Read);
    let mut binding = None;
    wait_until(
        &format!("the recorded binding for {caller}"),
        deadline.saturating_duration_since(Instant::now()),
        || {
            if Instant::now() >= deadline {
                return false;
            }
            binding = instrukt_company::conversations::conversation_binding(&home, &caller)
                .with_context(|| format!("read binding for {caller}"))
                .unwrap();
            binding.is_some() && Instant::now() < deadline
        },
    );
    binding.unwrap()
}

/// The paths of the files process `pid` holds open, as the operating system
/// names them. A listing that cannot be made fails the test; it is never
/// taken as an empty one.
#[cfg(target_os = "macos")]
fn open_paths(pid: u32) -> Vec<std::path::PathBuf> {
    let output = std::process::Command::new(common::tool_executable("lsof"))
        .args(["-n", "-P", "-p", &pid.to_string(), "-F", "pn"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "lsof -p {pid} failed with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let listing = String::from_utf8(output.stdout).unwrap();
    // Each process record opens with its `p` field, and its files follow.
    let processes = listing
        .lines()
        .filter_map(|line| line.strip_prefix('p'))
        .collect::<Vec<_>>();
    assert_eq!(processes, [pid.to_string()], "lsof listed other processes");
    listing
        .lines()
        .filter_map(|line| line.strip_prefix('n'))
        .map(std::path::PathBuf::from)
        .collect()
}

/// The paths of the files process `pid` holds open, as the operating system
/// names them. A listing that cannot be made fails the test; it is never
/// taken as an empty one.
#[cfg(target_os = "linux")]
fn open_paths(pid: u32) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .filter_map(|entry| {
            match std::fs::read_link(entry.unwrap().path()) {
                Ok(target) => Ok(Some(target)),
                // A descriptor closed between listing and reading is no
                // longer held.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            }
            .unwrap()
        })
        .collect()
}

/// Creates the company home `name` with `settings` applied through the
/// configuration verbs and its Slack tokens in its own secrets file.
pub fn company_home(env: &TestEnv, name: &str, app: &str, bot: &str, settings: &str) {
    let here = env.path("");
    env.run(&here, ["config", "init", "--company", name])
        .success();
    // An onboarded company's home has its runtime project.
    env.place_company_project(name);
    for (reference, value) in [("SLACK_APP_TOKEN", app), ("SLACK_BOT_TOKEN", bot)] {
        env.instrukt(&here)
            .args(["secrets", "set", reference, "--company", name])
            .write_stdin(value)
            .assert()
            .success();
    }
    patch_company(env, name, settings);
    let company_dir = env.instrukt_home().join("companies").join(name);
    if !company_dir.join(".git").exists() {
        env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    }
    env.git(&company_dir, ["add", ".gitignore", "company.yaml"]);
    env.git(
        &company_dir,
        ["commit", "--quiet", "--allow-empty", "-m", "init company"],
    );
}

/// Applies `settings` to the company home `name` through the configuration
/// verbs.
pub fn patch_company(env: &TestEnv, name: &str, settings: &str) {
    let here = env.path("");
    let revision = env
        .run(&here, ["config", "get", "--company", name, "--revision"])
        .success();
    let revision = String::from_utf8(revision.get_output().stdout.clone()).unwrap();
    env.run(
        &here,
        [
            "config",
            "patch",
            "--company",
            name,
            "--revision",
            revision.trim(),
            "--yaml",
            settings,
        ],
    )
    .success();
    let company_dir = env.instrukt_home().join("companies").join(name);
    if company_dir.join(".git").exists() {
        env.git(&company_dir, ["add", "company.yaml"]);
        env.git(
            &company_dir,
            [
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "patch company fixture",
            ],
        );
    }
}

/// The declaration of a Slack connector reading both tokens from the home.
pub fn slack_settings(members: &str, extra: &str) -> String {
    format!(
        "{{members: {members}, connectors: {{slack: {{handle: '@acme', app_token: '${{SLACK_APP_TOKEN}}', bot_token: '${{SLACK_BOT_TOKEN}}'{extra}}}}}}}"
    )
}

/// The same declaration with [`MEMBERS`], as the company document holds it.
fn slack_declarations(extra: &str) -> String {
    format!(
        "members: {MEMBERS}\nconnectors: {{slack: {{handle: '@acme', app_token: '${{SLACK_APP_TOKEN}}', bot_token: '${{SLACK_BOT_TOKEN}}'{extra}}}}}\n"
    )
}

/// Publishes the procedure conversations start from: one declaring the
/// role `company-agent`, in a domain of a docs project of its own. The
/// docs project keeps no history, so it adds no installation demand of
/// its own to the computer.
pub fn publish_company_procedure(env: &TestEnv) {
    publish_company_procedure_answering(env, "");
}

/// The same procedure, also declaring `subscriptions` in its frontmatter.
pub fn publish_company_procedure_answering(env: &TestEnv, subscriptions: &str) {
    let docs = documented::project(
        env,
        "assistance-docs",
        &[
            (
                "instrukt.yaml",
                format!(
                    "schema_version: {}\nproject: assistance-docs\nmodules: {{todos: false}}\n",
                    instrukt_core::config::PROJECT_SCHEMA_VERSION
                ),
            ),
            (
                "docs/domain/assistance/procedure/company-assistance.md",
                documented::snippet(
                    "procedure",
                    "Company Assistance",
                    "Assist a company's people in their conversations.",
                    &format!("role: company-agent\n{subscriptions}"),
                    &[],
                    "Carry out the message that addresses you.\n",
                ),
            ),
        ],
    );
    documented::sync(env, &docs);
}

/// The home of [`COMPANY`] as [`company_home`] leaves it, with `settings` as
/// its declarations: written at once, for a test that starts where the
/// operator's commands have ended.
fn written_company_home(env: &TestEnv, settings: &str) {
    use instrukt_core::config::{COMPANY_SCHEMA_VERSION, SecretSource, set_secret_in};

    let home = Home::at_user_home(env.home().into());
    let slug = ProjectSlug::parse(COMPANY).unwrap();
    let dir = home.company_dir(&slug);
    // An onboarded company's home has its runtime project.
    env.place_company_project(COMPANY);
    let document = dir.join("company.yaml");
    let identity = format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: {COMPANY}\n");
    std::fs::write(&document, &identity).unwrap();
    // The document is there, so this only ignores what stays on the computer.
    instrukt_core::config::write_company_settings(&dir, &slug).unwrap();
    // A secret is stored for a valid company only, and this process knows no
    // connector kinds: the declarations follow.
    let source = SecretSource::Company(slug);
    set_secret_in(&home, &source, "SLACK_APP_TOKEN", APP_TOKEN).unwrap();
    set_secret_in(&home, &source, "SLACK_BOT_TOKEN", BOT_TOKEN).unwrap();
    std::fs::write(&document, format!("{identity}{settings}")).unwrap();
    env.git(&dir, ["init", "--quiet", "--initial-branch=main"]);
    env.git(&dir, ["add", ".gitignore", "company.yaml"]);
    env.git(&dir, ["commit", "--quiet", "-m", "init company"]);
}

/// The procedure of [`publish_company_procedure`] as its publication leaves
/// it, beside what the home already holds.
fn written_company_procedure(env: &TestEnv) {
    use instrukt_core::index::GlobalIndex;

    let home = Home::at_user_home(env.home().into());
    let path = "assistance/procedure/company-assistance.md";
    let description = "Assist a company's people in their conversations.";
    let snippet = home.root().join("docs").join(path);
    std::fs::create_dir_all(snippet.parent().unwrap()).unwrap();
    std::fs::write(
        snippet,
        documented::snippet(
            "procedure",
            "Company Assistance",
            description,
            "role: company-agent\n",
            &[],
            "Carry out the message that addresses you.\n",
        ),
    )
    .unwrap();
    let mut index = GlobalIndex::load(&home).unwrap().unwrap_or_default();
    index.snippets.push(
        serde_yaml_ng::from_str(&format!(
            "id: assistance/procedure/company-assistance\ndescription: {description}\ntype: procedure\nscope: global\ndomain: assistance\npath: {path}\nsource_project: assistance-docs\nrole: company-agent\n"
        ))
        .unwrap(),
    );
    std::fs::create_dir_all(home.state_dir()).unwrap();
    std::fs::write(home.index_file(), serde_yaml_ng::to_string(&index).unwrap()).unwrap();
}

impl Company {
    /// A company whose Slack connector declares `extra` fields, on a
    /// computer with conversations switched on.
    pub fn new(extra: &str) -> Self {
        Self::on(TestEnv::new(), "", "", extra)
    }

    /// The company on a computer whose global layer also sets `modules`
    /// (entries each led by `, `; history keeps its default unless one sets
    /// it) and holds `machine` settings, with the procedure its
    /// conversations start from published.
    pub fn on(env: TestEnv, modules: &str, machine: &str, extra: &str) -> Self {
        let company = Self::without_procedure(env, modules, machine, extra);
        company.publish_procedure();
        company
    }

    pub fn publish_procedure(&self) {
        publish_company_procedure(&self.env);
    }

    /// The company as [`Self::on`] makes it, without a local NATS server or
    /// global `nats:` declaration, for testing missing-transport withholding.
    pub fn without_nats(env: TestEnv, modules: &str, machine: &str, extra: &str) -> Self {
        let company = Self::with_fakes(env);
        let trimmed_modules = modules.trim_start_matches(", ").trim();
        let modules_line = if trimmed_modules.is_empty() {
            String::new()
        } else {
            format!("modules: {{{trimmed_modules}}}\n")
        };
        std::fs::write(
            company.env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {}\nrunner: {{runtime: t3}}\n{modules_line}{machine}",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            ),
        )
        .unwrap();
        written_company_home(&company.env, &slack_declarations(extra));
        company.publish_procedure();
        company
    }

    /// Starts a disposable local NATS server owned by this company fixture and
    /// returns the global `nats:` YAML block (provisioning its seed in
    /// `secrets.env`).
    pub fn attach_nats(&mut self) -> String {
        let server = common::nats::NatsServer::new();
        let decl = server.declaration(&self.env, None);
        self.nats = Some(server);
        decl
    }

    /// The company as [`Self::on`] makes it, on a computer where no
    /// procedure declares the role its conversations start under yet.
    pub fn without_procedure(env: TestEnv, modules: &str, machine: &str, extra: &str) -> Self {
        let mut company = Self::with_fakes(env);
        let nats_decl = if machine.contains("nats:") {
            String::new()
        } else {
            company.attach_nats()
        };
        std::fs::write(
            company.env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{{}}}\n{nats_decl}{machine}",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION,
                modules.trim_start_matches(", ")
            ),
        )
        .unwrap();
        written_company_home(&company.env, &slack_declarations(extra));
        company
    }

    /// Start independent stand-ins in the test home before applying settings.
    pub fn with_fakes(mut env: TestEnv) -> Self {
        let slack = FakeSlack::start();
        env.set_env("INSTRUKT_SLACK_API_URL", &slack.api_url);
        let store = T3Store::new(&env);
        let runtime = FakeT3::create(&env);
        Self {
            evidence: None,
            runner: None,
            nats: None,
            env,
            store,
            runtime,
            slack,
            turns: 0,
        }
    }

    /// The company as [`Self::new`] makes it, for a test that starts where
    /// configuration and publication have ended: history is off, and the
    /// procedure is there without the docs project that published it.
    pub fn prepared(extra: &str) -> Self {
        let company = Self::without_procedure(TestEnv::new(), ", history: false", "", extra);
        written_company_procedure(&company.env);
        company
    }

    /// Starts the long-lived runner and waits for its outward connection.
    pub fn run(&mut self) {
        let before = self.slack.connections();
        self.start_runner();
        wait("the connector's outward connection", || {
            self.slack.connections() > before
        });
    }

    pub fn start_runner(&mut self) {
        self.evidence = Some(conversing_evidence::register(
            self.env.instrukt_home(),
            self.env.log_dir(),
            self.nats.as_ref().map(|nats| nats.url.clone()),
        ));
        self.runner = Some(Running::spawn(
            self.env
                .instrukt_process(self.env.home())
                .arg("run")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
        ));
        std::fs::write(
            self.runtime.state_dir().join("runner-owner"),
            self.runner.as_ref().unwrap().child.id().to_string(),
        )
        .unwrap();
    }

    /// Whether the runner process is still running.
    pub fn runner_running(&mut self) -> bool {
        self.runner
            .as_mut()
            .is_some_and(|runner| runner.exited().is_none())
    }

    /// The runner process dies where it stands.
    pub fn runner_dies(&mut self) {
        self.runner = None;
    }

    /// Stops the runner as a service manager does (SIGTERM) and waits until
    /// its process has ended.
    pub fn stop_runner(&mut self) {
        self.runner.as_mut().unwrap().stop();
    }

    /// How many descriptors the running runner holds open on the folder
    /// `dir` itself. A kqueue watch of the folder holds one; reading files
    /// inside it holds none.
    pub fn runner_files_on(&self, dir: &std::path::Path) -> usize {
        let runner = self.runner.as_ref().unwrap();
        let dir = dir.canonicalize().unwrap();
        open_paths(runner.child.id())
            .iter()
            .filter(|path| **path == dir)
            .count()
    }

    /// Waits until published subscriptions are answered: their reader on a new
    /// computer takes up only what is recorded after it is on the server.
    pub fn wait_for_subscriptions(&self) {
        let machine = self.env.instrukt_home().join("state/machine-id");
        let nats = self.nats.as_ref().unwrap();
        wait("the subscriptions' reader", || {
            std::fs::read_to_string(&machine).is_ok_and(|computer| {
                nats.reader(
                    instrukt_runner::transport::EventScope::Local.stream(),
                    &format!("procedure-activation-{}", computer.trim()),
                )
                .is_some()
            })
        });
    }

    /// The agent sessions started so far.
    pub fn sessions(&self) -> Vec<String> {
        self.runtime.threads()
    }

    /// Sends a new question and waits for its native start.
    pub fn ask_and_wait_for_session(&self, question: &str) -> String {
        let before = self.sessions();
        self.slack
            .mention("C1", "USTEVEN", &format!("<@UAGENT> {question}"), None);
        self.wait_for_new_session(&before)
    }

    pub fn wait_for_new_session(&self, before: &[String]) -> String {
        let mut started = None;
        wait("the question's session", || {
            let after = self.sessions();
            if after.len() == before.len() + 1 {
                started = after.into_iter().find(|session| !before.contains(session));
            }
            started.is_some()
        });
        started.unwrap()
    }

    /// Whether `instrukt events status` names a failing readiness refresh.
    pub fn readiness_failing(&self) -> bool {
        common::t3_readiness::failing(&self.env)
    }

    /// How many times `t3 auth session issue` was launched, without the
    /// runner's watch, whose thread takes its session in its own time.
    pub fn issue_launches(&self) -> usize {
        self.runtime
            .calls()
            .iter()
            .filter(|call| {
                call.starts_with("auth session issue ")
                    && !call.contains("instrukt-run-watch")
                    && !call.contains("instrukt-pressure-watch")
            })
            .count()
    }

    /// The one session, once a message started it.
    pub fn session(&self) -> String {
        wait("the conversation's session", || {
            self.runtime.threads().len() == 1
        });
        self.runtime.threads().remove(0)
    }

    /// Sends an explicit member-visible reply via `instrukt company reply`
    /// while acting as `session`.
    pub fn reply(&self, session: &str, conversation: Option<&str>, text: &str) {
        let native = self.runtime.native_id(session);
        let here = self.env.path("");
        let mut args = vec!["company", "reply"];
        if let Some(conv) = conversation {
            args.extend(["--conversation", conv]);
        }
        args.extend(["--text", "-"]);
        self.env
            .instrukt(&here)
            .env("T3CODE_THREAD_ID", &native)
            .args(args)
            .write_stdin(text)
            .assert()
            .success();
    }

    /// Replies while acting as `session`, giving the person who is speaking
    /// the link to the agent's thread.
    pub fn thread_link_cmd(&self, session: &str, text: &str) -> assert_cmd::Command {
        let mut cmd = self.env.instrukt(&self.env.path(""));
        cmd.env("T3CODE_THREAD_ID", self.runtime.native_id(session))
            .args(["company", "reply", "--thread-link", "--text", text]);
        cmd
    }

    /// Lists full workspace members via `instrukt company members`.
    pub fn members_cmd(&self, session: Option<&str>, json: bool) -> assert_cmd::Command {
        let here = self.env.path("");
        let mut cmd = self.env.instrukt(&here);
        if let Some(session) = session {
            let native = self.runtime.native_id(session);
            cmd.env("T3CODE_THREAD_ID", &native);
        }
        cmd.args(["company", "members"]);
        if json {
            cmd.arg("--json");
        }
        cmd
    }

    /// Places a requested reaction via `instrukt company react`.
    pub fn react_cmd(&self, session: &str, message: &[&str]) -> assert_cmd::Command {
        let native = self.runtime.native_id(session);
        let mut cmd = self.env.instrukt(&self.env.path(""));
        cmd.env("T3CODE_THREAD_ID", &native)
            .args(["company", "react"])
            .args(message);
        cmd
    }

    /// Lists reachable joined channels via `instrukt company channels`.
    pub fn channels_cmd(&self, session: Option<&str>, json: bool) -> assert_cmd::Command {
        let here = self.env.path("");
        let mut cmd = self.env.instrukt(&here);
        if let Some(session) = session {
            let native = self.runtime.native_id(session);
            cmd.env("T3CODE_THREAD_ID", &native);
        }
        cmd.args(["company", "channels"]);
        if json {
            cmd.arg("--json");
        }
        cmd
    }

    /// Sends a direct outreach message via `instrukt company message`.
    pub fn message_cmd(
        &self,
        session: Option<&str>,
        to: &str,
        text: &str,
        json: bool,
    ) -> assert_cmd::Command {
        let here = self.env.path("");
        let mut cmd = self.env.instrukt(&here);
        if let Some(session) = session {
            let native = self.runtime.native_id(session);
            cmd.env("T3CODE_THREAD_ID", &native);
        }
        cmd.args(["company", "message", "--to", to, "--text", text]);
        if json {
            cmd.arg("--json");
        }
        cmd
    }

    /// Sends a first message via `instrukt company message --first`.
    pub fn first_message_cmd(&self, to: &str, text: &str) -> assert_cmd::Command {
        let mut cmd = self.message_cmd(None, to, text, false);
        cmd.args(["--first", "--company", COMPANY, "--connector", "slack"]);
        cmd
    }

    /// Schedules a native chat message via `instrukt company message --at`.
    pub fn message_at_cmd(
        &self,
        session: Option<&str>,
        to: &str,
        text: &str,
        at: &str,
        json: bool,
    ) -> assert_cmd::Command {
        let here = self.env.path("");
        let mut cmd = self.env.instrukt(&here);
        if let Some(session) = session {
            let native = self.runtime.native_id(session);
            cmd.env("T3CODE_THREAD_ID", &native);
        }
        cmd.args(["company", "message", "--to", to, "--text", text, "--at", at]);
        if json {
            cmd.arg("--json");
        }
        cmd
    }

    /// Lists pending native scheduled chat messages via `instrukt company scheduled list`.
    pub fn scheduled_list_cmd(
        &self,
        session: Option<&str>,
        to: Option<&str>,
        json: bool,
    ) -> assert_cmd::Command {
        let here = self.env.path("");
        let mut cmd = self.env.instrukt(&here);
        if let Some(session) = session {
            let native = self.runtime.native_id(session);
            cmd.env("T3CODE_THREAD_ID", &native);
        }
        cmd.args(["company", "scheduled", "list"]);
        if let Some(target) = to {
            cmd.args(["--to", target]);
        }
        if json {
            cmd.arg("--json");
        }
        cmd
    }

    /// Cancels a pending native scheduled chat message via `instrukt company scheduled cancel`.
    pub fn scheduled_cancel_cmd(
        &self,
        session: Option<&str>,
        id: &str,
        conversation: Option<&str>,
        json: bool,
    ) -> assert_cmd::Command {
        let here = self.env.path("");
        let mut cmd = self.env.instrukt(&here);
        if let Some(session) = session {
            let native = self.runtime.native_id(session);
            cmd.env("T3CODE_THREAD_ID", &native);
        }
        cmd.args(["company", "scheduled", "cancel", "--id", id]);
        if let Some(conv) = conversation {
            cmd.args(["--conversation", conv]);
        }
        if json {
            cmd.arg("--json");
        }
        cmd
    }

    /// Sets the active turn's curated member-visible status line via
    /// `instrukt company status` while acting as `session`.
    pub fn set_status_line(&self, session: &str, conversation: Option<&str>, text: &str) {
        let native = self.runtime.native_id(session);
        let here = self.env.path("");
        let mut args = vec!["company", "status"];
        if let Some(conv) = conversation {
            args.extend(["--conversation", conv]);
        }
        args.extend(["--text", text]);
        self.env
            .instrukt(&here)
            .env("T3CODE_THREAD_ID", &native)
            .args(args)
            .assert()
            .success();
    }

    /// Completes the active turn idle without invoking `instrukt company reply`,
    /// optionally recording raw assistant output in the fake thread to verify
    /// that raw output is never posted to members.
    pub fn finish_idle_without_reply(&mut self, session: &str, raw_output: Option<&str>) {
        let native = self.runtime.native_id(session);
        if let Some(raw) = raw_output {
            self.runtime.finish(&native, "idle", raw);
        } else {
            self.runtime.set_status(&native, "idle");
        }
    }

    /// Marks the active turn failed on the runtime projection.
    pub fn fail_turn(&mut self, session: &str) {
        let native = self.runtime.native_id(session);
        self.runtime.set_status(&native, "failed");
    }

    /// The runtime finishes the turn started by the session's `n`th input,
    /// answering with `reply` via explicit `instrukt company reply` (when
    /// `reply` is non-empty and not `"NOOP"`), and the session becomes idle.
    pub fn finish_turn(&mut self, session: &str, n: usize, reply: &str) {
        let native = self.runtime.native_id(session);
        let session = native.as_str();
        self.finish_projected_turn(session, n, reply);
    }

    /// Complete a turn in an already projected thread: calls
    /// `instrukt company reply` when `reply` is a real answer, then marks the
    /// runtime thread idle (`TurnState::Completed`).
    pub fn finish_projected_turn(&mut self, session: &str, n: usize, reply: &str) {
        let native = self.runtime.native_id(session);
        let session = native.as_str();
        self.turns += 1;
        if !reply.is_empty() && reply != "NOOP" {
            wait_for_binding(&self.env, session);
            let input = self.runtime.message(session, n);
            let explicit_conv = input.lines().find_map(|line| {
                line.strip_prefix("Reply command: instrukt company reply --conversation ")
                    .and_then(|rest| rest.split_whitespace().next())
                    .map(str::to_owned)
            });
            self.reply(session, explicit_conv.as_deref(), reply);
            self.runtime.set_status(session, "idle");
        } else {
            self.runtime.set_status(session, "idle");
        }
    }

    /// What the session's `n`th accepted input carries, as the registered
    /// vocabulary reads it: the member who addressed the agent, and who said
    /// each accompanying message and whether it was the agent's own post.
    pub fn delivered(&self, session: &str, n: usize) -> Delivered {
        let input = self.runtime.message(session, n);
        let spans = envelopes::segment(&input);
        let body = spans
            .iter()
            .find_map(|span| match span {
                Span::Member { body, .. } => Some(*body),
                _ => None,
            })
            .unwrap();
        let context = spans
            .iter()
            .find_map(|span| match span {
                Span::Context { body, .. } => envelopes::context_body(body),
                _ => None,
            })
            .unwrap();
        Delivered {
            left_out: context.left_out,
            empty: usize::from(body.is_empty())
                + context
                    .entries
                    .iter()
                    .filter(|entry| entry.chars == 0)
                    .count(),
            accompanying: context.entries.len(),
            members: spans
                .iter()
                .filter(|span| matches!(span, Span::Member { .. }))
                .count(),
        }
    }

    /// Member-visible answers in posting order, excluding availability notices.
    pub fn answer_bodies(&self) -> Vec<String> {
        self.slack
            .posts()
            .into_iter()
            .filter_map(|post| post.markdown.or(post.text))
            .filter(|text| {
                !text
                    .split_once(' ')
                    .is_some_and(|(_, body)| body == instrukt_company::conversations::NOTICE)
            })
            .collect()
    }

    /// The session's first input whole, with the delivery's boundary token
    /// as a placeholder: what the session opens with.
    pub fn opening(&self, session: &str) -> String {
        self.delivered_input(session, 0)
    }

    pub fn delivered_input(&self, session: &str, n: usize) -> String {
        let input = self.runtime.message(session, n);
        let boundary = envelopes::segment(&input)
            .iter()
            .find_map(|span| match span {
                Span::Member { boundary, .. } => Some((*boundary).to_owned()),
                _ => None,
            })
            .unwrap();
        input.replace(&boundary, "[BOUNDARY]")
    }

    /// The session's `n`th input as the company's agent reads it, from its
    /// conversation context on, with the delivery's boundary token as a
    /// placeholder: what a snapshot of a delivered conversation records.
    pub fn input(&self, session: &str, n: usize) -> String {
        let input = self.delivered_input(session, n);
        let start = input.find("[Instrukt Conversation Context").unwrap();
        input[start..].to_owned()
    }

    /// Whether the session's `n`th input arrived while a turn was running,
    /// as the runtime recorded it on arrival; finishing a turn leaves this
    /// record as it was.
    pub fn queued(&self, session: &str, n: usize) -> bool {
        let thread: serde_json::Value = serde_json::from_slice(
            &std::fs::read(self.runtime.state_dir().join(format!("{session}.json"))).unwrap(),
        )
        .unwrap();
        thread["messages"][n]["busy"].as_bool().unwrap_or(false)
    }

    /// The operator's clock of this company's programs.
    fn now(&self) -> jiff::Timestamp {
        let Some(set) = self.env.injected("INSTRUKT_NOW") else {
            return jiff::Timestamp::now();
        };
        match set.strip_prefix('@') {
            Some(file) => std::fs::read_to_string(file)
                .unwrap()
                .trim()
                .parse()
                .unwrap(),
            None => set.parse().unwrap(),
        }
    }

    /// The conversations section of `instrukt events status`, read while the
    /// state database reads: what the operator is shown.
    pub fn conversations(&self) -> Conversations {
        serde_json::from_value(self.status()["conversations"].clone()).unwrap()
    }

    /// What that section is made from, read as the command reads it but in
    /// this process: for waits, since the command inspects the whole
    /// installation each time. It proves nothing of what the operator sees.
    pub fn recorded_conversations(&self) -> Conversations {
        let home = Home::at_user_home(self.env.home().into());
        let admitted = instrukt_core::config::Admitted::load(&home).ok();
        let status = instrukt_company::conversations::status_at(
            &home,
            self.now(),
            admitted.as_ref().map(|candidate| &candidate.generation),
        )
        .unwrap();
        Conversations {
            connectors: status.connectors,
            conversations: status.conversations.unwrap(),
        }
    }

    /// `instrukt events status --json`.
    pub fn status(&self) -> serde_json::Value {
        let out = self
            .env
            .run(self.env.home(), ["events", "status", "--json"])
            .success();
        serde_json::from_slice(&out.get_output().stdout).unwrap()
    }

    pub fn company(&self) -> ProjectSlug {
        ProjectSlug::parse(COMPANY).unwrap()
    }

    /// Ends the runner the way a signal does, with no chance to record it.
    pub fn kill_runner(&mut self) {
        drop(self.runner.take());
    }
}

/// The conversations section of `instrukt events status` while the state
/// database reads, its conversations known.
#[derive(Debug, serde::Deserialize)]
pub struct Conversations {
    pub connectors: Vec<ConnectorStatus>,
    pub conversations: Vec<ConversationStatus>,
}

/// Applies `settings` to the global configuration layer through the
/// configuration verbs.
pub fn patch_global(env: &TestEnv, settings: &str) {
    let here = env.path("");
    let revision = env
        .run(&here, ["config", "get", "--global", "--revision"])
        .success();
    let revision = String::from_utf8(revision.get_output().stdout.clone()).unwrap();
    env.run(
        &here,
        [
            "config",
            "patch",
            "--global",
            "--revision",
            revision.trim(),
            "--yaml",
            settings,
        ],
    )
    .success();
}

/// One validated multipart transcription request captured by [`TranscriptionStub`].
#[derive(Debug, Clone)]
pub struct TranscriptionRequest {
    pub file_bytes: Vec<u8>,
}

struct StubReply {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

struct StubPolicy {
    expected_bearer: Option<String>,
    expected_model: Option<String>,
}

struct ValidatedMultipart {
    file_bytes: Vec<u8>,
}

async fn validate_multipart(
    content_type: &str,
    body: Vec<u8>,
    expected_model: Option<&str>,
) -> Option<ValidatedMultipart> {
    let boundary = multer::parse_boundary(content_type).ok()?;
    let stream = futures_util::stream::once(async move {
        Ok::<multer::bytes::Bytes, std::convert::Infallible>(multer::bytes::Bytes::from(body))
    });
    let mut multipart = multer::Multipart::new(stream, boundary);
    let mut file_bytes: Option<Vec<u8>> = None;
    let mut model: Option<String> = None;
    let mut response_format: Option<String> = None;

    while let Some(field) = multipart.next_field().await.ok()? {
        match field.name() {
            Some("file") => {
                let has_filename = field.file_name().is_some_and(|f| !f.is_empty());
                let is_audio = field
                    .content_type()
                    .is_some_and(|ct| ct.type_().as_str() == "audio");
                let bytes = field.bytes().await.ok()?;
                if !has_filename || !is_audio || bytes.is_empty() {
                    return None;
                }
                file_bytes = Some(bytes.to_vec());
            }
            Some("model") => {
                model = Some(field.text().await.ok()?.trim().to_owned());
            }
            Some("response_format") => {
                response_format = Some(field.text().await.ok()?.trim().to_owned());
            }
            _ => {
                let _ = field.bytes().await.ok()?;
            }
        }
    }

    let model = model.filter(|m| !m.is_empty())?;
    if expected_model.is_some_and(|expected| expected != model) {
        return None;
    }
    if response_format.as_deref() != Some("json") {
        return None;
    }
    Some(ValidatedMultipart {
        file_bytes: file_bytes?,
    })
}

/// Programmable loopback OpenAI-compatible audio transcription endpoint for
/// real-binary integration scenarios. Enforces `POST /v1/audio/transcriptions`,
/// expected Bearer authorization, and multipart `file`, `model`, and
/// `response_format=json` fields decoded with `multer`.
pub struct TranscriptionStub {
    base_url: String,
    policy: std::sync::Arc<std::sync::Mutex<StubPolicy>>,
    replies: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<StubReply>>>,
    requests: std::sync::Arc<std::sync::Mutex<Vec<TranscriptionRequest>>>,
    server: std::sync::Arc<tiny_http::Server>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl TranscriptionStub {
    pub fn start() -> Self {
        let server = std::sync::Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let base_url = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
        let policy = std::sync::Arc::new(std::sync::Mutex::new(StubPolicy {
            expected_bearer: None,
            expected_model: None,
        }));
        let replies = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let server_bg = std::sync::Arc::clone(&server);
        let policy_bg = std::sync::Arc::clone(&policy);
        let replies_bg = std::sync::Arc::clone(&replies);
        let requests_bg = std::sync::Arc::clone(&requests);
        let handle = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            for mut req in server_bg.incoming_requests() {
                let mut body = Vec::new();
                let _ = req.as_reader().read_to_end(&mut body);
                let authorization = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map(|h| h.value.as_str().to_owned());
                let content_type = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Content-Type"))
                    .map(|h| h.value.as_str().to_owned())
                    .unwrap_or_default();
                let (expected_bearer, expected_model) = {
                    let p = policy_bg.lock().unwrap();
                    (p.expected_bearer.clone(), p.expected_model.clone())
                };
                let reply = if req.method() != &tiny_http::Method::Post
                    || req.url() != "/v1/audio/transcriptions"
                {
                    StubReply {
                        status: 404,
                        content_type: "application/json",
                        body: br#"{"error":"not found"}"#.to_vec(),
                    }
                } else if authorization != expected_bearer.map(|token| format!("Bearer {token}")) {
                    StubReply {
                        status: 401,
                        content_type: "application/json",
                        body: br#"{"error":"unauthorized"}"#.to_vec(),
                    }
                } else if let Some(valid) = rt.block_on(validate_multipart(
                    &content_type,
                    body,
                    expected_model.as_deref(),
                )) {
                    requests_bg.lock().unwrap().push(TranscriptionRequest {
                        file_bytes: valid.file_bytes,
                    });
                    replies_bg.lock().unwrap().pop_front().unwrap_or(StubReply {
                        status: 500,
                        content_type: "text/plain",
                        body: b"unexpected transcription request".to_vec(),
                    })
                } else {
                    StubReply {
                        status: 400,
                        content_type: "application/json",
                        body: br#"{"error":"invalid multipart transcription request"}"#.to_vec(),
                    }
                };
                let response = tiny_http::Response::from_data(reply.body)
                    .with_status_code(reply.status)
                    .with_header(
                        tiny_http::Header::from_bytes("Content-Type", reply.content_type).unwrap(),
                    );
                let _ = req.respond(response);
            }
        });
        Self {
            base_url,
            policy,
            replies,
            requests,
            server,
            handle: Some(handle),
        }
    }

    pub fn expect_bearer(&self, token: Option<&str>) {
        self.policy.lock().unwrap().expected_bearer = token.map(str::to_owned);
    }

    pub fn expect_model(&self, model: &str) {
        self.policy.lock().unwrap().expected_model = Some(model.to_owned());
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn push_ok_transcript(&self, text: &str) {
        self.push_json(200, &serde_json::json!({"text": text}).to_string());
    }

    pub fn push_json(&self, status: u16, body: &str) {
        self.replies.lock().unwrap().push_back(StubReply {
            status,
            content_type: "application/json",
            body: body.as_bytes().to_vec(),
        });
    }

    pub fn requests(&self) -> Vec<TranscriptionRequest> {
        self.requests.lock().unwrap().clone()
    }

    pub fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

impl Drop for TranscriptionStub {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
