//! The Slack SDK sessions and the admission request that needs response headers,
//! natively async on the shared Tokio runtime with every call judged by `Gate`.
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::connect::HttpConnector;
use instrukt_connector::{
    AnswerReceipt, DirectMessageReceipt, PermissionCheck, PostOrigin, VoiceTranscript,
};
use instrukt_outside::http::{ClientConfig, build_client, platform_tls_config, send_metered};
use instrukt_outside::{Attempted, CallKey, ChargeRule, Settings, Tried};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use slack_morphism::blocks::{
    SlackRichTextBlock, SlackRichTextElement, SlackRichTextQuote, SlackRichTextSection,
    SlackRichTextText,
};
use slack_morphism::hyper_tokio::SlackClientHyperConnector;
use slack_morphism::prelude::{
    SlackApiAppsConnectionOpenRequest, SlackApiAssistantThreadsSetStatusRequest,
    SlackApiChatPostMessageRequest, SlackApiUsersInfoRequest,
};
use slack_morphism::{
    ClientResult, SlackApiToken, SlackChannelId, SlackClient, SlackClientSession,
    SlackMessageContent, SlackMessageMetadata, SlackTs,
};

use crate::_outside::{
    ScopeCheckError, admission_answer, admission_transport, sdk_answer, token_key,
};
use crate::{
    Me, SESSION_POST_ANSWER_KEY, SESSION_POST_DIGEST_KEY, SESSION_POST_METADATA_EVENT,
    SESSION_POST_NONCE_KEY, SESSION_POST_VERSION_KEY, STATUS_TIMEOUT, SlackApi, SlackEndpoint,
    SlackError, VOICE_TRANSCRIPT_METADATA_EVENT, WEB_API_TIMEOUT, split_conversation, ts_time,
};

/// Conservative per-message character budget for Slack `rich_text` voice
/// transcript echo posts (Slack's recommended `text` fallback / rich-text
/// payload bound, distinct from `markdown_text`'s 12,000-character limit).
pub(crate) const SLACK_TRANSCRIPT_LIMIT: usize = 4_000;

/// Maximum per-request HTTP timeout for downloading a private Slack file.
const FILE_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
/// Upper bound on DNS + TCP + TLS connect for Slack Web API calls, kept
/// strictly below [`STATUS_TIMEOUT`] and [`WEB_API_TIMEOUT`] so connect stalls
/// fail as `hyper_util::client::legacy::Error::is_connect()` and record zero calls.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(crate) struct ConnectTimeoutConnector<C> {
    inner: C,
    timeout: Duration,
}

impl<C> tower_service::Service<http::Uri> for ConnectTimeoutConnector<C>
where
    C: tower_service::Service<http::Uri> + Clone + Send + 'static,
    C::Response: Send,
    C::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    C::Future: Send + 'static,
{
    type Response = C::Response;
    type Error = Box<dyn std::error::Error + Send + Sync>;
    type Future =
        std::pin::Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, req: http::Uri) -> Self::Future {
        let fut = self.inner.call(req);
        let timeout = self.timeout;
        Box::pin(async move {
            match tokio::time::timeout(timeout, fut).await {
                Ok(Ok(stream)) => Ok(stream),
                Ok(Err(err)) => Err(err.into()),
                Err(_) => Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "Slack connect timed out",
                ))
                    as Box<dyn std::error::Error + Send + Sync>),
            }
        })
    }
}

type SlackConnector =
    SlackClientHyperConnector<ConnectTimeoutConnector<HttpsConnector<HttpConnector>>>;
pub(crate) type Client = SlackClient<SlackConnector>;
type Session<'a> = SlackClientSession<'a, SlackConnector>;

#[derive(Deserialize)]
struct Identity {
    user_id: String,
    team_id: String,
    bot_id: Option<String>,
}

#[derive(Deserialize)]
struct Posted {
    channel: Option<String>,
    ts: Option<String>,
}

