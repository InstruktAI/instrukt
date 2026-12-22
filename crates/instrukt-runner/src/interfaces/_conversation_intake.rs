//! Provider-neutral conversation ingress verification and local acceptance port.

/// Verified, credential-free inbound conversation submission ready for local
/// JetStream publication (`INSTRUKT_CONVERSATIONS`) or remote XKey handoff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedConversationSubmission {
    pub msg_id: String,
    pub payload: Vec<u8>,
}

/// Result of verifying one inbound HTTP request for a declared push
/// conversation route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationVerifyOutcome {
    /// Verified subscription verification challenge body returned verbatim as
    /// `200 text/plain` with `Cache-Control: no-store`.
    Challenge(String),
    /// One or more addressed user messages translated into neutral submissions.
    Messages(Vec<AcceptedConversationSubmission>),
    /// Authenticated provider activity that does not start a turn; respond
    /// HTTP 200 without publishing or relaying.
    Ignored,
}

/// Classified error during conversation ingress verification or local
/// acceptance validation. Each variant carries a sanitized internal diagnostic
/// reason logged by the receiver without exposing internals on the public HTTP
/// wire.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConversationIntakeError {
    #[error("unauthorized conversation delivery: {0}")]
    Unauthorized(String),
    #[error("malformed conversation delivery: {0}")]
    Malformed(String),
    #[error("conversation route conflict or unknown target: {0}")]
    Conflict(String),
    #[error("conversation intake temporarily unavailable: {0}")]
    Unavailable(String),
}

/// Provider-neutral HTTP request inputs supplied to
/// [`ConversationIntake::verify_http`].
#[derive(Debug, Clone, Copy)]
pub enum ConversationHttpRequest<'a> {
    /// Bodyless `GET` subscription verification handshake carrying the raw URL
    /// query string (never logged).
    Handshake { query: &'a str },
    /// `POST` JSON delivery carrying bounded HTTP headers (preserving exact
    /// multiplicity and header names) and raw unparsed request body bytes.
    Delivery {
        headers: &'a [(String, String)],
        body: &'a [u8],
    },
}

/// Public HTTP ingress request inputs supplied to [`ConversationIntake::verify_http`].
pub struct ConversationIngressRequest<'a> {
    pub home: &'a instrukt_core::home::Home,
    pub route: &'a instrukt_core::config::ConversationRoute,
    pub http: ConversationHttpRequest<'a>,
    pub deadline: std::time::Instant,
}

/// Provider-neutral conversation ingress verification and local acceptance
/// port owned by the company context and consumed by `webhooks serve` and
/// `instrukt run`'s cross-computer relay responder.
#[async_trait::async_trait]
pub trait ConversationIntake: Send + Sync {
    /// Whether the declared push connector `kind` supports bodyless `GET`
    /// subscription verification handshakes on `/hooks/inbound/conversations/<route>`.
    fn kind_supports_handshake(&self, _kind: &str) -> bool {
        false
    }

    /// Verify an inbound HTTP request against the route's public identity (and
    /// any narrow declared verification secrets for local routes) and translate
    /// addressed messages into [`AcceptedConversationSubmission`] values,
    /// bounded by `request.deadline`.
    async fn verify_http(
        &self,
        request: ConversationIngressRequest<'_>,
    ) -> Result<ConversationVerifyOutcome, ConversationIntakeError>;

    /// Validate that a verified submission matches the current committed local
    /// company/connector registration on this destination computer before
    /// publishing to local `INSTRUKT_CONVERSATIONS`. Never touches provider
    /// Graph, standing, or agent runtimes.
    fn validate_local_acceptance(
        &self,
        home: &instrukt_core::home::Home,
        admitted: Option<&instrukt_core::config::Admitted>,
        target: &instrukt_core::config::ConversationRouteIdentity,
        msg_id: &str,
        payload: &[u8],
    ) -> Result<(), ConversationIntakeError>;
}
