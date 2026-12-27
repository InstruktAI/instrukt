//! Website chat widget connector (`kind: website`)
//! (`project/instrukt/spec/feature/company/embedded-chat`).
//!
//! Serves a framework-free Shadow DOM widget, browser session/SSE API, and
//! SafeLinks-safe email-verification landing endpoint directly from a company
//! guest's loopback port routed via `guest-public-ingress`.

pub mod _http;
pub mod _hub;
pub mod _markdown;
pub mod _store;
pub mod _verification;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CapturedSource, Clock, Connector, ConnectorError,
    ContextScope, ContextSelector, ConversationDisplay, Declaration, Declared, Earlier,
    EarlierCandidate, Field, IdentifierFormat, Inbox, Kind, Limits, OriginEvidence, Place,
    PostOrigin, RequestContext, Rule, SecretResolver, Transport, select_from_candidates,
};
use instrukt_core::config::Configuration;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use jiff::Timestamp;
use tokio::sync::watch;

use crate::KindBuildContext;

pub use _http::{HttpState, WIDGET_JS, bind_loopback, serve};
pub use _hub::{
    HubFull, ReplyDeliveryContext, ReplyDeliveryOutcome, SSE_KEEPALIVE_INTERVAL, SseFrame,
    WebsiteChatHub, WidgetActivity, WireMessage, WireVerified, connect_activity_consumer,
    deliver_persisted_reply, project_activity,
};
pub use _markdown::{
    BlockNode, InlineNode, ListItemNode, RenderPolicy, TableAlign, canonical_https_origin,
    render_markdown, sanitize_link_url,
};
pub(crate) use _store::emission_context;
pub use _store::{
    ChatAuthor, CreatedSession, HISTORY_REPLAY_LIMIT, IDLE_CONVERSATION_RETENTION,
    StoredConversation, StoredMessage, WebsiteStoreError, prune_idle_conversations,
    revoke_connector_conversations,
};
pub use _verification::{
    VerificationLookupError, VerifiedConversation, VerifyRefused, VisitorVerification,
};

/// Registered connector kind key.
pub const WEBSITE: &str = "website";

/// Generous message chunk ceiling so GFM tables and fenced code blocks are not
/// split mid-structure.
pub const WEBSITE_MESSAGE_LIMIT: usize = 16_384;

/// Maximum earlier messages supplied during `Connector::capture`.
const CAPTURE_CONTEXT_LIMIT: usize = 50;

/// Public path prefix derived for a website connector named `connector_key`.
/// Matches `guest-public-ingress`'s `<prefix>=<port>` route without drift.
pub fn derived_path_prefix(connector_key: &str) -> String {
    format!("/chat/{connector_key}")
}

/// Exact `guest-public-ingress` route string (`<prefix>=<port>`) for operator
/// setup and status display.
pub fn derived_tunnel_route(connector_key: &str, listen_port: u16) -> String {
    format!("{}={listen_port}", derived_path_prefix(connector_key))
}

/// Static declaration of the `website` connector kind.
pub static WEBSITE_DECLARATION: Declaration = Declaration {
    key: WEBSITE,
    transport: Transport::Connection,
    message_chars: WEBSITE_MESSAGE_LIMIT,
    setup: "Configure `allowed_origins` with the canonical lowercase HTTPS origins of the sites embedding this widget (for example `https://example.com` and `https://www.example.com`), and pick an unused loopback `listen_port` (1024-65535).\n\
Expose the connector through the company's outbound Cloudflare Tunnel (`guest-public-ingress`) using the derived route `/chat/<connector-key>=<listen_port>`.\n\
Embed the widget on your site with `<script src=\"https://<tunnel-host>/chat/<connector-key>/widget.js\" defer></script>`.\n\
Sites enforcing a strict Content-Security-Policy must permit the tunnel origin in `script-src`, `connect-src`, and `img-src`.",
    manifest: None,
    fields: &[
        Field {
            name: "allowed_origins",
            rule: Rule::IdentifierSet {
                required: true,
                format: IdentifierFormat::SiteOrigin,
                meaning: "canonical lowercase HTTPS site origins permitted to embed and call this widget (for example `https://example.com`)",
            },
        },
        Field {
            name: "listen_port",
            rule: Rule::Port {
                required: true,
                meaning: "guest-local loopback TCP port (`1024..=65535`) bound on `127.0.0.1` for `/chat/<connector-key>=<listen_port>`",
            },
        },
    ],
};

/// Connector kind factory for `kind: website`.
pub struct WebsiteKind {
    home: Home,
    hub: Arc<WebsiteChatHub>,
    verification: Option<Arc<dyn VisitorVerification>>,
    clock: Clock,
    keepalive_interval: Duration,
}

impl WebsiteKind {
    pub fn new(
        home: Home,
        hub: Arc<WebsiteChatHub>,
        verification: Option<Arc<dyn VisitorVerification>>,
        clock: Clock,
    ) -> Self {
        Self {
            home,
            hub,
            verification,
            clock,
            keepalive_interval: SSE_KEEPALIVE_INTERVAL,
        }
    }

