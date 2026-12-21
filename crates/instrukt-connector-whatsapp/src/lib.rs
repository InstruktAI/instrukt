//! Meta WhatsApp Business Cloud API push connector (`kind = "whatsapp"`).
//!
//! Translates inbound Meta Cloud API webhook handshakes and signed deliveries
//! into provider-neutral conversation events and delivers verified-destination
//! replies, typing indicators, and bounded media fetches through
//! `instrukt-outside`.

mod _declaration;
mod _format;
mod _intake;
mod _media;
mod _outbound;
mod _outside;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, Attachment, AttachmentFetchError, CallMode,
    CapturedSource, Connector, ConnectorError, ContextSelector, Declaration, Declared,
    FetchedAttachment, Inbox, IngressHttpRequest, IngressOutcome, IngressRoute, IngressSecrets,
    IngressVerifyError, Kind, Limits, PermissionCheck, Place, PostOrigin, RequestContext,
    SecretResolver,
};
use instrukt_outside::{CallMeter, Gate};
use tokio::sync::watch;

pub use _declaration::{
    DEFAULT_API_VERSION, WHATSAPP, WHATSAPP_DECLARATION, WHATSAPP_MESSAGE_LIMIT,
    WHATSAPP_REGISTRATION_FIELDS, WHATSAPP_VERIFICATION_SECRETS, is_valid_api_version,
    is_valid_media_id, is_valid_phone_number_id, is_valid_wa_id,
};
pub use _format::format_markdown_for_whatsapp;
pub use _intake::WhatsAppDestination;
pub use _outside::{
    API_URL_SETTING, APPROVED_MEDIA_HOST_SUFFIXES, GRAPH_API_ORIGIN, LOOPBACK_TARGET_HOST_HEADER,
    LOOPBACK_TARGET_SCHEME_HEADER, META_ERROR_REENGAGEMENT_WINDOW_CLOSED, WhatsAppEndpoint,
    validate_approved_media_url,
};

use _media::fetch_media_attachment;
use _outbound::{check_permissions, post_answer, post_plain_notice, post_typing_status};
use _outside::WhatsAppTransport;

/// WhatsApp typing indicators expire automatically after ~25 seconds on Meta's
/// servers, so long-running turns refresh every 20 seconds when driven by a
/// status refresh loop.
const WHATSAPP_TYPING_REFRESH: Duration = Duration::from_secs(20);

/// Channel provider implementation for Meta WhatsApp Business Cloud API.
pub struct WhatsAppKind {
    endpoint: WhatsAppEndpoint,
}

impl WhatsAppKind {
    /// Construct a [`WhatsAppKind`] for a process from its environment lookup,
    /// shared outside gate, call meter, caller identity, and explicit
    /// [`CallMode`].
    pub fn build(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
        meter: CallMeter,
        caller: &str,
        mode: CallMode,
    ) -> Result<Box<dyn Kind>, ConnectorError> {
        let endpoint = WhatsAppEndpoint::from_lookup_metered(lookup, gate, meter, caller, mode)?;
        Ok(Box::new(Self { endpoint }))
    }
}

#[async_trait]
impl Kind for WhatsAppKind {
    fn declaration(&self) -> &'static Declaration {
        &WHATSAPP_DECLARATION
    }

    fn open(
        &self,
        company: &str,
        connector: &str,
        declared: &Declared,
        secrets: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let phone_number_id = declared
            .text("phone_number_id")
            .map(str::trim)
            .filter(|v| is_valid_phone_number_id(v))
            .ok_or_else(|| {
                ConnectorError::new(
                    "WhatsApp connector requires a numeric `phone_number_id` (1..=32 ASCII digits)",
                )
            })?
            .to_owned();

        let api_version = declared
            .text("api_version")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(DEFAULT_API_VERSION);
        if !is_valid_api_version(api_version) {
            return Err(ConnectorError::new(
                "WhatsApp connector `api_version` must match `v<major>.<minor>` (for example `v22.0`)",
            ));
        }
        let api_version = api_version.to_owned();

        let access_token_ref = declared
            .text("access_token")
            .ok_or_else(|| ConnectorError::new("WhatsApp connector is missing `access_token`"))?;
        let access_token = secrets.resolve(access_token_ref)?;
        if access_token.trim().is_empty() {
            return Err(ConnectorError::new(
                "WhatsApp connector `access_token` secret resolved to an empty value",
            ));
        }

        // Verify required verification secrets are declared and resolvable at
        // open time so misconfigured credentials fail closed before serving.
        for required_secret in ["app_secret", "verify_token"] {
            let reference = declared.text(required_secret).ok_or_else(|| {
                ConnectorError::new(format!("WhatsApp connector is missing `{required_secret}`"))
            })?;
            let resolved = secrets.resolve(reference)?;
            if resolved.trim().is_empty() {
                return Err(ConnectorError::new(format!(
                    "WhatsApp connector `{required_secret}` secret resolved to an empty value"
                )));
            }
        }
        if let Some(prev_ref) = declared.text("previous_app_secret") {
            let _ = secrets.resolve(prev_ref)?;
        }

        let canonical_registration = WHATSAPP_DECLARATION
            .canonical_registration(declared)
            .ok_or_else(|| {
                ConnectorError::new("cannot derive canonical WhatsApp registration identity")
            })?;
        let transport = self.endpoint.transport(company, connector)?;

        Ok(Box::new(WhatsAppConnector {
            transport,
            phone_number_id,
            canonical_registration,
            api_version,
            access_token,
        }))
    }

    async fn verify_ingress(
        &self,
        route: IngressRoute<'_>,
        secrets: &IngressSecrets,
        request: IngressHttpRequest<'_>,
    ) -> Result<IngressOutcome, IngressVerifyError> {
        match request {
            IngressHttpRequest::Handshake { query } => _intake::verify_handshake(secrets, query),
            IngressHttpRequest::Delivery { headers, body } => {
                _intake::verify_delivery(route, secrets, headers, body)
            }
        }
    }
}

