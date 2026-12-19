#![allow(clippy::unwrap_used, reason = "temporary source fixtures")]
use crate::common::TestEnv;
use instrukt_core::state_db::rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Child, time::Duration};

/// How a write to T3's database waits while the other work streams: the
/// stream takes the database for a moment every millisecond, so the write is
/// tried again every millisecond, for up to 20 seconds, rather than on a
/// backoff the stream could outpace.
pub fn retry_soon(attempt: i32) -> bool {
    std::thread::sleep(Duration::from_millis(1));
    attempt < 20_000
}

pub struct T3Store {
    pub file: PathBuf,
    db: Connection,
}
impl T3Store {
    /// A computer whose T3 holds the seeded conversations: its machine id and
    /// global configuration, then T3's database.
    pub fn new(env: &TestEnv) -> Self {
        computer(env, "aaaaaaaaaaaaaaaa");
        std::fs::write(
            env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {}\nrunner: {{runtime: t3}}\n",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        Self::create(env)
    }
    /// T3 creates its database with the seeded conversations; nothing of
    /// instrukt's configuration changes.
    pub fn create(env: &TestEnv) -> Self {
        let file = env.home().join(".t3/userdata/statev2.sqlite");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut db = Connection::open(&file).unwrap();
        db.busy_handler(Some(retry_soon)).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL;
CREATE TABLE effect_sql_migrations(migration_id INTEGER PRIMARY KEY,name TEXT);
CREATE TABLE IF NOT EXISTS orchestration_command_receipts(command_id TEXT PRIMARY KEY,aggregate_kind TEXT,aggregate_id TEXT,command_type TEXT,status TEXT);
INSERT INTO effect_sql_migrations VALUES(79,'fixture');
CREATE TABLE projection_projects(project_id TEXT PRIMARY KEY,workspace_root TEXT NOT NULL,deleted_at TEXT);
CREATE TABLE orchestration_v2_projection_threads(thread_id TEXT PRIMARY KEY,project_id TEXT,title TEXT,created_at TEXT,updated_at TEXT,archived_at TEXT,deleted_at TEXT,payload_json TEXT);
CREATE TABLE orchestration_v2_projection_messages(message_id TEXT PRIMARY KEY,thread_id TEXT,role TEXT,streaming INTEGER,created_at TEXT,updated_at TEXT,payload_json TEXT);
CREATE TABLE orchestration_v2_projection_runs(run_id TEXT PRIMARY KEY,thread_id TEXT,status TEXT,requested_at TEXT,completed_at TEXT,payload_json TEXT);
CREATE TABLE orchestration_v2_projection_subagents(subagent_id TEXT PRIMARY KEY,thread_id TEXT,child_thread_id TEXT,updated_at TEXT,payload_json TEXT);
CREATE TABLE orchestration_v2_projection_turn_items(turn_item_id TEXT PRIMARY KEY,thread_id TEXT,ordinal INTEGER NOT NULL DEFAULT 0,type TEXT,status TEXT,updated_at TEXT,payload_json TEXT);").unwrap();
        let store = Self { file, db };
        store.thread("parent", None, None, "2026-11-08T10:00:00.000Z");
        store.thread("child", Some("parent"), None, "2026-11-08T10:00:00.000Z");
        store.message(
            "parent",
            "message-parent",
            "Keep the jewels searchable.",
            "2026-11-08T10:00:00.000Z",
            false,
        );
        store.message(
            "child",
            "message-child",
            "Keep the jewels searchable.",
            "2026-11-08T10:00:00.000Z",
            false,
        );
        store
    }
    pub fn thread(&self, id: &str, parent: Option<&str>, archive: Option<&str>, at: &str) {
        let payload = json!({"id":id,"projectId":"project","title":"Local jewels","lineage":{"parentThreadId":parent,"relationshipToParent":parent.map(|_|"subagent")},"createdAt":at,"updatedAt":at,"archivedAt":archive,"deletedAt":null});
        self.db.execute("INSERT OR REPLACE INTO orchestration_v2_projection_threads VALUES(?1,'project','Local jewels',?2,?2,?3,NULL,?4)",params![id,at,archive,payload.to_string()]).unwrap();
    }
    #[allow(dead_code, reason = "used by the conversation presence scenarios")]
    pub fn unproject_thread(&self, id: &str) {
        self.db
            .execute(
                "DELETE FROM orchestration_v2_projection_threads WHERE thread_id=?1",
                [id],
            )
            .unwrap();
    }
    pub fn message(&self, thread: &str, id: &str, text: &str, at: &str, streaming: bool) {
        let payload = json!({"id":id,"threadId":thread,"role":"assistant","text":text,"createdAt":at,"updatedAt":at,"streaming":streaming,"runId":null,"nodeId":null,"attachments":[],"createdBy":"agent","creationSource":"provider"});
        self.db.execute("INSERT INTO orchestration_v2_projection_messages VALUES(?1,?2,'assistant',?3,?4,?4,?5) ON CONFLICT(message_id) DO UPDATE SET streaming=excluded.streaming,updated_at=excluded.updated_at,payload_json=excluded.payload_json",params![id,thread,streaming,at,payload.to_string()]).unwrap();
    }
    pub fn dialogue(&self, thread: &str, prefix: &str, human: &str, agent: &str) {
        let at = "2026-11-08T10:00:00.000Z";
        let run = format!("{prefix}-run");
        for (suffix, role, text, actor, origin) in [
            ("user", "user", human, "user", "web"),
            ("reply", "assistant", agent, "agent", "provider"),
        ] {
            let id = format!("{prefix}-{suffix}");
            let payload = json!({"id":id,"threadId":thread,"role":role,"text":text,"createdAt":at,"updatedAt":at,"streaming":false,"runId":run,"nodeId":null,"attachments":[],"createdBy":actor,"creationSource":origin});
            self.db.execute("INSERT INTO orchestration_v2_projection_messages VALUES(?1,?2,?3,0,?4,?4,?5) ON CONFLICT(message_id) DO UPDATE SET payload_json=excluded.payload_json",params![id,thread,role,at,payload.to_string()]).unwrap();
        }
    }
    pub fn native_records(&self) {
        let at = "2026-11-08T10:00:00.000Z";
        for (id, role, text, actor, origin) in [
            (
                "native-user-message",
                "user",
                "Useritemtoken text.",
                "user",
                "web",
            ),
            (
                "native-assistant-message",
                "assistant",
                "Assistantitemtoken text.",
                "agent",
                "provider",
            ),
        ] {
            let mut payload = json!({"id":id,"threadId":"child","runId":"native-run","nodeId":null,"role":role,"text":text,"createdAt":at,"updatedAt":at,"streaming":false,"attachments":[],"createdBy":actor,"creationSource":origin});
            if role == "user" {
                // Composer context T3 stores beside what the person wrote:
                // terminal lines they attached and a review comment on a diff.
                payload["context"] = json!({"version":1,"records":[
                    {"version":1,"contextId":"terminal-fixture","kind":"terminal","label":"Terminal 1 lines 1-2","terminalId":"terminal-1","terminalLabel":"Terminal 1","lineStart":1,"lineEnd":2,"text":"Terminalonlytoken printed."},
                    {"version":1,"contextId":"review-comment-fixture","kind":"review-comment","label":"src/lib.rs lines 3-4","sectionId":"working-tree","sectionTitle":"Working tree","filePath":"src/lib.rs","startIndex":3,"endIndex":4,"rangeLabel":"Lines 3-4","text":"Keep this comment.","diff":"+Diffonlytoken added line"},
                    {"version":1,"contextId":"annotation-fixture","kind":"preview-annotation","label":"Fixture page","annotationId":"annotation-1","pageUrl":"http://localhost:3000/","pageTitle":"Fixture page","comment":"Make this button bigger.","targetSummary":"1 selected element","styleChanges":[],"elements":[{"pageUrl":"http://localhost:3000/","pageTitle":"Fixture page","tagName":"button","selector":"#save","htmlPreview":"<button id=\"save\">Htmlonlytoken</button>","componentName":"SaveButton","source":null,"styles":"color: red;"}],"elementIds":["element-1"],"styleChangeDetails":[]},
                    {"version":1,"contextId":"element-fixture","kind":"element","label":"button#save","pageUrl":"http://localhost:3000/","pageTitle":"Fixture page","tagName":"button","selector":"#save","htmlPreview":"<button id=\"save\">Htmlonlytoken</button>","componentName":"SaveButton","source":null,"styles":"color: red;"}
                ]});
            }
            self.db.execute("INSERT INTO orchestration_v2_projection_messages VALUES(?1,'child',?2,0,?3,?3,?4)",params![id,role,at,payload.to_string()]).unwrap();
        }
        let run = json!({"id":"native-run","threadId":"child","ordinal":1,"providerInstanceId":"fixture","modelSelection":{"instanceId":"fixture","model":"fixture"},"providerThreadId":null,"userMessageId":"native-user-message","rootNodeId":null,"activeAttemptId":null,"status":"completed","requestedAt":at,"startedAt":at,"completedAt":at,"checkpointId":null,"contextHandoffId":null});
        self.db.execute("INSERT INTO orchestration_v2_projection_runs VALUES('native-run','child','completed',?1,?1,?2)",params![at,run.to_string()]).unwrap();
        let subagent = json!({"id":"native-subagent","threadId":"child","runId":"native-run","parentNodeId":"root","origin":"provider_native","createdBy":"agent","driver":"codex","providerInstanceId":"fixture","providerThreadId":null,"childThreadId":null,"nativeTaskRef":null,"prompt":"Fixture work","title":null,"model":null,"status":"completed","result":"Subagenttoken result.","startedAt":at,"completedAt":at,"updatedAt":at});
        self.db.execute("INSERT INTO orchestration_v2_projection_subagents VALUES('native-subagent','child',NULL,?1,?2)",params![at,subagent.to_string()]).unwrap();
        for (ordinal, kind, text) in [
            (0, "user_message", "Useritemtoken text."),
            (1, "assistant_message", "Assistantitemtoken text."),
            (2, "command_execution", "Toolitemtoken output."),
            (3, "reasoning", "Reasonitemtoken text."),
        ] {
            let id = format!("native-item-{ordinal}");
            let mut item = json!({"id":id,"threadId":"child","runId":"native-run","nodeId":null,"providerThreadId":null,"providerTurnId":null,"nativeItemRef":null,"parentItemId":null,"ordinal":ordinal,"status":"completed","title":null,"startedAt":at,"completedAt":at,"updatedAt":at,"type":kind});
            if kind == "command_execution" {
                item["input"] = json!("fixture command");
                item["output"] = json!(text);
                item["exitCode"] = json!(0);
            } else {
                item["text"] = json!(text);
            }
            if kind == "user_message" {
                item["messageId"] = json!("native-user-message");
                item["createdBy"] = json!("user");
                item["creationSource"] = json!("web");
                item["inputIntent"] = json!("turn_start");
                item["attachments"] = json!([]);
            }
            if kind == "assistant_message" {
                item["messageId"] = json!("native-assistant-message");
                item["streaming"] = json!(false);
            }
            if kind == "reasoning" {
                item["streaming"] = json!(false);
            }
            self.db.execute("INSERT INTO orchestration_v2_projection_turn_items(turn_item_id,thread_id,type,status,updated_at,payload_json) VALUES(?1,'child',?2,'completed',?3,?4)",params![id,kind,at,item.to_string()]).unwrap();
        }
    }
    /// T3 changes a row of each of its run, subagent and turn-item tables
    /// for `child`, and nothing else of it.
    #[allow(dead_code, reason = "used by the history scenarios")]
    /// T3's run, subagent and turn-item tables are gone.
    #[allow(dead_code, reason = "used by the history scenarios")]
    /// T3's server writes two notifications into `child`: its report that a
    /// background command finished, with the command's output, and a
    /// delegated task's result whose own words open as such a report does.
    #[allow(dead_code, reason = "used by the history scenarios")]
    pub fn background_reports(&self) {
        let at = "2026-11-08T10:30:00.000Z";
        for (id, text, source) in [
            (
                "background-command-report",
                "Background command completed (exit 0): make check\n\nOutput tail:\nShelloutputtoken printed",
                json!({"kind":"background_command"}),
            ),
            (
                "delegated-task-report",
                "Background command completed: Delegatedresulttoken done.",
                json!({"kind":"delegated_task","taskIds":["node-fixture"]}),
            ),
        ] {
            let payload = json!({"id":id,"threadId":"child","runId":null,"nodeId":null,"role":"user","text":text,"createdAt":at,"updatedAt":at,"streaming":false,"attachments":[],"createdBy":"agent","creationSource":"server","notification":{"source":source,"outcome":"completed","summary":"Background work finished"}});
            self.db.execute("INSERT INTO orchestration_v2_projection_messages VALUES(?1,'child','user',0,?2,?2,?3)",params![id,at,payload.to_string()]).unwrap();
        }
    }
    #[allow(
        dead_code,
        reason = "completed turns are used by the shared relay scenarios"
    )]
    pub fn turn(&self, thread: &str, id: &str, order: u64, human: &str, agent: &str) {
        self.terminal_turn(thread, id, order, human, Some(agent), "completed", false);
    }

    #[allow(
        dead_code,
        reason = "failed turns are used by the conversation scenarios"
    )]
    pub fn failed_turn(&self, thread: &str, id: &str, order: u64, human: &str) {
        self.terminal_turn(thread, id, order, human, None, "failed", false);
    }

    #[allow(dead_code, reason = "used by the conversation answer scenarios")]
    pub fn streaming_turn(&self, thread: &str, id: &str, order: u64, human: &str, agent: &str) {
        self.terminal_turn(thread, id, order, human, Some(agent), "completed", true);
    }

    #[allow(dead_code, reason = "used by the conversation answer scenarios")]
    pub fn failed_turn_with_progress(
        &self,
        thread: &str,
        id: &str,
        order: u64,
        human: &str,
        progress: &str,
    ) {
        self.terminal_turn(thread, id, order, human, Some(progress), "failed", false);
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "native fixture dimensions are independent"
    )]
    fn terminal_turn(
        &self,
        thread: &str,
        id: &str,
        order: u64,
        human: &str,
        agent: Option<&str>,
        status: &str,
        streaming_reply: bool,
    ) {
        let at = "2026-11-08T10:00:00.000Z";
        let tx = self.db.unchecked_transaction().unwrap();
        let user = format!("{id}-user");
        let reply = format!("{id}-reply");
        for (message, role, text, ordinal) in std::iter::once((&user, "user", human, 0))
            .chain(agent.map(|text| (&reply, "assistant", text, 1)))
        {
            let streaming = role == "assistant" && streaming_reply;
            let native = json!({"id":message,"threadId":thread,"runId":id,"role":role,"text":text,"streaming":streaming,"createdAt":at,"updatedAt":at,"createdBy":if role=="user"{"user"}else{"agent"},"creationSource":if role=="user"{"web"}else{"provider"},"attachments":[]});
            tx.execute(
                "INSERT INTO orchestration_v2_projection_messages VALUES(?1,?2,?3,?4,?5,?5,?6)",
                params![message, thread, role, streaming, at, native.to_string()],
            )
            .unwrap();
            let item_id = format!("{id}-item-{ordinal}");
            let kind = if role == "user" {
                "user_message"
            } else {
                "assistant_message"
            };
            let item = json!({"id":item_id,"threadId":thread,"runId":id,"type":kind,"messageId":message,"ordinal":ordinal,"status":"completed","streaming":false,"text":text,"createdAt":at,"updatedAt":at,"completedAt":at});
            tx.execute("INSERT INTO orchestration_v2_projection_turn_items(turn_item_id,thread_id,type,status,updated_at,payload_json) VALUES(?1,?2,?3,'completed',?4,?5)",params![item_id,thread,kind,at,item.to_string()]).unwrap();
        }
        let run = json!({"id":id,"threadId":thread,"ordinal":order,"providerInstanceId":"fixture","modelSelection":{"instanceId":"fixture","model":"fixture"},"userMessageId":user,"status":status,"requestedAt":at,"completedAt":at});
        tx.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES(?1,?2,?3,?4,?4,?5)",
            params![id, thread, status, at, run.to_string()],
        )
        .unwrap();
        tx.commit().unwrap();
    }
    /// The messages whose id begins with `prefix` leave T3's projection, kept
    /// aside until [`T3Store::show_messages`] puts them back.
    #[allow(dead_code, reason = "used by the conversation scenarios")]
    pub fn hide_messages(&self, prefix: &str) {
        let pattern = format!("{prefix}%");
        self.db.execute_batch("CREATE TABLE IF NOT EXISTS hidden_messages AS SELECT * FROM orchestration_v2_projection_messages WHERE 0;").unwrap();
        self.db.execute("INSERT INTO hidden_messages SELECT * FROM orchestration_v2_projection_messages WHERE message_id LIKE ?1", [&pattern]).unwrap();
        self.db
            .execute(
                "DELETE FROM orchestration_v2_projection_messages WHERE message_id LIKE ?1",
                [&pattern],
            )
            .unwrap();
    }
    /// Puts back the messages [`T3Store::hide_messages`] kept aside; they
    /// stay kept aside, so putting them back again is harmless.
    #[allow(dead_code, reason = "used by the conversation scenarios")]
    pub fn show_messages(&self) {
        self.db.execute_batch("INSERT OR REPLACE INTO orchestration_v2_projection_messages SELECT * FROM hidden_messages;").unwrap();
    }
    /// Keep the WAL writer's exclusive lock across commits, so a native
    /// wake can reach a relay that cannot read the just-written data.
    #[allow(dead_code, reason = "used by the conversation scenarios")]
    pub fn exclude_readers(&self) {
        self.db
            .execute_batch("PRAGMA locking_mode=EXCLUSIVE")
            .unwrap();
    }

    /// Return to shared WAL access without writing another projection row.
    #[allow(dead_code, reason = "used by the conversation scenarios")]
    pub fn let_readers_in(&self) {
        self.db
            .execute_batch(
                "PRAGMA locking_mode=NORMAL; BEGIN; SELECT 1 FROM effect_sql_migrations; COMMIT",
            )
            .unwrap();
    }

    /// The agent writes `text` in the running turn `run` of `thread`: an
    /// assistant message T3 records in that turn, `ordinal` among its items.
    #[allow(dead_code, reason = "used by the conversation scenarios")]
    pub fn agent_writes(&self, thread: &str, run: &str, ordinal: u64, text: &str) {
        let at = "2026-11-08T10:00:00.000Z";
        let id = format!("{run}-written-{ordinal}");
        let message = json!({"id":id,"threadId":thread,"runId":run,"role":"assistant","text":text,"streaming":false,"createdAt":at,"updatedAt":at,"createdBy":"agent","creationSource":"provider","attachments":[]});
        let item = json!({"id":id,"threadId":thread,"runId":run,"type":"assistant_message","messageId":id,"ordinal":ordinal,"status":"completed","streaming":false,"text":text,"createdAt":at,"updatedAt":at,"completedAt":at});
        let tx = self.db.unchecked_transaction().unwrap();
        tx.execute(
            "INSERT INTO orchestration_v2_projection_messages VALUES(?1,?2,'assistant',0,?3,?3,?4)",
            params![id, thread, at, message.to_string()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO orchestration_v2_projection_turn_items(turn_item_id,thread_id,type,status,updated_at,payload_json) VALUES(?1,?2,'assistant_message','completed',?3,?4)",
            params![id, thread, at, item.to_string()],
        )
        .unwrap();
        tx.commit().unwrap();
    }
    /// Other work on the computer: `count` finished threads beside the
    /// scenario's own, each saying `said`, and one more whose answer is
    /// still streaming; [`Elsewhere::stream`] keeps rewriting it until
    /// [`Elsewhere::settle`], after which it says `said` too.
    #[allow(dead_code, reason = "shared by the source-reading scenarios")]
    pub fn elsewhere(&self, count: usize, said: &str) -> Elsewhere {
        let tx = self.db.unchecked_transaction().unwrap();
        let threads = (0..count)
            .map(|n| (format!("elsewhere-{n:04}"), false))
            .chain([(STREAMING.to_owned(), true)]);
        for (thread, streaming) in threads {
            let payload = json!({"id":thread,"projectId":"project","title":"Elsewhere","lineage":{"parentThreadId":null,"relationshipToParent":null},"createdAt":ELSEWHERE_AT,"updatedAt":ELSEWHERE_AT,"archivedAt":null,"deletedAt":null});
            tx.execute("INSERT INTO orchestration_v2_projection_threads VALUES(?1,'project','Elsewhere',?2,?2,NULL,NULL,?3)",params![thread,ELSEWHERE_AT,payload.to_string()]).unwrap();
            let message = if streaming {
                STREAMING_ANSWER.to_owned()
            } else {
                format!("{thread}-message")
            };
            let payload = json!({"id":message,"threadId":thread,"role":"assistant","text":said,"createdAt":ELSEWHERE_AT,"updatedAt":ELSEWHERE_AT,"streaming":streaming,"runId":null,"nodeId":null,"attachments":[],"createdBy":"agent","creationSource":"provider"});
            tx.execute("INSERT INTO orchestration_v2_projection_messages VALUES(?1,?2,'assistant',?3,?4,?4,?5)",params![message,thread,streaming,ELSEWHERE_AT,payload.to_string()]).unwrap();
        }
        tx.commit().unwrap();
        Elsewhere {
            file: self.file.clone(),
            said: said.to_owned(),
            stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            writer: None,
            deltas: 0,
        }
    }
    pub fn remove_threads(&self) {
        self.db.execute_batch("DELETE FROM orchestration_v2_projection_messages;DELETE FROM orchestration_v2_projection_threads;").unwrap();
    }
    /// T3's database removed: the connection closed and the database, its
    /// WAL and its shared memory deleted.
    pub fn remove(self) {
        let Self { file, db } = self;
        db.close().unwrap();
        for suffix in ["", "-wal", "-shm"] {
            let path = std::path::PathBuf::from(format!("{}{suffix}", file.display()));
            if path.exists() {
                std::fs::remove_file(path).unwrap();
            }
        }
    }
}