    /// Build a `WebsiteKind` matching [`crate::BuildKind`]. Requires an
    /// explicit `home` (never re-derives `INSTRUKT_HOME`).
    pub fn build(ctx: KindBuildContext<'_>) -> Result<Box<dyn Kind>, ConnectorError> {
        let home = ctx.home.ok_or_else(|| {
            ConnectorError::new("website connector requires an explicit instrukt home")
        })?;
        let hub = ctx
            .website_hub
            .unwrap_or_else(|| Arc::new(WebsiteChatHub::default()));
        Ok(Box::new(Self::new(
            home.clone(),
            hub,
            ctx.visitor_verification,
            ctx.clock,
        )))
    }
}

#[async_trait]
impl Kind for WebsiteKind {
    fn declaration(&self) -> &'static Declaration {
        &WEBSITE_DECLARATION
    }

    fn open(
        &self,
        company: &str,
        connector: &str,
        declared: &Declared,
        _secrets: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let company_slug = ProjectSlug::parse(company).map_err(|err| {
            ConnectorError::new(format!("invalid company slug `{company}`: {err}"))
        })?;
        let raw_origins = declared.set("allowed_origins").ok_or_else(|| {
            ConnectorError::new(format!(
                "website connector `{connector}` declares no `allowed_origins`"
            ))
        })?;
        if raw_origins.is_empty() {
            return Err(ConnectorError::new(format!(
                "website connector `{connector}` requires at least one allowed origin"
            )));
        }
        let mut allowed_origins = BTreeSet::new();
        for origin in raw_origins {
            if !IdentifierFormat::SiteOrigin.is_valid(origin) {
                return Err(ConnectorError::new(format!(
                    "website connector `{connector}` declares invalid allowed origin `{origin}`"
                )));
            }
            allowed_origins.insert(origin.clone());
        }
        let port_raw = declared.count("listen_port").ok_or_else(|| {
            ConnectorError::new(format!(
                "website connector `{connector}` declares no `listen_port`"
            ))
        })?;
        let listen_port = u16::try_from(port_raw)
            .ok()
            .filter(|port| *port >= 1024)
            .ok_or_else(|| {
                ConnectorError::new(format!(
                    "website connector `{connector}` listen_port `{port_raw}` must be in 1024..=65535"
                ))
            })?;

        let connector_origin = Configuration::load_global(&self.home)
            .ok()
            .and_then(|cfg| cfg.ingress_url().ok().flatten())
            .and_then(|url| canonical_https_origin(&url));

        // Do NOT bind the TCP port here: CLI processes open connectors too.
        // Binding happens strictly inside `Connector::listen`.
        Ok(Box::new(WebsiteConnector {
            home: self.home.clone(),
            company: company_slug,
            connector: connector.to_owned(),
            allowed_origins,
            connector_origin,
            listen_port,
            hub: Arc::clone(&self.hub),
            verification: self.verification.clone(),
            clock: Arc::clone(&self.clock),
            keepalive_interval: self.keepalive_interval,
        }))
    }
}

/// One company's website chat connector instance.
pub struct WebsiteConnector {
    home: Home,
    company: ProjectSlug,
    connector: String,
    allowed_origins: BTreeSet<String>,
    connector_origin: Option<String>,
    listen_port: u16,
    hub: Arc<WebsiteChatHub>,
    verification: Option<Arc<dyn VisitorVerification>>,
    clock: Clock,
    keepalive_interval: Duration,
}

impl WebsiteConnector {
    /// Derived `<prefix>=<port>` tunnel route string for operator status.
    pub fn tunnel_route(&self) -> String {
        derived_tunnel_route(&self.connector, self.listen_port)
    }

    fn render_policy(&self) -> RenderPolicy {
        RenderPolicy::new(
            self.allowed_origins.iter().cloned(),
            self.connector_origin.as_deref(),
        )
    }
}

#[async_trait]
impl Connector for WebsiteConnector {
    fn limits(&self) -> Limits {
        Limits {
            message_chars: WEBSITE_MESSAGE_LIMIT,
            working_refresh: None,
        }
    }

    async fn listen(
        &self,
        inbox: Arc<dyn Inbox>,
        shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        let listener = bind_loopback(self.listen_port).await.map_err(|err| {
            ConnectorError::new(format!(
                "website connector `{}` could not bind 127.0.0.1:{}: {err}",
                self.connector, self.listen_port
            ))
        })?;
        inbox.connected();
        self.hub
            .ensure_activity_bridge(self.home.clone(), shutdown.clone());
        let render_policy = self.render_policy();
        let (widget_js, widget_etag) = HttpState::render_widget_bundle(&render_policy);
        let state = Arc::new(HttpState {
            home: self.home.clone(),
            company: self.company.clone(),
            connector: self.connector.clone(),
            prefix: derived_path_prefix(&self.connector),
            allowed_origins: self.allowed_origins.clone(),
            render_policy,
            hub: Arc::clone(&self.hub),
            verification: self.verification.clone(),
            inbox,
            clock: Arc::clone(&self.clock),
            keepalive_interval: self.keepalive_interval,
            widget_js,
            widget_etag,
        });
        serve(listener, state, shutdown).await;
        Ok(())
    }

