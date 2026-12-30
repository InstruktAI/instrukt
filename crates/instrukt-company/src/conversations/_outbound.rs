//! Direct outbound company messaging (`instrukt company reply`,
//! `instrukt company members`, `instrukt company channels`,
//! `instrukt company message`) and shared ordered-piece connector posting.
//!
//! Invariants:
//! - `instrukt company reply` is strictly confined to the calling session's
//!   bound `(company, connector)` read via lock-free WAL `StateRead`.
//! - `instrukt company members`, `channels`, `message`, and `scheduled` default
//!   to the calling session's bound `(company, connector)` (refusing conflicting
//!   selectors so bound sessions stay inside their external tenant boundary),
//!   and accept explicit `--company` + `--connector` from unbound standing or
//!   human sessions (`project/instrukt/policy/standing-agent-freedom`), loading
//!   only the selected company's configuration and secrets.
//! - Outbound connector I/O (`Connector::answer`, `Connector::list_members`,
//!   `Connector::list_channels`, `Connector::resolve_target`) executes directly
//!   outside any database lock or transaction (`sdlc/policy/state-storage`).
//! - `instrukt company reply` commits one short post-effect local settlement
//!   transaction to `state/instrukt.db` strictly after every piece is accepted
//!   by the connector, preserving `dispatch_command_id`, `observed_run_id`, and
//!   `turn_started_at` so mid-turn `speaker()` and `instrukt company status`
//!   remain active.
//! - `instrukt company message` performs zero `state/instrukt.db` writes and
//!   never acquires `state/writer.lock`.
use std::sync::Arc;
use std::time::Duration;

use instrukt_connector::{
    AnswerDisposition, AnswerReceipt, Connector, ConnectorError, PostOrigin, ReachableChannel,
    ReachableMember, RequestContext, ResolvedTarget, SecretResolver, TargetError, TargetKind,
    TargetSpec,
};
use instrukt_core::config::{Configuration, SecretSource, resolve_secret_from};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_outside::{Gate, Report};
use instrukt_runner::keyed;
use instrukt_runner::runtime::RuntimeAdapter;
use instrukt_runner::state::{RunnerState, StateError};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::RegisteredKind;
use crate::connector_host::declared_values;

use super::_binding::{
    current_push_registration_from_home, held_reply_reference, provider_conversation,
    resolve_persisted_reply_reference, resolve_personal_reply_reference,
    verify_binding_registration,
};
use super::_delivery_identity::create_post_origin;
use super::_scope::BindingScope;
use super::_speaker::{
    ConversationBinding, SpeakerError, conversation_binding, resolve_active_turn_within,
    validate_target_conversation,
};
use super::_store::{TurnKey, mark_replied};
use super::ConversationError;

/// Split `text` into parts of at most `limit` characters, changing nothing
/// in it. While more than `limit` characters remain, a part takes the first
/// `limit` of them and ends after the last line break among them when that
/// line break lies after the first half, and after the `limit`th character
/// otherwise. The remainder is the last part, unchanged; an empty text has
/// no part.
pub fn split(text: &str, limit: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while rest.chars().count() > limit {
        let mut end = 0;
        let mut after_break = None;
        for (index, (at, character)) in rest.char_indices().take(limit).enumerate() {
            end = at + character.len_utf8();
            if character == '\n' && index >= limit / 2 {
                after_break = Some(end);
            }
        }
        let at = after_break.unwrap_or(end);
        parts.push(rest[..at].to_owned());
        rest = &rest[at..];
    }
    if !rest.is_empty() {
        parts.push(rest.to_owned());
    }
    parts
}

/// Maximum wait budget for live turn correlation during `instrukt company reply`.
const REPLY_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(5);

/// Origin classification for an explicit reply.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ReplyOrigin {
    AddressedTurn {
        /// Where the message being answered stands.
        conversation: String,
        message: String,
        /// The speaker's provider identity, when the provider reports them as
        /// a workspace administrator.
        administrator: Option<String>,
    },
    DirectOrCrossConversation,
}

/// Summary of an explicit reply posted directly through the connector.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostedReply {
    pub company: String,
    pub connector: String,
    pub conversation: String,
    pub turn: String,
    pub pieces: usize,
}

/// Summary of a direct outreach message posted directly through the connector.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostedOutreach {
    pub company: String,
    pub connector: String,
    pub conversation: String,
    pub display: String,
    pub is_direct: bool,
    pub turn: String,
    pub pieces: usize,
}

