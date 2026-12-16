//! The history store `state/history.db`
//! (`project/instrukt/spec/feature/runner/history`, History store): its own
//! SQLite file on the state database's machinery, written only under the
//! history lock, the store's write-isolation unit. Only the upgrade boundary
//! (`migrate`) brings an earlier schema forward and reclaims schema-freed
//! space; ongoing maintenance opens current stores only, and reads use
//! sidecar-free snapshots without migrating. No history read or write opens
//! the state database or takes its writer lock.
#[cfg(test)]
use super::RetainedMessage;
use super::{
    _earlier::{self, Current, Earlier},
    _store, HistoryError,
};
use instrukt_core::{
    home::Home,
    state_db::{
        Migration, Schema, Store, StoreDb, StoreLock,
        rusqlite::{self, Connection, Transaction, params},
    },
};
use std::time::{Duration, Instant};

/// How long a history writer waits for another one holding the history lock.
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// The most conversations one batch of the migration converts.
const BATCH_ROWS: usize = 128;

/// Version 1: the final shape earlier builds kept in the state database,
/// with an import position that is absent until a first batch commits,
/// and the record of how far the move of that history has progressed.
const V1: &str = r#"
CREATE TABLE history_sources (
 source TEXT PRIMARY KEY, position INTEGER, imported INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE history_conversations (
 id INTEGER PRIMARY KEY, source TEXT NOT NULL, native_id TEXT NOT NULL, computer TEXT NOT NULL,
 title TEXT NOT NULL, parent TEXT, aliases TEXT NOT NULL, document TEXT NOT NULL,
 body TEXT NOT NULL, limitations TEXT NOT NULL, UNIQUE(source,native_id)
);
CREATE VIRTUAL TABLE history_fts USING fts5(title,body,content='history_conversations',content_rowid='id');
CREATE TRIGGER history_insert AFTER INSERT ON history_conversations BEGIN
 INSERT INTO history_fts(rowid,title,body) VALUES(new.id,new.title,new.body);
END;
CREATE TRIGGER history_delete AFTER DELETE ON history_conversations BEGIN
 INSERT INTO history_fts(history_fts,rowid,title,body) VALUES('delete',old.id,old.title,old.body);
END;
CREATE TRIGGER history_update AFTER UPDATE ON history_conversations BEGIN
 INSERT INTO history_fts(history_fts,rowid,title,body) VALUES('delete',old.id,old.title,old.body);
 INSERT INTO history_fts(rowid,title,body) VALUES(new.id,new.title,new.body);
END;
CREATE TABLE history_projection_records (
 source TEXT NOT NULL, projection TEXT NOT NULL, native_id TEXT NOT NULL,
 thread_id TEXT NOT NULL, updated_at TEXT NOT NULL, payload_json TEXT NOT NULL,
 PRIMARY KEY(source,projection,native_id)
);
CREATE INDEX history_projection_threads ON history_projection_records(source,thread_id);
CREATE TABLE history_source_positions (source TEXT PRIMARY KEY,position_json TEXT NOT NULL);
CREATE TABLE history_move (
 id INTEGER PRIMARY KEY CHECK(id=1),
 state TEXT NOT NULL CHECK(state IN ('copying','removal_pending','complete')),
 conversations INTEGER, records INTEGER
);
"#;

/// Version 2's tables: each retained text once, and the index reading its
/// text from them through a view, one entry per conversation.
const V2: &str = r#"
CREATE TABLE history_messages (
 id INTEGER PRIMARY KEY, conversation INTEGER NOT NULL REFERENCES history_conversations(id),
 native_id TEXT NOT NULL, role TEXT, text TEXT NOT NULL, created_at TEXT, updated_at TEXT,
 place TEXT, record TEXT, UNIQUE(conversation,native_id)
);
CREATE VIEW history_search(id,title,body) AS
 SELECT c.id,c.title,coalesce((SELECT group_concat(m.text,char(10)||char(10) ORDER BY m.created_at,m.native_id)
  FROM history_messages m WHERE m.conversation=c.id),'')
 FROM history_conversations c;
CREATE TABLE history_reclaim (id INTEGER PRIMARY KEY CHECK(id=1));
"#;

/// The history store's schema: version 1, the migration to version 2, and
/// the dialogue-selection, capture and maintenance tables after it.
const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(1),
    create: V1,
    migrations: &[
        Migration::Step(version_2),
        Migration::Sql(V3),
        Migration::Sql(
            "CREATE TABLE history_maintenance(source TEXT PRIMARY KEY,next_due INTEGER NOT NULL);",
        ),
        Migration::Sql("DROP TABLE IF EXISTS history_maintenance_outcomes;"),
    ],
};

