//! Registration-partitioned conversation binding identity, SQL ownership
//! predicates, and fail-closed reply-reference validation and resolution.
//!
//! Connection kinds (such as Slack) keep their exact existing conversation
//! keys, empty `COMPANY_SCOPE_CONVERSATION` (`""`) sentinel, and semantic start
//! keys. Push kinds (such as Teams) namespace every conversation key, shared
//! company-scope sentinel, and semantic start key by a 128-bit digest of their
//! canonical `(kind, registration)` identity — excluding mutable regional
//! service URLs so a region change preserves session continuity while a
//! registration replacement cannot inherit an existing binding or act on it.

use instrukt_connector::{
    Incoming, MAX_REPLY_REFERENCE_BYTES, ReplyReferenceEnvelope, RequestContext,
};
use instrukt_core::config::{Admitted, Configuration, connector_declaration};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::StateRead;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use instrukt_runner::keyed;
use instrukt_runner::state::{self, StateError};
use sha2::{Digest, Sha256};

use super::_scope::BindingScope;
use super::_store::{COMPANY_SCOPE_CONVERSATION, company_key};
use super::ConversationError;

/// Prefix of registration-namespaced push conversation keys (`push:<32hex>:<provider_conv>`).
pub(super) const PUSH_CONVERSATION_PREFIX: &str = "push:";
/// Prefix of registration-namespaced push company-scope sentinels (`push-company:<32hex>`).
pub(super) const PUSH_COMPANY_SENTINEL_PREFIX: &str = "push-company:";
const REGISTRATION_TAG_LEN: usize = 32;

/// Fixed 32-character lowercase hex digest of a canonical push registration
/// identity (`canonical_registration(kind, &fields)`). Never includes mutable
/// service URLs.
pub(super) fn registration_tag(registration: &str) -> String {
    let digest = Sha256::digest(registration.as_bytes());
    hex::encode(&digest[..16])
}

