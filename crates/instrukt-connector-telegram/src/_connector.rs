//! `TelegramKind` and `TelegramConnector` implementing `instrukt-connector`.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, Attachment, AttachmentFetchError, CallMode,
    CapturedSource, Connector, ConnectorError, ContextSelector, ConversationDisplay, Declaration,
    Declared, FetchedAttachment, Inbox, Incoming, Kind, Limits, PermissionCheck, Place, PostOrigin,
    RequestContext, SecretResolver,
};
use instrukt_outside::{CallMeter, Gate};
use jiff::Timestamp;
use tokio::sync::watch;

use crate::_api::{POLL_TIMEOUT_SECS, TelegramApi, TgMessage, TgUpdate, TgUser};
use crate::_declaration::{TELEGRAM_DECLARATION, TELEGRAM_MESSAGE_LIMIT};
use crate::_files::{extract_attachments, fetch_attachment};
use crate::_format::render_telegram_html;
use crate::_outside::{
    LOG_TARGET, TelegramEndpoint, TelegramError, scrub_secret, validate_bot_token,
};

/// Fallback conversation label when no sender display name is cached in memory.
const FALLBACK_CONVERSATION_LABEL: &str = "Telegram chat";

/// How often the status worker refreshes `sendChatAction("typing")`. Telegram's
/// typing indicator expires after ~5 seconds.
const TYPING_REFRESH_INTERVAL: Duration = Duration::from_secs(4);

/// Maximum number of per-chat display names retained in memory per process so
/// repeated public visitor chats never cause unbounded growth.
const MAX_CACHED_DISPLAY_NAMES: usize = 2_048;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BotOffsetKey {
    company: String,
    connector: String,
    token_fingerprint: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct DisplayKey {
    company: String,
    connector: String,
    conversation: String,
}

#[derive(Default)]
struct SharedRuntimeState {
    offsets: Mutex<HashMap<BotOffsetKey, i64>>,
    display_names: Mutex<HashMap<DisplayKey, String>>,
}

impl SharedRuntimeState {
    fn get_offset(&self, key: &BotOffsetKey) -> Option<i64> {
        self.offsets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .copied()
    }

    fn set_offset(&self, key: BotOffsetKey, next_offset: i64) {
        self.offsets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, next_offset);
    }

    fn record_display(&self, key: DisplayKey, display: String) {
        let mut guard = self
            .display_names
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.len() >= MAX_CACHED_DISPLAY_NAMES && !guard.contains_key(&key) {
            guard.clear();
        }
        guard.insert(key, display);
    }

    fn lookup_display(&self, key: &DisplayKey) -> Option<String> {
        self.display_names
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
    }
}

fn token_fingerprint(bot_token: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    bot_token.hash(&mut hasher);
    hasher.finish()
}

/// Process-scoped Telegram connector kind built once per process.
pub struct TelegramKind {
    endpoint: TelegramEndpoint,
    shared: Arc<SharedRuntimeState>,
}

impl TelegramKind {
    /// Construct from a prepared [`TelegramEndpoint`].
    pub fn new(endpoint: TelegramEndpoint) -> Self {
        Self {
            endpoint,
            shared: Arc::new(SharedRuntimeState::default()),
        }
    }

    /// Build a `TelegramKind` matching `instrukt_company::BuildKind`.
    pub fn build(
        lookup: &dyn Fn(&str) -> Option<String>,
        gate: Gate,
        meter: CallMeter,
        caller: &str,
        mode: CallMode,
    ) -> Result<Box<dyn Kind>, ConnectorError> {
        let endpoint = TelegramEndpoint::from_lookup_metered(lookup, gate, meter, caller, mode)
            .map_err(ConnectorError::from)?;
        Ok(Box::new(Self::new(endpoint)))
    }
}

#[async_trait]
impl Kind for TelegramKind {
    fn declaration(&self) -> &'static Declaration {
        &TELEGRAM_DECLARATION
    }

    fn open(
        &self,
        company: &str,
        connector: &str,
        declared: &Declared,
        secrets: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let token_ref = declared.text("bot_token").ok_or_else(|| {
            ConnectorError::new("Telegram connector is missing required `bot_token` secret")
        })?;
        let raw_token = secrets.resolve(token_ref)?;
        let bot_token = validate_bot_token(&raw_token)?.to_owned();
        let api = TelegramApi::new(
            company.to_owned(),
            connector.to_owned(),
            self.endpoint.clone(),
            bot_token,
        )?;
        Ok(Box::new(TelegramConnector {
            api,
            shared: Arc::clone(&self.shared),
        }))
    }
}