/// Version 3: dialogue selection, revision-specific capture and requested
/// maintenance outcomes.
const V3: &str = r#"
CREATE TABLE history_captures (
 source TEXT NOT NULL,native_id TEXT NOT NULL,selection TEXT NOT NULL,
 complete INTEGER NOT NULL,coverage TEXT,PRIMARY KEY(source,native_id)
);
CREATE TABLE history_source_selections (source TEXT PRIMARY KEY,selection TEXT NOT NULL);
CREATE TABLE history_selection_move (id INTEGER PRIMARY KEY CHECK(id=1),revision TEXT NOT NULL,after_id INTEGER,complete INTEGER NOT NULL);
CREATE TABLE history_maintenance_outcomes (request TEXT PRIMARY KEY,outcome TEXT NOT NULL);
"#;

/// Version 2: every retained text stored once. In one transaction: each
/// conversation is converted by the kind of its source; the earlier records and searchable text are removed; the index
/// is rebuilt; and the space that freed is recorded to be reclaimed.
fn version_2(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let held: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM history_conversations) OR EXISTS(SELECT 1 FROM history_projection_records)",
        [],
        |r| r.get(0),
    )?;
    tx.execute_batch(
        "DROP TRIGGER history_insert; DROP TRIGGER history_delete; DROP TRIGGER history_update; DROP TABLE history_fts;",
    )?;
    tx.execute_batch(V2)?;
    let mut after = None;
    loop {
        let batch = {
            let mut statement = tx.prepare_cached(&format!(
                "{} WHERE ?1 IS NULL OR id>?1 ORDER BY id LIMIT ?2",
                _earlier::earlier_sql()
            ))?;
            statement
                .query_map(params![after, BATCH_ROWS as i64], Earlier::row)?
                .collect::<Result<Vec<_>, _>>()?
        };
        let Some(last) = batch.last().map(|c| c.id) else {
            break;
        };
        for earlier in &batch {
            let Current { document, texts } = _earlier::convert(tx, earlier)?;
            tx.execute(
                "UPDATE history_conversations SET document=?2 WHERE id=?1",
                params![earlier.id, document.to_string()],
            )?;
            _store::write_texts(tx, earlier.id, &texts)?;
        }
        after = Some(last);
    }
    tx.execute_batch(
        "DROP TABLE history_projection_records;
         ALTER TABLE history_conversations DROP COLUMN body;
         ALTER TABLE history_move DROP COLUMN records;
         CREATE VIRTUAL TABLE history_fts USING fts5(title,body,content='history_search',content_rowid='id');
         INSERT INTO history_fts(history_fts) VALUES('rebuild');",
    )?;
    if held {
        tx.execute("INSERT INTO history_reclaim(id) VALUES(1)", [])?;
    }
    Ok(())
}

pub(crate) fn store(home: &Home) -> Store {
    Store {
        name: "the history store",
        file: home.history_db_file(),
        lock: StoreLock::Exclusive(home.history_lock_file(), LOCK_TIMEOUT),
        schema: SCHEMA,
    }
}

/// Opens `state/history.db` for writing within maintenance's budget, creating
/// an absent store and reclaiming space a migration freed; an older store is
/// refused, directing to `instrukt install`. Dialogue-selection migration runs
/// from maintenance's drain, after this returns.
pub(super) fn open_with_budget(
    home: &Home,
    budget: &super::_maintenance::Budget,
) -> Result<StoreDb, HistoryError> {
    budget.check()?;
    let mut db = StoreDb::open(&store(home))?;
    budget.check()?;
    reclaim(&mut db)?;
    Ok(db)
}

/// The upgrade boundary's open of the history store: brought to the current
/// schema version, then the space that freed reclaimed, in that order.
pub(crate) fn migrate(home: &Home) -> Result<(), HistoryError> {
    let mut db = StoreDb::open_migrating(&store(home))?;
    reclaim(&mut db)?;
    Ok(())
}