fn is_hex_tag(text: &str) -> bool {
    text.len() == REGISTRATION_TAG_LEN
        && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Extracts the 32-char registration tag from a push conversation key
/// (`push:<32hex>:<provider_conv>`), returning `None` for connection keys.
pub(super) fn registration_tag_of_conversation(storage_conversation: &str) -> Option<&str> {
    let rest = storage_conversation.strip_prefix(PUSH_CONVERSATION_PREFIX)?;
    let (tag, provider) = rest.split_once(':')?;
    (is_hex_tag(tag) && !provider.is_empty()).then_some(tag)
}

/// Extracts the 32-char registration tag from a `connected_conversations`
/// binding column (either `push-company:<32hex>` or `push:<32hex>:<conv>`).
pub(super) fn registration_tag_of_binding(binding_conversation: &str) -> Option<&str> {
    if let Some(tag) = binding_conversation.strip_prefix(PUSH_COMPANY_SENTINEL_PREFIX) {
        return is_hex_tag(tag).then_some(tag);
    }
    registration_tag_of_conversation(binding_conversation)
}

/// Strips the `push:<32hex>:` namespace prefix if present, returning the opaque
/// provider conversation ID; returns connection keys unchanged.
pub(crate) fn provider_conversation(storage_conversation: &str) -> &str {
    if let Some(rest) = storage_conversation.strip_prefix(PUSH_CONVERSATION_PREFIX)
        && let Some((tag, provider)) = rest.split_once(':')
        && is_hex_tag(tag)
        && !provider.is_empty()
    {
        return provider;
    }
    storage_conversation
}

/// Encodes `(provider_conversation, registration)` into the storage
/// conversation key persisted in `conversation_turns` and
/// `connected_conversations`.
///
/// - For connection kinds (`registration: None`), preserves the exact provider
///   conversation key unchanged (refusing accidental `push:`/`push-company:`
///   collisions).
/// - For push kinds (`registration: Some(reg)`), yields
///   `push:<tag>:<provider_conversation>` (or accepts an already-prefixed key
///   carrying the exact same tag, refusing any mismatched tag).
pub(super) fn storage_conversation(
    conversation: &str,
    registration: Option<&str>,
) -> Result<String, ConversationError> {
    match registration {
        None => {
            if registration_tag_of_binding(conversation).is_some() {
                return Err(ConversationError::Refused(
                    "connection-mode conversation cannot use a push registration namespace".into(),
                ));
            }
            Ok(conversation.to_owned())
        }
        Some(reg) => {
            let expected_tag = registration_tag(reg);
            if let Some(existing_tag) = registration_tag_of_conversation(conversation) {
                if existing_tag != expected_tag {
                    return Err(ConversationError::Refused(
                        "conversation belongs to a different provider registration".into(),
                    ));
                }
                return Ok(conversation.to_owned());
            }
            if conversation.is_empty()
                || conversation.starts_with(PUSH_COMPANY_SENTINEL_PREFIX)
                || conversation.starts_with(PUSH_CONVERSATION_PREFIX)
            {
                return Err(ConversationError::Refused(
                    "invalid push conversation identifier".into(),
                ));
            }
            Ok(format!(
                "{PUSH_CONVERSATION_PREFIX}{expected_tag}:{conversation}"
            ))
        }
    }
}

/// Normalizes a caller-supplied `--conversation <id>` against a company-scoped
/// binding's sentinel (`""` for connection kinds, `push-company:<tag>` for push
/// kinds), refusing any cross-registration target.
pub(super) fn target_conversation_for_company_binding(
    binding_sentinel: &str,
    requested: &str,
) -> Result<String, ConversationError> {
    if let Some(tag) = binding_sentinel.strip_prefix(PUSH_COMPANY_SENTINEL_PREFIX) {
        if !is_hex_tag(tag) {
            return Err(ConversationError::Refused(
                "corrupt push company-scope binding sentinel".into(),
            ));
        }
        if let Some(req_tag) = registration_tag_of_conversation(requested) {
            if req_tag != tag {
                return Err(ConversationError::Refused(
                    "requested conversation belongs to a different provider registration".into(),
                ));
            }
            return Ok(requested.to_owned());
        }
        if requested.starts_with(PUSH_CONVERSATION_PREFIX)
            || requested.starts_with(PUSH_COMPANY_SENTINEL_PREFIX)
        {
            return Err(ConversationError::Refused(
                "invalid push conversation identifier".into(),
            ));
        }
        Ok(format!("{PUSH_CONVERSATION_PREFIX}{tag}:{requested}"))
    } else {
        if registration_tag_of_binding(requested).is_some() {
            return Err(ConversationError::Refused(
                "connection-scoped binding cannot target a push registration conversation".into(),
            ));
        }
        Ok(requested.to_owned())
    }
}

/// The `connected_conversations.conversation` sentinel for a
/// `session_scope: company` binding: `""` for connection kinds, disjoint
/// `push-company:<32hex>` for push kinds.
pub(super) fn company_scope_conversation(registration: Option<&str>) -> String {
    match registration {
        None => COMPANY_SCOPE_CONVERSATION.to_owned(),
        Some(reg) => format!("{PUSH_COMPANY_SENTINEL_PREFIX}{}", registration_tag(reg)),
    }
}

/// The `connected_conversations.conversation` company-scope sentinel implied
/// by a turn's stored conversation key (used when scope changes or when
/// resolving ownership from stored rows).
pub(super) fn company_sentinel_for_storage_conversation(storage_conversation: &str) -> String {
    match registration_tag_of_conversation(storage_conversation) {
        Some(tag) => format!("{PUSH_COMPANY_SENTINEL_PREFIX}{tag}"),
        None => COMPANY_SCOPE_CONVERSATION.to_owned(),
    }
}

/// The semantic start key for a `session_scope: company` binding, keeping
/// connection kinds on their existing key and partitioning push kinds by
/// registration digest.
pub(super) fn semantic_company_key(
    company: &ProjectSlug,
    connector: &str,
    registration: Option<&str>,
) -> String {
    match registration {
        None => company_key(company, connector),
        Some(reg) => format!(
            "instrukt:conversation:{}:{connector}:reg:{}",
            keyed::encode(company.as_str()),
            registration_tag(reg)
        ),
    }
}

/// Centralized SQL predicate matching a `session_scope = 'company'` binding's
/// sentinel (`binding_conv_expr`) to a `conversation_turns` conversation column
/// (`turn_conv_expr`) by registration namespace.
pub(super) fn company_binding_matches_turn_sql(
    binding_conv_expr: &str,
    turn_conv_expr: &str,
) -> String {
    let conv_prefix = PUSH_CONVERSATION_PREFIX;
    let conv_prefix_len = conv_prefix.len();
    let sentinel_prefix = PUSH_COMPANY_SENTINEL_PREFIX;
    let sentinel_prefix_len = sentinel_prefix.len();
    let sentinel_tag_start = sentinel_prefix_len + 1;
    let conv_tag_prefix_len = conv_prefix_len + REGISTRATION_TAG_LEN + 1;
    format!(
        "(({binding_conv_expr} = '{COMPANY_SCOPE_CONVERSATION}' AND substr({turn_conv_expr}, 1, {conv_prefix_len}) != '{conv_prefix}') \
          OR (substr({binding_conv_expr}, 1, {sentinel_prefix_len}) = '{sentinel_prefix}' \
              AND substr({turn_conv_expr}, 1, {conv_tag_prefix_len}) = '{conv_prefix}' || substr({binding_conv_expr}, {sentinel_tag_start}) || ':'))"
    )
}

/// Centralized SQL predicate matching a `session_scope = 'company'` binding's
/// sentinel (`binding_conv_expr`) to the `conversation_turns` rows (`turn_alias`)
/// it owns: strictly partitioned by registration namespace AND excluding turns
/// owned by a `session_scope = 'conversation'` binding or by a channel's agent.
pub(super) fn company_owned_turns_sql(turn_alias: &str, binding_conv_expr: &str) -> String {
    let matches_namespace =
        company_binding_matches_turn_sql(binding_conv_expr, &format!("{turn_alias}.conversation"));
    format!(
        "({matches_namespace} \
          AND {turn_alias}.channel IS NULL \
          AND NOT EXISTS ( \
              SELECT 1 FROM connected_conversations cc \
              WHERE cc.company = {turn_alias}.company \
                AND cc.connector = {turn_alias}.connector \
                AND cc.conversation = {turn_alias}.conversation \
                AND cc.session_scope = 'conversation' \
          ))"
    )
}

/// Centralized SQL predicate matching a binding's conversation column
/// (`binding_conv_expr`) to the `conversation_turns` rows (`turn_alias`) that
/// the session bound under `scope` was given.
pub(super) fn owned_turns_sql(
    scope: BindingScope,
    turn_alias: &str,
    binding_conv_expr: &str,
) -> String {
    match scope {
        BindingScope::Conversation => format!(
            "({turn_alias}.conversation = {binding_conv_expr} AND {turn_alias}.channel IS NULL)"
        ),
        BindingScope::Company => company_owned_turns_sql(turn_alias, binding_conv_expr),
        BindingScope::Channel => format!("({turn_alias}.channel = {binding_conv_expr})"),
    }
}

/// Validate a serialized credential-free [`ReplyReferenceEnvelope`] against
/// byte limits, version, expected registration, and expected provider
/// conversation ID.
pub(super) fn validate_reply_reference(
    raw: &str,
    expected_registration: &str,
    expected_provider_conversation: &str,
) -> Result<ReplyReferenceEnvelope, ConversationError> {
    if raw.len() > MAX_REPLY_REFERENCE_BYTES {
        return Err(ConversationError::Refused(
            "reply reference exceeds maximum permitted size".into(),
        ));
    }
    let envelope: ReplyReferenceEnvelope = serde_json::from_str(raw)
        .map_err(|_| ConversationError::Refused("malformed reply reference envelope".into()))?;
    envelope
        .validate(expected_registration, expected_provider_conversation)
        .map_err(|reason| ConversationError::Refused(reason.into()))?;
    Ok(envelope)
}

/// Validated identity and destination context derived from an [`Incoming`]
/// message and the connector's current admitted registration.
#[derive(Debug, Clone)]
pub(super) struct ValidatedIncoming {
    pub storage_conversation: String,
    pub provider_conversation: String,
    pub registration: Option<String>,
    pub reply_reference: Option<String>,
}

impl ValidatedIncoming {
    pub(super) fn request_context(&self) -> RequestContext<'_> {
        RequestContext::new(
            self.registration.as_deref(),
            self.reply_reference.as_deref(),
        )
    }
}

