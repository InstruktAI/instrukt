//! The values a connector and the connector host exchange.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use instrukt_outside::Wait;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::_channel_history::ThreadListing;

/// Whether a connector is opened for long-lived runner serving or a one-shot
/// CLI/notification command, controlling whether `instrukt-outside::Gate`
/// cooldown checks and waits apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallMode {
    LongLived,
    OneShot,
}

macro_rules! define_conversation_ingress_limits {
    ($body_kib:literal, $headers:literal, $header_kib:literal, $deadline_secs:literal) => {
        /// Maximum JSON request body size accepted on the conversation push
        /// ingress endpoint.
        pub const CONVERSATION_INGRESS_MAX_BODY_BYTES: usize = $body_kib * 1024;
        /// Maximum HTTP header count accepted on the conversation push ingress
        /// endpoint.
        pub const CONVERSATION_INGRESS_MAX_HEADERS: usize = $headers;
        /// Maximum single HTTP header value size accepted on the conversation
        /// push ingress endpoint.
        pub const CONVERSATION_INGRESS_MAX_HEADER_VALUE_BYTES: usize = $header_kib * 1024;
        /// Total wall-clock response budget for the conversation push ingress
        /// endpoint.
        pub const CONVERSATION_INGRESS_DEADLINE: Duration = Duration::from_secs($deadline_secs);

        /// Compile-time human-readable summary of the conversation push ingress
        /// edge limits, derived from the same literals enforced by the server.
        #[macro_export]
        macro_rules! conversation_ingress_limits_text {
            () => {
                concat!(
                    $body_kib,
                    " KiB JSON bodies, ",
                    $headers,
                    " headers, ",
                    $header_kib,
                    " KiB per header, and an ",
                    $deadline_secs,
                    "s total response budget"
                )
            };
        }
    };
}

define_conversation_ingress_limits!(256, 64, 16, 8);

/// Opaque, per-piece authorship evidence attached to an explicit reply or
/// outreach post so the conversation core can distinguish the receiving
/// session's own posts from other sessions sharing the same provider account.
/// Carries a fresh random nonce and a scoped comparison digest — never content,
/// personal data or secret. It names the session only when that session asked
/// for the answer (`answer_to`).
#[derive(Clone, PartialEq, Eq)]
pub struct PostOrigin {
    pub version: u8,
    pub nonce: String,
    pub digest: String,
    /// The writing session, when it wants the answer to this post brought back
    /// to it. As read from a provider it is a claim: the core believes it only
    /// when `digest` was made for that same session.
    pub answer_to: Option<String>,
}

impl std::fmt::Debug for PostOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostOrigin")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// Why a recognized provider authorship marker on an account post could not be
/// used to identify the writing session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginMalformed {
    MissingPayload,
    InvalidVersion,
    UnsupportedVersion,
    InvalidNonce,
    InvalidDigest,
}

impl OriginMalformed {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MissingPayload => "missing_payload",
            Self::InvalidVersion => "invalid_version",
            Self::UnsupportedVersion => "unsupported_version",
            Self::InvalidNonce => "invalid_nonce",
            Self::InvalidDigest => "invalid_digest",
        }
    }
}

/// Authorship evidence extracted from a provider's earlier-message metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum OriginEvidence {
    /// Ordinary post carrying no authorship marker.
    #[default]
    Absent,
    /// Recognized marker with syntactically valid bounded fields.
    Present(PostOrigin),
    /// Recognized marker whose fields were malformed or incomplete.
    Malformed(OriginMalformed),
}

/// Whether an earlier message belongs to the addressed conversation itself or
/// to surrounding discussion before a new conversation began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextScope {
    /// Inside the addressed conversation (direct message or same thread).
    Conversation,
    /// Surrounding discussion outside the addressed conversation (e.g. channel
    /// history preceding a new thread root).
    Surrounding,
}

/// Cheap, pre-enrichment facts of one earlier message offered newest-first to
/// the core context selector (`ContextSelector`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlierFact<'a> {
    /// Optional provider message id (used for deduplication and diagnostics).
    pub id: Option<&'a str>,
    /// Whether this connector's provider account posted the message.
    pub own: bool,
    /// Authorship evidence carried by the provider on an account post.
    pub origin: &'a OriginEvidence,
    /// Whether this record newly addressed the agent under the connector's rules.
    pub addressed: bool,
    /// Whether this record belongs to the conversation or surrounding discussion.
    pub scope: ContextScope,
}