/// Parameters for [`send_explicit_reply`].
pub struct ExplicitReply<'a> {
    pub home: &'a Home,
    pub caller: &'a SessionRef,
    pub adapter: &'a dyn RuntimeAdapter,
    pub builders: &'a [RegisteredKind],
    pub env_lookup: &'a dyn Fn(&str) -> Option<String>,
    pub meter: &'a instrukt_outside::CallMeter,
    pub requested_conversation: Option<&'a str>,
    pub text: &'a str,
    /// Whether the administrator speaking in this turn is also sent the link
    /// to the calling session's thread, in a private message.
    pub thread_link: bool,
    pub now: Timestamp,
}

struct CompanySecretResolver<'a> {
    home: &'a Home,
    company: ProjectSlug,
}

impl SecretResolver for CompanySecretResolver<'_> {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        resolve_secret_from(
            self.home,
            &SecretSource::Company(self.company.clone()),
            reference,
        )
        .map_err(|err| ConnectorError::new(err.to_string()))
    }
}

/// The connector kinds this build registers, and the meter the outside calls
/// of a connector opened from them are counted on.
#[derive(Clone, Copy)]
pub(crate) struct ConnectorKinds<'a> {
    pub(crate) builders: &'a [RegisteredKind],
    pub(crate) meter: &'a instrukt_outside::CallMeter,
}

/// Open a company home's declared connector outside any SQLite lock, reusing
/// that company's `company.yaml` connector declaration and `secrets.env`; its
/// outside calls are counted under `meter_caller`.
pub(crate) fn open_company_connector(
    home: &Home,
    company: &ProjectSlug,
    connector_name: &str,
    kinds: ConnectorKinds<'_>,
    env_lookup: &dyn Fn(&str) -> Option<String>,
    meter_caller: &str,
    gate: Gate,
) -> Result<Box<dyn Connector>, ConversationError> {
    let cfg = Configuration::load_company(home, company)?;
    let declared = cfg
        .connectors()?
        .into_iter()
        .find(|declared| declared.key == connector_name)
        .ok_or_else(|| {
            ConversationError::Refused(format!(
                "connector `{connector_name}` is not declared for company `{company}`"
            ))
        })?;
    let entry = kinds
        .builders
        .iter()
        .find(|entry| entry.declaration.key == declared.kind)
        .ok_or_else(|| {
            ConversationError::Refused(format!(
                "connector kind `{}` is not registered in this build",
                declared.kind
            ))
        })?;
    let kind = (entry.build)(crate::KindBuildContext {
        home: Some(home),
        env: env_lookup,
        gate,
        meter: kinds.meter.clone(),
        caller: meter_caller,
        mode: instrukt_connector::CallMode::OneShot,
        clock: crate::website_chat::system_clock(),
        website_hub: None,
        visitor_verification: None,
    })?;
    let secrets = CompanySecretResolver {
        home,
        company: company.clone(),
    };
    let connector = kind.open(
        company.as_str(),
        connector_name,
        &declared_values(&declared.entry),
        &secrets,
    )?;
    Ok(connector)
}

fn open_connector_for_binding(
    home: &Home,
    binding: &ConversationBinding,
    builders: &[RegisteredKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    meter: &instrukt_outside::CallMeter,
    meter_caller: &str,
    now: Timestamp,
) -> Result<Box<dyn Connector>, ConversationError> {
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        Report::to(|_| {}),
    );
    open_company_connector(
        home,
        &binding.company,
        &binding.connector,
        ConnectorKinds { builders, meter },
        env_lookup,
        meter_caller,
        gate,
    )
}

/// Optional explicit `(company, connector)` target for outbound company
/// discovery, outreach, and scheduled-message commands. Bound conversation
/// sessions default to their bound `(company, connector)` when omitted;
/// unbound standing or human callers pass both.
#[derive(Debug, Clone, Copy, Default)]
pub struct OutreachTarget<'a> {
    pub company: Option<&'a ProjectSlug>,
    pub connector: Option<&'a str>,
}

/// Shared caller, target, and connector-factory context for outbound company
/// discovery, outreach, and scheduled-message calls.
pub struct OutreachContext<'a> {
    pub home: &'a Home,
    pub caller: Option<&'a SessionRef>,
    pub target: OutreachTarget<'a>,
    pub builders: &'a [RegisteredKind],
    pub env_lookup: &'a dyn Fn(&str) -> Option<String>,
    pub meter: &'a instrukt_outside::CallMeter,
    pub now: Timestamp,
}

pub(super) struct ResolvedConnector {
    pub company: ProjectSlug,
    pub connector: String,
    /// The current registration of a push connector.
    pub registration: Option<String>,
    pub client: Box<dyn Connector>,
}

impl ResolvedConnector {
    /// Resolve `spec` to a destination this connector can post to now.
    pub(super) fn resolve(
        &self,
        home: &Home,
        spec: &TargetSpec,
    ) -> Result<ResolvedTarget, ConversationError> {
        instrukt_outside::runtime::block_on(resolve_target(
            self.client.as_ref(),
            home,
            &self.company,
            &self.connector,
            self.registration.as_deref(),
            spec,
        ))
        .map_err(|err| ConversationError::Refused(err.to_string()))?
    }
}

