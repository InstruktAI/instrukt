//! Revision-specific durable dialogue coverage, queried without acquiring a writer.
use super::{
    _inspection::{self, Budget, Readiness},
    _selection, HistoryError,
};
use crate::{interfaces::MembershipRevision, runtime::cold_text::CompleteDialogue};
use instrukt_core::{
    home::Home,
    state_db::rusqlite::{OptionalExtension, Transaction, params},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SelectionRevision(String);

impl SelectionRevision {
    pub fn current(membership: &MembershipRevision) -> Self {
        let mut hash = Sha256::new();
        hash.update(_selection::REVISION.as_bytes());
        hash.update([0]);
        hash.update(membership.as_str().as_bytes());
        Self(hex::encode(hash.finalize()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoveredCapture {
    pub dialogue: CompleteDialogue,
    pub selection: SelectionRevision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Capture {
    Current { covered: CoveredCapture },
    Absent,
    Incomplete,
    Stale,
    Disabled,
    Failed { detail: String },
}

/// `expected` comes from the independent current source observation, never a cursor.
pub fn capture(
    home: &Home,
    source: &str,
    expected: &CompleteDialogue,
    selection: &SelectionRevision,
) -> Capture {
    match super::enabled(home) {
        Ok(false) => return Capture::Disabled,
        Err(error) => return failed(error),
        Ok(true) => {}
    }
    match read(home, source, expected, selection) {
        Ok(capture) => capture,
        Err(error) => failed(error),
    }
}

fn failed(error: HistoryError) -> Capture {
    tracing::warn!(event="history_capture_unavailable",%error);
    Capture::Failed {
        detail: error.public_message().into_owned(),
    }
}

fn read(
    home: &Home,
    source: &str,
    expected: &CompleteDialogue,
    selection: &SelectionRevision,
) -> Result<Capture, HistoryError> {
    let source = source.to_owned();
    let expected = expected.clone();
    let selection = selection.clone();
    Ok(_inspection::query(
        home,
        &mut Budget::new(std::time::Duration::from_secs(2)),
        Readiness::Dialogue,
        move |db| {
            let stored: Option<(String, bool, Option<String>)> = db.query_row(
                "SELECT selection,complete,coverage FROM history_captures WHERE source=?1 AND native_id=?2",
                params![source, expected.conversation.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).optional()?;
            let Some((revision, complete, coverage)) = stored else {
                return Ok(Capture::Absent);
            };
            if serde_json::from_str::<SelectionRevision>(&revision)? != selection {
                return Ok(Capture::Stale);
            }
            let Some(coverage) = coverage else {return Ok(Capture::Incomplete);};
            let covered: CoveredCapture = serde_json::from_str(&coverage)?;
            Ok(compare(complete, covered, &expected, &selection))
        },
    )?.unwrap_or(Capture::Absent))
}

fn compare(
    complete: bool,
    covered: CoveredCapture,
    expected: &CompleteDialogue,
    selection: &SelectionRevision,
) -> Capture {
    if &covered.dialogue != expected || &covered.selection != selection {
        Capture::Stale
    } else if !complete {
        Capture::Incomplete
    } else {
        Capture::Current { covered }
    }
}

pub(super) fn write(
    tx: &Transaction<'_>,
    source: &str,
    conversation: &str,
    selection: &SelectionRevision,
    dialogue: Option<&CompleteDialogue>,
    complete: bool,
) -> Result<(), HistoryError> {
    let covered = dialogue.map(|dialogue| CoveredCapture {
        dialogue: dialogue.clone(),
        selection: selection.clone(),
    });
    tx.execute("INSERT INTO history_captures(source,native_id,selection,complete,coverage) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(source,native_id) DO UPDATE SET selection=excluded.selection,complete=excluded.complete,coverage=excluded.coverage",params![source,conversation,serde_json::to_string(selection)?,complete,covered.as_ref().map(serde_json::to_string).transpose()?])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::cold_text::{DialogueRevision, SourceIncarnation};
    #[test]
    fn coverage_requires_the_same_source_generation_dialogue_and_selection() {
        let dialogue = CompleteDialogue {
            incarnation: SourceIncarnation::new("generation".into()),
            conversation: instrukt_core::ids::SessionId::parse("thread").unwrap(),
            revision: DialogueRevision::new("revision".into()),
        };
        let selection = SelectionRevision::current(&MembershipRevision::new("members".into()));
        let covered = CoveredCapture {
            dialogue: dialogue.clone(),
            selection: selection.clone(),
        };
        assert_eq!(
            compare(true, covered.clone(), &dialogue, &selection),
            Capture::Current {
                covered: covered.clone()
            }
        );
        assert_eq!(
            compare(false, covered.clone(), &dialogue, &selection),
            Capture::Incomplete
        );
        let mut replaced = dialogue.clone();
        replaced.incarnation = SourceIncarnation::new("replacement".into());
        assert_eq!(
            compare(true, covered.clone(), &replaced, &selection),
            Capture::Stale
        );
        replaced = dialogue.clone();
        replaced.revision = DialogueRevision::new("edited".into());
        assert_eq!(
            compare(true, covered.clone(), &replaced, &selection),
            Capture::Stale
        );
        assert_eq!(
            compare(
                true,
                covered,
                &dialogue,
                &SelectionRevision::current(&MembershipRevision::new("new-members".into()))
            ),
            Capture::Stale
        );
    }
}
