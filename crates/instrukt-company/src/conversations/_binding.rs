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
use instrukt_core::config::{
    Admitted, Configuration, canonical_registration, connector_declaration,
};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::StateRead;
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::keyed;
use instrukt_runner::state::{self, StateError};
use sha2::{Digest, Sha256};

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
/// sentinel (`binding_conv_expr`) to the `conversation_turns` rows (`turn_alias`)
/// it owns: strictly partitioned by registration namespace AND excluding turns
/// owned by a `session_scope = 'conversation'` binding.
pub(super) fn company_owned_turns_sql(turn_alias: &str, binding_conv_expr: &str) -> String {
    // `'push:'` is 5 bytes; `'push-company:'` is 13 bytes; tag is 32 hex chars;
    // `'push:' || tag || ':'` is 5 + 32 + 1 = 38 bytes.
    format!(
        "((({binding_conv_expr} = '' AND substr({turn_alias}.conversation, 1, 5) != 'push:') \
           OR (substr({binding_conv_expr}, 1, 13) = 'push-company:' \
               AND substr({turn_alias}.conversation, 1, 38) = 'push:' || substr({binding_conv_expr}, 14) || ':')) \
          AND NOT EXISTS ( \
              SELECT 1 FROM connected_conversations cc \
              WHERE cc.company = {turn_alias}.company \
                AND cc.connector = {turn_alias}.connector \
                AND cc.conversation = {turn_alias}.conversation \
                AND cc.session_scope = 'conversation' \
          ))"
    )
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
/// if a push connector has no admitted route or its route conflicts with the
/// declared connector).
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
    if route.kind != declared.kind {
        return Err(ConversationError::Refused(format!(
            "admitted route kind `{}` does not match connector kind `{}`",
            route.kind, declared.kind
        )));
    }
    Ok(Some(route.canonical_registration()))
}