/// Borrowed per-connector outbound configuration passed to `_outbound` and
/// `_media` helpers.
#[derive(Clone, Copy)]
pub(crate) struct OutboundConfig<'a> {
    pub(crate) transport: &'a WhatsAppTransport,
    pub(crate) api_version: &'a str,
    pub(crate) phone_number_id: &'a str,
    pub(crate) canonical_registration: &'a str,
    pub(crate) access_token: &'a str,
}

/// Live per-company WhatsApp Cloud API connector bound to one `phone_number_id`.
struct WhatsAppConnector {
    transport: WhatsAppTransport,
    phone_number_id: String,
    canonical_registration: String,
    api_version: String,
    access_token: String,
}

impl WhatsAppConnector {
    fn outbound(&self) -> OutboundConfig<'_> {
        OutboundConfig {
            transport: &self.transport,
            api_version: &self.api_version,
            phone_number_id: &self.phone_number_id,
            canonical_registration: &self.canonical_registration,
            access_token: &self.access_token,
        }
    }
}

#[async_trait]
impl Connector for WhatsAppConnector {
    async fn check_permissions(&self) -> Result<PermissionCheck, ConnectorError> {
        check_permissions(self.outbound()).await
    }

    async fn fetch_attachment(
        &self,
        conversation: &str,
        _message: &str,
        attachment: &Attachment,
        max_bytes: usize,
        context: RequestContext<'_>,
    ) -> Result<FetchedAttachment, AttachmentFetchError> {
        fetch_media_attachment(
            self.outbound(),
            conversation,
            attachment,
            max_bytes,
            context,
        )
        .await
    }

    fn limits(&self) -> Limits {
        Limits {
            message_chars: WHATSAPP_MESSAGE_LIMIT,
            working_refresh: Some(WHATSAPP_TYPING_REFRESH),
        }
    }

    async fn listen(
        &self,
        _inbox: Arc<dyn Inbox>,
        _shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        // Push connector: messages arrive through the runner HTTP ingress
        // (`/hooks/inbound/conversations/<route>`), never a persistent socket.
        Ok(())
    }

    async fn admit(&self, _sender: &str) -> Admission {
        // WhatsApp has no company workspace directory; internal `members` and
        // `admins_only` admission fail closed unconditionally. Public visitor
        // traffic routes via `admit: public_visitors` (`visitor-assistance`).
        Admission::NotOwn
    }

    async fn capture(
        &self,
        _conversation: &str,
        _message: &str,
        text: &str,
        _context: RequestContext<'_>,
        selector: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError> {
        // Meta Cloud API provides no server-side message history endpoint.
        selector.set_limit(0);
        Ok(CapturedSource {
            display: None,
            fallback_label: Some("WhatsApp conversation".into()),
            text: text.to_owned(),
            selected_newest_first: Vec::new(),
            attachments: None,
        })
    }

    async fn answer(
        &self,
        conversation: &str,
        part: &str,
        _origin: Option<&PostOrigin>,
        context: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        post_answer(self.outbound(), conversation, part, context).await
    }

    async fn turn_away(
        &self,
        conversation: &str,
        text: &str,
        context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        post_plain_notice(self.outbound(), conversation, text, context).await
    }

    async fn unavailable_notice(
        &self,
        conversation: &str,
        _member: &str,
        text: &str,
        context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        post_plain_notice(self.outbound(), conversation, text, context).await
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
        post_typing_status(self.outbound(), place, text, context).await
    }
}
