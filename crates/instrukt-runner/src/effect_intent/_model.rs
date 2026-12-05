//! Validated domain model and typed errors for the external-effect intent home
//! (`project/instrukt/spec/feature/runner/external-effect-intent`).

use std::fmt;

use instrukt_core::state_db::StoreError;
use jiff::Timestamp;

/// Maximum UTF-8 byte length for compact identifiers (`system`, `target`,
/// `kind`, `idempotency_key`, `scope_key`, `external_id`).
pub(super) const MAX_IDENTIFIER_LEN: usize = 256;

/// Maximum UTF-8 byte length for reconciliation markers and target surface
/// addresses.
pub(super) const MAX_PAYLOAD_TOKEN_LEN: usize = 512;

/// Maximum UTF-8 byte length for bounded diagnostic/reconciliation text
/// (`metadata`, `receipt_metadata`, failure/cancellation reasons).
pub(super) const MAX_TEXT_LEN: usize = 4096;

/// Why an external-effect intent operation was refused or failed.
#[derive(Debug, thiserror::Error)]
pub enum EffectIntentError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("invalid external-effect intent {field}: {message}")]
    InvalidInput {
        field: &'static str,
        message: String,
    },
    #[error("external-effect intent not found: {key}")]
    NotFound { key: EffectKey },
    #[error("external-effect intent is already settled: {key}")]
    AlreadySettled {
        key: EffectKey,
        external_id: Option<String>,
    },
    #[error("external-effect intent is still pending and cannot be retired: {key}")]
    StillPending { key: EffectKey },
    #[error("external-effect intent store contains a corrupt record: {0}")]
    CorruptRecord(String),
}

pub(super) fn validate_token(
    field: &'static str,
    value: &str,
    max_len: usize,
) -> Result<String, EffectIntentError> {
    if value.is_empty() {
        return Err(EffectIntentError::InvalidInput {
            field,
            message: "must not be empty".to_owned(),
        });
    }
    if value.trim() != value {
        return Err(EffectIntentError::InvalidInput {
            field,
            message: "must not have leading or trailing whitespace".to_owned(),
        });
    }
    if value.chars().any(char::is_control) {
        return Err(EffectIntentError::InvalidInput {
            field,
            message: "must not contain control characters".to_owned(),
        });
    }
    if value.len() > max_len {
        return Err(EffectIntentError::InvalidInput {
            field,
            message: format!("exceeds maximum length of {max_len} bytes"),
        });
    }
    Ok(value.to_owned())
}

pub(super) fn validate_text(
    field: &'static str,
    value: &str,
    max_len: usize,
) -> Result<String, EffectIntentError> {
    if value.trim().is_empty() {
        return Err(EffectIntentError::InvalidInput {
            field,
            message: "must not be empty or whitespace-only".to_owned(),
        });
    }
    if value.contains('\0') {
        return Err(EffectIntentError::InvalidInput {
            field,
            message: "must not contain NUL characters".to_owned(),
        });
    }
    if value.len() > max_len {
        return Err(EffectIntentError::InvalidInput {
            field,
            message: format!("exceeds maximum length of {max_len} bytes"),
        });
    }
    Ok(value.to_owned())
}

/// Deterministic four-part identity uniquely addressing an active external-effect
/// intent.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EffectKey {
    system: String,
    target: String,
    kind: String,
    idempotency_key: String,
}

impl EffectKey {
    /// Validates and constructs a four-part effect identity.
    pub fn new(
        system: &str,
        target: &str,
        kind: &str,
        idempotency_key: &str,
    ) -> Result<Self, EffectIntentError> {
        Ok(Self {
            system: validate_token("system", system, MAX_IDENTIFIER_LEN)?,
            target: validate_token("target", target, MAX_IDENTIFIER_LEN)?,
            kind: validate_token("kind", kind, MAX_IDENTIFIER_LEN)?,
            idempotency_key: validate_token(
                "idempotency_key",
                idempotency_key,
                MAX_IDENTIFIER_LEN,
            )?,
        })
    }

    pub fn system(&self) -> &str {
        &self.system
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn idempotency_key(&self) -> &str {
        &self.idempotency_key
    }
}

impl fmt::Display for EffectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}/{}/{}/{}",
            self.system, self.target, self.kind, self.idempotency_key
        )
    }
}

