//! Provider-neutral conversation ingress verification and local acceptance port.

use std::future::Future;
use std::pin::Pin;

/// Verified, credential-free inbound conversation submission ready for local
/// JetStream publication (`INSTRUKT_CONVERSATIONS`) or remote XKey handoff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedConversationSubmission {
    pub msg_id: String,
    pub payload: Vec<u8>,
}

/// Result of verifying one inbound HTTP delivery for a declared push
/// conversation route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationVerifyOutcome {
    /// Addressed user message translated into a neutral submission.
    Addressed(AcceptedConversationSubmission),
    /// Authenticated provider activity that does not start a turn; respond
    /// HTTP 200 without publishing or relaying.
    Ignored,
}

/// Classified error during conversation ingress verification or local
/// acceptance validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConversationIntakeError {
    #[error("unauthorized conversation delivery")]
    Unauthorized,
    #[error("malformed conversation delivery")]
    Malformed,
    #[error("conversation route conflict or unknown target")]
    Conflict,
    #[error("conversation intake temporarily unavailable: {0}")]
    Unavailable(String),
}

/// Public HTTP ingress request inputs supplied to [`ConversationIntake::verify_http`].
pub struct ConversationIngressRequest<'a> {
    pub route: &'a instrukt_core::config::ConversationRoute,
    pub authorization: Option<&'a str>,
    pub body: &'a [u8],
    pub deadline: std::time::Instant,
}

/// Provider-neutral conversation ingress verification and local acceptance
/// port owned by the company context and consumed by `webhooks serve` and
/// `instrukt run`'s cross-computer relay responder.
pub trait ConversationIntake: Send + Sync {
    /// Verify an inbound HTTP delivery strictly against the route's public
    /// identity (no company secrets) and translate addressed messages into an
    /// [`AcceptedConversationSubmission`], bounded by `request.deadline`.
    fn verify_http<'a>(
        &'a self,
        request: ConversationIngressRequest<'a>,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<ConversationVerifyOutcome, ConversationIntakeError>>
                + Send
                + 'a,
        >,
    >;

    /// Validate that a verified submission matches the current committed local
    /// company/connector registration on this destination computer before
    /// publishing to local `INSTRUKT_CONVERSATIONS`. Never touches provider
    /// Graph, standing, or agent runtimes.
    fn validate_local_acceptance(
        &self,
        home: &instrukt_core::home::Home,
        admitted: Option<&instrukt_core::config::Admitted>,
        route: &instrukt_core::config::ConversationRoute,
        msg_id: &str,
        payload: &[u8],
    ) -> Result<(), ConversationIntakeError>;
}