/// One company's named Telegram bot connector.
pub struct TelegramConnector {
    api: TelegramApi,
    shared: Arc<SharedRuntimeState>,
}

impl TelegramConnector {
    /// Open directly for tests with an explicit token and endpoint.
    pub fn open_direct(
        company: impl Into<String>,
        connector: impl Into<String>,
        endpoint: TelegramEndpoint,
        bot_token: impl Into<String>,
    ) -> Result<Self, ConnectorError> {
        let raw_token = bot_token.into();
        let validated = validate_bot_token(&raw_token)?.to_owned();
        let api = TelegramApi::new(company.into(), connector.into(), endpoint, validated)?;
        Ok(Self {
            api,
            shared: Arc::new(SharedRuntimeState::default()),
        })
    }

    fn offset_key(&self) -> BotOffsetKey {
        BotOffsetKey {
            company: self.api.company.clone(),
            connector: self.api.connector.clone(),
            token_fingerprint: token_fingerprint(&self.api.bot_token),
        }
    }

    fn display_key(&self, conversation: &str) -> DisplayKey {
        DisplayKey {
            company: self.api.company.clone(),
            connector: self.api.connector.clone(),
            conversation: conversation.to_owned(),
        }
    }

    fn process_batch(
        &self,
        updates: Vec<TgUpdate>,
        inbox: &dyn Inbox,
        next_offset: &mut Option<i64>,
    ) -> Result<(), ConnectorError> {
        let offset_key = self.offset_key();
        for update in updates {
            let candidate_next = update.update_id.saturating_add(1);
            if let Some(incoming) = self.translate_update(&update) {
                let display = incoming.sender_display.clone();
                let conversation = incoming.conversation.clone();
                if let Err(err) = inbox.retain_pending(incoming) {
                    let safe_cause = scrub_secret(&err.to_string(), &self.api.bot_token);
                    inbox.unretained(&safe_cause);
                    return Err(err);
                }
                if let Some(label) = display {
                    self.shared
                        .record_display(self.display_key(&conversation), label);
                }
            }
            *next_offset = Some(candidate_next);
            self.shared.set_offset(offset_key.clone(), candidate_next);
        }
        Ok(())
    }

    fn translate_update(&self, update: &TgUpdate) -> Option<Incoming> {
        let message = update.message.as_ref()?;
        translate_private_message(&self.api.connector, message, self.api.endpoint.gate.now())
    }
}

fn format_sender_display(user: &TgUser) -> String {
    let first = user.first_name.trim();
    let last = user.last_name.as_deref().map(str::trim).unwrap_or("");
    let full_name = match (first.is_empty(), last.is_empty()) {
        (false, false) => format!("{first} {last}"),
        (false, true) => first.to_owned(),
        (true, false) => last.to_owned(),
        (true, true) => String::new(),
    };
    let username = user
        .username
        .as_deref()
        .map(str::trim)
        .map(|u| u.trim_start_matches('@'))
        .filter(|u| !u.is_empty());

    match (full_name.is_empty(), username) {
        (false, Some(handle)) => format!("{full_name} (@{handle})"),
        (false, None) => full_name,
        (true, Some(handle)) => format!("@{handle}"),
        (true, None) => user.id.to_string(),
    }
}

fn translate_private_message(
    connector: &str,
    message: &TgMessage,
    fallback_now: Timestamp,
) -> Option<Incoming> {
    if message.chat.chat_type != "private" {
        return None;
    }
    let sender = message.from.as_ref()?;
    if sender.is_bot {
        return None;
    }

    let attachments = extract_attachments(message);
    let text = message
        .text
        .as_deref()
        .or(message.caption.as_deref())
        .map(str::trim)
        .unwrap_or("");

    if text.is_empty() && attachments.is_empty() {
        return None;
    }

    let written_at = Timestamp::from_second(message.date).unwrap_or(fallback_now);
    let sender_display = format_sender_display(sender);

    Some(Incoming {
        connector: connector.to_owned(),
        conversation: message.chat.id.to_string(),
        message: message.message_id.to_string(),
        sender: sender.id.to_string(),
        sender_display: Some(sender_display),
        written_at,
        text: text.to_owned(),
        is_direct: true,
        thread: None,
        attachments,
        registration: None,
        reply_reference: None,
    })
}

fn validate_chat_id(conversation: &str) -> Result<&str, ConnectorError> {
    let trimmed = conversation.trim();
    if trimmed.is_empty() || trimmed.parse::<i64>().is_err() {
        return Err(ConnectorError::new(
            "Telegram conversation must be a numeric chat ID",
        ));
    }
    Ok(trimmed)
}

