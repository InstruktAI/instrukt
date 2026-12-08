//! The Slack SDK sessions and the admission request that needs response headers,
//! natively async on the shared Tokio runtime with every call judged by `Gate`.
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::connect::HttpConnector;
use instrukt_connector::{AnswerReceipt, DirectMessageReceipt, PermissionCheck};
use instrukt_outside::http::{ClientConfig, build_client, send_metered};
use instrukt_outside::{Attempted, CallKey, ChargeRule, Settings, Tried};
use serde::Deserialize;
use serde_json::Value;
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
    Me, STATUS_TIMEOUT, SlackApi, SlackEndpoint, SlackError, WEB_API_TIMEOUT, split_conversation,
    ts_time,
};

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
        Self::new_with_connect_timeout(
            company,
            connector,
            endpoint,
            app_token,
            bot_token,
            CONNECT_TIMEOUT,
        )
    }

    fn new_with_connect_timeout(
        company: &str,
        connector: &str,
        endpoint: &SlackEndpoint,
        app_token: String,
        bot_token: String,
        connect_timeout: Duration,
    ) -> Result<Self, SlackError> {
        instrukt_outside::http::ensure_crypto_provider();
        let mut http = HttpConnector::new();
        http.enforce_http(false);
        let tls_builder = HttpsConnectorBuilder::new()
            .with_native_roots()
            .map_err(|error| api_error("client setup", error))?;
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
            timeout: connect_timeout,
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
        self.sdk_call_with_timeout(app, method, timeout, call).await
    }

    async fn sdk_call_with_timeout<T: Send>(
        &self,
        app: bool,
        method: &str,
        timeout: Duration,
        call: impl Future<Output = ClientResult<T>> + Send,
    ) -> Result<T, SlackError> {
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

    /// Post Slack-rendered Markdown to a channel thread or direct conversation.
    pub async fn answer(
        &self,
        conversation: &str,
        markdown: &str,
    ) -> Result<AnswerReceipt, SlackError> {
        let (channel, thread) = split_conversation(conversation);
        let content = SlackMessageContent::new().with_markdown_text(markdown.into());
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
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use instrukt_outside::{CallMeter, Gate, Report};
    use jiff::Timestamp;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn test_api(url: String, connect_timeout: Duration) -> (SlackApi, CallMeter) {
        let gate = Gate::new(
            Arc::new(Timestamp::now),
            Arc::new(Instant::now),
            Report::log(),
        );
        let meter = CallMeter::new();
        let endpoint = SlackEndpoint::from_lookup_metered(
            &|key| (key == crate::API_URL_SETTING).then(|| url.clone()),
            gate,
            meter.clone(),
            "connector.slack",
        )
        .unwrap();
        let api = SlackApi::new_with_connect_timeout(
            "acme",
            "slack",
            &endpoint,
            "xapp-test".into(),
            "xoxb-test".into(),
            connect_timeout,
        )
        .unwrap();
        (api, meter)
    }

    #[tokio::test]
    async fn slack_connect_refusal_records_zero_calls() {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = probe.local_addr().unwrap().port();
        drop(probe);

        let (api, meter) = test_api(format!("http://127.0.0.1:{closed_port}"), CONNECT_TIMEOUT);
        assert!(api.identity().await.is_err());
        let snapshot = meter.drain();
        assert!(
            snapshot.counts.is_empty(),
            "connect refusal must record 0 calls, got: {:?}",
            snapshot.counts
        );
    }

    #[tokio::test]
    async fn slack_connect_timeout_records_zero_calls() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        // Accept TCP and hold open without replying to TLS ClientHello so the
        // connect phase stalls past `connect_timeout` before any HTTP bytes leave.
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            let _ = done_rx.await;
        });

        let (api, meter) = test_api(format!("https://{addr}"), Duration::from_millis(60));
        assert!(api.identity().await.is_err());
        let _ = done_tx.send(());
        server.await.unwrap();
        let snapshot = meter.drain();
        assert!(
            snapshot.counts.is_empty(),
            "connect timeout must record 0 calls, got: {:?}",
            snapshot.counts
        );
    }

    #[tokio::test]
    async fn slack_post_send_eof_records_one_call() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            drop(stream);
        });

        let (api, meter) = test_api(format!("http://{addr}"), CONNECT_TIMEOUT);
        assert!(api.identity().await.is_err());
        server.await.unwrap();
        let snapshot = meter.drain();
        let total: u64 = snapshot
            .counts
            .iter()
            .filter(|b| b.charged)
            .map(|b| b.count)
            .sum();
        assert_eq!(
            total, 1,
            "post-send EOF must record 1 charged call, got: {:?}",
            snapshot.counts
        );
    }

    #[tokio::test]
    async fn slack_wire_response_records_one_call() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"ok":true,"user_id":"U1","team_id":"T1"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });

        let (api, meter) = test_api(format!("http://{addr}"), CONNECT_TIMEOUT);
        let me = api.identity().await.unwrap();
        server.await.unwrap();
        assert_eq!(me.user, "U1");
        let snapshot = meter.drain();
        let total: u64 = snapshot
            .counts
            .iter()
            .filter(|b| b.charged)
            .map(|b| b.count)
            .sum();
        assert_eq!(
            total, 1,
            "wire response must record 1 charged call, got: {:?}",
            snapshot.counts
        );
    }

    #[tokio::test]
    async fn slack_outer_read_timeout_records_one_call() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        // Accept TCP and read the request bytes, then hold the connection open
        // past the outer SDK timeout so `Err(Elapsed)` fires after connect.
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            let _ = done_rx.await;
        });

        let (api, meter) = test_api(format!("http://{addr}"), Duration::from_secs(2));
        let session = api.app_session();
        let outcome = api
            .sdk_call_with_timeout(
                true,
                "apps.connections.open",
                Duration::from_millis(80),
                session.apps_connections_open(&SlackApiAppsConnectionOpenRequest::new()),
            )
            .await;
        let _ = done_tx.send(());
        server.await.unwrap();
        assert!(outcome.is_err());
        let snapshot = meter.drain();
        let total: u64 = snapshot
            .counts
            .iter()
            .filter(|b| b.charged)
            .map(|b| b.count)
            .sum();
        assert_eq!(
            total, 1,
            "outer read timeout after connect must record 1 charged call, got: {:?}",
            snapshot.counts
        );
    }

    #[tokio::test]
    async fn slack_api_error_response_records_one_call() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"ok":false,"error":"invalid_auth"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });

        let (api, meter) = test_api(format!("http://{addr}"), CONNECT_TIMEOUT);
        assert!(api.identity().await.is_err());
        server.await.unwrap();
        let snapshot = meter.drain();
        let total: u64 = snapshot
            .counts
            .iter()
            .filter(|b| b.charged)
            .map(|b| b.count)
            .sum();
        assert_eq!(
            total, 1,
            "Slack ok:false API error must record 1 charged call, got: {:?}",
            snapshot.counts
        );
    }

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
}
