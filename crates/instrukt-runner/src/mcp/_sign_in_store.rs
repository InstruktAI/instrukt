//! The MCP sign-in return entries on the cluster NATS endpoint (`mcp-access`,
//! "The return"): one stream, one subject per entry named by the state's
//! digest, holding at most one message.
//!
//! No OAuth client secret ever enters the store.

use std::time::Duration;

use async_nats::HeaderMap;
use async_nats::jetstream::ErrorCode;
use async_nats::jetstream::stream::{self, DiscardPolicy};
use instrukt_core::config::{ConfigError, Configuration};
use serde::{Deserialize, Serialize};

use crate::transport::{EventScope, NatsClient, NatsEndpoints, NatsError};

/// The stream holding the entries.
const STREAM: &str = "INSTRUKT_SIGN_IN";
/// The subject prefix an entry's state digest completes.
const SUBJECT_PREFIX: &str = "instrukt.signin.";
/// How long an entry waits to be claimed.
const ENTRY_LIFETIME: Duration = Duration::from_secs(600);
/// The most entries held at once.
const MAX_ENTRIES: i64 = 1000;

/// How a sign-in return reached the receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInResponseMode {
    #[default]
    Query,
    Fragment,
}

/// One sign-in return written by ingress and claimed by the waiting computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInReturnEntry {
    pub return_id: String,
    #[serde(default)]
    pub response_mode: SignInResponseMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iss: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
}

/// Outcome of storing one sign-in return entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreOutcome {
    Stored,
    Duplicate,
    Full,
}

/// Why the store could not be used.
#[derive(Debug, thiserror::Error)]
pub enum SignInStoreError {
    #[error("the cluster NATS endpoint is not configured for use: {0}")]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Nats(#[from] NatsError),
}

/// The sign-in return entries on this computer's cluster endpoint.
pub struct SignInStore {
    cluster: NatsClient,
}

impl SignInStore {
    /// Connects to `config`'s cluster endpoint and makes sure the entries'
    /// stream is there.
    pub fn open(config: &Configuration) -> Result<Self, SignInStoreError> {
        let cluster = NatsEndpoints::new(config.nats()?).endpoint(EventScope::Cluster)?;
        cluster.ensure_stream(stream::Config {
            name: STREAM.into(),
            subjects: vec![format!("{SUBJECT_PREFIX}*")],
            max_messages: MAX_ENTRIES,
            max_messages_per_subject: 1,
            discard: DiscardPolicy::New,
            max_age: ENTRY_LIFETIME,
            ..Default::default()
        })?;
        Ok(Self { cluster })
    }

    /// Stores `entry` under `state_digest`, unless an entry already holds
    /// that digest or the store holds its most entries.
    pub fn store(
        &self,
        state_digest: &str,
        entry: &SignInReturnEntry,
    ) -> Result<StoreOutcome, SignInStoreError> {
        let payload = serde_json::to_vec(entry).map_err(|error| NatsError::Failed {
            what: "sign-in return",
            detail: error.to_string(),
        })?;
        let mut headers = HeaderMap::new();
        // Stored only while no entry holds the digest.
        headers.insert("Nats-Expected-Last-Subject-Sequence", "0");
        let subject = format!("{SUBJECT_PREFIX}{state_digest}");
        match self.cluster.publish(&subject, headers, payload) {
            Ok(_) => Ok(StoreOutcome::Stored),
            Err(error) => match error.refusal() {
                Some(ErrorCode::STREAM_WRONG_LAST_SEQUENCE) => Ok(StoreOutcome::Duplicate),
                // The stream refuses a store for any of its limits; only
                // the entry cap reached is capacity.
                Some(ErrorCode::STREAM_STORE_FAILED)
                    if self
                        .cluster
                        .stream_info(STREAM)?
                        .is_some_and(|info| info.state.messages >= MAX_ENTRIES.unsigned_abs()) =>
                {
                    Ok(StoreOutcome::Full)
                }
                _ => Err(error.into()),
            },
        }
    }

    /// Non-destructively checks whether a return entry exists under `state_digest`.
    pub fn has_return(&self, state_digest: &str) -> Result<bool, SignInStoreError> {
        let subject = format!("{SUBJECT_PREFIX}{state_digest}");
        Ok(self.cluster.last_message(STREAM, &subject)?.is_some())
    }

    /// Takes the entry under `state_digest` out of the store, when one is
    /// there; of two claims of one entry, only one receives it.
    pub fn claim(&self, state_digest: &str) -> Result<Option<SignInReturnEntry>, SignInStoreError> {
        let subject = format!("{SUBJECT_PREFIX}{state_digest}");
        let Some(message) = self.cluster.last_message(STREAM, &subject)? else {
            return Ok(None);
        };
        if !self.cluster.delete_message(STREAM, message.sequence)? {
            return Ok(None);
        }
        Ok(serde_json::from_slice(&message.payload).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::{SignInResponseMode, SignInReturnEntry};

    #[test]
    fn legacy_entry_without_response_mode_or_id_token_deserializes_as_query() {
        let legacy_json = r#"{"return_id":"0123456789abcdef0123456789abcdef","code":"abc","iss":"https://id.example"}"#;
        let entry: SignInReturnEntry = serde_json::from_str(legacy_json).expect("legacy json");
        assert_eq!(entry.return_id, "0123456789abcdef0123456789abcdef");
        assert_eq!(entry.response_mode, SignInResponseMode::Query);
        assert_eq!(entry.code.as_deref(), Some("abc"));
        assert_eq!(entry.iss.as_deref(), Some("https://id.example"));
        assert_eq!(entry.id_token, None);
    }

    #[test]
    fn fragment_entry_with_id_token_round_trips() {
        let entry = SignInReturnEntry {
            return_id: "0123456789abcdef0123456789abcdef".to_owned(),
            response_mode: SignInResponseMode::Fragment,
            code: Some("auth-code".to_owned()),
            error: None,
            iss: Some("https://id.example".to_owned()),
            id_token: Some("eyJ.eyJ.sig".to_owned()),
        };
        let bytes = serde_json::to_vec(&entry).expect("serialize");
        let parsed: SignInReturnEntry = serde_json::from_slice(&bytes).expect("deserialize");
        assert_eq!(parsed, entry);
    }
}