/// Resolve a push connector's current registration directly from committed
/// configuration on disk (used by standalone CLI processes such as
/// `instrukt company reply`). Returns `Ok(None)` for connection kinds.
pub(super) fn current_push_registration_from_home(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
) -> Result<Option<String>, ConversationError> {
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
    let Some(decl) = connector_declaration(&declared.kind) else {
        return Err(ConversationError::Refused(format!(
            "connector kind `{}` is not installed in this build",
            declared.kind
        )));
    };
    if !decl.transport.is_push() {
        return Ok(None);
    }
    let global = Configuration::load_global(home)?;
    let routes = global.conversation_routes()?;
    let route = routes
        .values()
        .find(|r| &r.company == company && r.connector.as_str() == connector)
        .ok_or_else(|| {
            ConversationError::Refused(format!(
                "push connector `{connector}` for company `{company}` has no configured route"
            ))
        })?;
    if route.kind != declared.kind {
        return Err(ConversationError::Refused(format!(
            "configured route kind `{}` does not match connector kind `{}`",
            route.kind, declared.kind
        )));
    }
    for (field, expected) in &route.registration {
        let actual = declared.entry.get(field.as_str()).and_then(|v| v.as_str());
        if actual != Some(expected.as_str()) {
            return Err(ConversationError::Refused(format!(
                "configured route registration `{field}` conflicts with company `{company}` connector `{connector}`"
            )));
        }
    }
    Ok(Some(canonical_registration(
        &route.kind,
        &route.registration,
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
            .ok();
        let raw = raw.flatten().ok_or_else(|| {
            ConversationError::Refused(
                "no verified reply destination recorded for this addressed turn".into(),
            )
        })?;
        let _ = validate_reply_reference(&raw, expected_registration, provider_conv)?;
        return Ok(raw);
    }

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

    if rows.is_empty() {
        return Err(ConversationError::Refused(
            "no verified reply destination recorded for target conversation".into(),
        ));
    }

    let mut best: Option<(jiff::Timestamp, String, String)> = None;
    let mut ambiguous_tie = false;

    for raw in rows {
        let env = validate_reply_reference(&raw, expected_registration, provider_conv)?;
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
        return Err(ConversationError::Refused(
            "ambiguous reply destination: multiple dispatches tie on verified activity time with distinct destinations"
                .into(),
        ));
    }

    best.map(|(_, _, raw)| raw).ok_or_else(|| {
        ConversationError::Refused(
            "no verified reply destination recorded for target conversation".into(),
        )
    })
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

    let mut best: Option<(jiff::Timestamp, String, String)> = None;
    let mut ambiguous_tie = false;

    for (storage_conv, raw) in rows {
        if !storage_conv.starts_with(&prefix) {
            continue;
        }
        let provider_conv = provider_conversation(&storage_conv);
        let Ok(env) = validate_reply_reference(&raw, expected_registration, provider_conv) else {
            continue;
        };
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
        return Err(ConversationError::Refused(
            "ambiguous personal destination: multiple dispatches tie on verified activity time with distinct destinations"
                .into(),
        ));
    }

    Ok(best.map(|(_, _, raw)| raw))
}

#[cfg(test)]
mod tests {
    use instrukt_connector::{
        Attachment, Incoming, MAX_REPLY_REFERENCE_BYTES, REPLY_REFERENCE_VERSION,
        ReplyReferenceEnvelope,
    };
    use instrukt_core::config::{
        COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, GLOBAL_SCHEMA_VERSION, SessionScope,
    };
    use instrukt_core::home::Home;
    use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
    use instrukt_runner::state::RunnerState;
    use jiff::{SignedDuration, Timestamp};

    use super::{
        company_owned_turns_sql, current_push_registration_from_home, provider_conversation,
        resolve_persisted_reply_reference, storage_conversation, validate_incoming_context,
        verify_binding_registration,
    };
    use crate::conversations::_speaker::{ConversationBinding, validate_target_conversation};
    use crate::conversations::_store::{
        DispatchedTurn, TurnKey, ensure_binding, mark_settled, prune_settled_turns,
        record_dispatched, record_waiting_failure, set_binding_session,
    };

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

    fn init_home_with_teams(
        tenant_id: &str,
        app_id: &str,
    ) -> (tempfile::TempDir, Home, ProjectSlug) {
        crate::install_test_connectors();
        let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(root.path().to_path_buf());
        let acme = ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&acme);
        instrukt_core::fsx::create_dir_all(home.state_dir()).unwrap();
        instrukt_core::fsx::create_dir_all(&company_dir).unwrap();
        write_teams_config(&home, &company_dir, tenant_id, app_id);
        (root, home, acme)
    }

    fn write_teams_config(
        home: &Home,
        company_dir: &std::path::Path,
        tenant_id: &str,
        app_id: &str,
    ) {
        instrukt_core::fsx::write(
            home.global_config(),
            format!(
                concat!(
                    "schema_version: {g}\n",
                    "computer: 0123456789abcdef\n",
                    "ingress:\n",
                    "  computer: 0123456789abcdef\n",
                    "  url: https://ingress.example.test\n",
                    "  port: 8443\n",
                    "  conversations:\n",
                    "    acme-teams:\n",
                    "      kind: teams_test\n",
                    "      company: acme\n",
                    "      connector: teams\n",
                    "      computer: 0123456789abcdef\n",
                    "      registration:\n",
                    "        tenant_id: {tenant}\n",
                    "        app_id: {app}\n",
                ),
                g = GLOBAL_SCHEMA_VERSION,
                tenant = tenant_id,
                app = app_id,
            ),
        )
        .unwrap();
        instrukt_core::fsx::write(
            company_dir.join(COMPANY_DOCUMENT),
            format!(
                concat!(
                    "schema_version: {c}\n",
                    "company: acme\n",
                    "connectors:\n",
                    "  teams:\n",
                    "    kind: teams_test\n",
                    "    handle: '@office'\n",
                    "    tenant_id: {tenant}\n",
                    "    app_id: {app}\n",
                ),
                c = COMPANY_SCHEMA_VERSION,
                tenant = tenant_id,
                app = app_id,
            ),
        )
        .unwrap();
    }

    #[test]
    fn same_name_connector_replacement_isolates_both_scopes_and_blocks_former_binding() {
        let (_root, home, acme) = init_home_with_teams("tenant-a", "app-a");
        let state = RunnerState::new(&home);
        let role = RoleName::parse("company-agent").unwrap();
        let reg_a = current_push_registration_from_home(&home, &acme, "teams")
            .unwrap()
            .unwrap();
        let conv_a = storage_conversation("19:chat@thread.v2", Some(&reg_a)).unwrap();
        assert_eq!(provider_conversation(&conv_a), "19:chat@thread.v2");

        // Create both conversation-scope and company-scope bindings under reg_a.
        let b_conv_a = ensure_binding(
            &state,
            &acme,
            "teams",
            &conv_a,
            Some(&reg_a),
            &role,
            SessionScope::Conversation,
        )
        .unwrap();
        let b_co_a = ensure_binding(
            &state,
            &acme,
            "teams",
            &conv_a,
            Some(&reg_a),
            &role,
            SessionScope::Company,
        )
        .unwrap();
        let sess_conv_a: SessionRef = "t3:sess-conv-a".parse().unwrap();
        let sess_co_a: SessionRef = "t3:sess-co-a".parse().unwrap();
        set_binding_session(&state, &b_conv_a, &sess_conv_a, false).unwrap();
        set_binding_session(&state, &b_co_a, &sess_co_a, false).unwrap();

        // Replace connector `teams` with registration B (different app_id).
        write_teams_config(&home, &home.company_dir(&acme), "tenant-a", "app-b");
        let reg_b = current_push_registration_from_home(&home, &acme, "teams")
            .unwrap()
            .unwrap();
        assert_ne!(reg_a, reg_b);
        let conv_b = storage_conversation("19:chat@thread.v2", Some(&reg_b)).unwrap();
        assert_ne!(conv_a, conv_b);

        // New registration creates completely separate bindings with no inherited sessions.
        let b_conv_b = ensure_binding(
            &state,
            &acme,
            "teams",
            &conv_b,
            Some(&reg_b),
            &role,
            SessionScope::Conversation,
        )
        .unwrap();
        let b_co_b = ensure_binding(
            &state,
            &acme,
            "teams",
            &conv_b,
            Some(&reg_b),
            &role,
            SessionScope::Company,
        )
        .unwrap();
        assert!(b_conv_b.session.is_none());
        assert!(b_co_b.session.is_none());
        assert_ne!(b_conv_a.semantic_key, b_conv_b.semantic_key);
        assert_ne!(b_co_a.semantic_key, b_co_b.semantic_key);
        assert_ne!(b_co_a.conversation, b_co_b.conversation);

        // Former bindings (both scopes) are refused against replacement reg_b.
        assert!(verify_binding_registration(&b_conv_a.conversation, Some(&reg_b)).is_err());
        assert!(verify_binding_registration(&b_co_a.conversation, Some(&reg_b)).is_err());
        assert!(verify_binding_registration(&b_conv_b.conversation, Some(&reg_b)).is_ok());
        assert!(verify_binding_registration(&b_co_b.conversation, Some(&reg_b)).is_ok());

        // Cross-registration target conversation on a company-scope binding is refused.
        let co_b_binding = ConversationBinding {
            company: acme.clone(),
            connector: "teams".into(),
            conversation: b_co_b.conversation.clone(),
            role: role.clone(),
            session_scope: SessionScope::Company,
        };
        assert!(validate_target_conversation(&home, &co_b_binding, Some(&conv_a)).is_err());
        assert!(
            validate_target_conversation(&home, &co_b_binding, Some("19:chat@thread.v2")).is_err(),
            "unseen conversation in reg_b must not inherit reg_a turns"
        );

        // Scope transition (company -> conversation) stays isolated per registration.
        let now: Timestamp = "2026-12-01T10:00:00Z".parse().unwrap();
        let env_a = make_envelope(
            &reg_a,
            "19:chat@thread.v2",
            now,
            "{\"serviceUrl\":\"https://smba.trafficmanager.net/emea/\"}",
        );
        record_dispatched(
            &state,
            &DispatchedTurn {
                key: TurnKey {
                    company: &acme,
                    connector: "teams",
                    conversation: &conv_a,
                    message: "m-a1",
                },
                sender: "oid-1",
                sender_name: "Ada",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some("cmd-a1"),
                boundary: "0123456789abcdef0123456789abcdef",
                packet_ref: None,
                reply_reference: Some(&env_a),
                now,
            },
        )
        .unwrap();
        // reg_b cannot resolve reg_a's persisted reply_reference.
        assert!(
            resolve_persisted_reply_reference(&home, &acme, "teams", &conv_a, None, &reg_b)
                .is_err()
        );
        assert!(
            resolve_persisted_reply_reference(&home, &acme, "teams", &conv_b, None, &reg_b)
                .is_err()
        );
        // Company ownership SQL excludes reg_a turns from reg_b's company sentinel.
        let owned_by_b: i64 = state
            .read(|conn, path| {
                let sql = format!(
                    "SELECT COUNT(*) FROM conversation_turns ct WHERE ct.company='acme' AND ct.connector='teams' AND {}",
                    company_owned_turns_sql("ct", "?1")
                );
                conn.query_row(&sql, [b_co_b.conversation.as_str()], |r| r.get(0))
                    .map_err(instrukt_runner::state::sql(path))
            })
            .unwrap()
            .unwrap();
        assert_eq!(owned_by_b, 0);
    }

    #[test]
    fn region_change_preserves_identity_and_selects_latest_immutable_activity_refusing_ambiguous_ties()
     {
        let (_root, home, acme) = init_home_with_teams("tenant-a", "app-a");
        let state = RunnerState::new(&home);
        let role = RoleName::parse("company-agent").unwrap();
        let reg = current_push_registration_from_home(&home, &acme, "teams")
            .unwrap()
            .unwrap();
        let conv = storage_conversation("19:room@thread.v2", Some(&reg)).unwrap();
        let b1 = ensure_binding(
            &state,
            &acme,
            "teams",
            &conv,
            Some(&reg),
            &role,
            SessionScope::Conversation,
        )
        .unwrap();

        let t1: Timestamp = "2026-12-01T10:00:00Z".parse().unwrap();
        let t2: Timestamp = "2026-12-01T10:05:00Z".parse().unwrap();
        let t3_settle: Timestamp = "2026-12-01T10:10:00Z".parse().unwrap();
        let t4_fail: Timestamp = "2026-12-01T10:20:00Z".parse().unwrap();

        let ref_emea = make_envelope(
            &reg,
            "19:room@thread.v2",
            t1,
            "{\"serviceUrl\":\"https://smba.trafficmanager.net/emea/\"}",
        );
        let ref_amer = make_envelope(
            &reg,
            "19:room@thread.v2",
            t2,
            "{\"serviceUrl\":\"https://smba.trafficmanager.net/amer/\"}",
        );

        let k1 = TurnKey {
            company: &acme,
            connector: "teams",
            conversation: &conv,
            message: "m1",
        };
        let k2 = TurnKey {
            company: &acme,
            connector: "teams",
            conversation: &conv,
            message: "m2",
        };
        record_dispatched(
            &state,
            &DispatchedTurn {
                key: k1.clone(),
                sender: "oid-1",
                sender_name: "Ada",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some("cmd-1"),
                boundary: "0123456789abcdef0123456789abcdef",
                packet_ref: None,
                reply_reference: Some(&ref_emea),
                now: t1,
            },
        )
        .unwrap();
        record_dispatched(
            &state,
            &DispatchedTurn {
                key: k2.clone(),
                sender: "oid-2",
                sender_name: "Bram",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some("cmd-2"),
                boundary: "fedcba9876543210fedcba9876543210",
                packet_ref: None,
                reply_reference: Some(&ref_amer),
                now: t2,
            },
        )
        .unwrap();

        // Settling m1 later than m2 MUST NOT beat m2's newer verified activity_at.
        mark_settled(&state, &k1, None, t3_settle).unwrap();
        // A newer waiting failure MUST NOT affect reply_reference selection.
        let k_wait = TurnKey {
            company: &acme,
            connector: "teams",
            conversation: &conv,
            message: "m-wait",
        };
        record_waiting_failure(&state, &k_wait, "oid-3", false, "transient", t4_fail).unwrap();

        // Exact turn lookup returns m1's EMEA destination; latest returns m2's AMER destination.
        assert_eq!(
            resolve_persisted_reply_reference(&home, &acme, "teams", &conv, Some("m1"), &reg)
                .unwrap(),
            ref_emea
        );
        assert_eq!(
            resolve_persisted_reply_reference(&home, &acme, "teams", &conv, None, &reg).unwrap(),
            ref_amer
        );
        // Binding identity stays identical across region change.
        let b2 = ensure_binding(
            &state,
            &acme,
            "teams",
            &conv,
            Some(&reg),
            &role,
            SessionScope::Conversation,
        )
        .unwrap();
        assert_eq!(b1.semantic_key, b2.semantic_key);

        // Identical destination tie at t2 is accepted.
        let k2_same = TurnKey {
            company: &acme,
            connector: "teams",
            conversation: &conv,
            message: "m2-same",
        };
        record_dispatched(
            &state,
            &DispatchedTurn {
                key: k2_same,
                sender: "oid-2",
                sender_name: "Bram",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some("cmd-2-same"),
                boundary: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                packet_ref: None,
                reply_reference: Some(&ref_amer),
                now: t2,
            },
        )
        .unwrap();
        assert_eq!(
            resolve_persisted_reply_reference(&home, &acme, "teams", &conv, None, &reg).unwrap(),
            ref_amer
        );

        // Tie at t2 with a DISTINCT destination MUST fail closed.
        let ref_apac = make_envelope(
            &reg,
            "19:room@thread.v2",
            t2,
            "{\"serviceUrl\":\"https://smba.trafficmanager.net/apac/\"}",
        );
        let k2_tie = TurnKey {
            company: &acme,
            connector: "teams",
            conversation: &conv,
            message: "m2-tie",
        };
        record_dispatched(
            &state,
            &DispatchedTurn {
                key: k2_tie,
                sender: "oid-3",
                sender_name: "Clara",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some("cmd-2-tie"),
                boundary: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                packet_ref: None,
                reply_reference: Some(&ref_apac),
                now: t2,
            },
        )
        .unwrap();
        assert!(
            resolve_persisted_reply_reference(&home, &acme, "teams", &conv, None, &reg).is_err()
        );
    }

    #[test]
    fn prune_settled_turns_partitions_by_registration_and_only_marks_matching_binding() {
        let (_root, home, acme) = init_home_with_teams("tenant-a", "app-a");
        let state = RunnerState::new(&home);
        let role = RoleName::parse("company-agent").unwrap();
        let reg_a = "teams_test:app_id=app-a&tenant_id=tenant-a";
        let reg_b = "teams_test:app_id=app-b&tenant_id=tenant-a";
        let conv_a = storage_conversation("19:room@thread.v2", Some(reg_a)).unwrap();
        let conv_b = storage_conversation("19:room@thread.v2", Some(reg_b)).unwrap();

        let b_co_a = ensure_binding(
            &state,
            &acme,
            "teams",
            &conv_a,
            Some(reg_a),
            &role,
            SessionScope::Company,
        )
        .unwrap();
        let b_co_b = ensure_binding(
            &state,
            &acme,
            "teams",
            &conv_b,
            Some(reg_b),
            &role,
            SessionScope::Company,
        )
        .unwrap();

        let now: Timestamp = "2026-12-25T10:00:00Z".parse().unwrap();
        let old = now - SignedDuration::from_hours(40 * 24);
        let recent = now - SignedDuration::from_hours(2 * 24);

        let k_old_a = TurnKey {
            company: &acme,
            connector: "teams",
            conversation: &conv_a,
            message: "m-old-a",
        };
        record_dispatched(
            &state,
            &DispatchedTurn {
                key: k_old_a.clone(),
                sender: "oid-1",
                sender_name: "Ada",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some("cmd-old-a"),
                boundary: "0123456789abcdef0123456789abcdef",
                packet_ref: None,
                reply_reference: None,
                now: old,
            },
        )
        .unwrap();
        mark_settled(&state, &k_old_a, None, old).unwrap();

        let k_recent_b = TurnKey {
            company: &acme,
            connector: "teams",
            conversation: &conv_b,
            message: "m-recent-b",
        };
        record_dispatched(
            &state,
            &DispatchedTurn {
                key: k_recent_b.clone(),
                sender: "oid-2",
                sender_name: "Bram",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some("cmd-recent-b"),
                boundary: "fedcba9876543210fedcba9876543210",
                packet_ref: None,
                reply_reference: None,
                now: recent,
            },
        )
        .unwrap();
        mark_settled(&state, &k_recent_b, None, recent).unwrap();

        let deleted = prune_settled_turns(&home, now).unwrap();
        assert_eq!(deleted, 1);

        let pruned_flags: (i32, i32) = state
            .read(|conn, path| {
                let a: i32 = conn
                    .query_row(
                        "SELECT turns_pruned FROM connected_conversations WHERE company='acme' AND connector='teams' AND conversation=?1",
                        [b_co_a.conversation.as_str()],
                        |r| r.get(0),
                    )
                    .map_err(instrukt_runner::state::sql(path))?;
                let b: i32 = conn
                    .query_row(
                        "SELECT turns_pruned FROM connected_conversations WHERE company='acme' AND connector='teams' AND conversation=?1",
                        [b_co_b.conversation.as_str()],
                        |r| r.get(0),
                    )
                    .map_err(instrukt_runner::state::sql(path))?;
                Ok((a, b))
            })
            .unwrap()
            .unwrap();
        assert_eq!(pruned_flags, (1, 0));
    }

    #[test]
    fn pre_extension_slack_payload_redelivers_while_incomplete_push_payload_is_refused() {
        // Pre-extension Slack wire payload (no `registration` or `reply_reference` JSON keys).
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

        // File-only push incoming missing registration or reply_reference MUST be refused.
        let reg = "teams_test:app_id=app-a&tenant_id=tenant-a";
        let now: Timestamp = "2026-12-01T10:00:00Z".parse().unwrap();
        let file_only = Incoming {
            connector: "teams".into(),
            conversation: "19:dm@thread.v2".into(),
            thread: None,
            message: "msg-file-only".into(),
            sender: "oid-1".into(),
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
        };
        assert!(validate_incoming_context(&file_only, Some(reg)).is_err());

        // With registration but missing reply_reference: refused.
        let mut no_ref = file_only.clone();
        no_ref.registration = Some(reg.to_owned());
        assert!(validate_incoming_context(&no_ref, Some(reg)).is_err());

        // With oversized reply_reference: refused.
        let mut huge_ref = no_ref.clone();
        huge_ref.reply_reference = Some("x".repeat(MAX_REPLY_REFERENCE_BYTES + 1));
        assert!(validate_incoming_context(&huge_ref, Some(reg)).is_err());

        // With mismatched conversation inside reply_reference: refused.
        let mut wrong_conv = no_ref.clone();
        wrong_conv.reply_reference = Some(make_envelope(reg, "19:other@thread.v2", now, "{}"));
        assert!(validate_incoming_context(&wrong_conv, Some(reg)).is_err());

        // With valid registration + reply_reference: accepted and normalized.
        let mut valid_file_only = no_ref;
        valid_file_only.reply_reference = Some(make_envelope(reg, "19:dm@thread.v2", now, "{}"));
        let validated = validate_incoming_context(&valid_file_only, Some(reg)).unwrap();
        assert_eq!(validated.provider_conversation, "19:dm@thread.v2");
        assert!(validated.storage_conversation.starts_with("push:"));
    }
}