/// Validate an incoming message against the connector's transport and current
/// admitted registration.
///
/// - Push connectors (`expected_registration: Some(reg)`) require both
///   matching `incoming.registration` and a valid bounded `reply_reference`
///   matching `(reg, provider_conversation)` — including file-only inputs.
/// - Connection connectors (`expected_registration: None`) keep existing
///   un-namespaced keys and allow absent `registration`/`reply_reference` so
///   pre-extension Slack payloads redeliver seamlessly.
pub(super) fn validate_incoming_context(
    incoming: &Incoming,
    expected_registration: Option<&str>,
) -> Result<ValidatedIncoming, ConversationError> {
    match expected_registration {
        None => {
            let storage = storage_conversation(&incoming.conversation, None)?;
            Ok(ValidatedIncoming {
                provider_conversation: storage.clone(),
                storage_conversation: storage,
                registration: None,
                reply_reference: None,
            })
        }
        Some(expected_reg) => {
            let incoming_reg = incoming.registration.as_deref().ok_or_else(|| {
                ConversationError::Refused(
                    "push connector incoming message is missing verified registration".into(),
                )
            })?;
            if incoming_reg != expected_reg {
                return Err(ConversationError::Refused(
                    "incoming message registration does not match current admitted route".into(),
                ));
            }
            let storage = storage_conversation(&incoming.conversation, Some(expected_reg))?;
            let provider = provider_conversation(&storage).to_owned();
            let raw_ref = incoming.reply_reference.as_deref().ok_or_else(|| {
                ConversationError::Refused(
                    "push connector incoming message is missing verified reply reference".into(),
                )
            })?;
            let _ = validate_reply_reference(raw_ref, expected_reg, &provider)?;
            Ok(ValidatedIncoming {
                storage_conversation: storage,
                provider_conversation: provider,
                registration: Some(expected_reg.to_owned()),
                reply_reference: Some(raw_ref.to_owned()),
            })
        }
    }
}