/// Validated pre-effect intent payload recorded before executing a bounded
/// external write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEffectIntent {
    key: EffectKey,
    reconciliation_marker: String,
    target_surface: String,
    scope_key: Option<String>,
    metadata: Option<String>,
}

impl NewEffectIntent {
    /// Constructs a validated pre-effect intent requiring a deterministic
    /// reconciliation marker and canonical target surface address.
    pub fn new(
        key: EffectKey,
        reconciliation_marker: &str,
        target_surface: &str,
    ) -> Result<Self, EffectIntentError> {
        Ok(Self {
            key,
            reconciliation_marker: validate_token(
                "reconciliation_marker",
                reconciliation_marker,
                MAX_PAYLOAD_TOKEN_LEN,
            )?,
            target_surface: validate_token(
                "target_surface",
                target_surface,
                MAX_PAYLOAD_TOKEN_LEN,
            )?,
            scope_key: None,
            metadata: None,
        })
    }

    /// Attaches a caller-owned lifecycle scope grouping related active receipts.
    pub fn with_scope_key(mut self, scope_key: &str) -> Result<Self, EffectIntentError> {
        self.scope_key = Some(validate_token("scope_key", scope_key, MAX_IDENTIFIER_LEN)?);
        Ok(self)
    }

    /// Attaches bounded non-secret reconciliation or diagnostic metadata.
    pub fn with_metadata(mut self, metadata: &str) -> Result<Self, EffectIntentError> {
        self.metadata = Some(validate_text("metadata", metadata, MAX_TEXT_LEN)?);
        Ok(self)
    }

    pub fn key(&self) -> &EffectKey {
        &self.key
    }

    pub fn reconciliation_marker(&self) -> &str {
        &self.reconciliation_marker
    }

    pub fn target_surface(&self) -> &str {
        &self.target_surface
    }

    pub fn scope_key(&self) -> Option<&str> {
        self.scope_key.as_deref()
    }

    pub fn metadata(&self) -> Option<&str> {
        self.metadata.as_deref()
    }
}

/// Provenance of a settled external-effect receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettlementSource {
    /// Confirmed directly by the external call's response.
    Direct,
    /// Confirmed by targeted recovery lookup on the recorded target surface.
    Reconciled,
}

impl SettlementSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Reconciled => "reconciled",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "direct" => Some(Self::Direct),
            "reconciled" => Some(Self::Reconciled),
            _ => None,
        }
    }
}

impl fmt::Display for SettlementSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validated settlement payload transitioning a `pending` intent to `settled`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settlement {
    source: SettlementSource,
    external_id: Option<String>,
    receipt_metadata: Option<String>,
}

impl Settlement {
    /// Validates and constructs a settlement payload with explicit provenance.
    pub fn new(
        source: SettlementSource,
        external_id: Option<&str>,
        receipt_metadata: Option<&str>,
    ) -> Result<Self, EffectIntentError> {
        let external_id = external_id
            .map(|id| validate_token("external_id", id, MAX_IDENTIFIER_LEN))
            .transpose()?;
        let receipt_metadata = receipt_metadata
            .map(|meta| validate_text("receipt_metadata", meta, MAX_TEXT_LEN))
            .transpose()?;
        Ok(Self {
            source,
            external_id,
            receipt_metadata,
        })
    }

    /// Settlement confirmed directly by the external write response.
    pub fn direct(
        external_id: Option<&str>,
        receipt_metadata: Option<&str>,
    ) -> Result<Self, EffectIntentError> {
        Self::new(SettlementSource::Direct, external_id, receipt_metadata)
    }

    /// Settlement confirmed by targeted recovery lookup on the target surface.
    pub fn reconciled(
        external_id: Option<&str>,
        receipt_metadata: Option<&str>,
    ) -> Result<Self, EffectIntentError> {
        Self::new(SettlementSource::Reconciled, external_id, receipt_metadata)
    }

    pub fn source(&self) -> SettlementSource {
        self.source
    }

    pub fn external_id(&self) -> Option<&str> {
        self.external_id.as_deref()
    }