/// The provider's id of the conversation `raw` names and, on a push connector,
/// the verified reference held for it. One of another registration is refused.
pub(super) fn known_conversation(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    registration: Option<&str>,
    raw: &str,
) -> Result<(String, Option<String>), ConversationError> {
    let Some(registration) = registration else {
        return Ok((raw.to_owned(), None));
    };
    Ok((
        provider_conversation(raw).to_owned(),
        held_reply_reference(home, company, connector, raw, registration)?,
    ))
}

/// Resolve `spec` through `client`, the company's connector `name`, under its
/// current `registration`. A raw conversation id goes with the verified
/// reference held for it, and one of another registration is refused.
pub(crate) async fn resolve_target(
    client: &dyn Connector,
    home: &Home,
    company: &ProjectSlug,
    name: &str,
    registration: Option<&str>,
    spec: &TargetSpec,
) -> Result<ResolvedTarget, ConversationError> {
    let (spec, held) = match spec {
        TargetSpec::Conversation(raw) => {
            let (conversation, held) = known_conversation(home, company, name, registration, raw)?;
            (TargetSpec::Conversation(conversation), held)
        }
        _ => (spec.clone(), None),
    };
    client
        .resolve_target(&spec, RequestContext::new(registration, held.as_deref()))
        .await
        .map_err(|err| ConversationError::Refused(err.to_string()))
}

/// Post `text`, which no session wrote, to the configured `target` of the
/// company's connector `name`: privately to a member, openly to a channel.
pub(crate) async fn notify_target(
    client: &dyn Connector,
    home: &Home,
    company: &ProjectSlug,
    name: &str,
    registration: Option<&str>,
    target: &str,
    text: &str,
) -> Result<(), String> {
    let spec = TargetSpec::parse(target).map_err(|err| err.to_string())?;
    let resolved = resolve_target(client, home, company, name, registration, &spec)
        .await
        .map_err(|err| err.to_string())?;
    let context = resolved.request_context(registration);
    if let TargetKind::Direct { recipient } = &resolved.kind {
        return client
            .direct_message(recipient, text, context)
            .await
            .map(|_| ())
            .map_err(|err| err.to_string());
    }
    for part in &split(text, client.limits().message_chars) {
        client
            .answer(&resolved.conversation, part, None, context)
            .await
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

pub(super) fn open_outreach_connector(
    ctx: &OutreachContext<'_>,
    meter_caller: &str,
) -> Result<ResolvedConnector, ConversationError> {
    let explicit_connector = match ctx.target.connector {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ConversationError::Refused(
                    "`--connector` must not be empty".into(),
                ));
            }
            Some(trimmed)
        }
        None => None,
    };
    let binding = match ctx.caller {
        Some(session) => conversation_binding(ctx.home, session).map_err(StateError::from)?,
        None => None,
    };
    if let Some(binding) = binding {
        if ctx
            .target
            .company
            .is_some_and(|company| company != &binding.company)
            || explicit_connector.is_some_and(|connector| connector != binding.connector)
        {
            return Err(ConversationError::Refused(format!(
                "this session is bound to company `{}` connector `{}`; explicit `--company`/`--connector` selectors must match the bound conversation",
                binding.company, binding.connector
            )));
        }
        let current_reg =
            current_push_registration_from_home(ctx.home, &binding.company, &binding.connector)?;
        verify_binding_registration(&binding.conversation, current_reg.as_deref())?;
        let client = open_connector_for_binding(
            ctx.home,
            &binding,
            ctx.builders,
            ctx.env_lookup,
            ctx.meter,
            meter_caller,
            ctx.now,
        )?;
        return Ok(ResolvedConnector {
            company: binding.company,
            connector: binding.connector,
            registration: current_reg,
            client,
        });
    }
    let (Some(company), Some(connector_name)) = (ctx.target.company, explicit_connector) else {
        return Err(ConversationError::Refused(
            "this session is not bound to an active company conversation; pass both `--company` and `--connector` to target a company connector explicitly".into(),
        ));
    };
    let registration = current_push_registration_from_home(ctx.home, company, connector_name)?;
    let now = ctx.now;
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        Report::to(|_| {}),
    );
    let client = open_company_connector(
        ctx.home,
        company,
        connector_name,
        ConnectorKinds {
            builders: ctx.builders,
            meter: ctx.meter,
        },
        ctx.env_lookup,
        meter_caller,
        gate,
    )?;
    Ok(ResolvedConnector {
        company: company.clone(),
        connector: connector_name.to_owned(),
        registration,
        client,
    })
}

