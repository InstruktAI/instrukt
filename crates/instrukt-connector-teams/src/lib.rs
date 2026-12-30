//! Microsoft Teams push connector (`teams-conversations` spec):
//! - Public-identity signed Bot Framework intake (`TeamsIngressVerifier`).
//! - Company-scoped Teams connector (`TeamsKind` / `TeamsConnector`) sharing
//!   token caches strictly within `(tenant_id, app_id, credential_generation)`.
//! - Fresh per-question Entra standing (`_standing`) and withholding
//!   `check_permissions`.
//! - Metered single-attempt HTTP over `instrukt-outside` (`_outside`).

mod _audience;
mod _context;
mod _declaration;
mod _files;
mod _intake;
mod _latest;
mod _outbound;
mod _outside;
mod _personal;
mod _reactions;
mod _standing;
mod _targets;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, Attachment, AttachmentFetchError, CallMode,
    CapturedSource, Connector, ConnectorError, ContextSelector, Declaration, Declared,
    DeliveryAdmission, DirectMessageError, DirectMessageReceipt, FetchedAttachment, Inbox,
    IngressHttpRequest, IngressOutcome, IngressRoute, IngressSecrets, IngressVerifyError, Kind,
    Limits, MessageAddress, PermissionCheck, Place, PostOrigin, ReachableChannel, ReachableMember,
    ReactionReceipt, RequestContext, ResolvedTarget, SecretResolver, TargetError, TargetSpec,
    VoiceTranscript,
};
use instrukt_outside::{CallMeter, Gate};
use jiff::Timestamp;
use sha2::{Digest, Sha256};
use teams_protocol::{
    BotCredentials, ConnectorClient, GraphClient, SharePointClient, SiteReaderCredentials,
    TokenProvider, is_guid,
};
use tokio::sync::watch;

pub use _context::{decode_post_origin_id, encode_post_origin_id};
pub use _declaration::{
    DEFAULT_ADMIN_ROLE_SCOPE, TEAMS, TEAMS_DECLARATION, TEAMS_MESSAGE_LIMIT,
    TEAMS_REGISTRATION_FIELDS,
};
pub use _intake::{
    IntakeError, IntakeOutcome, TeamsDestination, TeamsIngressVerifier, TeamsRouteIdentity,
    TeamsTarget, canonical_provider_conversation,
};
pub use _outside::{
    API_URL_SETTING, LOOPBACK_TARGET_HOST_HEADER, LOOPBACK_TARGET_SCHEME_HEADER, OutsideTransport,
    TeamsEndpoint,
};

use _standing::{SiteReaderConfig, StandingConfig};

/// Tracing target the connectors share.
pub(crate) const LOG_TARGET: &str = "instrukt_runner::connectors";

/// Shared per-`(registration, credential_generation)` runtime cache so
/// repeated `Kind::open` calls within the same admitted generation reuse valid
/// tokens while never sharing state across registrations or secret rotations.
#[derive(Clone)]
struct GenerationCache {
    tokens: Arc<TokenProvider>,
    graph: Arc<GraphClient>,
    connector: Arc<ConnectorClient>,
    sharepoint: Arc<SharePointClient>,
    clock: teams_protocol::Clock,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CachePartitionKey {
    registration: String,
    credential_generation: [u8; 32],
}

/// Process-scoped Microsoft Teams connector kind built once per process.
pub struct TeamsKind {
    endpoint: TeamsEndpoint,
    caches: Mutex<HashMap<CachePartitionKey, GenerationCache>>,
    verifier: Mutex<Option<Arc<TeamsIngressVerifier>>>,
}

impl TeamsKind {
    /// Construct from a prepared [`TeamsEndpoint`].
    pub fn new(endpoint: TeamsEndpoint) -> Self {
        Self {
            endpoint,
            caches: Mutex::new(HashMap::new()),
            verifier: Mutex::new(None),
        }
    }

    fn shared_ingress_verifier(&self) -> Result<Arc<TeamsIngressVerifier>, ConnectorError> {
        let mut guard = self.verifier.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = guard.as_ref() {
            return Ok(Arc::clone(existing));
        }
        let created = Arc::new(TeamsIngressVerifier::new(&self.endpoint)?);
        *guard = Some(Arc::clone(&created));
        Ok(created)
    }