/// Resolve the connector's current admitted push registration from an
/// [`Admitted`] generation (`None` for connection kinds such as Slack; `Err`
/// if a push connector has no admitted route). Route-to-connector consistency
/// is enforced by configuration admission (`instrukt-core::config`).
pub(crate) fn current_push_registration(
    admitted: &Admitted,
    company: &ProjectSlug,
    connector: &str,
) -> Result<Option<String>, ConversationError> {
    let declared = admitted
        .company(company)
        .and_then(|c| c.connectors.iter().find(|entry| entry.key == connector))
        .ok_or_else(|| {
            ConversationError::Refused(format!(
                "connector `{connector}` is not admitted for company `{company}`"
            ))
        })?;
    let is_push = connector_declaration(&declared.kind).is_some_and(|d| d.transport.is_push());
    if !is_push {
        return Ok(None);
    }
    let route = admitted
        .conversation_route_for(company, connector)
        .ok_or_else(|| {
            ConversationError::Refused(format!(
                "push connector `{connector}` for company `{company}` has no admitted route"
            ))
        })?;
    Ok(Some(route.canonical_registration()))
}

/// Resolve a push connector's current admitted registration from disk via
/// configuration admission (`Admitted::load`), honoring route withholding.
/// Returns `Ok(None)` for connection kinds.
pub(crate) fn current_push_registration_from_home(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
) -> Result<Option<String>, ConversationError> {
    // A connection connector needs nothing from the computer's other companies,
    // and stays reachable by one-shot commands when host admission withholds it
    // (e.g. standalone homes without NATS).
    let company_cfg = Configuration::load_company(home, company)?;
    let declared = company_cfg
        .connectors()?
        .into_iter()
        .find(|entry| entry.key == connector)
        .ok_or_else(|| {
            ConversationError::Refused(format!(
                "connector `{connector}` is not declared for company `{company}`"
            ))
        })?;
    if !connector_declaration(&declared.kind).is_some_and(|d| d.transport.is_push()) {
        return Ok(None);
    }
    let admitted = Admitted::load(home)
        .map_err(|err| ConversationError::Refused(err.to_string()))?
        .generation;
    if admitted
        .company(company)
        .is_some_and(|c| c.connectors.iter().any(|entry| entry.key == connector))
    {
        return current_push_registration(&admitted, company, connector);
    }
    Err(ConversationError::Refused(format!(
        "push connector `{connector}` for company `{company}` has no admitted route"
    )))
}