const ELSEWHERE_AT: &str = "2026-11-08T09:00:00.000Z";
const STREAMING: &str = "elsewhere-streaming";
const STREAMING_ANSWER: &str = "elsewhere-answer";

/// The other work of [`T3Store::elsewhere`]; dropping it settles its stream.
pub struct Elsewhere {
    file: PathBuf,
    said: String,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    writer: Option<std::thread::JoinHandle<()>>,
    deltas: u64,
}
#[allow(dead_code, reason = "shared by the source-reading scenarios")]
impl Elsewhere {
    /// The streaming answer keeps changing, as a provider's deltas do,
    /// until [`Self::settle`].
    pub fn stream(&mut self) {
        if self.writer.is_some() {
            return;
        }
        self.stop.store(false, std::sync::atomic::Ordering::Relaxed);
        let stopping = self.stop.clone();
        let file = self.file.clone();
        let said = self.said.clone();
        self.writer = Some(std::thread::spawn(move || {
            let db = Connection::open(&file).unwrap();
            let mut n = 0_u64;
            while !stopping.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                delta(&db, &format!("{said} {n}"), true);
                // Paces the stream like a provider's deltas.
                std::thread::sleep(Duration::from_millis(1));
            }
        }));
    }
    /// One more delta of the streaming answer, now.
    pub fn nudge(&mut self) {
        self.deltas += 1;
        let db = Connection::open(&self.file).unwrap();
        delta(&db, &format!("{} nudged {}", self.said, self.deltas), true);
    }
    /// Stops the stream; its answer is finished and says what the others say.
    pub fn settle(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(writer) = self.writer.take() {
            writer.join().unwrap();
        }
        let db = Connection::open(&self.file).unwrap();
        delta(&db, &self.said, false);
    }
}
impl Drop for Elsewhere {
    /// The stream always stops and its writer is reaped; a failing test
    /// only skips the finished answer, and nothing here panics again while
    /// it unwinds.
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(writer) = self.writer.take() {
                let _ = writer.join();
            }
        } else {
            self.settle();
        }
    }
}
fn delta(db: &Connection, text: &str, streaming: bool) {
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    let payload = json!({"id":STREAMING_ANSWER,"threadId":STREAMING,"role":"assistant","text":text,"createdAt":ELSEWHERE_AT,"updatedAt":ELSEWHERE_AT,"streaming":streaming,"runId":null,"nodeId":null,"attachments":[],"createdBy":"agent","creationSource":"provider"});
    db.execute(
        "UPDATE orchestration_v2_projection_messages SET streaming=?1,payload_json=?2 WHERE message_id=?3",
        params![streaming, payload.to_string(), STREAMING_ANSWER],
    )
    .unwrap();
}