    /// Build a `TeamsKind` matching `instrukt_company::BuildKind`.
    pub fn build(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
        meter: CallMeter,
        caller: &str,
        mode: CallMode,
    ) -> Result<Box<dyn Kind>, ConnectorError> {
        let endpoint = TeamsEndpoint::from_lookup_metered(lookup, gate, meter, caller, mode)?;
        Ok(Box::new(Self::new(endpoint)))
    }

    fn cache_for(
        &self,
        registration: &str,
        credential_generation: [u8; 32],
    ) -> Result<GenerationCache, ConnectorError> {
        let key = CachePartitionKey {
            registration: registration.to_owned(),
            credential_generation,
        };
        if let Some(existing) = self
            .caches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned()
        {
            return Ok(existing);
        }
        let scope_digest = hex::encode(&Sha256::digest(registration.as_bytes())[..8]);
        let transport = self.endpoint.transport(format!("reg:{scope_digest}"))?;
        let clock = self.endpoint.protocol_clock();
        let tokens = Arc::new(TokenProvider::new(
            Arc::clone(&transport) as _,
            Arc::clone(&clock),
        ));
        let graph = Arc::new(GraphClient::new(
            Arc::clone(&transport) as _,
            Arc::clone(&tokens),
        ));
        let connector = Arc::new(ConnectorClient::new(
            Arc::clone(&transport) as _,
            Arc::clone(&tokens),
        ));
        let sharepoint = Arc::new(SharePointClient::new(
            Arc::clone(&transport) as _,
            Arc::clone(&tokens),
        ));
        let created = GenerationCache {
            tokens,
            graph,
            connector,
            sharepoint,
            clock,
        };
        let mut guard = self.caches.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(guard.entry(key).or_insert(created).clone())
    }
}

#[async_trait]
impl Kind for TeamsKind {
    fn declaration(&self) -> &'static Declaration {
        &TEAMS_DECLARATION
    }

    fn open(
        &self,
        company: &str,
        connector: &str,
        declared: &Declared,
        secrets: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let tenant_id = require_guid(declared, "tenant_id")?;
        let app_id = require_guid(declared, "app_id")?;
        let secret_ref = declared
            .text("app_secret")
            .ok_or_else(|| ConnectorError::new("teams connector missing required `app_secret`"))?;
        let app_secret = secrets.resolve(secret_ref)?;
        let bot_gen = secret_generation(&[
            tenant_id.as_bytes(),
            app_id.as_bytes(),
            app_secret.as_bytes(),
        ]);
        let bot_credentials =
            BotCredentials::new(tenant_id.clone(), app_id.clone(), app_secret, bot_gen)
                .map_err(|err| ConnectorError::new(err.to_string()))?;

        let admin_group_ids = declared_guid_set(declared, "admin_group_ids")?;
        let admin_role_ids = declared_guid_set(declared, "admin_role_ids")?;
        let admin_role_scope = declared
            .text("admin_role_scope")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_ADMIN_ROLE_SCOPE)
            .to_owned();
        if !admin_role_scope.starts_with('/') {
            return Err(ConnectorError::new(
                "teams `admin_role_scope` must start with `/`",
            ));
        }

        let site_reader = parse_site_reader(declared, secrets, &tenant_id)?;
        let context_messages = declared
            .count("context_messages")
            .unwrap_or(instrukt_connector::DEFAULT_CONTEXT_MESSAGES)
            as usize;

        let registration = TEAMS_DECLARATION
            .canonical_registration(declared)
            .ok_or_else(|| {
                ConnectorError::new("teams connector missing required registration identifiers")
            })?;
        let cred_gen = combined_credential_generation(
            bot_credentials.generation,
            site_reader.as_ref().map(|r| r.credentials.generation),
        );
        let cache = self.cache_for(&registration, cred_gen)?;