/// One provider-neutral earlier message with transient selection metadata
/// (never serialized or sent to the runtime).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierCandidate {
    pub message: Earlier,
    pub origin: OriginEvidence,
    pub addressed: bool,
    pub scope: ContextScope,
}

impl EarlierCandidate {
    pub fn fact(&self) -> EarlierFact<'_> {
        EarlierFact {
            id: self.message.id.as_deref(),
            own: self.message.own,
            origin: &self.origin,
            addressed: self.addressed,
            scope: self.scope,
        }
    }
}

/// Decision returned by the core context selector for one candidate offered
/// newest-first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextDecision {
    /// Keep this candidate for enrichment and continue scanning older records.
    Take,
    /// Omit this candidate and continue scanning older records.
    Skip,
    /// Stop scanning immediately without keeping this candidate or fetching
    /// further pages.
    Stop,
}

/// One earlier message of a conversation, kept with the addressed message
/// it accompanies until that message is delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earlier {
    pub id: Option<String>,
    pub speaker: String,
    pub email: Option<String>,
    pub own: bool,
    pub at: Option<Timestamp>,
    pub text: String,
    /// The session waiting for the answer to this post, once the core has
    /// verified it; connectors leave it empty.
    pub answer_to: Option<String>,
}

/// Earlier messages available at capture and their delivery limit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Accompanying {
    pub messages: Vec<Earlier>,
    /// The connector's delivery limit.
    pub limit: Option<usize>,
    pub left_out: bool,
}

/// Provider-neutral metadata for one file attached to an addressed message.
/// Carries only metadata and an optional credential-free locator; bytes and
/// pre-authenticated URLs never ride the event spine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub media_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<String>,
}

/// Bounded attachment bytes fetched from a connector while preparing a turn.
/// `Debug` prints only the byte length so file bytes never enter logs.
#[derive(Clone, PartialEq, Eq)]
pub struct FetchedAttachment {
    pub bytes: Vec<u8>,
    pub media_type: Option<String>,
    pub name: Option<String>,
}

impl std::fmt::Debug for FetchedAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FetchedAttachment")
            .field("bytes_len", &self.bytes.len())
            .field("media_type", &self.media_type)
            .field("name", &self.name)
            .finish()
    }
}

/// Why a connector could not fetch an attachment's bytes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttachmentFetchError {
    #[error("attachment exceeds maximum allowed size")]
    TooLarge,
    #[error("connector is not permitted to fetch attachment")]
    NotPermitted,
    #[error(transparent)]
    Unavailable(#[from] ConnectorError),
}

/// Result of checking a connector's provider permissions before serving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionCheck {
    /// Every manifest permission is present.
    Ready,
    /// Serving permissions are present, but one or more non-withholding
    /// permissions are missing; the connector serves while surfacing `finding`
    /// and re-checking after `wait`.
    Degraded { finding: String, wait: Option<Wait> },
}

/// Public route identity supplied to [`crate::Kind::verify_ingress`] when
/// verifying an inbound push webhook request.
#[derive(Debug, Clone, Copy)]
pub struct IngressRoute<'a> {
    pub kind: &'a str,
    pub connector: &'a str,
    pub registration: &'a BTreeMap<String, String>,
    pub canonical_registration: &'a str,
}

/// Narrow, redacted verification-only secrets resolved from the declaring
/// company's secrets file for push kinds that declare
/// `Transport::Push { verification_secrets, .. }`. Never carries posting
/// credentials or unrestricted secret lookup.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct IngressSecrets {
    values: BTreeMap<String, String>,
}

impl IngressSecrets {
    pub fn new(values: BTreeMap<String, String>) -> Self {
        Self { values }
    }