/// Verify that a stored binding's registration namespace matches the
/// connector's current registration (refusing former registrations from acting
/// on a replacement).
pub(super) fn verify_binding_registration(
    binding_conversation: &str,
    current_registration: Option<&str>,
) -> Result<(), ConversationError> {
    match (
        registration_tag_of_binding(binding_conversation),
        current_registration,
    ) {
        (None, None) => Ok(()),
        (Some(binding_tag), Some(reg)) if binding_tag == registration_tag(reg) => Ok(()),
        (Some(_), Some(_)) => Err(ConversationError::Refused(
            "binding belongs to a former provider registration and cannot act on its replacement"
                .into(),
        )),
        (Some(_), None) => Err(ConversationError::Refused(
            "push binding cannot act through a connection-mode connector".into(),
        )),
        (None, Some(_)) => Err(ConversationError::Refused(
            "connection binding cannot act through a push connector".into(),
        )),
    }
}

fn select_newest_verified_reference<I>(
    candidates: I,
    ambiguous_message: &str,
) -> Result<Option<String>, ConversationError>
where
    I: IntoIterator<Item = (ReplyReferenceEnvelope, String)>,
{
    let mut best: Option<(jiff::Timestamp, String, String)> = None;
    let mut ambiguous_tie = false;

    for (env, raw) in candidates {
        match &best {
            None => {
                best = Some((env.activity_at, env.destination, raw));
                ambiguous_tie = false;
            }
            Some((best_at, best_dest, _)) => match env.activity_at.cmp(best_at) {
                std::cmp::Ordering::Greater => {
                    best = Some((env.activity_at, env.destination, raw));
                    ambiguous_tie = false;
                }
                std::cmp::Ordering::Equal => {
                    if env.destination != *best_dest {
                        ambiguous_tie = true;
                    }
                }
                std::cmp::Ordering::Less => {}
            },
        }
    }

    if ambiguous_tie {
        return Err(ConversationError::Refused(ambiguous_message.into()));
    }

    Ok(best.map(|(_, _, raw)| raw))
}