impl SlackApi {
    pub(crate) fn new(
        company: &str,
        connector: &str,
        endpoint: &SlackEndpoint,
        app_token: String,
        bot_token: String,
    ) -> Result<Self, SlackError> {
        instrukt_outside::http::ensure_crypto_provider();
        let mut http = HttpConnector::new();
        http.enforce_http(false);
        let tls_config = platform_tls_config().map_err(|error| api_error("client setup", error))?;
        let tls_builder = HttpsConnectorBuilder::new().with_tls_config(tls_config.clone());
        let tls = if endpoint.local {
            tls_builder
                .https_or_http()
                .enable_http1()
                .enable_http2()
                .wrap_connector(http)
        } else {
            tls_builder
                .https_only()
                .enable_http1()
                .enable_http2()
                .wrap_connector(http)
        };
        let sdk_connector = SlackClientHyperConnector::with_connector(ConnectTimeoutConnector {
            inner: tls,
            timeout: CONNECT_TIMEOUT,
        })
        .with_slack_api_url(&endpoint.api);
        let admission_client = build_client(&ClientConfig {
            request_timeout: WEB_API_TIMEOUT,
            follow_redirects: false,
            ..ClientConfig::default()
        })
        .map_err(|error| api_error("admission client setup", error))?;
        let download_client = build_client(&ClientConfig {
            request_timeout: FILE_DOWNLOAD_TIMEOUT,
            follow_redirects: false,
            ..ClientConfig::default()
        })
        .map_err(|error| api_error("download client setup", error))?;

        Ok(Self {
            company: company.to_owned(),
            connector: connector.to_owned(),
            endpoint: endpoint.clone(),
            app_token: SlackApiToken::new(app_token.into()),
            bot_token: SlackApiToken::new(bot_token.into()),
            client: Arc::new(SlackClient::new(sdk_connector)),
            socket_tls: Arc::new(tls_config),
            admission_client,
            download_client,
        })
    }