    /// Fail-closed stranger admission under `conversations`: website visitors
    /// are never company workspace members, so the core refuses them with a
    /// fixed notice via `turn_away` and spends zero unjailed agent tokens
    /// until `help-desk-flow` owns stranger procedure routing.
    async fn admit(&self, _sender: &str) -> Admission {
        Admission::NotOwn
    }

    async fn capture(
        &self,
        conversation: &str,
        message: &str,
        text: &str,
        _context: RequestContext<'_>,
        selector: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError> {
        let before_seq = message
            .strip_prefix("m:")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(i64::MAX);
        let home = self.home.clone();
        let conv = conversation.to_owned();
        let earlier_rows = tokio::task::spawn_blocking(move || {
            _store::earlier_messages_before(&home, &conv, before_seq, CAPTURE_CONTEXT_LIMIT)
        })
        .await
        .map_err(|err| ConnectorError::new(format!("capture worker failed: {err}")))?
        .map_err(|err| ConnectorError::new(err.to_string()))?;

        let candidates: Vec<EarlierCandidate> = earlier_rows
            .into_iter()
            .map(|row| {
                let own = row.author == ChatAuthor::Agent;
                EarlierCandidate {
                    message: Earlier {
                        id: Some(format!("m:{}", row.seq)),
                        speaker: if own {
                            "assistant".to_owned()
                        } else {
                            "visitor".to_owned()
                        },
                        email: None,
                        own,
                        at: Some(row.created_at),
                        text: row.body,
                        answer_to: None,
                    },
                    origin: OriginEvidence::Absent,
                    addressed: !own,
                    scope: ContextScope::Conversation,
                }
            })
            .collect();

        let selected_newest_first =
            select_from_candidates(selector, CAPTURE_CONTEXT_LIMIT, candidates);
        Ok(CapturedSource {
            display: Some(ConversationDisplay::Direct(format!(
                "website:{conversation}"
            ))),
            fallback_label: Some("Website chat".to_owned()),
            text: text.to_owned(),
            selected_newest_first,
            attachments: None,
        })
    }

    async fn answer(
        &self,
        conversation: &str,
        part: &str,
        _origin: Option<&PostOrigin>,
        _context: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        let home = self.home.clone();
        let company = self.company.clone();
        let connector = self.connector.clone();
        let conv = conversation.to_owned();
        let body = part.to_owned();
        let now = (self.clock)();
        let stored = tokio::task::spawn_blocking(move || {
            let msg = _store::append_reply_and_event(
                &home,
                &company,
                &connector,
                &conv,
                ChatAuthor::Agent,
                &body,
                now,
            )?;
            instrukt_runner::transport::announce(&home, now);
            Ok::<_, WebsiteStoreError>(msg)
        })
        .await
        .map_err(|err| AnswerError::new(format!("website answer worker failed: {err}")))?
        .map_err(|err| AnswerError::new(err.to_string()))?;
        Ok(AnswerReceipt {
            message_id: Some(format!("m:{}", stored.seq)),
            posted_at: Some(stored.created_at),
        })
    }

    async fn turn_away(
        &self,
        conversation: &str,
        text: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        self.append_notice(conversation, text).await
    }

    async fn unavailable_notice(
        &self,
        conversation: &str,
        _member: &str,
        text: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        self.append_notice(conversation, text).await
    }

    fn place(&self, conversation: &str, message: &str) -> Place {
        Place(conversation.to_owned(), message.to_owned())
    }

    async fn status(
        &self,
        place: &Place,
        text: Option<&str>,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        let now = (self.clock)().to_string();
        let activity = match text {
            Some(_) => WidgetActivity::Working {
                turn_id: place.1.clone(),
                timestamp: now,
            },
            None => WidgetActivity::Idle {
                turn_id: place.1.clone(),
                timestamp: now,
            },
        };
        self.hub.publish_activity(&place.0, activity);
        Ok(())
    }
}

impl WebsiteConnector {
    async fn append_notice(&self, conversation: &str, text: &str) -> Result<(), ConnectorError> {
        let home = self.home.clone();
        let company = self.company.clone();
        let connector = self.connector.clone();
        let conv = conversation.to_owned();
        let body = text.to_owned();
        let now = (self.clock)();
        tokio::task::spawn_blocking(move || {
            let _ = _store::append_reply_and_event(
                &home,
                &company,
                &connector,
                &conv,
                ChatAuthor::Notice,
                &body,
                now,
            )?;
            instrukt_runner::transport::announce(&home, now);
            Ok::<_, WebsiteStoreError>(())
        })
        .await
        .map_err(|err| ConnectorError::new(format!("website notice worker failed: {err}")))?
        .map_err(|err| ConnectorError::new(err.to_string()))?;
        Ok(())
    }
}

/// Helper for tests or runtime wiring that want a system clock.
pub fn system_clock() -> Clock {
    Arc::new(Timestamp::now)
}
