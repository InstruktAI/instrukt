//! Fixed-command effect intents, separate from history, requests and work.
use super::{_eligibility::Release, Outcome, Report};
use crate::runtime::purge::{PurgeCommand, PurgeCommandId};
use instrukt_core::{
    home::Home,
    ids::SessionRef,
    state_db::{
        Schema, Store, StoreDb, StoreLock,
        rusqlite::{OptionalExtension, params},
    },
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(1),
    create: "CREATE TABLE intents(command_id TEXT PRIMARY KEY,root TEXT NOT NULL UNIQUE,command TEXT NOT NULL,evidence TEXT NOT NULL,state TEXT NOT NULL,delivered INTEGER NOT NULL DEFAULT 0);CREATE TABLE last_pass(id INTEGER PRIMARY KEY CHECK(id=1),report TEXT NOT NULL);",
    migrations: &[],
};
const MAX_INTENT_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Prepared,
    Unsubmitted,
    Accepted,
    Uncertain,
    DeletedPending,
    DeletedFailed,
    Completed,
    Rejected,
    Changed,
    ExternallyAbsent,
}
impl Phase {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Rejected | Self::Changed | Self::ExternallyAbsent
        )
    }
}

pub(super) struct Intent {
    pub command: PurgeCommand,
    pub evidence: Release,
    pub phase: Phase,
}

fn descriptor(home: &Home) -> Store {
    Store {
        name: "the thread-retention store",
        file: home.thread_retention_db_file(),
        lock: StoreLock::Exclusive(home.thread_retention_lock_file(), Duration::from_secs(2)),
        schema: SCHEMA,
    }
}

pub(super) struct Journal {
    db: StoreDb,
}
impl Journal {
    pub fn open(home: &Home) -> Result<Self, super::RetentionError> {
        Ok(Self {
            db: StoreDb::open(&descriptor(home))?,
        })
    }
    pub fn outstanding(&self) -> Result<Vec<Intent>, super::RetentionError> {
        let mut statement = self
            .db
            .conn()
            .prepare("SELECT command,evidence,state FROM intents ORDER BY command_id LIMIT 129")?;
        let intents = statement
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .map(|row| {
                let (command, evidence, state) = row?;
                if command.len() + evidence.len() > MAX_INTENT_BYTES {
                    return Err(super::RetentionError::Budget);
                }
                Ok(Intent {
                    command: serde_json::from_str(&command)?,
                    evidence: serde_json::from_str(&evidence)?,
                    phase: serde_json::from_str(&state)?,
                })
            })
            .collect::<Result<Vec<_>, super::RetentionError>>()?;
        if intents.len() > 128 {
            return Err(super::RetentionError::Budget);
        }
        Ok(intents)
    }
    pub fn retire_delivered(&mut self) -> Result<(), super::RetentionError> {
        self.db.write(|tx| -> Result<(), super::RetentionError> {
            tx.execute("DELETE FROM intents WHERE delivered=1", [])?;
            Ok(())
        })
    }
    pub fn record(&mut self, intent: &Intent) -> Result<(), super::RetentionError> {
        let command = serde_json::to_string(&intent.command)?;
        let evidence = serde_json::to_string(&intent.evidence)?;
        if command.len() + evidence.len() > MAX_INTENT_BYTES {
            return Err(super::RetentionError::Budget);
        }
        self.db.write(|tx|->Result<(),super::RetentionError>{
            tx.execute("INSERT INTO intents(command_id,root,command,evidence,state) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(command_id) DO UPDATE SET command=excluded.command,evidence=excluded.evidence,state=excluded.state",params![intent.command.id.as_str(),intent.command.observed.root.to_string(),command,evidence,serde_json::to_string(&intent.phase)?])?;Ok(())
        })
    }
    pub fn phase(
        &mut self,
        intent: &mut Intent,
        phase: Phase,
    ) -> Result<(), super::RetentionError> {
        intent.phase = phase;
        self.record(intent)
    }
    /// The public retained report is the delivery boundary. Only terminal
    /// commands represented there can retire on a later pass.
    pub fn publish(&mut self, report: &Report) -> Result<(), super::RetentionError> {
        self.db.write(|tx|->Result<(),super::RetentionError>{
            tx.execute("INSERT INTO last_pass VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET report=excluded.report",[serde_json::to_string(report)?])?;
            for entry in &report.outcomes {
                if entry.outcome.terminal() && let Some(command)=&entry.command {
                    tx.execute("UPDATE intents SET delivered=1 WHERE command_id=?1",[command.as_str()])?;
                }
            }
            Ok(())
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Pending {
    pub command: PurgeCommandId,
    pub root: SessionRef,
    pub outcome: Outcome,
}

#[derive(Debug, Default, Serialize)]
pub struct Retained {
    pub last_pass: Option<Report>,
    pub outstanding: Vec<Pending>,
}

pub(super) fn read(home: &Home) -> Result<Retained, super::RetentionError> {
    let file = home.thread_retention_db_file();
    let mut bytes = 0_u64;
    for suffix in ["", "-wal", "-journal"] {
        let mut path = file.as_os_str().to_os_string();
        path.push(suffix);
        match std::fs::symlink_metadata(std::path::PathBuf::from(path)) {
            Ok(metadata) => bytes = bytes.saturating_add(metadata.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(super::RetentionError::Io(error)),
        }
    }
    if bytes > 64 * 1024 * 1024 {
        return Err(super::RetentionError::Budget);
    }
    let Some(db) = instrukt_core::state_db::inspect_file(&file)? else {
        return Ok(Retained::default());
    };
    let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != descriptor(home).version() {
        return Err(super::RetentionError::StorageShape);
    }
    let report: Option<String> = db
        .query_row("SELECT report FROM last_pass WHERE id=1", [], |r| r.get(0))
        .optional()?;
    let mut statement = db.prepare(
        "SELECT command_id,root,state FROM intents WHERE delivered=0 ORDER BY command_id",
    )?;
    let outstanding = statement
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .map(|row| {
            let (command, root, state) = row?;
            let phase: Phase = serde_json::from_str(&state)?;
            Ok(Pending {
                command: PurgeCommandId::parse(command)
                    .map_err(|_| super::RetentionError::StorageShape)?,
                root: SessionRef::parse(&root).map_err(|_| super::RetentionError::StorageShape)?,
                outcome: super::outcome_of_phase(phase),
            })
        })
        .collect::<Result<Vec<_>, super::RetentionError>>()?;
    Ok(Retained {
        last_pass: report
            .map(|report| serde_json::from_str(&report))
            .transpose()?,
        outstanding,
    })
}