        Ok(Box::new(TeamsConnector {
            company: company.to_owned(),
            name: connector.to_owned(),
            registration,
            app_id,
            context_messages,
            standing: StandingConfig {
                tenant_id,
                bot_credentials,
                admin_group_ids,
                admin_role_ids,
                admin_role_scope,
                site_reader,
            },
            cache,
        }))
    }

    async fn verify_ingress(
        &self,
        route: IngressRoute<'_>,
        _secrets: &IngressSecrets,
        request: IngressHttpRequest<'_>,
    ) -> Result<IngressOutcome, IngressVerifyError> {
        let (headers, body) = match request {
            IngressHttpRequest::Delivery { headers, body } => (headers, body),
            IngressHttpRequest::Handshake { .. } => {
                return Err(IngressVerifyError::Malformed(
                    "Teams push ingress does not support GET verification handshakes".into(),
                ));
            }
        };
        let mut authorization: Option<&str> = None;
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("authorization") {
                if authorization.is_some() {
                    return Err(IngressVerifyError::Unauthorized(
                        "duplicate Authorization header".into(),
                    ));
                }
                authorization = Some(value.as_str());
            }
        }
        let identity = TeamsRouteIdentity::from_route(route).map_err(|err| match err {
            IntakeError::Unauthorized(msg) => IngressVerifyError::Unauthorized(msg),
            IntakeError::Malformed(msg) => IngressVerifyError::Malformed(msg),
            IntakeError::Unavailable { cause, wait } => {
                IngressVerifyError::Unavailable(match wait {
                    Some(w) => ConnectorError::waiting(cause, w),
                    None => ConnectorError::new(cause),
                })
            }
        })?;
        let verifier = self
            .shared_ingress_verifier()
            .map_err(IngressVerifyError::Unavailable)?;
        match verifier
            .verify_and_translate(&identity, route.connector, authorization, body)
            .await
        {
            Ok(IntakeOutcome::Message(incoming)) => Ok(IngressOutcome::Messages(vec![*incoming])),
            Ok(IntakeOutcome::Ignored { .. }) => Ok(IngressOutcome::Ignored),
            Err(IntakeError::Unauthorized(msg)) => Err(IngressVerifyError::Unauthorized(msg)),
            Err(IntakeError::Malformed(msg)) => Err(IngressVerifyError::Malformed(msg)),
            Err(IntakeError::Unavailable { cause, wait }) => {
                Err(IngressVerifyError::Unavailable(match wait {
                    Some(w) => ConnectorError::waiting(cause, w),
                    None => ConnectorError::new(cause),
                }))
            }
        }
    }
}

fn secret_generation(parts: &[&[u8]]) -> u64 {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    let digest = hasher.finalize();
    let mut buf = [0u8; 8];
    buf.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(buf)
}

fn require_guid(declared: &Declared, field: &str) -> Result<String, ConnectorError> {
    let value = declared
        .text(field)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            ConnectorError::new(format!("teams connector missing required `{field}`"))
        })?;
    if !is_guid(value) {
        return Err(ConnectorError::new(format!(
            "teams connector `{field}` must be a valid GUID"
        )));
    }
    Ok(value.to_owned())
}

fn declared_guid_set(declared: &Declared, field: &str) -> Result<Vec<String>, ConnectorError> {
    let Some(items) = declared.set(field) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let trimmed = item.trim();
        if !is_guid(trimmed) {
            return Err(ConnectorError::new(format!(
                "teams connector `{field}` entry must be a valid GUID"
            )));
        }
        out.push(trimmed.to_owned());
    }
    Ok(out)
}

fn parse_site_reader(
    declared: &Declared,
    secrets: &dyn SecretResolver,
    tenant_id: &str,
) -> Result<Option<SiteReaderConfig>, ConnectorError> {
    let reader_app = declared
        .text("site_reader_app_id")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let thumbprint = declared
        .text("site_reader_cert_thumbprint")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let key_ref = declared
        .text("site_reader_private_key")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let origin = declared
        .text("sharepoint_origin")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let allowed_sites = declared.set("allowed_site_ids").unwrap_or(&[]);

    if reader_app.is_none()
        && thumbprint.is_none()
        && key_ref.is_none()
        && origin.is_none()
        && allowed_sites.is_empty()
    {
        return Ok(None);
    }

    let reader_app = reader_app.ok_or_else(|| {
        ConnectorError::new("SharePoint site reader configuration requires `site_reader_app_id`")
    })?;
    if !is_guid(reader_app) {
        return Err(ConnectorError::new(
            "teams `site_reader_app_id` must be a valid GUID",
        ));
    }
    let thumbprint = thumbprint.ok_or_else(|| {
        ConnectorError::new(
            "SharePoint site reader configuration requires `site_reader_cert_thumbprint`",
        )
    })?;
    let key_ref = key_ref.ok_or_else(|| {
        ConnectorError::new(
            "SharePoint site reader configuration requires `site_reader_private_key`",
        )
    })?;
    let origin_raw = origin.ok_or_else(|| {
        ConnectorError::new("SharePoint site reader configuration requires `sharepoint_origin`")
    })?;
    if !_declaration::SHAREPOINT_ORIGIN_FORMAT.is_valid(origin_raw) {
        return Err(ConnectorError::new(format!(
            "`sharepoint_origin` must be {}",
            _declaration::SHAREPOINT_ORIGIN_FORMAT.expected_description()
        )));
    }
    let parsed_origin = url::Url::parse(origin_raw.trim())
        .map_err(|_| ConnectorError::new("`sharepoint_origin` must be a valid HTTPS URL"))?;
    let sharepoint_host = parsed_origin
        .host_str()
        .ok_or_else(|| ConnectorError::new("`sharepoint_origin` missing host"))?
        .to_ascii_lowercase();
    let pem = secrets.resolve(key_ref)?;
    let reader_gen = secret_generation(&[
        tenant_id.as_bytes(),
        reader_app.as_bytes(),
        thumbprint.as_bytes(),
        pem.as_bytes(),
    ]);
    let credentials = SiteReaderCredentials::new(
        tenant_id.to_owned(),
        reader_app.to_owned(),
        thumbprint.to_owned(),
        pem,
        reader_gen,
    )
    .map_err(|err| ConnectorError::new(err.to_string()))?;

    Ok(Some(SiteReaderConfig {
        credentials,
        sharepoint_host,
        allowed_site_ids: allowed_sites.to_vec(),
    }))
}