    pub fn receipt_metadata(&self) -> Option<&str> {
        self.receipt_metadata.as_deref()
    }
}

/// An active intent whose external outcome has not yet been settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingIntent {
    pub key: EffectKey,
    pub reconciliation_marker: String,
    pub target_surface: String,
    pub scope_key: Option<String>,
    pub metadata: Option<String>,
    pub attempt_count: u32,
    pub created_at: Timestamp,
    pub last_attempt_at: Timestamp,
    pub last_error: Option<String>,
}

/// An active deduplication receipt confirming an external effect has landed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettledIntent {
    pub key: EffectKey,
    pub reconciliation_marker: String,
    pub target_surface: String,
    pub scope_key: Option<String>,
    pub metadata: Option<String>,
    pub attempt_count: u32,
    pub created_at: Timestamp,
    pub last_attempt_at: Timestamp,
    pub source: SettlementSource,
    pub external_id: Option<String>,
    pub receipt_metadata: Option<String>,
    pub settled_at: Timestamp,
}

/// An active record in the external-effect intent store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffectIntent {
    Pending(PendingIntent),
    Settled(SettledIntent),
}

impl EffectIntent {
    pub fn key(&self) -> &EffectKey {
        match self {
            Self::Pending(intent) => &intent.key,
            Self::Settled(intent) => &intent.key,
        }
    }

    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending(_))
    }

    pub fn is_settled(&self) -> bool {
        matches!(self, Self::Settled(_))
    }

    pub fn as_pending(&self) -> Option<&PendingIntent> {
        match self {
            Self::Pending(intent) => Some(intent),
            Self::Settled(_) => None,
        }
    }

    pub fn as_settled(&self) -> Option<&SettledIntent> {
        match self {
            Self::Pending(_) => None,
            Self::Settled(intent) => Some(intent),
        }
    }
}

/// Outcome of atomically recording pre-effect intent via `begin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeginOutcome {
    /// New `pending` intent recorded; caller may execute the external write.
    Recorded(PendingIntent),
    /// Existing `pending` intent preserved intact; caller must run targeted
    /// recovery on `target_surface` using `reconciliation_marker`.
    AlreadyPending(PendingIntent),
    /// Existing `settled` receipt returned; caller skips the external write
    /// without reading the outside system.
    AlreadySettled(SettledIntent),
}

/// Terminal disposition of a retired history entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetiredOutcome {
    Settled {
        source: SettlementSource,
        external_id: Option<String>,
        receipt_metadata: Option<String>,
        settled_at: Timestamp,
    },
    Cancelled {
        reason: String,
    },
}

/// A retired audit entry stored separately from active deduplication state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetiredIntent {
    pub id: i64,
    pub key: EffectKey,
    pub reconciliation_marker: String,
    pub target_surface: String,
    pub scope_key: Option<String>,
    pub metadata: Option<String>,
    pub attempt_count: u32,
    pub created_at: Timestamp,
    pub last_attempt_at: Timestamp,
    pub last_error: Option<String>,
    pub outcome: RetiredOutcome,
    pub retired_at: Timestamp,
}

/// Summary of retiring settled receipts for a closed scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeRetirement {
    pub retired_settled: usize,
    pub kept_pending: usize,
}

/// Filter for listing active unsettled intents.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PendingFilter<'a> {
    pub system: Option<&'a str>,
    pub target: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub scope_key: Option<&'a str>,
}