    pub fn get(&self, field: &str) -> Option<&str> {
        self.values.get(field).map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

impl std::fmt::Debug for IngressSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IngressSecrets")
            .field("fields", &self.values.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// Provider-neutral HTTP request inputs passed into [`crate::Kind::verify_ingress`].
#[derive(Debug, Clone, Copy)]
pub enum IngressHttpRequest<'a> {
    /// Bodyless `GET` subscription verification handshake with raw query string
    /// (never logged).
    Handshake { query: &'a str },
    /// `POST` JSON delivery carrying bounded HTTP headers (preserving exact
    /// multiplicity and header names) and raw unparsed request body bytes.
    Delivery {
        headers: &'a [(String, String)],
        body: &'a [u8],
    },
}

/// Outcome of verifying one inbound push HTTP request for a conversation route.
#[derive(Debug, Clone)]
pub enum IngressOutcome {
    /// Verified subscription handshake challenge body returned verbatim as
    /// `200 text/plain` with `Cache-Control: no-store`.
    Challenge(String),
    /// One or more verified addressed messages ready for durable retention or
    /// relay (an empty list is treated identically to [`Self::Ignored`]).
    Messages(Vec<Incoming>),
    /// Authenticated provider activity that does not start a turn (respond 200
    /// without publishing or relaying).
    Ignored,
}

/// Classified refusal or transient outage during push HTTP ingress verification.
#[derive(Debug, Clone, thiserror::Error)]
pub enum IngressVerifyError {
    /// Missing, invalid, expired, or mismatched provider authentication.
    #[error("{0}")]
    Unauthorized(String),
    /// Malformed payload, unsupported route fields, or inconsistent parentage.
    #[error("{0}")]
    Malformed(String),
    /// Temporary signing-key discovery or outside-gate unavailability (HTTP 503).
    #[error("{0}")]
    Unavailable(#[from] ConnectorError),
}

/// How many earlier messages of one conversation accompany an addressed message
/// when the company's `context_messages` names no other number (`conversations`
/// spec).
pub const DEFAULT_CONTEXT_MESSAGES: u64 = 10;

/// Maximum serialized byte size for a persisted credential-free reply reference.
pub const MAX_REPLY_REFERENCE_BYTES: usize = 4096;

/// Current wire version of [`ReplyReferenceEnvelope`].
pub const REPLY_REFERENCE_VERSION: u8 = 1;

/// Neutral, credential-free metadata envelope stored inside
/// `Incoming.reply_reference` and `conversation_turns.reply_reference` for push
/// connectors. Carries only immutable verified activity ordering time,
/// registration/conversation bindings, and an opaque provider destination
/// payload (never bearer tokens, secrets, raw cards, or download URLs).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyReferenceEnvelope {
    pub version: u8,
    pub registration: String,
    pub conversation: String,
    pub activity_at: Timestamp,
    pub destination: String,
}

impl ReplyReferenceEnvelope {
    /// Validate envelope version, non-empty fields, and exact match against
    /// `expected_registration` and `expected_conversation`.
    pub fn validate(
        &self,
        expected_registration: &str,
        expected_conversation: &str,
    ) -> Result<(), &'static str> {
        if self.version != REPLY_REFERENCE_VERSION {
            return Err("unsupported reply reference version");
        }
        if self.registration.trim().is_empty() || self.conversation.trim().is_empty() {
            return Err("reply reference is missing registration or conversation");
        }
        if self.destination.trim().is_empty() {
            return Err("reply reference is missing destination");
        }
        if self.registration != expected_registration {
            return Err("reply reference registration does not match current registration");
        }
        if self.conversation != expected_conversation {
            return Err("reply reference conversation does not match target conversation");
        }
        Ok(())
    }
}

impl std::fmt::Debug for ReplyReferenceEnvelope {
    /// Redacts `destination` so provider service URLs never enter diagnostics.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplyReferenceEnvelope")
            .field("version", &self.version)
            .field("registration", &self.registration)
            .field("conversation", &self.conversation)
            .field("activity_at", &self.activity_at)
            .finish_non_exhaustive()
    }
}

/// Verified, credential-free request/destination metadata passed by the host
/// to connector operations. Absent for connection kinds such as Slack; required
/// for push kinds such as Teams.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct RequestContext<'a> {
    pub registration: Option<&'a str>,
    pub reply_reference: Option<&'a str>,
    /// Verified attachments already carried on the inbound activity (for
    /// example Connector media attachments that Graph message reads omit).
    pub incoming_attachments: &'a [Attachment],
}

impl<'a> RequestContext<'a> {
    pub const fn new(registration: Option<&'a str>, reply_reference: Option<&'a str>) -> Self {
        Self {
            registration,
            reply_reference,
            incoming_attachments: &[],
        }
    }