pub fn computer(env: &TestEnv, id: &str) {
    std::fs::create_dir_all(env.instrukt_home().join("state")).unwrap();
    std::fs::write(env.instrukt_home().join("state/machine-id"), id).unwrap();
}

pub fn configure_cluster(env: &TestEnv, cluster: &crate::common::nats::NatsServer) {
    let declared = cluster.declaration(env, None);
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{runtime: t3}}\n{declared}",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
}
pub struct Runner(Child);
impl Drop for Runner {
    fn drop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
        }
        self.0.wait().unwrap();
    }
}
impl Runner {
    /// The runner process this fixture started, still running and the same
    /// process (its pid).
    pub fn running(&mut self) -> Option<u32> {
        self.0.try_wait().unwrap().is_none().then(|| self.0.id())
    }
}
pub fn local_runner(env: &TestEnv) -> Runner {
    let child = env
        .command(
            std::path::Path::new(env!("CARGO_BIN_EXE_instrukt")),
            env.home(),
        )
        .arg("run")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    Runner(child)
}

pub fn runner(env: &TestEnv) -> Runner {
    let mut runner = local_runner(env);
    let child = &mut runner.0;
    // The query worker is ready once its request queue exists on the cluster
    // endpoint: requests sent from then on wait there for it.
    let cluster = cluster_client(env);
    crate::common::wait_until("history responder startup", Duration::from_secs(15), || {
        let queue = format!(
            "fleet-history-{}",
            std::fs::read_to_string(env.instrukt_home().join("state/machine-id"))
                .unwrap()
                .trim()
        );
        if cluster
            .consumer_info("INSTRUKT_FLEET", &queue)
            .unwrap()
            .is_some()
        {
            return true;
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "history runner stopped before readiness"
        );
        false
    });
    runner
}