/// Filter for listing retired external-effect history.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HistoryFilter<'a> {
    pub system: Option<&'a str>,
    pub target: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub idempotency_key: Option<&'a str>,
    pub scope_key: Option<&'a str>,
    pub limit: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::{
        EffectIntentError, EffectKey, MAX_IDENTIFIER_LEN, MAX_PAYLOAD_TOKEN_LEN, MAX_TEXT_LEN,
        NewEffectIntent, Settlement, SettlementSource,
    };

    #[test]
    fn effect_key_preserves_validated_identifiers_and_rejects_malformed_input() {
        let key =
            EffectKey::new("github", "owner/repo#10", "mention.refusal", "actor:alice").unwrap();
        assert_eq!(key.system(), "github");
        assert_eq!(key.target(), "owner/repo#10");
        assert_eq!(key.kind(), "mention.refusal");
        assert_eq!(key.idempotency_key(), "actor:alice");

        let too_long = "a".repeat(MAX_IDENTIFIER_LEN + 1);
        for malformed in [
            EffectKey::new("", "owner/repo#10", "mention.refusal", "k1"),
            EffectKey::new(" github", "owner/repo#10", "mention.refusal", "k1"),
            EffectKey::new("github", "owner/repo\n10", "mention.refusal", "k1"),
            EffectKey::new("github", "owner/repo#10", "mention.refusal", &too_long),
        ] {
            assert!(matches!(
                malformed,
                Err(EffectIntentError::InvalidInput { .. })
            ));
        }
    }

    #[test]
    fn new_effect_intent_preserves_caller_reconciliation_payload_and_rejects_malformed_input() {
        let key =
            EffectKey::new("github", "owner/repo#10", "mention.refusal", "actor:alice").unwrap();
        let intent = NewEffectIntent::new(
            key.clone(),
            "instrukt:refusal:actor:alice",
            "github:issue:owner/repo#10:comments",
        )
        .unwrap()
        .with_scope_key("repo:owner/repo")
        .unwrap()
        .with_metadata("{\"issue\":10,\"actor_id\":1}")
        .unwrap();

        assert_eq!(intent.key(), &key);
        assert_eq!(
            intent.reconciliation_marker(),
            "instrukt:refusal:actor:alice"
        );
        assert_eq!(
            intent.target_surface(),
            "github:issue:owner/repo#10:comments"
        );
        assert_eq!(intent.scope_key(), Some("repo:owner/repo"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(intent.metadata().unwrap()).unwrap(),
            serde_json::json!({ "issue": 10, "actor_id": 1 })
        );

        let too_long_token = "m".repeat(MAX_PAYLOAD_TOKEN_LEN + 1);
        let too_long_text = "x".repeat(MAX_TEXT_LEN + 1);
        assert!(matches!(
            NewEffectIntent::new(key.clone(), &too_long_token, "github:issue:10"),
            Err(EffectIntentError::InvalidInput { .. })
        ));
        assert!(matches!(
            NewEffectIntent::new(key.clone(), "m1", "github:issue:10")
                .unwrap()
                .with_metadata("   "),
            Err(EffectIntentError::InvalidInput { .. })
        ));
        assert!(matches!(
            NewEffectIntent::new(key.clone(), "m1", "github:issue:10")
                .unwrap()
                .with_metadata("bad\0nul"),
            Err(EffectIntentError::InvalidInput { .. })
        ));
        assert!(matches!(
            NewEffectIntent::new(key, "m1", "github:issue:10")
                .unwrap()
                .with_metadata(&too_long_text),
            Err(EffectIntentError::InvalidInput { .. })
        ));
    }

    #[test]
    fn settlement_preserves_provenance_external_id_and_receipt_payload() {
        let direct = Settlement::direct(
            Some("gh-comment-101"),
            Some("{\"comment_id\":101,\"landed\":true}"),
        )
        .unwrap();
        assert_eq!(direct.source(), SettlementSource::Direct);
        assert_eq!(direct.external_id(), Some("gh-comment-101"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(direct.receipt_metadata().unwrap()).unwrap(),
            serde_json::json!({ "comment_id": 101, "landed": true })
        );

        let reconciled = Settlement::reconciled(
            Some("gh-comment-202"),
            Some("{\"comment_id\":202,\"matched\":true}"),
        )
        .unwrap();
        assert_eq!(reconciled.source(), SettlementSource::Reconciled);
        assert_eq!(reconciled.external_id(), Some("gh-comment-202"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(reconciled.receipt_metadata().unwrap())
                .unwrap(),
            serde_json::json!({ "comment_id": 202, "matched": true })
        );

        assert!(matches!(
            Settlement::direct(Some(""), None),
            Err(EffectIntentError::InvalidInput { .. })
        ));
        assert!(matches!(
            Settlement::reconciled(None, Some("  ")),
            Err(EffectIntentError::InvalidInput { .. })
        ));
    }
}