    pub const fn with_incoming_attachments(mut self, attachments: &'a [Attachment]) -> Self {
        self.incoming_attachments = attachments;
        self
    }
}

impl std::fmt::Debug for RequestContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestContext")
            .field("registration", &self.registration)
            .field("has_reply_reference", &self.reply_reference.is_some())
            .field("incoming_attachments_len", &self.incoming_attachments.len())
            .finish()
    }
}

/// What a connector supplies for one message addressed to the agent, as it
/// arrives. The company whose connector received it is the host's to add.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Incoming {
    pub connector: String,
    pub conversation: String,
    /// The connector's identity of the message, unique in its conversation.
    pub message: String,
    /// The sender's identity on the connector. It decides nothing:
    /// admission reads the provider's record for it.
    pub sender: String,
    /// Optional provider-supplied sender display name (for example a Telegram
    /// or WhatsApp profile name); advisory presentation metadata only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_display: Option<String>,
    pub written_at: Timestamp,
    pub text: String,
    /// Whether the conversation is a direct message rather than a channel or group.
    #[serde(default)]
    pub is_direct: bool,
    /// Optional connector-supplied thread identifier when the conversation is
    /// threaded (`None` for direct messages or unthreaded places). Keeps
    /// `conversation` opaque to generic company logic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// Provider-neutral references to files attached to this addressed message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Opaque provider-neutral registration identity for push connectors;
    /// absent and omitted for connection kinds such as Slack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration: Option<String>,
    /// Bounded, credential-free verified destination envelope serialized for
    /// push connectors; absent and omitted for connection kinds such as Slack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_reference: Option<String>,
    /// The provider's id of the channel the conversation is a thread of; absent
    /// for a direct message and where a connector serves no channel as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// The edit this delivery reports; absent for a message as first written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<Edit>,
}

impl Incoming {
    /// When what this delivery reports happened: the edit, or the writing of
    /// the message.
    pub fn occurred_at(&self) -> Timestamp {
        self.edit.map_or(self.written_at, |edit| edit.at)
    }
}

/// An edit of a message a person wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub at: Timestamp,
    /// Whether the edited message addresses the agent. An edit that does not
    /// carries no text and no attachments.
    pub addressed: bool,
}

/// A provider page and the in-memory continuation for the next request within
/// one reconnect scan pass.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ReadBackPage {
    pub items: Vec<(Incoming, String)>,
    /// The recent threads of the channels with one agent, each read to its end.
    pub threads: Vec<ThreadListing>,
    pub next: Option<String>,
}

/// Why a page could not be read; `wait` is the outside gate's wait when the
/// provider was unavailable.
#[derive(Debug, thiserror::Error)]
#[error("{}", rendered(cause, wait.as_ref()))]
pub struct ReadBackError {
    pub cause: String,
    pub wait: Option<Wait>,
}

/// A cause followed by the outside gate's rendering of its wait, when it has
/// one: what a recorded cause shows the operator.
fn rendered(cause: &str, wait: Option<&Wait>) -> String {
    match wait {
        Some(wait) => format!("{cause}; {wait}"),
        None => cause.to_owned(),
    }
}

/// The sender of an admitted message, as the provider gave them when it was
/// admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    pub name: String,
    pub email: Option<String>,
    pub is_admin: bool,
}

/// Admission outcome paired with the speaker's unaltered profile display name
/// (when available and supported by the connector) for voice transcript echoes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryAdmission {
    pub admission: Admission,
    /// Unaltered profile display name (never a raw provider ID or email
    /// fallback). `None` when unavailable or unsupported.
    pub speaker_display_name: Option<String>,
}

/// Ordered verbatim voice transcript(s) prepared from one addressed message,
/// handed to a connector to post before the agent's turn starts. `Debug`
/// redacts both speaker name and transcript text so neither enters logs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct VoiceTranscript<'a> {
    /// Unaltered profile display name, or `None` when unavailable (post the
    /// quote without a name line).
    pub speaker: Option<&'a str>,
    /// Ordered non-empty verbatim transcripts from the addressed message.
    pub transcripts: &'a [&'a str],
}

impl std::fmt::Debug for VoiceTranscript<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceTranscript")
            .field("has_speaker", &self.speaker.is_some())
            .field("transcripts_len", &self.transcripts.len())
            .finish()
    }
}