/// Resolve the persisted verified `reply_reference` for an outbound post using
/// a lock-free WAL `StateRead` snapshot:
/// - If `exact_message` is given, requires the exact admitted dispatched turn's
///   `reply_reference`.
/// - Otherwise selects the latest admitted dispatched turn for the already
///   validated `(company, connector, storage_conversation)` ordered by the
///   immutable verified `activity_at` inside each envelope (never waiting
///   failures, never `settled_at`, never a different conversation), refusing
///   ties that do not agree on a unique destination.
/// - Fails closed on missing, malformed, inconsistent, or ambiguous evidence.
pub(super) fn resolve_persisted_reply_reference(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    storage_conversation: &str,
    exact_message: Option<&str>,
    expected_registration: &str,
) -> Result<String, ConversationError> {
    let expected_tag = registration_tag(expected_registration);
    if registration_tag_of_conversation(storage_conversation) != Some(expected_tag.as_str()) {
        return Err(ConversationError::Refused(
            "target conversation does not belong to the current provider registration".into(),
        ));
    }
    let provider_conv = provider_conversation(storage_conversation);
    let Some(db) = StateRead::open(home).map_err(StateError::from)? else {
        return Err(ConversationError::Refused(
            "conversation state database is unavailable to verify reply destination".into(),
        ));
    };

    if let Some(message) = exact_message {
        let raw: Option<Option<String>> = db
            .conn()
            .query_row(
                "SELECT reply_reference
                 FROM conversation_turns
                 WHERE company=?1 AND connector=?2 AND conversation=?3 AND message=?4
                   AND sender_name IS NOT NULL AND dispatch_command_id IS NOT NULL",
                params![company.as_str(), connector, storage_conversation, message],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(state::sql(db.path()))?;
        let raw = raw.flatten().ok_or_else(|| {
            ConversationError::Refused(
                "no verified reply destination recorded for this addressed turn".into(),
            )
        })?;
        let _ = validate_reply_reference(&raw, expected_registration, provider_conv)?;
        return Ok(raw);
    }

    latest_reply_reference(
        &db,
        company,
        connector,
        storage_conversation,
        expected_registration,
    )?
    .ok_or_else(|| {
        ConversationError::Refused(
            "no verified reply destination recorded for target conversation".into(),
        )
    })
}

/// The verified reference of the latest admitted dispatched turn of
/// `conversation`, a provider or storage id, when one is recorded.
pub(super) fn held_reply_reference(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    conversation: &str,
    registration: &str,
) -> Result<Option<String>, ConversationError> {
    let storage = storage_conversation(conversation, Some(registration))?;
    let Some(db) = StateRead::open(home).map_err(StateError::from)? else {
        return Ok(None);
    };
    latest_reply_reference(&db, company, connector, &storage, registration)
}

fn latest_reply_reference(
    db: &StateRead,
    company: &ProjectSlug,
    connector: &str,
    storage_conversation: &str,
    expected_registration: &str,
) -> Result<Option<String>, ConversationError> {
    let provider_conv = provider_conversation(storage_conversation);
    let mut stmt = db
        .conn()
        .prepare(
            "SELECT reply_reference
             FROM conversation_turns
             WHERE company=?1 AND connector=?2 AND conversation=?3
               AND sender_name IS NOT NULL
               AND dispatch_command_id IS NOT NULL
               AND reply_reference IS NOT NULL",
        )
        .map_err(state::sql(db.path()))?;
    let rows: Vec<String> = stmt
        .query_map(
            params![company.as_str(), connector, storage_conversation],
            |r| r.get::<_, String>(0),
        )
        .map_err(state::sql(db.path()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(state::sql(db.path()))?;

    let validated = rows
        .into_iter()
        .map(|raw| {
            let env = validate_reply_reference(&raw, expected_registration, provider_conv)?;
            Ok((env, raw))
        })
        .collect::<Result<Vec<_>, ConversationError>>()?;

    select_newest_verified_reference(
        validated,
        "ambiguous reply destination: multiple dispatches tie on verified activity time with distinct destinations",
    )
}

/// Resolve the latest verified personal (`is_direct = 1`) `reply_reference`
/// for `recipient` under `expected_registration` via lock-free WAL `StateRead`.
///
/// Strictly refuses shared conversations (`is_direct = 0`), other recipients,
/// other registrations, waiting-only rows, malformed envelopes, and ambiguous
/// highest-timestamp ties with distinct destinations. Returns `Ok(None)` when
/// no verified personal destination exists for this recipient under the
/// current registration.
pub(crate) fn resolve_personal_reply_reference(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    recipient: &str,
    expected_registration: &str,
) -> Result<Option<String>, ConversationError> {
    let expected_tag = registration_tag(expected_registration);
    let prefix = format!("{PUSH_CONVERSATION_PREFIX}{expected_tag}:");
    let Some(db) = StateRead::open(home).map_err(StateError::from)? else {
        return Ok(None);
    };

    let mut stmt = db
        .conn()
        .prepare(
            "SELECT conversation, reply_reference
             FROM conversation_turns
             WHERE company=?1 AND connector=?2 AND sender=?3
               AND is_direct = 1
               AND sender_name IS NOT NULL
               AND dispatch_command_id IS NOT NULL
               AND reply_reference IS NOT NULL",
        )
        .map_err(state::sql(db.path()))?;
    let rows: Vec<(String, String)> = stmt
        .query_map(params![company.as_str(), connector, recipient], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(state::sql(db.path()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(state::sql(db.path()))?;

    let validated = rows
        .into_iter()
        .filter(|(storage_conv, _)| storage_conv.starts_with(&prefix))
        .map(|(storage_conv, raw)| {
            let provider_conv = provider_conversation(&storage_conv);
            let env = validate_reply_reference(&raw, expected_registration, provider_conv)?;
            Ok((env, raw))
        })
        .collect::<Result<Vec<_>, ConversationError>>()?;

    select_newest_verified_reference(
        validated,
        "ambiguous personal destination: multiple dispatches tie on verified activity time with distinct destinations",
    )
}

#[cfg(test)]
mod tests {
    use instrukt_connector::{
        Attachment, Incoming, MAX_REPLY_REFERENCE_BYTES, REPLY_REFERENCE_VERSION,
        ReplyReferenceEnvelope,
    };
    use jiff::Timestamp;

    use super::validate_incoming_context;

    fn make_envelope(
        registration: &str,
        conversation: &str,
        activity_at: Timestamp,
        destination: &str,
    ) -> String {
        serde_json::to_string(&ReplyReferenceEnvelope {
            version: REPLY_REFERENCE_VERSION,
            registration: registration.to_owned(),
            conversation: conversation.to_owned(),
            activity_at,
            destination: destination.to_owned(),
        })
        .unwrap()
    }

    #[test]
    fn pre_extension_slack_payload_redelivers_unchanged() {
        let legacy_json = r#"{
            "connector": "slack",
            "conversation": "C123/1700.0001",
            "thread": "1700.0001",
            "message": "1700.0002",
            "sender": "U1",
            "text": "hello",
            "written_at": "2026-12-01T10:00:00Z",
            "is_direct": false
        }"#;
        let slack_incoming: Incoming = serde_json::from_str(legacy_json).unwrap();
        assert!(slack_incoming.registration.is_none());
        assert!(slack_incoming.reply_reference.is_none());
        let validated_slack = validate_incoming_context(&slack_incoming, None).unwrap();
        assert_eq!(validated_slack.storage_conversation, "C123/1700.0001");
        assert_eq!(validated_slack.provider_conversation, "C123/1700.0001");
    }

    #[test]
    fn push_payload_requires_matching_registration_and_bounded_reply_reference() {
        let reg = "teams_test:app_id=app-a&tenant_id=tenant-a";
        let now: Timestamp = "2026-12-01T10:00:00Z".parse().unwrap();
        let file_only = Incoming {
            connector: "teams".into(),
            conversation: "19:dm@thread.v2".into(),
            thread: None,
            message: "msg-file-only".into(),
            sender: "oid-1".into(),
            sender_display: None,
            text: String::new(),
            written_at: now,
            is_direct: true,
            attachments: vec![Attachment {
                id: "att-1".into(),
                name: "invoice.pdf".into(),
                media_type: "application/pdf".into(),
                size: Some(128),
                locator: None,
            }],
            registration: None,
            reply_reference: None,
            edit: None,
            channel: None,
        };
        assert!(validate_incoming_context(&file_only, Some(reg)).is_err());

        let mut no_ref = file_only.clone();
        no_ref.registration = Some(reg.to_owned());
        assert!(validate_incoming_context(&no_ref, Some(reg)).is_err());

        let mut huge_ref = no_ref.clone();
        huge_ref.reply_reference = Some("x".repeat(MAX_REPLY_REFERENCE_BYTES + 1));
        assert!(validate_incoming_context(&huge_ref, Some(reg)).is_err());

        let mut wrong_conv = no_ref.clone();
        wrong_conv.reply_reference = Some(make_envelope(reg, "19:other@thread.v2", now, "{}"));
        assert!(validate_incoming_context(&wrong_conv, Some(reg)).is_err());

        let mut valid_file_only = no_ref;
        valid_file_only.reply_reference = Some(make_envelope(reg, "19:dm@thread.v2", now, "{}"));
        let validated = validate_incoming_context(&valid_file_only, Some(reg)).unwrap();
        assert_eq!(validated.provider_conversation, "19:dm@thread.v2");
        assert_eq!(
            validated.storage_conversation,
            super::storage_conversation("19:dm@thread.v2", Some(reg)).unwrap()
        );
    }
}