fn combined_credential_generation(bot_gen: u64, reader_gen: Option<u64>) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bot_gen.to_be_bytes());
    if let Some(r) = reader_gen {
        hasher.update([1u8]);
        hasher.update(r.to_be_bytes());
    } else {
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Company-scoped Microsoft Teams push connector.
pub struct TeamsConnector {
    company: String,
    name: String,
    registration: String,
    app_id: String,
    context_messages: usize,
    standing: StandingConfig,
    cache: GenerationCache,
}

impl TeamsConnector {
    fn outbound_inputs(&self) -> _outbound::OutboundInputs<'_> {
        _outbound::OutboundInputs {
            company: &self.company,
            connector_name: &self.name,
            registration: &self.registration,
            tenant_id: &self.standing.tenant_id,
            bot_app_id: &self.app_id,
            creds: &self.standing.bot_credentials,
            connector: &self.cache.connector,
            graph: &self.cache.graph,
            clock: &self.cache.clock,
        }
    }

    fn target_inputs(&self) -> _targets::TargetInputs<'_> {
        _targets::TargetInputs {
            registration: &self.registration,
            standing: &self.standing,
            graph: &self.cache.graph,
            connector: &self.cache.connector,
            clock: &self.cache.clock,
        }
    }

    fn capture_inputs(&self) -> _context::CaptureInputs<'_> {
        _context::CaptureInputs {
            company: &self.company,
            connector_name: &self.name,
            registration: &self.registration,
            tenant_id: &self.standing.tenant_id,
            bot_app_id: &self.app_id,
            creds: &self.standing.bot_credentials,
            context_messages: self.context_messages,
            graph: &self.cache.graph,
            connector: &self.cache.connector,
        }
    }
}

#[async_trait]
impl Connector for TeamsConnector {
    fn limits(&self) -> Limits {
        Limits {
            message_chars: TEAMS_MESSAGE_LIMIT,
            working_refresh: None,
        }
    }

    async fn check_permissions(&self) -> Result<PermissionCheck, ConnectorError> {
        _standing::check_permissions(&self.standing, &self.cache.tokens, &self.cache.graph).await
    }

    async fn fetch_attachment(
        &self,
        conversation: &str,
        message: &str,
        attachment: &Attachment,
        max_bytes: usize,
        context: RequestContext<'_>,
    ) -> Result<FetchedAttachment, AttachmentFetchError> {
        let inputs = _files::FileFetchInputs {
            registration: &self.registration,
            tenant_id: &self.standing.tenant_id,
            bot_app_id: &self.app_id,
            creds: &self.standing.bot_credentials,
            site_reader: self.standing.site_reader.as_ref(),
            graph: &self.cache.graph,
            connector: &self.cache.connector,
            sharepoint: &self.cache.sharepoint,
            clock: &self.cache.clock,
        };
        _files::fetch_teams_attachment(
            &inputs,
            conversation,
            message,
            attachment,
            max_bytes,
            context,
        )
        .await
    }