/// The clock a kind keeps its provider's waits by.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// Why a connector could not do what it was asked; its rendering is kept
/// where the work it concerns is recorded. `wait` is the outside gate's wait
/// when the provider was unavailable, which the host paces by.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", rendered(cause, wait.as_ref()))]
pub struct ConnectorError {
    pub cause: String,
    pub wait: Option<Wait>,
}

impl ConnectorError {
    /// A failure without a wait.
    pub fn new(cause: impl Into<String>) -> Self {
        Self {
            cause: cause.into(),
            wait: None,
        }
    }

    /// The provider is unavailable until `wait`.
    pub fn waiting(cause: impl Into<String>, wait: Wait) -> Self {
        Self {
            cause: cause.into(),
            wait: Some(wait),
        }
    }
}

/// Evidence returned by one successful provider post; neither field is required.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnswerReceipt {
    pub message_id: Option<String>,
    pub posted_at: Option<Timestamp>,
}

/// Typed delivery disposition carried by [`AnswerError`] so callers can
/// distinguish closed channels / expired reply windows from transient or
/// ambiguous transport failures without string matching.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AnswerDisposition {
    /// Transient failure, rate limit, timeout, unknown acceptance, or other
    /// refusal where email fallback must not run.
    #[default]
    Other,
    /// Provider explicitly refused delivery because the channel's customer-
    /// service reply window has expired (for example WhatsApp's 24-hour window).
    ReplyWindowExpired,
    /// Provider explicitly refused delivery because the visitor's channel
    /// session is closed or disconnected (for example a closed website chat).
    ChannelClosed,
}

impl AnswerDisposition {
    /// Whether this disposition allows late-reply fallback to a verified email
    /// address when zero pieces of the reply were delivered.
    pub fn allows_email_fallback(self) -> bool {
        matches!(self, Self::ReplyWindowExpired | Self::ChannelClosed)
    }
}

/// The result of an unsuccessful attempt to post.
#[derive(Debug, thiserror::Error)]
#[error("{cause}")]
pub struct AnswerError {
    pub cause: String,
    pub disposition: AnswerDisposition,
}

impl AnswerError {
    pub fn new(cause: impl Into<String>) -> Self {
        Self {
            cause: cause.into(),
            disposition: AnswerDisposition::Other,
        }
    }

    pub fn reply_window_expired(cause: impl Into<String>) -> Self {
        Self {
            cause: cause.into(),
            disposition: AnswerDisposition::ReplyWindowExpired,
        }
    }

    pub fn channel_closed(cause: impl Into<String>) -> Self {
        Self {
            cause: cause.into(),
            disposition: AnswerDisposition::ChannelClosed,
        }
    }
}

/// Receipt returned after posting a private direct message to a user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirectMessageReceipt {
    pub channel: Option<String>,
    pub message_id: Option<String>,
}

/// Failure posting a private direct message to a user, classified by whether
/// the provider failure is retryable (rate limit, server error, transport) or final.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessageError {
    #[error("{0}")]
    Retryable(String),
    #[error("{0}")]
    Final(String),
}

/// What the provider says about the sender of an addressed message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    /// One of the company's own, with what the provider gave about them.
    Admitted(Sender),
    /// Not one of the company's own: they receive the fixed reply.
    NotOwn,
    /// Nothing is decided yet; the message waits, with this cause and the
    /// outside gate's wait when the provider was unavailable.
    Undecided { cause: String, wait: Option<Wait> },
}

/// Why an addressed message was refused without starting or waking a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalReason {
    /// Sender is not a full member of the company's workspace.
    NotOwn,
    /// Connector admits workspace administrators only and sender is not one.
    NotAdmin,
}

impl RefusalReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotOwn => "not_own",
            Self::NotAdmin => "not_admin",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "not_own" => Some(Self::NotOwn),
            "not_admin" => Some(Self::NotAdmin),
            _ => None,
        }
    }
}

/// Optional provider-owned presentation facts; never conversation identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationDisplay {
    Channel(String),
    Direct(String),
}