/// Where the agent of `channel` replies: under the message that calls it, at
/// the top level when none does, or in the place of the channel it names.
fn place_in_channel(
    connector: &dyn Connector,
    channel: &str,
    requested: Option<&str>,
    origin: &ReplyOrigin,
) -> Result<String, ConversationError> {
    let Some(requested) = requested.map(str::trim) else {
        return Ok(match origin {
            ReplyOrigin::AddressedTurn { conversation, .. } => conversation.clone(),
            ReplyOrigin::DirectOrCrossConversation => channel.to_owned(),
        });
    };
    if connector
        .channel_history()
        .is_some_and(|history| history.channel_of(requested) == channel)
    {
        return Ok(requested.to_owned());
    }
    Err(ConversationError::Refused(format!(
        "conversation `{requested}` is outside this session's channel `{channel}`"
    )))
}

fn resolve_reply_origin(
    home: &Home,
    caller: &SessionRef,
    binding: &ConversationBinding,
    target_conversation: Option<&str>,
    adapter: &dyn RuntimeAdapter,
) -> Result<ReplyOrigin, ConversationError> {
    match resolve_active_turn_within(home, caller, adapter, REPLY_OBSERVATION_TIMEOUT) {
        Ok(Some(active)) => {
            // The agent of a channel may answer in another of its threads.
            if binding.session_scope == BindingScope::Company
                && Some(active.conversation.as_str()) != target_conversation
            {
                Ok(ReplyOrigin::DirectOrCrossConversation)
            } else {
                let speaker = active.speaker;
                Ok(ReplyOrigin::AddressedTurn {
                    conversation: active.conversation,
                    message: active.message,
                    administrator: speaker.identity.filter(|_| speaker.is_admin),
                })
            }
        }
        Ok(None) => Ok(ReplyOrigin::DirectOrCrossConversation),
        Err(SpeakerError::NotRunning {
            presence: instrukt_runtime::Presence::Present,
            state: instrukt_runtime::SessionState::InputReady,
        }) => Ok(ReplyOrigin::DirectOrCrossConversation),
        Err(error) => Err(ConversationError::Refused(error.to_string())),
    }
}

/// Session scope for minting one fresh per-piece authorship marker on ordinary
/// session posts (`instrukt company reply` and `instrukt company message`).
#[derive(Clone, Copy)]
pub(super) struct PostOriginScope<'a> {
    pub company: &'a str,
    pub connector: &'a str,
    pub session: &'a SessionRef,
    /// Whether the session wants the answer to this post brought back to it.
    pub answer_back: bool,
}

impl PostOriginScope<'_> {
    fn mint(self) -> Result<PostOrigin, ConversationError> {
        let mut origin = create_post_origin(self.company, self.connector, self.session)?;
        origin.answer_to = self.answer_back.then(|| self.session.to_string());
        Ok(origin)
    }
}

/// Detailed failure returned when posting ordered pieces through a connector,
/// preserving the provider's [`AnswerDisposition`] and how many leading pieces
/// were already accepted so late-reply email fallback never duplicates partial
/// deliveries or triggers on transient outages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{cause}")]
pub struct PostPiecesError {
    pub cause: String,
    pub disposition: AnswerDisposition,
    pub pieces_delivered: usize,
}

pub(super) fn post_direct_pieces_detailed(
    connector: &dyn Connector,
    conversation: &str,
    parts: &[String],
    origin_scope: Option<PostOriginScope<'_>>,
    context: RequestContext<'_>,
    now: Timestamp,
) -> Result<Vec<AnswerReceipt>, PostPiecesError> {
    let mut receipts = Vec::with_capacity(parts.len());
    for part in parts {
        let origin = origin_scope
            .map(PostOriginScope::mint)
            .transpose()
            .map_err(|err| PostPiecesError {
                cause: err.to_string(),
                disposition: AnswerDisposition::Other,
                pieces_delivered: receipts.len(),
            })?;
        let mut receipt = instrukt_outside::runtime::block_on(connector.answer(
            conversation,
            part,
            origin.as_ref(),
            context,
        ))
        .map_err(|err| PostPiecesError {
            cause: err.to_string(),
            disposition: AnswerDisposition::Other,
            pieces_delivered: receipts.len(),
        })?
        .map_err(|err| PostPiecesError {
            cause: err.cause,
            disposition: err.disposition,
            pieces_delivered: receipts.len(),
        })?;
        receipt.posted_at.get_or_insert(now);
        receipts.push(receipt);
    }
    Ok(receipts)
}