    fn bot_session(&self) -> Session<'_> {
        self.client.open_session(&self.bot_token)
    }

    fn app_session(&self) -> Session<'_> {
        self.client.open_session(&self.app_token)
    }

    async fn bot_call<T: Send>(
        &self,
        method: &str,
        call: impl Future<Output = ClientResult<T>> + Send,
    ) -> Result<T, SlackError> {
        self.sdk_call(false, method, call).await
    }

    async fn app_call<T: Send>(
        &self,
        method: &str,
        call: impl Future<Output = ClientResult<T>> + Send,
    ) -> Result<T, SlackError> {
        self.sdk_call(true, method, call).await
    }

    pub(crate) fn call_key(&self) -> CallKey {
        CallKey::new(
            "slack",
            format!("{}/{}", self.company, self.connector),
            self.endpoint.caller.as_str(),
        )
    }

    async fn sdk_call<T: Send>(
        &self,
        app: bool,
        method: &str,
        call: impl Future<Output = ClientResult<T>> + Send,
    ) -> Result<T, SlackError> {
        let timeout = if method == "assistant.threads.setStatus" {
            STATUS_TIMEOUT
        } else {
            WEB_API_TIMEOUT
        };
        self.attempt(app, method, async {
            let result = tokio::time::timeout(timeout, call).await;
            if slack_outcome_reached_wire(&result) {
                self.endpoint.meter.record_call(
                    &self.call_key(),
                    "",
                    true,
                    self.endpoint.meter.now(),
                );
            }
            sdk_answer(method, result, self.endpoint.gate.now())
        })
        .await
    }

    async fn attempt<T: Send>(
        &self,
        app: bool,
        method: &str,
        call: impl Future<Output = Tried<T, SlackError>> + Send,
    ) -> Result<T, SlackError> {
        let gate = &self.endpoint.gate;
        let key = token_key(&self.company, &self.connector, app).item(method);
        match gate
            .attempt_async(&key, &Settings::default(), || call)
            .await
        {
            Attempted::Done(value) => Ok(value),
            Attempted::Defect(error) => Err(error),
            Attempted::Wait { wait, error } => Err(SlackError::Unavailable {
                method: method.into(),
                cause: error.map(|error| match error {
                    SlackError::Api { cause, .. } => cause,
                    other => other.to_string(),
                }),
                wait,
            }),
        }
    }

    /// Ask Slack for one single-use Socket Mode WebSocket URL under the app
    /// token, judged by the outside gate and verified against `admits_socket`.
    pub(crate) async fn connection_url(&self) -> Result<String, SlackError> {
        const METHOD: &str = "apps.connections.open";
        let opened = self
            .app_call(
                METHOD,
                self.app_session()
                    .apps_connections_open(&SlackApiAppsConnectionOpenRequest::new()),
            )
            .await?;
        let url = opened.url.0.to_string();
        if !self.endpoint.admits_socket(&url) {
            return Err(SlackError::Socket);
        }
        Ok(url)
    }

    pub(crate) async fn check_scopes(
        &self,
        required: &[String],
    ) -> Result<PermissionCheck, SlackError> {
        const METHOD: &str = "auth.test";
        // Isolate scope-check waits from `identity()`'s `auth.test` key so a
        // standing missing `files:read` wait never blocks bot-identity lookups
        // during `listen`, `admit`, or `read_back`. Token-wide `Extent::Scope`
        // failures (`invalid_auth`, `503`) remain shared on the bot token.
        let gate = &self.endpoint.gate;
        let key = token_key(&self.company, &self.connector, false).item("scope_check");
        let attempted = gate
            .attempt_async(&key, &Settings::default(), || async {
                let request = self
                    .admission_client
                    .post(format!("{}/{METHOD}", self.endpoint.api))
                    .bearer_auth(&self.bot_token.token_value.0);
                let response = send_metered(
                    request,
                    &self.endpoint.meter,
                    &self.call_key(),
                    ChargeRule::AllCharged,
                )
                .await;
                let received_at = self.endpoint.gate.now();
                let response = match response {
                    Ok(response) => response,
                    Err(error) => return admission_transport(None, received_at, &error),
                };
                let status = response.status().as_u16();
                let headers = response.headers().clone();
                match response.text().await {
                    Ok(body) => admission_answer(status, &headers, received_at, &body, required),
                    Err(error) => {
                        admission_transport(Some((status, &headers)), received_at, &error)
                    }
                }
            })
            .await;
        match attempted {
            Attempted::Done(()) => Ok(PermissionCheck::Ready),
            Attempted::Wait {
                wait,
                error: Some(ScopeCheckError::Degraded(finding)),
            } => Ok(PermissionCheck::Degraded {
                finding,
                wait: Some(wait),
            }),
            Attempted::Wait { wait, error } => Err(SlackError::Unavailable {
                method: METHOD.into(),
                cause: error.map(|err| match err {
                    ScopeCheckError::Failed(SlackError::Api { cause, .. }) => cause,
                    ScopeCheckError::Failed(other) => other.to_string(),
                    ScopeCheckError::Degraded(finding) => finding,
                }),
                wait,
            }),
            Attempted::Defect(ScopeCheckError::Failed(error)) => Err(error),
            Attempted::Defect(ScopeCheckError::Degraded(finding)) => {
                Ok(PermissionCheck::Degraded {
                    finding,
                    wait: None,
                })
            }
        }
    }

    pub(crate) async fn identity(&self) -> Result<Me, SlackError> {
        const METHOD: &str = "auth.test";
        // Identity needs only the installation IDs, which also work when
        // Slack omits the workspace's display information.
        let session = self.bot_session();
        let identity: Identity = self
            .bot_call(
                METHOD,
                session
                    .http_session_api
                    .http_get(METHOD, &[] as &[(&str, Option<&str>); 0], None),
            )
            .await?;
        if identity.user_id.is_empty() || identity.team_id.is_empty() {
            return Err(api_error(METHOD, "missing installation IDs"));
        }
        Ok(Me {
            user: identity.user_id,
            team: identity.team_id,
            bot: identity.bot_id,
        })
    }

    pub(crate) async fn user(&self, user: &str) -> Result<Value, SlackError> {
        let result = self
            .bot_call(
                "users.info",
                self.bot_session()
                    .users_info(&SlackApiUsersInfoRequest::new(user.into())),
            )
            .await?;
        serde_json::to_value(result.user).map_err(|error| api_error("users.info", error))
    }

    /// Keep the full conversation response for unmodelled Slack fields,
    /// including DM partners and message subtypes published after this SDK.
    pub(crate) async fn read(
        &self,
        method: &str,
        args: &[(&str, &str)],
    ) -> Result<Value, SlackError> {
        let params: Vec<_> = args
            .iter()
            .map(|&(name, value)| (name, Some(value)))
            .collect();
        self.bot_call(
            method,
            self.bot_session()
                .http_session_api
                .http_get(method, &params, None),
        )
        .await
    }

    pub(crate) async fn status(
        &self,
        channel: &str,
        thread: &str,
        status: &str,
    ) -> Result<(), SlackError> {
        let request = SlackApiAssistantThreadsSetStatusRequest::new(
            channel.into(),
            status.into(),
            thread.into(),
        );
        self.bot_call(
            "assistant.threads.setStatus",
            self.bot_session().assistant_threads_set_status(&request),
        )
        .await
        .map(drop)
    }

    /// Send a JSON POST request to a Slack Web API method under the bot token,
    /// judged by the outside gate and counted on the call meter.
    pub(crate) async fn post_json<Req: Serialize + Send + Sync, Resp: DeserializeOwned + Send>(
        &self,
        method: &str,
        request: &Req,
    ) -> Result<Resp, SlackError> {
        self.bot_call(
            method,
            self.bot_session()
                .http_session_api
                .http_post(method, request, None),
        )
        .await
    }

    async fn post_content(
        &self,
        channel: SlackChannelId,
        thread: Option<SlackTs>,
        content: SlackMessageContent,
    ) -> Result<Posted, SlackError> {
        const METHOD: &str = "chat.postMessage";
        let request = SlackApiChatPostMessageRequest::new(channel, content).opt_thread_ts(thread);
        // A successful post need not include enough evidence for a receipt.
        self.bot_call(
            METHOD,
            self.bot_session()
                .http_session_api
                .http_post(METHOD, &request, None),
        )
        .await
    }

    /// Post Slack-rendered Markdown to a channel thread or direct conversation,
    /// optionally carrying opaque per-piece session authorship metadata.
    pub async fn answer(
        &self,
        conversation: &str,
        markdown: &str,
        origin: Option<&PostOrigin>,
    ) -> Result<AnswerReceipt, SlackError> {
        let (channel, thread) = split_conversation(conversation);
        let mut content = SlackMessageContent::new().with_markdown_text(markdown.into());
        if let Some(origin) = origin {
            let mut payload = std::collections::HashMap::with_capacity(4);
            payload.insert(
                SESSION_POST_VERSION_KEY.to_owned(),
                origin.version.to_string(),
            );
            payload.insert(SESSION_POST_NONCE_KEY.to_owned(), origin.nonce.clone());
            payload.insert(SESSION_POST_DIGEST_KEY.to_owned(), origin.digest.clone());
            if let Some(session) = &origin.answer_to {
                payload.insert(SESSION_POST_ANSWER_KEY.to_owned(), session.clone());
            }
            let metadata = SlackMessageMetadata::new(SESSION_POST_METADATA_EVENT.into())
                .with_event_payload(payload);
            content = content.with_metadata(metadata);
        }
        let post = self
            .post_content(channel.into(), thread.map(Into::into), content)
            .await?;
        Ok(AnswerReceipt {
            posted_at: post.ts.as_deref().and_then(ts_time),
            message_id: post.ts,
        })
    }

    /// Post plain text to a channel thread or direct conversation.
    pub async fn post(&self, conversation: &str, text: &str) -> Result<(), SlackError> {
        let (channel, thread) = split_conversation(conversation);
        let content = SlackMessageContent::new().with_text(text.into());
        self.post_content(channel.into(), thread.map(Into::into), content)
            .await
            .map(drop)
    }

    /// Post directly to a Slack user ID and mark the DM private so it is
    /// excluded from context reads. Escapes Slack `mrkdwn` angle directives
    /// so caller-supplied plain text cannot inject pings or spoofed links.
    pub async fn post_private_dm(
        &self,
        recipient: &str,
        text: &str,
    ) -> Result<DirectMessageReceipt, SlackError> {
        let metadata = SlackMessageMetadata::new("instrukt_private".into())
            .with_event_payload(Default::default());
        let content = SlackMessageContent::new()
            .with_text(escape_dm_mrkdwn(text))
            .with_metadata(metadata);
        let post = self.post_content(recipient.into(), None, content).await?;
        Ok(DirectMessageReceipt {
            channel: post.channel,
            message_id: post.ts,
        })
    }

    /// Post verbatim voice transcript(s) as Slack Block Kit `rich_text` block(s)
    /// with unaltered bold speaker attribution (`<name>` bold, ` said:` normal)
    /// and native `rich_text_quote` elements, automatic parsing/linking disabled,
    /// and `instrukt_voice_transcript` metadata for context exclusion.
    pub async fn post_voice_transcript(
        &self,
        conversation: &str,
        transcript: VoiceTranscript<'_>,
    ) -> Result<(), SlackError> {
        let pieces = pack_slack_transcript_pieces(
            transcript.speaker,
            transcript.transcripts,
            SLACK_TRANSCRIPT_LIMIT,
        );
        if pieces.is_empty() {
            return Ok(());
        }
        let (channel, thread) = split_conversation(conversation);
        for clips in pieces {
            let request =
                build_voice_transcript_request(channel, thread, transcript.speaker, &clips);
            let _: Posted = self.post_json("chat.postMessage", &request).await?;
        }
        Ok(())
    }
}