/// What a connector returns from [`crate::Connector::capture`]: optional
/// presentation facts, an optional static fallback label used when no display
/// enrichment is available, the addressed text with mentions rendered as names,
/// and the earlier messages accepted by [`crate::ContextSelector`] in
/// newest-first order. The company core reverses them and pairs them with the
/// selector's limit and `left_out` flag to assemble [`Accompanying`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedSource {
    pub display: Option<ConversationDisplay>,
    /// Static connector-supplied fallback label used when `display` is absent
    /// (e.g. `"Slack thread"`).
    pub fallback_label: Option<String>,
    /// The addressed text, mentions written as names.
    pub text: String,
    /// Selected earlier messages, newest first, matching every
    /// [`ContextDecision::Take`] returned during capture.
    pub selected_newest_first: Vec<Earlier>,
    /// Optional authoritative ordered attachment references from the addressed
    /// provider record. `None` preserves `Incoming.attachments`; `Some(list)`
    /// replaces it authoritatively (including `Some(vec![])` distinct from a
    /// failed capture).
    pub attachments: Option<Vec<Attachment>>,
}

/// What a connector declares about its channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most characters one posted part of an answer holds.
    pub message_chars: usize,
    /// How often the working indicator is set again while it stays; `None`
    /// when the provider has no indicator.
    pub working_refresh: Option<Duration>,
}

/// Where the status for an addressed message sits, as its connector names
/// it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place(pub String, pub String);

/// What a status shows a person of their unfinished message.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    /// The assistant is working on the request.
    Working,
    /// The assistant cannot work on it now, and the message is saved.
    Unavailable,
    /// The newest message the agent has written in the running turn, as
    /// written: shown as it is.
    Update(String),
}

/// One channel a connector can reach for direct outreach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReachableChannel {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub address: String,
    pub is_private: bool,
}

/// One full workspace member a connector can reach by direct outreach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReachableMember {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub is_admin: bool,
}

/// A parsed CLI target address for direct company outreach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetSpec {
    Email(String),
    Channel(String),
    Conversation(String),
}

impl TargetSpec {
    /// Parse a target address (`email`, `#channel`, or raw conversation id).
    pub fn parse(raw: &str) -> Result<Self, TargetError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(TargetError::NotFound(
                "target address cannot be empty".into(),
            ));
        }
        if let Some(rest) = trimmed.strip_prefix('#') {
            let name = rest.trim();
            if name.is_empty() {
                return Err(TargetError::NotFound(format!(
                    "invalid channel target '{trimmed}': missing channel name"
                )));
            }
            return Ok(Self::Channel(name.to_owned()));
        }
        if !trimmed.chars().any(char::is_whitespace)
            && !trimmed.contains(':')
            && !trimmed.contains('/')
            && let Some((local, domain)) = trimmed.split_once('@')
            && !local.is_empty()
            && !domain.is_empty()
            && !domain.contains('@')
        {
            return Ok(Self::Email(trimmed.to_lowercase()));
        }
        Ok(Self::Conversation(trimmed.to_owned()))
    }
}

/// Whether a resolved target is a direct conversation with a specific member
/// (carrying the provider user identity ready for
/// [`crate::Connector::direct_message`]) or a channel/group conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetKind {
    Direct { recipient: String },
    Channel,
}

/// A provider-resolved outreach destination. `conversation` is the destination
/// ready for [`crate::Connector::answer`], and `kind` distinguishes direct
/// targets (with their provider `recipient` identity for
/// [`crate::Connector::direct_message`]) from channel targets.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedTarget {
    pub conversation: String,
    pub display: String,
    pub kind: TargetKind,
    /// The verified destination a push connector posts to, as a
    /// [`ReplyReferenceEnvelope`]; absent for connection kinds such as Slack.
    #[serde(skip)]
    pub reply_reference: Option<String>,
}

impl std::fmt::Debug for ResolvedTarget {
    /// Leaves out the reference, so provider service URLs never enter diagnostics.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedTarget")
            .field("conversation", &self.conversation)
            .field("display", &self.display)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl ResolvedTarget {
    /// What a post to this target is sent under, for the `registration` it was
    /// resolved under.
    pub fn request_context<'a>(&'a self, registration: Option<&'a str>) -> RequestContext<'a> {
        RequestContext::new(registration, self.reply_reference.as_deref())
    }

    pub fn is_direct(&self) -> bool {
        matches!(self.kind, TargetKind::Direct { .. })
    }
}

/// Why a direct-outreach target could not be resolved.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TargetError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Ambiguous(String),
    #[error(transparent)]
    Provider(#[from] ConnectorError),
}

/// Provider receipt returned after scheduling a future message via
/// [`crate::Connector::schedule_message`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledReceipt {
    pub id: String,
    pub conversation: String,
    pub post_at: Timestamp,
}