/// Post ordered text pieces directly through `connector` outside any database
/// lock, returning each provider receipt in order or failing immediately if any
/// piece is refused or local marker creation fails.
pub(super) fn post_direct_pieces(
    connector: &dyn Connector,
    conversation: &str,
    parts: &[String],
    origin_scope: Option<PostOriginScope<'_>>,
    context: RequestContext<'_>,
    now: Timestamp,
) -> Result<Vec<AnswerReceipt>, ConversationError> {
    post_direct_pieces_with_check(
        connector,
        conversation,
        parts,
        origin_scope,
        context,
        now,
        |_| Ok(()),
    )
}

fn post_direct_pieces_with_check(
    connector: &dyn Connector,
    conversation: &str,
    parts: &[String],
    origin_scope: Option<PostOriginScope<'_>>,
    context: RequestContext<'_>,
    now: Timestamp,
    mut before_piece: impl FnMut(usize) -> Result<(), ConversationError>,
) -> Result<Vec<AnswerReceipt>, ConversationError> {
    let mut receipts = Vec::with_capacity(parts.len());
    let mut post = |index: usize, part: &str| {
        before_piece(index)?;
        let origin = origin_scope.map(PostOriginScope::mint).transpose()?;
        let mut receipt = instrukt_outside::runtime::block_on(connector.answer(
            conversation,
            part,
            origin.as_ref(),
            context,
        ))
        .map_err(|err| ConversationError::Refused(err.to_string()))?
        .map_err(|err| ConversationError::Refused(err.cause))?;
        receipt.posted_at.get_or_insert(now);
        Ok(receipt)
    };
    for (index, part) in parts.iter().enumerate() {
        match post(index, part) {
            Ok(receipt) => receipts.push(receipt),
            Err(ConversationError::Refused(cause)) if index > 0 => {
                return Err(ConversationError::Refused(format!(
                    "{index} of {} parts posted, then it stopped: {cause}",
                    parts.len()
                )));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(receipts)
}

/// Refuse to post the pieces after the first once the connector's registration
/// is no longer the one they were prepared under.
fn unchanged_registration(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    registration: Option<&str>,
    index: usize,
) -> Result<(), ConversationError> {
    if index > 0
        && registration.is_some()
        && current_push_registration_from_home(home, company, connector)?.as_deref() != registration
    {
        return Err(ConversationError::Refused(
            "provider registration changed while posting the message's pieces".into(),
        ));
    }
    Ok(())
}

struct PostedSettlement<'a> {
    home: &'a Home,
    binding: &'a ConversationBinding,
    origin: &'a ReplyOrigin,
    receipts: &'a [AnswerReceipt],
    now: Timestamp,
}

fn record_posted_reply(settlement: PostedSettlement<'_>) -> Result<(), ConversationError> {
    let PostedSettlement {
        home,
        binding,
        origin,
        receipts,
        now,
    } = settlement;
    let ReplyOrigin::AddressedTurn {
        conversation,
        message,
        ..
    } = origin
    else {
        return Ok(());
    };
    let replied_at = receipts
        .last()
        .and_then(|receipt| receipt.posted_at)
        .unwrap_or(now);
    let provider_post_id = receipts
        .last()
        .and_then(|receipt| receipt.message_id.as_deref());
    let key = TurnKey {
        company: &binding.company,
        connector: &binding.connector,
        conversation,
        message,
    };
    mark_replied(
        &RunnerState::new(home),
        &key,
        provider_post_id,
        replied_at,
        now,
    )
    .map_err(|err| {
        ConversationError::Refused(format!(
            "reply posted to connector, but local settlement failed: {err}"
        ))
    })?;
    Ok(())
}

/// The private message that gives an administrator the link to a session's
/// thread.
struct PrivateThreadLink {
    recipient: String,
    text: String,
    reply_reference: Option<String>,
}

/// Settle everything the private link message needs before anything is posted:
/// an administrator speaking in the running turn, the runtime's link, and the
/// verified personal destination held for them.
fn prepare_thread_link(
    home: &Home,
    caller: &SessionRef,
    adapter: &dyn RuntimeAdapter,
    binding: &ConversationBinding,
    origin: &ReplyOrigin,
    registration: Option<&str>,
) -> Result<PrivateThreadLink, ConversationError> {
    let ReplyOrigin::AddressedTurn {
        administrator: Some(recipient),
        ..
    } = origin
    else {
        return Err(ConversationError::Refused(
            "nothing was posted: the thread link goes only to a workspace administrator whose message is being answered in this conversation".into(),
        ));
    };
    let link = adapter.thread_link(caller)?.ok_or_else(|| {
        ConversationError::Refused(
            "nothing was posted: the runtime has no link for this thread".into(),
        )
    })?;
    let reply_reference = personal_reply_reference(
        home,
        &binding.company,
        &binding.connector,
        recipient,
        registration,
    )
    .map_err(undelivered_link)?;
    Ok(PrivateThreadLink {
        recipient: recipient.clone(),
        text: format!("Here is the link to my thread, where you can continue with me: {link}"),
        reply_reference,
    })
}

fn undelivered_link(cause: String) -> ConversationError {
    ConversationError::Refused(format!(
        "nothing was posted: the private message with the thread link was not sent: {cause}"
    ))
}

/// The verified personal destination held for `recipient` under a push
/// connector's `registration`. Without one the connector finds the recipient's
/// personal conversation itself.
fn personal_reply_reference(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    recipient: &str,
    registration: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(registration) = registration else {
        return Ok(None);
    };
    resolve_personal_reply_reference(home, company, connector, recipient, registration)
        .map_err(|err| err.to_string())
}

/// Send `recipient` a private message, which never accompanies a later
/// message to the agent.
fn send_private_message(
    connector: &dyn Connector,
    recipient: &str,
    text: &str,
    context: RequestContext<'_>,
) -> Result<(), String> {
    instrukt_outside::runtime::block_on(connector.direct_message(recipient, text, context))
        .map_err(|err| err.to_string())?
        .map(|_| ())
        .map_err(|err| err.to_string())
}

/// Send an explicit reply from an active company conversation session directly
/// through the bound connector, verbatim and split to the connector's declared
/// message character limit, then record short post-effect settlement in
/// `state/instrukt.db`.
pub fn send_explicit_reply(request: ExplicitReply<'_>) -> Result<PostedReply, ConversationError> {
    let ExplicitReply {
        home,
        caller,
        adapter,
        builders,
        env_lookup,
        meter,
        requested_conversation,
        text,
        thread_link,
        now,
    } = request;
    let Some(binding) = conversation_binding(home, caller).map_err(StateError::from)? else {
        return Err(ConversationError::Refused(
            "this session is not bound to an active company conversation".into(),
        ));
    };
    if text.trim().is_empty() {
        return Err(ConversationError::Refused(
            "reply text must not be empty".into(),
        ));
    }
    let current_reg =
        current_push_registration_from_home(home, &binding.company, &binding.connector)?;
    verify_binding_registration(&binding.conversation, current_reg.as_deref())?;
    let named =
        match binding.session_scope {
            BindingScope::Channel => None,
            BindingScope::Conversation | BindingScope::Company => Some(
                validate_target_conversation(home, &binding, requested_conversation)?,
            ),
        };
    let origin = resolve_reply_origin(home, caller, &binding, named.as_deref(), adapter)?;
    let connector = open_connector_for_binding(
        home,
        &binding,
        builders,
        env_lookup,
        meter,
        "company.reply",
        now,
    )?;
    let target = match named {
        Some(target) => target,
        None => place_in_channel(
            connector.as_ref(),
            &binding.conversation,
            requested_conversation,
            &origin,
        )?,
    };
    let exact_message = match &origin {
        ReplyOrigin::AddressedTurn { message, .. } => Some(message.as_str()),
        ReplyOrigin::DirectOrCrossConversation => None,
    };
    let reply_ref = match current_reg.as_deref() {
        Some(reg) => Some(resolve_persisted_reply_reference(
            home,
            &binding.company,
            &binding.connector,
            &target,
            exact_message,
            reg,
        )?),
        None => None,
    };
    let private_link = thread_link
        .then(|| {
            prepare_thread_link(
                home,
                caller,
                adapter,
                &binding,
                &origin,
                current_reg.as_deref(),
            )
        })
        .transpose()?;
    let parts = split(text, connector.limits().message_chars);
    if parts.is_empty() {
        return Err(ConversationError::Refused(
            "reply text must not be empty".into(),
        ));
    }
    let reply_id = format!("reply:{}", keyed::request_id()?);
    let origin_scope = PostOriginScope {
        company: binding.company.as_str(),
        connector: &binding.connector,
        session: caller,
        answer_back: false,
    };
    let context = RequestContext::new(current_reg.as_deref(), reply_ref.as_deref());
    // The agent of a channel can answer a message in another of its threads.
    let answers_in_place = matches!(
        &origin,
        ReplyOrigin::AddressedTurn { conversation, .. } if *conversation == target
    );
    if !answers_in_place {
        confirm_reply_destination(connector.as_ref(), provider_conversation(&target), context)?;
    }
    // Before the reply, so that no reply announces a link that was not sent.
    if let Some(link) = &private_link {
        send_private_message(
            connector.as_ref(),
            &link.recipient,
            &link.text,
            RequestContext::new(current_reg.as_deref(), link.reply_reference.as_deref()),
        )
        .map_err(undelivered_link)?;
    }
    let receipts = post_direct_pieces_with_check(
        connector.as_ref(),
        provider_conversation(&target),
        &parts,
        Some(origin_scope),
        context,
        now,
        |index| {
            unchanged_registration(
                home,
                &binding.company,
                &binding.connector,
                current_reg.as_deref(),
                index,
            )
        },
    )?;
    record_posted_reply(PostedSettlement {
        home,
        binding: &binding,
        origin: &origin,
        receipts: &receipts,
        now,
    })?;
    Ok(PostedReply {
        company: binding.company.to_string(),
        connector: binding.connector,
        conversation: provider_conversation(&target).to_owned(),
        turn: reply_id,
        pieces: parts.len(),
    })
}

/// List full workspace members for the resolved `(company, connector)`
/// (defaulting to the calling session's bound conversation, or using explicit
/// `--company` + `--connector` from an unbound standing or human session).
pub fn list_members(ctx: &OutreachContext<'_>) -> Result<Vec<ReachableMember>, ConversationError> {
    let resolved = open_outreach_connector(ctx, "company.members")?;
    let result = instrukt_outside::runtime::block_on(resolved.client.list_members())
        .map_err(|err| ConversationError::Refused(err.to_string()))?;
    Ok(result?)
}

/// The workspace member with `email`, as the person a sign-in link is for:
/// found and written to through the resolved `(company, connector)`.
pub fn sign_in_recipient(
    ctx: &OutreachContext<'_>,
    email: &str,
) -> Result<instrukt_runner::mcp::Speaker, ConversationError> {
    let spec = TargetSpec::parse(email)
        .ok()
        .filter(|spec| matches!(spec, TargetSpec::Email(_)))
        .ok_or_else(|| ConversationError::Refused(format!("`{email}` is not an email address")))?;
    let resolved = open_outreach_connector(ctx, "mcp.sign-in")?;
    let member = resolved.resolve(ctx.home, &spec)?;
    let TargetKind::Direct { recipient } = member.kind else {
        return Err(ConversationError::Refused(format!(
            "`{email}` does not resolve to a member of company `{}`",
            resolved.company
        )));
    };
    Ok(instrukt_runner::mcp::Speaker {
        company: resolved.company,
        identity: Some(recipient),
        name: member.display.clone(),
        email: Some(member.display),
        // The lookup does not say, and a sign-in does not depend on it.
        is_admin: false,
        is_direct: true,
        connector: Some(resolved.connector),
        conversation: None,
        message: None,
    })
}

/// List reachable joined channels for the resolved `(company, connector)`
/// (defaulting to the calling session's bound conversation, or using explicit
/// `--company` + `--connector` from an unbound standing or human session).
pub fn list_channels(
    ctx: &OutreachContext<'_>,
) -> Result<Vec<ReachableChannel>, ConversationError> {
    let resolved = open_outreach_connector(ctx, "company.channels")?;
    let result = instrukt_outside::runtime::block_on(resolved.client.list_channels())
        .map_err(|err| ConversationError::Refused(err.to_string()))?;
    Ok(result?)
}

/// Target and body of a direct outreach message.
pub struct OutreachRequest<'a> {
    pub to: &'a str,
    pub text: &'a str,
    /// Mark the message so that the recipient's own conversation brings the
    /// answer back to the calling session.
    pub reply_to_me: bool,
    /// Post only when nothing has been written yet in the direct conversation
    /// with the recipient.
    pub first: bool,
}

/// Resolve `request.to` (`<email>`, `#<channel>`, or raw conversation id) within
/// the resolved `(company, connector)` and post a verbatim outreach message
/// directly through the connector without writing to `state/instrukt.db`.
pub fn send_outreach(
    ctx: &OutreachContext<'_>,
    request: OutreachRequest<'_>,
) -> Result<PostedOutreach, ConversationError> {
    if request.text.trim().is_empty() {
        return Err(ConversationError::Refused(
            "message text must not be empty".into(),
        ));
    }
    let spec =
        TargetSpec::parse(request.to).map_err(|err| ConversationError::Refused(err.to_string()))?;
    if request.reply_to_me && ctx.caller.is_none() {
        return Err(ConversationError::Refused(
            "--reply-to-me needs a conversation to bring the answer to; run it from an agent session"
                .into(),
        ));
    }
    let resolved_conn = open_outreach_connector(ctx, "company.message")?;
    let resolved = resolved_conn.resolve(ctx.home, &spec)?;
    if request.first {
        refuse_begun_conversation(resolved_conn.client.as_ref(), &resolved)?;
    }
    let parts = split(request.text, resolved_conn.client.limits().message_chars);
    if parts.is_empty() {
        return Err(ConversationError::Refused(
            "message text must not be empty".into(),
        ));
    }
    let outreach_id = format!("outreach:{}", keyed::request_id()?);
    let origin_scope = ctx.caller.map(|session| PostOriginScope {
        company: resolved_conn.company.as_str(),
        connector: &resolved_conn.connector,
        session,
        answer_back: request.reply_to_me,
    });
    let registration = resolved_conn.registration.as_deref();
    let _receipts = post_direct_pieces_with_check(
        resolved_conn.client.as_ref(),
        &resolved.conversation,
        &parts,
        origin_scope,
        resolved.request_context(registration),
        ctx.now,
        |index| {
            unchanged_registration(
                ctx.home,
                &resolved_conn.company,
                &resolved_conn.connector,
                registration,
                index,
            )
        },
    )?;
    let is_direct = resolved.is_direct();
    Ok(PostedOutreach {
        company: resolved_conn.company.to_string(),
        connector: resolved_conn.connector,
        conversation: resolved.conversation,
        display: resolved.display,
        is_direct,
        turn: outreach_id,
        pieces: parts.len(),
    })
}

/// Confirm that an existing reply destination still stands before posting an
/// unattended or cross-conversation explicit reply.
fn confirm_reply_destination(
    connector: &dyn Connector,
    conversation: &str,
    context: RequestContext<'_>,
) -> Result<(), ConversationError> {
    let outcome = instrukt_outside::runtime::block_on(
        connector.confirm_reply_destination(conversation, context),
    )
    .map_err(|err| ConversationError::Refused(err.to_string()))?;
    match outcome {
        Ok(()) => Ok(()),
        Err(TargetError::NotFound(cause) | TargetError::Ambiguous(cause)) => {
            Err(ConversationError::Refused(cause))
        }
        Err(TargetError::Provider(err)) => Err(ConversationError::Connector(err)),
    }
}

/// Refuse a first message where it would not be the first, or where the
/// connector cannot tell.
fn refuse_begun_conversation(
    connector: &dyn Connector,
    target: &ResolvedTarget,
) -> Result<(), ConversationError> {
    let TargetKind::Direct { recipient } = &target.kind else {
        return Err(ConversationError::Refused(format!(
            "--first is for a direct message to one member; {} is a channel",
            target.display
        )));
    };
    let begun = instrukt_outside::runtime::block_on(connector.direct_conversation_begun(recipient))
        .map_err(|err| ConversationError::Refused(err.to_string()))?
        .map_err(|err| {
            ConversationError::Refused(format!(
                "nothing was posted: whether a conversation with {} has begun is not known: {err}",
                target.display
            ))
        })?;
    if begun {
        return Err(ConversationError::Refused(format!(
            "nothing was posted: a conversation with {} has already begun",
            target.display
        )));
    }
    Ok(())
}

/// Parameters for [`send_sign_in_direct_message`].
pub struct SignInDirectMessageRequest<'a> {
    pub home: &'a Home,
    pub company: &'a ProjectSlug,
    pub connector: &'a str,
    pub conversation: &'a str,
    pub recipient: &'a str,
    pub text: &'a str,
    pub builders: &'a [RegisteredKind],
    pub env_lookup: &'a dyn Fn(&str) -> Option<String>,
    pub meter: &'a instrukt_outside::CallMeter,
    pub gate: Option<Gate>,
    pub now: Timestamp,
}

