//! Commits a text read's conversations with the runtime-opaque source
//! position.
use super::{
    _capture::{self, SelectionRevision},
    _earlier::MESSAGES,
    _selection,
    _store::{self, Conversation, Place, StoredTime, Text},
    HistoryError,
};
use crate::{
    interfaces::ColdMembership,
    runtime::cold_text::{ConversationText, SourcePosition},
};
use instrukt_core::{
    home::Home,
    state_db::{
        StoreDb,
        rusqlite::{OptionalExtension, params},
    },
};
use serde_json::json;

pub(super) fn position(
    db: &StoreDb,
    source: &str,
    selection: &SelectionRevision,
) -> Result<Option<SourcePosition>, HistoryError> {
    let previous: Option<String> = db
        .conn()
        .query_row(
            "SELECT selection FROM history_source_selections WHERE source=?1",
            [source],
            |r| r.get(0),
        )
        .optional()?;
    if previous.as_deref() != Some(serde_json::to_string(selection)?.as_str()) {
        return Ok(None);
    }
    let stored: Option<String> = db
        .conn()
        .query_row(
            "SELECT position_json FROM history_source_positions WHERE source=?1",
            [source],
            |r| r.get(0),
        )
        .optional()?;
    stored
        .map(|s| serde_json::from_str(&s).map_err(HistoryError::from))
        .transpose()
}

/// Select outside the transaction, then commit dialogue, coverage and progress together.
pub(super) fn apply(
    home: &Home,
    db: &mut StoreDb,
    source: &str,
    conversations: Vec<ConversationText>,
    position: &SourcePosition,
    membership: &dyn ColdMembership,
) -> Result<usize, HistoryError> {
    let computer = instrukt_core::machine::machine_id(home)?.to_string();
    let loaded = conversations.len();
    let selection = SelectionRevision::current(membership.revision());
    let selected = conversations
        .into_iter()
        .map(|changed| {
            let complete = changed.complete().cloned();
            let (conversation, record, messages) = changed.into_parts();
            let runtime = source
                .split_once(':')
                .ok_or_else(|| HistoryError::Source("cold source has no runtime identity".into()))?
                .0;
            let session =
                instrukt_core::ids::SessionRef::parse(&format!("{runtime}:{conversation}"))
                    .map_err(|e| HistoryError::Source(e.to_string()))?;
            let messages = messages
                .into_iter()
                .map(|m| m.into_parts())
                .collect::<Vec<_>>();
            let evidence = _selection::evidence(&session, &messages, membership);
            Ok((
                conversation,
                record,
                complete,
                _selection::select(messages, evidence),
            ))
        })
        .collect::<Result<Vec<_>, HistoryError>>()?;
    db.write(|tx| -> Result<usize, HistoryError> {
        for (conversation, record, complete, selected) in selected {
            let texts = selected.messages
                .into_iter()
                .map(|m| {
                    Ok(Text {
                        native_id: m.id,
                        role: serde_json::to_value(m.role)?.as_str().map(str::to_owned),
                        text: m.text,
                        created_at: m.created_at.map(StoredTime::from),
                        updated_at: m.updated_at.map(StoredTime::from),
                        place: Place::Appended {
                            list: MESSAGES.into(),
                            record: m.record,
                        },
                    })
                })
                .collect::<Result<Vec<_>, HistoryError>>()?;
            let retained:Option<i64>=tx.query_row("SELECT id FROM history_conversations WHERE source=?1 AND native_id=?2",params![source,conversation.as_str()],|r|r.get(0)).optional()?;
            if let Some(key)=retained && !selected.excluded.is_empty() {
                _store::prune(tx,key,_store::Pruning {excluded:&selected.excluded,replacements:&[],remove_empty:!selected.human})?;
            }
            if selected.human {
              match record {
                Some(record) => _store::write_conversation(
                    tx,
                    source,
                    None,
                    &Conversation {
                        aliases: vec![conversation.to_string()],
                        native_id: conversation.to_string(),
                        computer: computer.clone(),
                        title: record.title,
                        parent: record.parent.map(|parent| parent.to_string()),
                        limitations: vec![
                            "Only content retained by the source runtime is available.".into(),
                        ],
                        document: json!({"messages": [], "thread": record.native}),
                        texts,
                    },
                )?,
                None => _store::write_texts_of(tx, source, conversation.as_str(), &texts)?,
              }
            }
            _capture::write(tx,source,conversation.as_str(),&selection,complete.as_ref(),selected.human && selected.complete && complete.is_some())?;
        }
        tx.execute("INSERT INTO history_source_positions VALUES(?1,?2) ON CONFLICT(source) DO UPDATE SET position_json=excluded.position_json",params![source,serde_json::to_string(position)?])?;
        tx.execute("INSERT INTO history_source_selections VALUES(?1,?2) ON CONFLICT(source) DO UPDATE SET selection=excluded.selection",params![source,serde_json::to_string(&selection)?])?;
        Ok(loaded)
    })
}