/// One pending scheduled message returned by
/// [`crate::Connector::list_scheduled_messages`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledMessage {
    pub id: String,
    pub conversation: String,
    pub post_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// One existing message: the connector's id of it, within its conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageAddress {
    pub conversation: String,
    pub message: String,
}

/// A reaction the provider confirmed via [`crate::Connector::react`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionReceipt {
    pub conversation: String,
    pub message: String,
    /// The provider's name of the reaction.
    pub reaction: String,
    /// Whether this connector's account had placed the same reaction before;
    /// `None` when the provider does not tell.
    pub already_present: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_spec_parses_email_channel_and_conversation_addresses() {
        assert_eq!(
            TargetSpec::parse("  Alice.Smith@Example.COM "),
            Ok(TargetSpec::Email("alice.smith@example.com".into()))
        );
        assert_eq!(
            TargetSpec::parse("#general"),
            Ok(TargetSpec::Channel("general".into()))
        );
        assert_eq!(
            TargetSpec::parse("#Sales Team/General"),
            Ok(TargetSpec::Channel("Sales Team/General".into()))
        );
        assert_eq!(
            TargetSpec::parse("C0123/1700.1"),
            Ok(TargetSpec::Conversation("C0123/1700.1".into()))
        );
        assert_eq!(
            TargetSpec::parse("19:abc@thread.v2"),
            Ok(TargetSpec::Conversation("19:abc@thread.v2".into()))
        );
        assert!(matches!(
            TargetSpec::parse("   "),
            Err(TargetError::NotFound(_))
        ));
        assert!(matches!(
            TargetSpec::parse("#"),
            Err(TargetError::NotFound(_))
        ));
        assert!(matches!(
            TargetSpec::parse("#   "),
            Err(TargetError::NotFound(_))
        ));
    }

    #[test]
    fn incoming_deserializes_with_default_attachments_when_omitted() {
        use serde::Deserialize;
        use serde::de::value::{Error as DeError, MapDeserializer};

        #[derive(Clone)]
        enum FieldVal {
            Str(&'static str),
            Bool(bool),
        }
        impl<'de> serde::de::IntoDeserializer<'de, DeError> for FieldVal {
            type Deserializer = Self;
            fn into_deserializer(self) -> Self::Deserializer {
                self
            }
        }
        impl<'de> serde::Deserializer<'de> for FieldVal {
            type Error = DeError;
            fn deserialize_any<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                match self {
                    Self::Str(s) => visitor.visit_str(s),
                    Self::Bool(b) => visitor.visit_bool(b),
                }
            }
            fn deserialize_option<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                visitor.visit_some(self)
            }
            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes
                byte_buf unit unit_struct newtype_struct seq tuple tuple_struct
                map struct enum identifier ignored_any
            }
        }

        // Simulates a pre-upgrade `Incoming` payload on `INSTRUKT_CONVERSATIONS`
        // written before `Incoming.attachments` existed.
        let legacy_incoming = vec![
            ("connector", FieldVal::Str("slack")),
            ("conversation", FieldVal::Str("C1/1700.0001")),
            ("message", FieldVal::Str("1700.0001")),
            ("sender", FieldVal::Str("USTEVEN")),
            ("written_at", FieldVal::Str("2026-11-20T10:00:00Z")),
            ("text", FieldVal::Str("hello")),
            ("is_direct", FieldVal::Bool(false)),
            ("thread", FieldVal::Str("1700.0001")),
        ];
        let incoming = Incoming::deserialize(MapDeserializer::<_, DeError>::new(
            legacy_incoming.into_iter(),
        ))
        .expect("legacy Incoming without attachments");
        assert_eq!(incoming.connector, "slack");
        assert!(incoming.attachments.is_empty());
    }

    #[test]
    fn fetched_attachment_debug_redacts_bytes() {
        let fetched = FetchedAttachment {
            bytes: b"secret-audio-payload".to_vec(),
            media_type: Some("audio/mp4".into()),
            name: Some("clip.m4a".into()),
        };
        let rendered = format!("{fetched:?}");
        assert!(!rendered.is_empty());
        assert!(!rendered.contains("secret-audio-payload"));
    }
}