/// Reclaims the space a migration freed while that is recorded pending,
/// and records it done once the rewrite has committed. A failure leaves it
/// pending for the next write-open.
pub(super) fn reclaim(db: &mut StoreDb) -> Result<(), HistoryError> {
    let pending: bool =
        db.conn()
            .query_row("SELECT EXISTS(SELECT 1 FROM history_reclaim)", [], |r| {
                r.get(0)
            })?;
    if !pending {
        return Ok(());
    }
    let started = Instant::now();
    db.reclaim()?;
    db.write(|tx| -> Result<(), HistoryError> {
        tx.execute("DELETE FROM history_reclaim", [])?;
        Ok(())
    })?;
    tracing::info!(
        event = "history_reclaimed",
        duration_ms = started.elapsed().as_millis() as u64,
        "the space a history store migration freed is reclaimed"
    );
    Ok(())
}

/// Strict query-only acquisition. The upgrade boundary advances the on-disk
/// schema; maintenance finishes dialogue-selection migration and reclaims space.
pub(super) fn inspect(home: &Home) -> Result<Option<Connection>, HistoryError> {
    let Some(conn) = snapshot(home)? else {
        return Ok(None);
    };
    let selected: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM history_selection_move WHERE complete=1)",
        [],
        |row| row.get(0),
    )?;
    if !selected {
        return Err(HistoryError::MaintenanceRequired);
    }
    let reclaim: bool =
        conn.query_row("SELECT EXISTS(SELECT 1 FROM history_reclaim)", [], |row| {
            row.get(0)
        })?;
    if reclaim {
        return Err(HistoryError::MaintenanceRequired);
    }
    Ok(Some(conn))
}

/// Sidecar-free snapshot read of `state/history.db`.
fn snapshot(home: &Home) -> Result<Option<Connection>, HistoryError> {
    Ok(store(home).read(instrukt_core::home::StoreAccess::Snapshot)?)
}