/// Deliver a private MCP sign-in link or outcome message directly through the
/// company's declared connector outside any SQLite lock (replacing the retired
/// 250ms DB-polled sign-in worker). For push connectors (Teams), verifies the
/// current registration and passes the verified personal reply reference held
/// for the recipient, if any.
pub fn send_sign_in_direct_message(request: SignInDirectMessageRequest<'_>) -> Result<(), String> {
    let SignInDirectMessageRequest {
        home,
        company,
        connector: connector_name,
        conversation,
        recipient,
        text,
        builders,
        env_lookup,
        meter,
        gate,
        now,
    } = request;
    let current_reg = current_push_registration_from_home(home, company, connector_name)
        .map_err(|err| err.to_string())?;
    if let Some(reg) = current_reg.as_deref()
        && conversation.starts_with("push:")
    {
        verify_binding_registration(conversation, Some(reg)).map_err(|err| err.to_string())?;
    }
    let reply_ref = personal_reply_reference(
        home,
        company,
        connector_name,
        recipient,
        current_reg.as_deref(),
    )?;
    let gate = gate.unwrap_or_else(|| {
        Gate::new(
            Arc::new(move || now),
            Arc::new(std::time::Instant::now),
            Report::to(|_| {}),
        )
    });
    let connector = open_company_connector(
        home,
        company,
        connector_name,
        ConnectorKinds { builders, meter },
        env_lookup,
        "mcp.sign_in",
        gate,
    )
    .map_err(|err| err.to_string())?;
    send_private_message(
        connector.as_ref(),
        recipient,
        text,
        RequestContext::new(current_reg.as_deref(), reply_ref.as_deref()),
    )
}
