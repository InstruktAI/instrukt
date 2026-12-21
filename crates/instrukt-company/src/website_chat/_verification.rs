//! Channel-neutral email-wall handoff contract between the website chat
//! connector and `help-desk-flow`
//! (`project/instrukt/spec/feature/company/embedded-chat`).
//!
//! Token lifecycle, expiry, single-use invalidation, and verified-email
//! persistence live exclusively in `help-desk-flow`. When no verifier is
//! wired (`None`), the connector fails closed on verify landing requests and
//! never dispatches late-reply emails.

/// Conversation accepted by the email-wall verifier when a visitor completes
/// verification on the connector's verify landing endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedConversation {
    pub conversation: String,
}

/// Fail-closed refusal returned by [`VisitorVerification::verify`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VerifyRefused {
    #[error("this verification link is invalid, expired, or has already been used")]
    InvalidOrExpired,
    #[error("email verification is currently unavailable")]
    Unavailable,
}

/// Transient or storage error while looking up a verified visitor email.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct VerificationLookupError(pub String);

/// Port implemented by `help-desk-flow` and injected into [`super::WebsiteKind`].
#[async_trait::async_trait]
pub trait VisitorVerification: Send + Sync {
    /// Delegates a POST verification-link submission to the email-wall contract.
    /// Must never be invoked on `GET` requests.
    async fn verify(
        &self,
        company: &str,
        connector: &str,
        link_token: &str,
    ) -> Result<VerifiedConversation, VerifyRefused>;

    /// Reads the verified email address bound to `(company, connector, conversation)`
    /// from the email-wall contract, or `Ok(None)` when unverified.
    async fn verified_email(
        &self,
        company: &str,
        connector: &str,
        conversation: &str,
    ) -> Result<Option<String>, VerificationLookupError>;
}
