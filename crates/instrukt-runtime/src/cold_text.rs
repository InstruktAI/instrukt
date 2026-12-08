//! Non-live cold conversation text mirror contract. History capture reads
//! dialogue through it; native purge loss sets carry its dialogue, source and
//! incarnation identities so retention can match them to that capture.
use std::path::PathBuf;

use instrukt_core::ids::{InputId, RunId, SessionId};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Runtime-owned position. Consumers persist it without interpreting its contents.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourcePosition(Value);

impl SourcePosition {
    pub fn new(value: Value) -> Self {
        Self(value)
    }

    pub fn value(&self) -> &Value {
        &self.0
    }

    /// Body-free correlation for the opaque runtime-owned position.
    pub fn reference(&self) -> String {
        crate::reference(self.0.to_string().as_bytes())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    System,
}

/// Identity of one durable source generation, independent of its location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourceIncarnation(String);

impl SourceIncarnation {
    pub fn new(reference: String) -> Self {
        Self(reference)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Opaque state of the complete consumed conversation, never an incremental position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DialogueRevision(String);

impl DialogueRevision {
    pub fn new(reference: String) -> Self {
        Self(reference)
    }
}

/// Structured input authorship, translated by the source rather than inferred from role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Authorship {
    DirectHuman,
    Automation,
    Agent,
    Operational,
    Unknown,
}

/// Whether a retained native document proves it was produced by this runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyOrigin {
    Native,
    Imported,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageProvenance {
    pub authorship: Authorship,
    pub input: Option<InputId>,
    pub run: Option<RunId>,
}

impl Default for MessageProvenance {
    fn default() -> Self {
        Self {
            authorship: Authorship::Unknown,
            input: None,
            run: None,
        }
    }
}

/// Coverage observed across every page of one stable, non-streaming conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompleteDialogue {
    pub incarnation: SourceIncarnation,
    pub conversation: SessionId,
    pub revision: DialogueRevision,
}

/// One batch of the cold text read: what a text mirror of conversations receives.
pub struct TextChanges {
    pub conversations: Vec<ConversationText>,
    pub position: SourcePosition,
    pub has_more: bool,
}

/// One changed conversation of a cold text read, named by its native id whether
/// or not the read found the conversation's own record; it always carries that
/// record or at least one finished message.
pub struct ConversationText {
    conversation: SessionId,
    record: Option<ConversationOwnRecord>,
    messages: Vec<MessageText>,
    complete: Option<CompleteDialogue>,
}

impl ConversationText {
    pub fn new(
        conversation: SessionId,
        record: Option<ConversationOwnRecord>,
        messages: Vec<MessageText>,
    ) -> Option<Self> {
        (record.is_some() || !messages.is_empty()).then_some(Self {
            conversation,
            record,
            messages,
            complete: None,
        })
    }

    pub fn conversation(&self) -> &SessionId {
        &self.conversation
    }

    pub fn with_complete(mut self, complete: CompleteDialogue) -> Result<Self, SourceError> {
        if complete.conversation != self.conversation {
            return Err(SourceError::Shape(
                "complete dialogue identifies another conversation",
            ));
        }
        self.complete = Some(complete);
        Ok(self)
    }

    pub fn complete(&self) -> Option<&CompleteDialogue> {
        self.complete.as_ref()
    }

    pub fn into_parts(self) -> (SessionId, Option<ConversationOwnRecord>, Vec<MessageText>) {
        (self.conversation, self.record, self.messages)
    }
}

/// What a source holds of a conversation itself.
pub struct ConversationOwnRecord {
    pub title: String,
    pub parent: Option<SessionId>,
    pub native: Value,
}

/// One finished message: its text, and the source's record of it without that
/// text, so the text is held once.
pub struct MessageText {
    id: String,
    role: Role,
    text: String,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
    record: Value,
    provenance: MessageProvenance,
}

/// The parts of a [`MessageText`], taken apart by its consumer.
pub struct MessageParts {
    pub id: String,
    pub role: Role,
    pub text: String,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    pub record: Value,
    pub provenance: MessageProvenance,
}

impl MessageText {
    pub fn from_record(
        id: String,
        role: Role,
        created_at: Option<Timestamp>,
        updated_at: Option<Timestamp>,
        mut record: Value,
    ) -> Option<Self> {
        let Some(Value::String(text)) = record.as_object_mut()?.shift_remove("text") else {
            return None;
        };
        Some(Self {
            id,
            role,
            text,
            created_at,
            updated_at,
            record,
            provenance: MessageProvenance::default(),
        })
    }

    pub fn with_provenance(mut self, provenance: MessageProvenance) -> Self {
        self.provenance = provenance;
        self
    }

    pub fn into_parts(self) -> MessageParts {
        MessageParts {
            id: self.id,
            role: self.role,
            text: self.text,
            created_at: self.created_at,
            updated_at: self.updated_at,
            record: self.record,
            provenance: self.provenance,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("cold text source I/O at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cold text source SQLite: {0}")]
    Sql(#[from] instrukt_core::state_db::rusqlite::Error),
    #[error("cold text source JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cold text source incompatible: {0}")]
    Shape(&'static str),
}

/// Optional non-live cold conversation text mirror. History capture reads it;
/// purge observations stamp their loss sets with its source identity.
pub trait ColdTextSource: Send {
    fn identity(&self) -> &str;
    fn text_since(&self, position: Option<&SourcePosition>) -> Result<TextChanges, SourceError>;
    /// Translates retained native records without reading the source store.
    fn legacy_provenance(&self, _record: &Value) -> Result<MessageProvenance, SourceError> {
        Ok(MessageProvenance::default())
    }
    fn legacy_origin(&self, _record: &Value) -> LegacyOrigin {
        LegacyOrigin::Unknown
    }
}