/// The messages that carry a role of conversation `thread` from `source`,
/// in order: one keyed read of a snapshot taken without the history lock,
/// which changes nothing on disk; a store at an earlier schema version is
/// brought forward in memory for it. `None` when no store exists or it has
/// not retained the conversation.
#[cfg(test)]
pub(super) fn retained_messages(
    home: &Home,
    source: &str,
    thread: &str,
) -> Result<Option<Vec<RetainedMessage>>, HistoryError> {
    let Some(conn) = store(home).read(instrukt_core::home::StoreAccess::Snapshot)? else {
        return Ok(None);
    };
    _store::messages(&conn, source, thread)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::runtime::cold_text::Role;
    use instrukt_core::config::{NativeCapabilities, RuntimeDeclaration};
    use instrukt_core::state_db::rusqlite::OpenFlags;
    use serde_json::Value;
    use std::path::Path;

    fn test_legacy_normalizer(message: &mut Value) -> bool {
        if matches!(
            message
                .pointer("/notification/source/kind")
                .and_then(Value::as_str),
            Some("command" | "background_command")
        ) {
            return false;
        }
        if let Some(records) = message
            .pointer_mut("/context/records")
            .and_then(Value::as_array_mut)
        {
            let remove = |holder: &mut Value, member: &str| {
                if let Some(holder) = holder.as_object_mut() {
                    holder.shift_remove(member);
                }
            };
            for record in records {
                match record["kind"].as_str() {
                    Some("terminal") => remove(record, "text"),
                    Some("review-comment") => remove(record, "diff"),
                    Some("element") => remove(record, "htmlPreview"),
                    Some("preview-annotation") => {
                        if let Some(elements) =
                            record.get_mut("elements").and_then(Value::as_array_mut)
                        {
                            for element in elements {
                                remove(element, "htmlPreview");
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        true
    }

    pub(crate) fn install_test_runtime() {
        static TEST_RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
            name: "t3",
            purges_threads: true,
            worktree_create: true,
            worktree_attach: true,
            cold_text_source: true,
            link: false,
            notify: false,
            unattended_agent_selection: true,
            native_capabilities: NativeCapabilities {
                shared_delegation: true,
                worktree_attach: true,
                agent_selection: true,
            },
            turn_files: None,
            shipped_yaml: "",
            legacy_history_normalizer: Some(test_legacy_normalizer),
        };
        static LIST: [&RuntimeDeclaration; 1] = [&TEST_RUNTIME];
        instrukt_core::config::install_runtime_declarations(&LIST);
    }

    fn raw(file: &Path) -> Connection {
        instrukt_core::fsx::open_database(file, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap()
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn found(home: &Home, query: &str) -> Vec<String> {
        let mut found: Vec<String> = _store::search_in(&raw(&home.history_db_file()), query, 1000)
            .unwrap()
            .into_iter()
            .map(|m| m.conversation)
            .collect();
        found.sort();
        found
    }

    /// Each runtime source's position, and each import's progress.
    type Bookkeeping = (Vec<(String, String)>, Vec<(String, Option<i64>, i64)>);

    fn bookkeeping(conn: &Connection) -> Bookkeeping {
        (
            conn.prepare(
                "SELECT source,position_json FROM history_source_positions ORDER BY source",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap(),
            conn.prepare("SELECT source,position,imported FROM history_sources ORDER BY source")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap(),
        )
    }

    /// One retained conversation of the frozen version 1 store, as its
    /// earlier row held it.
    struct Held {
        source: String,
        native_id: String,
        computer: String,
        parent: Option<String>,
        aliases: Vec<String>,
        document: Value,
    }

    #[test]
    fn a_version_1_store_comes_forward_with_each_text_once_and_nothing_tools_held() {
        install_test_runtime();
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let file = home.history_db_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let earlier = Connection::open(&file).unwrap();
        earlier
            .execute_batch(include_str!("history-store-v1.sql"))
            .unwrap();
        let held: Vec<Held> = earlier
            .prepare("SELECT source,native_id,computer,parent,aliases,document FROM history_conversations ORDER BY id")
            .unwrap()
            .query_map([], |r| {
                Ok(Held {
                    source: r.get(0)?,
                    native_id: r.get(1)?,
                    computer: r.get(2)?,
                    parent: r.get(3)?,
                    aliases: serde_json::from_str(&r.get::<_, String>(4)?).unwrap(),
                    document: serde_json::from_str(&r.get::<_, String>(5)?).unwrap(),
                })
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let kept = bookkeeping(&earlier);
        drop(earlier);
        let [runtime, transcript, sources, other] = held.as_slice() else {
            panic!("the fixture holds four conversations");
        };

        migrate(&home).unwrap();

        let db = raw(&file);
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            store(&home).version()
        );
        // Each conversation is found by its title and by a token of each of
        // its texts; text only tool, run and subagent records held is not.
        let by = |query: &str, conversation: &Held| {
            assert_eq!(
                found(&home, query),
                [conversation.native_id.as_str()],
                "{query}"
            );
        };
        by("Runtimetitle", runtime);
        by("Userwordtoken", runtime);
        by("Answertoken", runtime);
        by("Latertoken", runtime);
        by("Delegatedresulttoken", runtime);
        by("Transcripttitle", transcript);
        by("Transcripttoken", transcript);
        by("Sourcetitle", sources);
        by("Archivaltoken", sources);
        by("Sourcemessagetoken", sources);
        by("Sourcereplytoken", sources);
        by("Othertitle", other);
        by("Othertoken", other);
        assert!(found(&home, "Runtimetitle OR Mirrormessagetoken").len() == 1);
        assert!(
            found(
                &home,
                "Commandonlytoken OR Outputonlytoken OR Reasononlytoken OR Subagentonlytoken OR Runonlytoken OR Terminalonlytoken OR Diffonlytoken OR Htmlonlytoken OR Shelloutputtoken"
            )
            .is_empty()
        );
        // Each conversation keeps its computer, parent and archive aliases:
        // search reports them, and every earlier alias still finds its
        // conversation's document.
        for conversation in &held {
            let found = _store::search_in(
                &db,
                "Runtimetitle OR Transcripttitle OR Sourcetitle OR Othertitle",
                10,
            )
            .unwrap()
            .into_iter()
            .find(|m| m.conversation == conversation.native_id)
            .unwrap();
            assert_eq!(
                (&found.computer, &found.parent, &found.aliases),
                (
                    &conversation.computer,
                    &conversation.parent,
                    &conversation.aliases
                )
            );
            let by_id =
                _store::show_in(&db, &conversation.source, &conversation.native_id).unwrap();
            for alias in &conversation.aliases {
                assert_eq!(
                    _store::show_in(&db, &conversation.source, alias).unwrap(),
                    by_id,
                    "{alias}"
                );
            }
        }
        assert!(held.iter().any(|c| c.parent.is_some()));
        assert!(
            held.iter()
                .any(|c| c.aliases.iter().any(|a| *a != c.native_id))
        );
        // A mirror with a transcript is indexed by that transcript alone, once.
        let body = |native_id: &str| -> String {
            db.query_row(
                "SELECT s.body FROM history_search s JOIN history_conversations c ON c.id=s.id WHERE c.native_id=?1",
                [native_id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(
            Value::String(body(&transcript.native_id)),
            transcript.document["mirror"]["conversation_text"]
        );
        // Each shown mirror and imported document is its earlier document,
        // member for member and in order.
        for conversation in [transcript, sources, other] {
            let shown =
                _store::show_in(&db, &conversation.source, &conversation.native_id).unwrap();
            assert_eq!(shown.to_string(), conversation.document.to_string());
        }
        // The shown runtime document holds the earlier thread and messages,
        // in order, without the run, subagent and turn-item collections; a
        // message keeps its composer context without the terminal lines and
        // diff lines the composer captured.
        let shown = _store::show_in(&db, &runtime.source, &runtime.native_id).unwrap();
        let members: Vec<&String> = shown.as_object().unwrap().keys().collect();
        assert_eq!(members, ["messages", "thread"]);
        assert_eq!(shown["thread"], runtime.document["thread"]);
        let mut earlier_messages = runtime.document["messages"].as_array().unwrap().clone();
        // A background command's report is no message history keeps.
        let before = earlier_messages.len();
        earlier_messages.retain(|m| m["id"] != "m-command");
        assert_eq!(earlier_messages.len(), before - 1);
        let captured = earlier_messages
            .iter_mut()
            .find(|m| m.get("context").is_some())
            .unwrap();
        for (record, member) in [
            ("/context/records/0", "text"),
            ("/context/records/1", "diff"),
            ("/context/records/2/elements/0", "htmlPreview"),
            ("/context/records/3", "htmlPreview"),
        ] {
            let record = captured
                .pointer_mut(record)
                .and_then(Value::as_object_mut)
                .unwrap();
            assert!(record.shift_remove(member).is_some());
        }
        let shown_messages = shown["messages"].as_array().unwrap();
        assert_eq!(shown_messages.len(), earlier_messages.len());
        for message in shown_messages {
            assert!(earlier_messages.contains(message));
        }
        let mut in_order: Vec<&Value> = earlier_messages.iter().collect();
        in_order.sort_by_key(|m| {
            m["createdAt"]
                .as_str()
                .unwrap()
                .parse::<jiff::Timestamp>()
                .unwrap()
        });
        let shown_ids: Vec<&Value> = shown_messages.iter().map(|m| &m["id"]).collect();
        let earlier_ids: Vec<&Value> = in_order.iter().map(|m| &m["id"]).collect();
        assert_eq!(shown_ids, earlier_ids);
        // Review's read: the runtime conversation's messages under their
        // roles, in order, and nothing for a conversation not retained.
        let retained = retained_messages(&home, &runtime.source, &runtime.native_id)
            .unwrap()
            .unwrap();
        let expected: Vec<RetainedMessage> = in_order
            .iter()
            .map(|m| RetainedMessage {
                role: serde_json::from_value::<Role>(m["role"].clone()).unwrap(),
                text: m["text"].as_str().unwrap().to_owned(),
            })
            .collect();
        assert_eq!(retained, expected);
        assert_eq!(
            retained_messages(&home, &runtime.source, "not-retained").unwrap(),
            None
        );
        // An imported conversation's texts that carry a role come back under
        // it, in document order; a transcript or a searchable text carries
        // none.
        let mirror_messages: Vec<RetainedMessage> = sources.document["sources"][0]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["text"].as_str().is_some_and(|text| !text.is_empty()))
            .map(|m| RetainedMessage {
                role: serde_json::from_value::<Role>(m["role"].clone()).unwrap(),
                text: m["text"].as_str().unwrap().to_owned(),
            })
            .collect();
        assert_eq!(mirror_messages.len(), 2);
        assert_eq!(
            retained_messages(&home, &sources.source, &sources.native_id).unwrap(),
            Some(mirror_messages)
        );
        for conversation in [transcript, other] {
            assert_eq!(
                retained_messages(&home, &conversation.source, &conversation.native_id).unwrap(),
                Some(Vec::new())
            );
        }
        // Each text is retained exactly once: no row's record, and no stored
        // document at a row's place, still holds it.
        let rows: Vec<(String, Option<String>, Option<String>, String)> = db
            .prepare("SELECT c.document,m.place,m.record,m.text FROM history_messages m JOIN history_conversations c ON c.id=m.conversation")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(rows.len(), 4 + 1 + 3 + 1);
        for (document, place, record, text) in &rows {
            let document: Value = serde_json::from_str(document).unwrap();
            assert_eq!(
                rows.iter().filter(|(_, _, _, t)| t == text).count(),
                1,
                "{text}"
            );
            match (place, record) {
                (Some(place), Some(record)) => {
                    let record: Value = serde_json::from_str(record).unwrap();
                    assert_eq!(record.get("text"), None);
                    assert_eq!(document.pointer(place), Some(&Value::Array(Vec::new())));
                }
                (Some(place), None) => assert_eq!(document.pointer(place), Some(&Value::Null)),
                (None, _) => assert_eq!(document, Value::Object(Default::default())),
            }
        }
        // The earlier records and searchable text are gone; bookkeeping is
        // as it was; no free page remains; the index is intact.
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM sqlite_master WHERE name='history_projection_records'"
            ),
            0
        );
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM pragma_table_info('history_conversations') WHERE name='body'"
            ),
            0
        );
        assert_eq!(bookkeeping(&db), kept);
        assert_eq!(
            count(&db, "SELECT freelist_count FROM pragma_freelist_count"),
            0
        );
        assert_eq!(count(&db, "SELECT count(*) FROM history_reclaim"), 0);
        db.execute(
            "INSERT INTO history_fts(history_fts,rank) VALUES('integrity-check',1)",
            [],
        )
        .unwrap();
    }

    #[test]
    fn v4_migration_drops_history_maintenance_outcomes_losslessly() {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let file = home.history_db_file();
        let db = Connection::open(&file).unwrap();
        db.execute_batch(&format!(
            "{V1}\n{V3}\nCREATE TABLE history_maintenance(source TEXT PRIMARY KEY,next_due INTEGER NOT NULL);\n\
             DROP TRIGGER history_insert; DROP TRIGGER history_delete; DROP TRIGGER history_update; DROP TABLE history_fts;\n\
             {V2}\nDROP TABLE history_projection_records;\n\
             ALTER TABLE history_conversations DROP COLUMN body;\n\
             ALTER TABLE history_move DROP COLUMN records;\n\
             CREATE VIRTUAL TABLE history_fts USING fts5(title,body,content='history_search',content_rowid='id');\n\
             INSERT INTO history_conversations(id,source,native_id,computer,title,parent,aliases,document,limitations) VALUES(1,'t3:test','c1','local','Title',NULL,'[]','{{}}','[]');\n\
             INSERT INTO history_messages(id,conversation,native_id,role,text) VALUES(1,1,'m1','user','Preservedtoken message');\n\
             INSERT INTO history_fts(history_fts) VALUES('rebuild');\n\
             INSERT INTO history_maintenance_outcomes(request,outcome) VALUES('req-1','{{\"state\":\"completed\"}}');\n\
             INSERT INTO history_selection_move(id,revision,after_id,complete) VALUES(1,'rev-1',NULL,1);\n\
             PRAGMA user_version=4;"
        ))
        .unwrap();
        drop(db);

        migrate(&home).unwrap();

        let db = Connection::open(&file).unwrap();
        let version: u32 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 5);
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM sqlite_master WHERE name='history_maintenance_outcomes'"
            ),
            0
        );
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM history_selection_move WHERE id=1"
            ),
            1
        );
        assert_eq!(found(&home, "Preservedtoken"), ["c1"]);
        let retained = retained_messages(&home, "t3:test", "c1").unwrap().unwrap();
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].role, Role::User);
        assert!(!retained[0].text.is_empty());
        db.execute(
            "INSERT INTO history_fts(history_fts,rank) VALUES('integrity-check',1)",
            [],
        )
        .unwrap();
    }
}