#[async_trait]
impl Connector for TelegramConnector {
    async fn check_permissions(&self) -> Result<PermissionCheck, ConnectorError> {
        let me = self.api.get_me().await.map_err(ConnectorError::from)?;
        tracing::debug!(
            target: LOG_TARGET,
            event = "telegram_bot_verified",
            company = %self.api.company,
            connector = %self.api.connector,
            bot_id = me.id,
            bot_username = me.username.as_deref().unwrap_or(""),
            "verified Telegram bot identity"
        );
        Ok(PermissionCheck::Ready)
    }

    async fn fetch_attachment(
        &self,
        _conversation: &str,
        _message: &str,
        attachment: &Attachment,
        max_bytes: usize,
        _context: RequestContext<'_>,
    ) -> Result<FetchedAttachment, AttachmentFetchError> {
        fetch_attachment(&self.api, attachment, max_bytes).await
    }

    fn limits(&self) -> Limits {
        Limits {
            message_chars: TELEGRAM_MESSAGE_LIMIT,
            working_refresh: Some(TYPING_REFRESH_INTERVAL),
        }
    }

    async fn listen(
        &self,
        inbox: Arc<dyn Inbox>,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        if *shutdown.borrow() {
            return Ok(());
        }

        let mut next_offset = self.shared.get_offset(&self.offset_key());

        // Initial non-blocking probe proves the token and detects 409 Conflict
        // or unreachable endpoints before reporting connected.
        let initial = tokio::select! {
            biased;
            _ = shutdown.wait_for(|requested| *requested) => {
                return Ok(());
            }
            res = self.api.get_updates(next_offset, 0) => res.map_err(ConnectorError::from)?,
        };

        inbox.connected();
        self.process_batch(initial, inbox.as_ref(), &mut next_offset)?;

        while !*shutdown.borrow() {
            let updates = tokio::select! {
                biased;
                _ = shutdown.wait_for(|requested| *requested) => {
                    return Ok(());
                }
                res = self.api.get_updates(next_offset, POLL_TIMEOUT_SECS) => {
                    res.map_err(ConnectorError::from)?
                }
            };
            self.process_batch(updates, inbox.as_ref(), &mut next_offset)?;
        }

        Ok(())
    }

    async fn admit(&self, _sender: &str) -> Admission {
        Admission::NotOwn
    }

    async fn capture(
        &self,
        conversation: &str,
        _message: &str,
        text: &str,
        _context: RequestContext<'_>,
        selector: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError> {
        selector.set_limit(0);
        let display = self
            .shared
            .lookup_display(&self.display_key(conversation))
            .map(ConversationDisplay::Direct);
        Ok(CapturedSource {
            display,
            fallback_label: Some(FALLBACK_CONVERSATION_LABEL.to_owned()),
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
        _context: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        let chat_id = validate_chat_id(conversation).map_err(|e| AnswerError::new(e.cause))?;
        let html = render_telegram_html(part);
        let sent = match self.api.send_message(chat_id, &html, Some("HTML")).await {
            Ok(msg) => msg,
            Err(TelegramError::MarkupRejected { .. }) => self
                .api
                .send_message(chat_id, part, None)
                .await
                .map_err(|err| map_answer_error(err, &self.api.bot_token))?,
            Err(err) => return Err(map_answer_error(err, &self.api.bot_token)),
        };

        Ok(AnswerReceipt {
            message_id: Some(sent.message_id.to_string()),
            posted_at: Timestamp::from_second(sent.date).ok(),
        })
    }

    async fn turn_away(
        &self,
        conversation: &str,
        text: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        let chat_id = validate_chat_id(conversation)?;
        self.api
            .send_message(chat_id, text, None)
            .await
            .map(|_| ())
            .map_err(ConnectorError::from)
    }

    async fn unavailable_notice(
        &self,
        conversation: &str,
        _member: &str,
        text: &str,
        _context: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        let chat_id = validate_chat_id(conversation)?;
        self.api
            .send_message(chat_id, text, None)
            .await
            .map(|_| ())
            .map_err(ConnectorError::from)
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
        if text.is_none() {
            return Ok(());
        }
        let chat_id = validate_chat_id(&place.0)?;
        self.api
            .send_chat_action(chat_id, "typing")
            .await
            .map(|_| ())
            .map_err(ConnectorError::from)
    }
}

fn map_answer_error(error: TelegramError, bot_token: &str) -> AnswerError {
    match error {
        TelegramError::ChannelClosed { cause, .. } => {
            AnswerError::channel_closed(scrub_secret(&cause, bot_token))
        }
        other => AnswerError::new(scrub_secret(&ConnectorError::from(other).cause, bot_token)),
    }
}
