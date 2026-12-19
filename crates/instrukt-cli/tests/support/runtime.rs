//! The fake T3 host boundary shared by runner and work tests.
#![allow(clippy::unwrap_used, dead_code, reason = "isolated test setup")]
pub use super::t3::FakeT3;
use crate::common::TestEnv;
use std::path::Path;

pub struct FakeRuntime {
    pub name: String,
    fake: FakeT3,
}
impl FakeRuntime {
    pub fn new(env: &TestEnv, _name: &str, _link: bool) -> Self {
        Self {
            name: "t3".into(),
            fake: FakeT3::create(env),
        }
    }
    pub fn native_id(&self, id: &str) -> String {
        self.fake.native_id(id)
    }
    pub fn open_session(&self, id: &str) {
        let json = serde_json::json!({"runtimeMode":"full-access","interactionMode":"default","threadId":id,"projectId":"test","title":"Developer thread","checkout":"test","status":"waiting","providerInstanceId":"codex","model":"gpt-test","worktreePath":null,"branch":null,"pendingRequestCount":0,"archived":false,"messages":[]});
        std::fs::write(
            self.state_dir().join(format!("{id}.json")),
            serde_json::to_vec(&json).unwrap(),
        )
        .unwrap();
    }
    /// A developer's session `id`, opened by hand in `checkout`: it runs in
    /// the T3 project containing that checkout.
    pub fn open_session_in(&self, id: &str, checkout: &Path) {
        self.open_session(id);
        let project = self.fake.containing_project_id(checkout);
        self.fake.change(id, "projectId", project.into());
        self.fake
            .change(id, "checkout", checkout.to_string_lossy().as_ref().into());
    }
    pub fn start_without_printing_ids(&self) {
        self.fake.flag("silent-start", true);
    }
    pub fn kill_runner_on_next_start(&self) {
        self.fake.flag("die-after-start", true);
    }
    /// T3 reports a wait for input as a pending request on a running thread;
    /// any other state answers it.
    pub fn set_status(&self, id: &str, value: &str) {
        let (native, pending) = match value {
            "ended ok" => ("completed", 0),
            "ended failed" => ("failed", 0),
            "needs-input" => ("running", 1),
            other => (other, 0),
        };
        self.fake.set_status(id, native);
        self.fake.set_pending(id, pending);
    }
    pub fn finish(&self, id: &str, status: &str, text: &str) {
        self.fake.finish(id, status, text);
    }
    pub fn consume(&self, id: &str) {
        self.fake.consume(id);
    }
    pub fn archive(&self, id: &str) {
        self.fake.archive(id);
    }
    pub fn notifications(&self) -> Vec<String> {
        std::fs::read_to_string(self.state_dir().join("notifications"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
    pub fn input_log(&self, id: &str) -> String {
        self.fake.input_log(id)
    }
    pub fn message_count(&self, id: &str) -> usize {
        self.fake.message_count(id)
    }
    pub fn calls(&self) -> Vec<String> {
        self.fake.calls()
    }
    /// The thread operations among the calls: what was started, sent or
    /// read; readiness reads its provider snapshot on every wake.
    pub fn thread_calls(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|call| call.starts_with("thread "))
            .collect()
    }
    pub fn opening(&self, id: &str) -> String {
        self.fake.message(id, 0)
    }
    pub fn folder(&self, id: &str) -> std::path::PathBuf {
        self.fake.folder(id)
    }
    pub fn worktree(&self, id: &str) -> Option<std::path::PathBuf> {
        self.fake.worktree_if_present(id)
    }
    pub fn branch(&self, id: &str) -> Option<String> {
        self.fake.branch(id)
    }
    pub fn started_count(&self) -> usize {
        self.fake.threads().len()
    }
    pub fn sent_count(&self, id: &str) -> usize {
        self.fake.message_count(id) - 1
    }
    pub fn sent(&self, id: &str, n: usize) -> String {
        self.fake.message(id, n)
    }
    pub fn active_command_id(&self, id: &str) -> Option<String> {
        self.fake.active_command_id(id)
    }
    pub fn message_by_command_id(&self, id: &str, command_id: &str) -> Option<String> {
        self.fake.message_by_command_id(id, command_id)
    }
    pub fn state_dir(&self) -> &Path {
        self.fake.state_dir()
    }
    pub fn fake(&self) -> &FakeT3 {
        &self.fake
    }
}
pub fn global_layer(env: &TestEnv, modules: &str, runtimes: &[&FakeRuntime]) {
    global_layer_with(env, modules, runtimes, "");
}
pub fn global_layer_with(env: &TestEnv, modules: &str, runtimes: &[&FakeRuntime], extra: &str) {
    write_global_layer(env, modules, runtimes, extra, true);
}
pub fn global_layer_without_nats(
    env: &TestEnv,
    modules: &str,
    runtimes: &[&FakeRuntime],
    extra: &str,
) {
    write_global_layer(env, modules, runtimes, extra, false);
}
fn write_global_layer(
    env: &TestEnv,
    modules: &str,
    runtimes: &[&FakeRuntime],
    extra: &str,
    with_nats: bool,
) {
    let file = env.instrukt_home().join("instrukt.yaml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let notify = runtimes
        .first()
        .map(|rt| {
            format!(
                "  notify: >-\n    sh -c 'printf \"%s\\n\" \"$1\" >> \"$0\"' '{}'\n",
                rt.state_dir().join("notifications").display()
            )
        })
        .unwrap_or_default();
    let nats = if with_nats && !extra.contains("nats:") {
        env.nats_declaration()
    } else {
        String::new()
    };
    let llm = if !extra.contains("llm:") {
        "llm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n"
    } else {
        ""
    };
    let modules_line = if modules.trim().is_empty() {
        String::new()
    } else {
        format!("modules: {{{modules}}}\n")
    };
    let headroom = if extra.contains("disk_headroom_floor:") {
        ""
    } else {
        "  disk_headroom_floor: 1\n"
    };
    std::fs::write(
        file,
        format!(
            "schema_version: {}\n{modules_line}runner:\n  runtime: t3\n{headroom}{notify}{nats}{llm}{extra}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
}

/// A native launch result supplied to instrukt's record-only entry boundary.
pub struct NativePlacement<'a> {
    pub cwd: &'a Path,
    pub slug: &'a str,
    pub role: &'a str,
    pub session: &'a str,
}
pub fn placement_evidence(env: &TestEnv, request: &NativePlacement<'_>) -> String {
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let (id, project): (String, String) = db
        .query_row(
            "SELECT id,project FROM todos WHERE project='demo' AND slug=?1 AND status='active'",
            [request.slug],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    use instrukt_core::state_db::rusqlite::OptionalExtension as _;
    let active:Option<String>=db.query_row("SELECT semantic_key FROM session_bindings WHERE todo_id=?1 AND role=?2 AND released_at IS NULL ORDER BY attempt DESC LIMIT 1",instrukt_core::state_db::rusqlite::params![id,request.role],|row|row.get(0)).optional().unwrap();
    let number: u64 = db
        .query_row(
            "SELECT COALESCE(MAX(attempt),0)+1 FROM session_bindings WHERE todo_id=?1 AND role=?2",
            instrukt_core::state_db::rusqlite::params![id, request.role],
            |row| row.get(0),
        )
        .unwrap();
    let key = active
        .unwrap_or_else(|| instrukt_runner::keyed::todo_key(&project, &id, request.role, number));
    let head = env.git(request.cwd, ["rev-parse", "HEAD"]);
    let branch = env.git(request.cwd, ["branch", "--show-current"]);
    serde_json::json!({"title":FakeT3::create(env).title_if_present(request.session).unwrap_or_else(||format!("{} · {}",request.role,request.slug)),"session":format!("t3:{}",request.session),"key":key,"worktree":request.cwd,"branch":branch,"head":head,"source":"native launch/recorded-workspace fixture plus Git HEAD"}).to_string()
}
