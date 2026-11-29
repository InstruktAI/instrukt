//! Evidence-based pruning of retained native records in bounded committed batches.
use super::{evidence, select};
use crate::{
    history::{_capture::SelectionRevision, _db, _store, HistoryError},
    interfaces::ColdMembership,
    runtime::{
        RuntimeRegistry,
        cold_text::{LegacyOrigin, MessageParts, Role},
    },
};
use instrukt_core::{
    config::Env,
    home::Home,
    ids::SessionRef,
    state_db::{
        StoreDb,
        rusqlite::{OptionalExtension, params},
    },
};
use serde_json::Value;

const BATCH_ROWS: i64 = 128;
const BATCH_BYTES: usize = 32 * 1024 * 1024;

pub(in crate::history) struct Context<'a> {
    pub home: &'a Home,
    pub env: &'a Env,
    pub runtimes: &'a RuntimeRegistry,
    pub membership: &'a dyn ColdMembership,
    pub budget: &'a crate::history::_maintenance::Budget,
}

pub(in crate::history) fn migrate(
    context: &Context<'_>,
    db: &mut StoreDb,
) -> Result<(), HistoryError> {
    let membership = context.membership;
    let revision = serde_json::to_string(&SelectionRevision::current(membership.revision()))?;
    let previous: Option<(String, Option<i64>, bool)> = db
        .conn()
        .query_row(
            "SELECT revision,after_id,complete FROM history_selection_move WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let mut after = match previous {
        Some((old, _, true)) if old == revision => return Ok(()),
        Some((old, after, false)) if old == revision => after,
        _ => None,
    };
    loop {
        context.budget.check()?;
        let mut batch = Vec::new();
        let mut bytes = 0;
        {
            let mut statement=db.conn().prepare("SELECT id,source,native_id,document FROM history_conversations WHERE ?1 IS NULL OR id>?1 ORDER BY id LIMIT ?2")?;
            let rows = statement.query_map(params![after, BATCH_ROWS], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (key, source, native, document) = row?;
                let size:usize=db.conn().query_row("SELECT coalesce(sum(length(CAST(text AS BLOB))+coalesce(length(CAST(record AS BLOB)),0)),0) FROM history_messages WHERE conversation=?1",[key],|r|r.get(0))?;
                if !batch.is_empty() && bytes + size + document.len() > BATCH_BYTES {
                    break;
                }
                bytes += size + document.len();
                let change = pruning(
                    context,
                    db,
                    &Retained {
                        key,
                        source,
                        native,
                        document,
                    },
                )?;
                batch.push((key, change));
            }
        }
        let last = batch.last().map(|(key, _)| *key);
        let done = last.is_none();
        db.write(|tx| -> Result<(),HistoryError> {
            for (key,change) in batch {
                if let Some((excluded,replacements))=change {
                    _store::prune(tx,key,_store::Pruning {excluded:&excluded,replacements:&replacements,remove_empty:true})?;
                    tx.execute("INSERT OR IGNORE INTO history_reclaim VALUES(1)",[])?;
                }
            }
            tx.execute("INSERT INTO history_selection_move(id,revision,after_id,complete) VALUES(1,?1,?2,?3) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,after_id=excluded.after_id,complete=excluded.complete",params![revision,last.or(after),done])?;
            Ok(())
        })?;
        if done {
            break;
        }
        after = last;
    }
    _db::reclaim(db)
}

type Pruning = Option<(Vec<String>, Vec<(String, String)>)>;

struct Retained {
    key: i64,
    source: String,
    native: String,
    document: String,
}

fn pruning(
    context: &Context<'_>,
    db: &StoreDb,
    retained: &Retained,
) -> Result<Pruning, HistoryError> {
    let Context {
        home,
        env,
        runtimes,
        membership,
        ..
    } = context;
    let Retained {
        key,
        source,
        native,
        document,
    } = retained;
    let Some((runtime, _)) = source.split_once(':') else {
        return Ok(None);
    };
    let Ok(session) = SessionRef::parse(&format!("{runtime}:{native}")) else {
        return Ok(None);
    };
    let adapter = match runtimes.adapter(session.runtime.as_str(), env) {
        Ok(adapter) => adapter,
        Err(error) => {
            tracing::debug!(event="history_legacy_preserved",%source,%native,%error,cause="runtime normalizer unavailable");
            return Ok(None);
        }
    };
    let normalizer = match adapter.cold_text_source(home, env) {
        Ok(normalizer) => normalizer,
        Err(error) => {
            tracing::debug!(event="history_legacy_preserved",%source,%native,%error,cause="cold normalizer unavailable");
            return Ok(None);
        }
    };
    let document: Value = serde_json::from_str(document)?;
    if document.as_object().is_none_or(|object| {
        object
            .keys()
            .any(|key| key != "thread" && key != "messages")
    }) {
        return Ok(None);
    }
    if normalizer.legacy_origin(&document["thread"]) != LegacyOrigin::Native {
        return Ok(None);
    }
    let messages = {
        let mut statement=db.conn().prepare("SELECT native_id,role,text,record FROM history_messages WHERE conversation=?1 ORDER BY created_at,native_id")?;
        let rows = statement.query_map([key], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut messages = Vec::new();
        for row in rows {
            let (id, role, text, record) = row?;
            let (Some(role), Some(record)) = (role, record) else {
                return Ok(None);
            };
            let role: Role = serde_json::from_value(Value::String(role))?;
            let record: Value = serde_json::from_str(&record)?;
            let provenance = match normalizer.legacy_provenance(&record) {
                Ok(provenance) => provenance,
                Err(error) => {
                    tracing::debug!(event="history_legacy_preserved",%source,%native,message=%id,%error,cause="unknown retained provenance");
                    Default::default()
                }
            };
            messages.push(MessageParts {
                id,
                role,
                text,
                created_at: None,
                updated_at: None,
                record,
                provenance,
            });
        }
        messages
    };
    let evidence = evidence(&session, &messages, *membership);
    let selected = select(messages, evidence);
    let replacements = selected
        .messages
        .into_iter()
        .map(|m| (m.id, m.text))
        .collect::<Vec<_>>();
    Ok((!selected.excluded.is_empty() || !replacements.is_empty())
        .then_some((selected.excluded, replacements)))
}