fn escape_slack_fallback(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn escaped_char_len(text: &str) -> usize {
    text.chars()
        .map(|ch| match ch {
            '&' => 5,
            '<' | '>' => 4,
            _ => 1,
        })
        .sum()
}

fn format_slack_fallback(speaker: Option<&str>, clips: &[String]) -> String {
    let mut out = String::new();
    if let Some(name) = speaker {
        out.push_str(&escape_slack_fallback(name));
        out.push_str(" said:\n");
    }
    for (idx, clip) in clips.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push('\u{201C}');
        out.push_str(&escape_slack_fallback(clip));
        out.push('\u{201D}');
    }
    out
}

/// Split a single clip into pieces whose Slack-escaped fallback length fits
/// within `max_escaped_chars` (at least one Unicode scalar value per chunk),
/// preferring a newline past the midpoint when splitting.
fn split_slack_clip(clip: &str, max_escaped_chars: usize) -> Vec<String> {
    let budget = max_escaped_chars.max(1);
    let mut parts = Vec::new();
    let mut rest = clip;
    while !rest.is_empty() {
        if escaped_char_len(rest) <= budget {
            parts.push(rest.to_owned());
            break;
        }
        let mut used = 0usize;
        let mut end = 0usize;
        let mut after_break = None;
        for (at, ch) in rest.char_indices() {
            let cost = match ch {
                '&' => 5,
                '<' | '>' => 4,
                _ => 1,
            };
            if end > 0 && used + cost > budget {
                break;
            }
            used += cost;
            end = at + ch.len_utf8();
            if ch == '\n' && used >= budget / 2 {
                after_break = Some(end);
            }
        }
        let split_at = after_break.unwrap_or(end);
        parts.push(rest[..split_at].to_owned());
        rest = &rest[split_at..];
    }
    parts
}