    async fn listen(
        &self,
        _inbox: Arc<dyn Inbox>,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        // Push connectors receive traffic through the HTTP ingress endpoint,
        // not a long-lived outward listen loop. Wait cleanly until stopped.
        let _ = shutdown.wait_for(|requested| *requested).await;
        Ok(())
    }

    async fn admit(&self, sender: &str) -> Admission {
        _standing::admit_sender(&self.standing, &self.cache.graph, sender).await
    }

    async fn admit_for_delivery(&self, sender: &str) -> DeliveryAdmission {
        _standing::admit_sender_for_delivery(&self.standing, &self.cache.graph, sender).await
    }

    fn supports_voice_transcript(&self) -> bool {
        true
    }

    async fn post_voice_transcript(
        &self,
        conversation: &str,
        transcript: VoiceTranscript<'_>,
        context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        _outbound::post_voice_transcript(&self.outbound_inputs(), conversation, transcript, context)
            .await
    }

    async fn capture(
        &self,
        conversation: &str,
        message: &str,
        text: &str,
        context: RequestContext<'_>,
        selector: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError> {
        _context::capture_discussion(
            &self.capture_inputs(),
            conversation,
            message,
            text,
            context,
            selector,
        )
        .await
    }

    async fn latest_when_edited(
        &self,
        conversation: &str,
        message: &str,
        edited_at: Timestamp,
        context: RequestContext<'_>,
    ) -> Result<bool, ConnectorError> {
        _latest::latest_when_edited(
            &self.capture_inputs(),
            conversation,
            message,
            edited_at,
            context,
        )
        .await
    }

    async fn answer(
        &self,
        conversation: &str,
        part: &str,
        origin: Option<&PostOrigin>,
        context: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        _outbound::post_answer(&self.outbound_inputs(), conversation, part, origin, context).await
    }

    async fn turn_away(
        &self,
        conversation: &str,
        text: &str,
        context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        _outbound::post_turn_away(&self.outbound_inputs(), conversation, text, context).await
    }

    async fn unavailable_notice(
        &self,
        conversation: &str,
        member: &str,
        text: &str,
        context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        _outbound::post_unavailable_notice(
            &self.outbound_inputs(),
            conversation,
            member,
            text,
            context,
        )
        .await
    }

    async fn direct_message(
        &self,
        recipient: &str,
        text: &str,
        context: RequestContext<'_>,
    ) -> Result<DirectMessageReceipt, DirectMessageError> {
        _outbound::post_direct_message(
            &self.outbound_inputs(),
            &self.target_inputs(),
            recipient,
            text,
            context,
        )
        .await
    }

    fn place(&self, conversation: &str, message: &str) -> Place {
        Place(conversation.to_owned(), message.to_owned())
    }

    async fn status(
        &self,
        place: &Place,
        text: Option<&str>,
        context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        _outbound::post_status(&self.outbound_inputs(), place, text, context).await
    }

    async fn list_members(&self) -> Result<Vec<ReachableMember>, ConnectorError> {
        _targets::list_members(&self.target_inputs()).await
    }

    async fn list_channels(&self) -> Result<Vec<ReachableChannel>, ConnectorError> {
        _targets::list_channels(&self.target_inputs()).await
    }

    async fn resolve_target(
        &self,
        spec: &TargetSpec,
        context: RequestContext<'_>,
    ) -> Result<ResolvedTarget, TargetError> {
        _targets::resolve(&self.target_inputs(), spec, context).await
    }

    async fn confirm_reply_destination(
        &self,
        conversation: &str,
        context: RequestContext<'_>,
    ) -> Result<(), TargetError> {
        _targets::confirm_reply_destination(&self.target_inputs(), conversation, context).await
    }

    fn linked_message(&self, link: &str) -> Result<MessageAddress, ConnectorError> {
        _reactions::linked_message(&self.standing.tenant_id, link)
    }

    async fn react(
        &self,
        message: &MessageAddress,
        reaction: Option<&str>,
        context: RequestContext<'_>,
    ) -> Result<ReactionReceipt, ConnectorError> {
        _reactions::react(&self.target_inputs(), message, reaction, context).await
    }

    async fn direct_conversation_begun(&self, recipient: &str) -> Result<bool, ConnectorError> {
        _outside::with_wait_scope(async move {
            Ok(
                _personal::begun(&self.cache.graph, &self.standing.bot_credentials, recipient)
                    .await?,
            )
        })
        .await
    }
}