/// Joins the computer of `env` to the cluster NATS server `cluster`, keeping
/// its global layer, with the machine id `id`.
pub fn join_cluster(env: &TestEnv, cluster: &crate::common::nats::NatsServer, id: &str) {
    computer(env, id);
    let path = env.instrukt_home().join("instrukt.yaml");
    let mut global = std::fs::read_to_string(&path).unwrap();
    global.push_str(&cluster.declaration(env, None));
    std::fs::write(path, global).unwrap();
}

/// A client of the NATS server `env`'s global layer names as its endpoint.
pub fn cluster_client(env: &TestEnv) -> instrukt_runner::transport::NatsClient {
    let config: Value = serde_yaml_ng::from_str(
        &std::fs::read_to_string(env.instrukt_home().join("instrukt.yaml")).unwrap(),
    )
    .unwrap();
    crate::common::nats::client(config["nats"]["local"]["url"].as_str().unwrap())
}

/// `instrukt run` on `env`'s computer, once its evaluation responder has
/// written its entry on the fleet membership record.
pub fn evaluation_runner(env: &TestEnv) -> Runner {
    let mut child = env
        .command(
            std::path::Path::new(env!("CARGO_BIN_EXE_instrukt")),
            env.home(),
        )
        .arg("run")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let cluster = cluster_client(env);
    let id = std::fs::read_to_string(env.instrukt_home().join("state/machine-id")).unwrap();
    crate::common::wait_until(
        "evaluation responder startup",
        Duration::from_secs(30),
        || {
            // The membership bucket exists once the first entry is kept.
            if cluster
                .entries("instrukt_fleet_members")
                .is_ok_and(|entries| entries.iter().any(|(key, _)| key == id.trim()))
            {
                return true;
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "evaluation runner stopped before it kept its membership entry"
            );
            false
        },
    );
    Runner(child)
}