/// Pack ordered non-empty transcript clips into Slack message pieces whose
/// fallback text stays within `limit` characters, splitting oversized clips
/// across ordered continuation pieces while preserving attribution.
pub(crate) fn pack_slack_transcript_pieces(
    speaker: Option<&str>,
    transcripts: &[&str],
    limit: usize,
) -> Vec<Vec<String>> {
    let header_chars = speaker.map_or(0, |name| escaped_char_len(name) + " said:\n".len());
    let single_clip_budget = limit.saturating_sub(header_chars + 2).max(1);

    let mut pieces: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut current_chars = header_chars;

    for raw in transcripts {
        if raw.is_empty() {
            continue;
        }
        for chunk in split_slack_clip(raw, single_clip_budget) {
            let chunk_cost = escaped_char_len(&chunk) + 2; // typographic quotes
            let sep = usize::from(!current.is_empty());
            if !current.is_empty() && current_chars + sep + chunk_cost > limit {
                pieces.push(std::mem::take(&mut current));
                current_chars = header_chars;
            }
            let sep = usize::from(!current.is_empty());
            current_chars += sep + chunk_cost;
            current.push(chunk);
        }
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces
}

/// `SlackApiChatPostMessageRequest` bridged with Slack's `mrkdwn` flag, which
/// `slack-morphism` 2.34.0 does not model on the request struct.
#[derive(Serialize)]
pub(crate) struct VoiceTranscriptPostRequest {
    #[serde(flatten)]
    request: SlackApiChatPostMessageRequest,
    mrkdwn: bool,
}

pub(crate) fn build_voice_transcript_request(
    channel: &str,
    thread: Option<&str>,
    speaker: Option<&str>,
    clips: &[String],
) -> VoiceTranscriptPostRequest {
    let mut elements: Vec<SlackRichTextElement> =
        Vec::with_capacity(clips.len() + usize::from(speaker.is_some()));
    if let Some(name) = speaker {
        elements.push(
            SlackRichTextSection::new(vec![
                SlackRichTextText::new(name.to_owned()).bold().into(),
                " said:".into(),
            ])
            .into(),
        );
    }
    for clip in clips {
        elements.push(SlackRichTextQuote::new(vec![clip.clone().into()]).into());
    }
    let metadata = SlackMessageMetadata::new(VOICE_TRANSCRIPT_METADATA_EVENT.into())
        .with_event_payload(Default::default());
    let content = SlackMessageContent::new()
        .with_text(format_slack_fallback(speaker, clips))
        .with_blocks(vec![SlackRichTextBlock::new(elements).into()])
        .with_metadata(metadata);
    let request = SlackApiChatPostMessageRequest::new(channel.into(), content)
        .opt_thread_ts(thread.map(Into::into))
        .with_parse("none".into())
        .with_link_names(false)
        .with_unfurl_links(false)
        .with_unfurl_media(false);
    VoiceTranscriptPostRequest {
        request,
        mrkdwn: false,
    }
}

fn slack_outcome_reached_wire<T>(
    outcome: &Result<ClientResult<T>, tokio::time::error::Elapsed>,
) -> bool {
    use slack_morphism::errors::SlackClientError;
    match outcome {
        Err(_) | Ok(Ok(_)) => true,
        Ok(Err(SlackClientError::HttpProtocolError(err))) => err
            .cause
            .as_deref()
            .is_some_and(|cause| instrukt_outside::http::error_chain_reached_wire(cause)),
        Ok(Err(SlackClientError::SystemError(err))) => err
            .cause
            .as_deref()
            .is_some_and(|cause| instrukt_outside::http::error_chain_reached_wire(cause)),
        Ok(Err(_)) => true,
    }
}

/// Escape Slack `mrkdwn` angle-bracket directives (`<`, `>`) so plain-text
/// private DMs cannot inject mentions (`<@U...>`), broadcasts (`<!channel>`),
/// or spoofed links (`<https://evil.test|spoof>`), while preserving `&` so
/// query-bearing OAuth sign-in and deep-link URLs remain intact.
fn escape_dm_mrkdwn(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn api_error(method: &str, cause: impl std::fmt::Display) -> SlackError {
    SlackError::Api {
        method: method.into(),
        cause: cause.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SLACK_TRANSCRIPT_LIMIT, build_voice_transcript_request, escape_dm_mrkdwn,
        pack_slack_transcript_pieces,
    };

    #[test]
    fn escape_dm_mrkdwn_neutralizes_slack_angle_directives() {
        insta::assert_snapshot!(
            escape_dm_mrkdwn("Check <!channel> and <https://evil.test|spoof>"),
            @"Check &lt;!channel&gt; and &lt;https://evil.test|spoof&gt;"
        );
    }

    #[test]
    fn escape_dm_mrkdwn_preserves_ampersands_in_urls() {
        insta::assert_snapshot!(
            escape_dm_mrkdwn("https://auth.example.test/start?a=1&b=2"),
            @"https://auth.example.test/start?a=1&b=2"
        );
    }

    #[test]
    fn voice_transcript_payload_preserves_unaltered_name_bold_only_and_disables_linking() {
        let request = build_voice_transcript_request(
            "C1",
            Some("1700.000100"),
            Some("Ann*a_B <team> & co"),
            &[
                "First *verbatim* _line_ <!here>".to_owned(),
                "Second clip.".to_owned(),
            ],
        );
        let payload = serde_json::to_value(&request).expect("serialize request");
        assert_eq!(payload["channel"], "C1");
        assert_eq!(payload["thread_ts"], "1700.000100");
        assert_eq!(payload["mrkdwn"], false);
        assert_eq!(payload["parse"], "none");
        assert_eq!(payload["link_names"], false);
        assert_eq!(payload["unfurl_links"], false);
        assert_eq!(payload["unfurl_media"], false);
        assert_eq!(
            payload["metadata"]["event_type"],
            "instrukt_voice_transcript"
        );
        assert_eq!(payload["metadata"]["event_payload"], serde_json::json!({}));
        assert_eq!(
            payload["text"],
            "Ann*a_B &lt;team&gt; &amp; co said:\n\u{201C}First *verbatim* _line_ &lt;!here&gt;\u{201D}\n\u{201C}Second clip.\u{201D}"
        );

        let elements = payload["blocks"][0]["elements"].as_array().unwrap();
        assert_eq!(elements.len(), 3);
        assert_eq!(elements[0]["type"], "rich_text_section");
        assert_eq!(elements[0]["elements"][0]["text"], "Ann*a_B <team> & co");
        assert_eq!(elements[0]["elements"][0]["style"]["bold"], true);
        assert_eq!(elements[0]["elements"][1]["text"], " said:");
        assert!(elements[0]["elements"][1].get("style").is_none());
        assert_eq!(elements[1]["type"], "rich_text_quote");
        assert_eq!(
            elements[1]["elements"][0]["text"],
            "First *verbatim* _line_ <!here>"
        );
        assert_eq!(elements[2]["type"], "rich_text_quote");
        assert_eq!(elements[2]["elements"][0]["text"], "Second clip.");
    }

    #[test]
    fn voice_transcript_payload_without_speaker_omits_header_and_thread_for_dm() {
        let request =
            build_voice_transcript_request("D1", None, None, &["Just the quote.".to_owned()]);
        let payload = serde_json::to_value(&request).expect("serialize request");
        assert_eq!(payload["channel"], "D1");
        assert!(payload.get("thread_ts").is_none());
        let elements = payload["blocks"][0]["elements"].as_array().unwrap();
        assert_eq!(elements.len(), 1);
        assert_eq!(elements[0]["type"], "rich_text_quote");
        assert_eq!(elements[0]["elements"][0]["text"], "Just the quote.");
    }

    #[test]
    fn pack_slack_transcript_pieces_splits_long_clips_under_limit_losslessly() {
        let line = "a & b < c > d\n".repeat(400);
        let pieces = pack_slack_transcript_pieces(Some("Anna"), &[&line], SLACK_TRANSCRIPT_LIMIT);
        assert!(pieces.len() >= 2);
        let joined: String = pieces.iter().flatten().cloned().collect();
        assert_eq!(joined, line);
        for clips in &pieces {
            let request = build_voice_transcript_request("D1", None, Some("Anna"), clips);
            let payload = serde_json::to_value(&request).expect("serialize request");
            let fallback_chars = payload["text"].as_str().unwrap().chars().count();
            assert!(
                fallback_chars <= SLACK_TRANSCRIPT_LIMIT,
                "fallback exceeded limit: {fallback_chars}"
            );
        }
    }
}
