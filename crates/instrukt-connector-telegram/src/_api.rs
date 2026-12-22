//! Metered, single-attempt Telegram Bot API HTTP client and wire types.

use std::time::Duration;

use http::HeaderMap;
use instrukt_connector::{CallMode, ConnectorError};
use instrukt_outside::http::{
    BodyReadError, read_bounded_body, send_metered, shared_single_send_no_redirect_client,
};
use instrukt_outside::{Attempted, ChargeRule, Settings, Tried};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::_outside::{
    TelegramEndpoint, TelegramError, call_key, classify_api_failure, classify_reqwest_error,
    method_key,
};

/// Default request timeout for standard Telegram Bot API calls (`getMe`,
/// `sendMessage`, `sendChatAction`, `getFile`).
pub(crate) const API_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Long-poll server wait sent to Telegram `getUpdates` (in seconds).
pub(crate) const POLL_TIMEOUT_SECS: u64 = 25;

/// HTTP deadline for long-polling `getUpdates`: strictly greater than
/// `POLL_TIMEOUT_SECS` so Telegram's idle poll returns normally rather than
/// tripping a client timeout.
pub(crate) const POLL_REQUEST_TIMEOUT: Duration = Duration::from_secs(40);

/// Maximum JSON response body size accepted from Telegram Bot API endpoints
/// (4 MiB — well above normal `getUpdates` batches while bounding memory).
const MAX_API_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum download timeout for bounded attachment fetches.
pub(crate) const FILE_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

/// Standard Telegram Bot API response envelope.
#[derive(Debug, Deserialize)]
pub(crate) struct TelegramEnvelope<T> {
    pub ok: bool,
    pub result: Option<T>,
    pub description: Option<String>,
    pub error_code: Option<u16>,
    pub parameters: Option<ResponseParameters>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ResponseParameters {
    pub retry_after: Option<u64>,
}

/// Telegram `User` object (subset used by the connector).
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TgUser {
    pub id: i64,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub first_name: String,
    pub last_name: Option<String>,
    pub username: Option<String>,
}

/// Telegram `Chat` object (subset used by the connector).
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TgChat {
    pub id: i64,
    #[serde(rename = "type")]
    pub chat_type: String,
}

/// Telegram `Voice` object.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TgVoice {
    pub file_id: String,
    pub file_unique_id: String,
    pub mime_type: Option<String>,
    pub file_size: Option<u64>,
}

/// Telegram `Audio` object.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TgAudio {
    pub file_id: String,
    pub file_unique_id: String,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    pub file_size: Option<u64>,
}

/// Telegram `Document` object.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TgDocument {
    pub file_id: String,
    pub file_unique_id: String,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    pub file_size: Option<u64>,
}

/// Telegram `PhotoSize` object.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TgPhotoSize {
    pub file_id: String,
    pub file_unique_id: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    pub file_size: Option<u64>,
}

/// Telegram `Message` object (subset used for private-chat intake and send
/// receipts).
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TgMessage {
    pub message_id: i64,
    pub date: i64,
    pub chat: TgChat,
    pub from: Option<TgUser>,
    pub text: Option<String>,
    pub caption: Option<String>,
    pub voice: Option<TgVoice>,
    pub audio: Option<TgAudio>,
    pub document: Option<TgDocument>,
    pub photo: Option<Vec<TgPhotoSize>>,
}

/// Telegram `Update` object. Only `message` is processed; all other update
/// kinds are intentionally ignored while advancing the transport offset.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TgUpdate {
    pub update_id: i64,
    pub message: Option<TgMessage>,
}

/// Telegram `File` metadata returned by `getFile`.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TgFile {
    pub file_size: Option<u64>,
    pub file_path: Option<String>,
}

#[derive(Serialize)]
struct GetUpdatesPayload<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    offset: Option<i64>,
    timeout: u64,
    allowed_updates: &'a [&'a str],
}

#[derive(Serialize)]
struct SendMessagePayload<'a> {
    chat_id: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    parse_mode: Option<&'a str>,
}

#[derive(Serialize)]
struct SendChatActionPayload<'a> {
    chat_id: &'a str,
    action: &'a str,
}

#[derive(Serialize)]
struct GetFilePayload<'a> {
    file_id: &'a str,
}

/// Metered, single-attempt Telegram Bot API client for one company's named
/// connector.
#[derive(Clone)]
pub(crate) struct TelegramApi {
    pub(crate) company: String,
    pub(crate) connector: String,
    pub(crate) endpoint: TelegramEndpoint,
    pub(crate) bot_token: String,
    pub(crate) client: reqwest::Client,
}

impl TelegramApi {
    pub(crate) fn new(
        company: String,
        connector: String,
        endpoint: TelegramEndpoint,
        bot_token: String,
    ) -> Result<Self, ConnectorError> {
        let client = shared_single_send_no_redirect_client()
            .map_err(|err| ConnectorError::new(format!("cannot initialize HTTP client: {err}")))?;
        Ok(Self {
            company,
            connector,
            endpoint,
            bot_token,
            client,
        })
    }

    pub(crate) fn call_key(&self) -> instrukt_outside::CallKey {
        call_key(&self.endpoint.caller, &self.company, &self.connector)
    }

    /// Execute one Telegram Bot API JSON POST method, metered through
    /// `CallMeter` and gated through `Gate` (in `CallMode::LongLived`).
    async fn call_json<P, R>(
        &self,
        method: &str,
        payload: Option<&P>,
        timeout: Duration,
    ) -> Result<R, TelegramError>
    where
        P: Serialize + Sync,
        R: DeserializeOwned,
    {
        let url = self.endpoint.method_url(&self.bot_token, method)?;
        match self.endpoint.mode {
            CallMode::OneShot => match self.execute_json_once(method, &url, payload, timeout).await
            {
                Tried::Done(value) => Ok(value),
                Tried::Unavailable(_, err) | Tried::Defect(err) => Err(err),
            },
            CallMode::LongLived => {
                let key = method_key(&self.company, &self.connector, method);
                let settings = Settings::default();
                let attempted = self
                    .endpoint
                    .gate
                    .attempt_async(&key, &settings, || {
                        self.execute_json_once(method, &url, payload, timeout)
                    })
                    .await;
                match attempted {
                    Attempted::Done(value) => Ok(value),
                    Attempted::Defect(err) => Err(err),
                    Attempted::Wait { wait, error } => Err(TelegramError::Unavailable {
                        method: method.to_owned(),
                        cause: error.map(|err| match err {
                            TelegramError::Api { cause, .. }
                            | TelegramError::ChannelClosed { cause, .. }
                            | TelegramError::MarkupRejected { cause, .. } => cause,
                            other => other.to_string(),
                        }),
                        wait,
                    }),
                }
            }
        }
    }

    async fn execute_json_once<P, R>(
        &self,
        method: &str,
        url: &url::Url,
        payload: Option<&P>,
        timeout: Duration,
    ) -> Tried<R, TelegramError>
    where
        P: Serialize + Sync,
        R: DeserializeOwned,
    {
        let mut request = self.client.post(url.clone()).timeout(timeout);
        if let Some(body) = payload {
            request = request.json(body);
        }
        let response = match send_metered(
            request,
            &self.endpoint.meter,
            &self.call_key(),
            ChargeRule::AllCharged,
        )
        .await
        {
            Ok(resp) => resp,
            Err(err) => return classify_reqwest_error(method, err),
        };

        let status = response.status().as_u16();
        let headers: HeaderMap = response.headers().clone();
        let received_at = self.endpoint.gate.now();

        let bytes = match read_bounded_body(response, MAX_API_RESPONSE_BYTES).await {
            Ok(bytes) => bytes,
            Err(BodyReadError::TooLarge { .. }) => {
                return Tried::Defect(TelegramError::Api {
                    method: method.to_owned(),
                    cause: "response exceeded maximum size".to_owned(),
                });
            }
            Err(BodyReadError::Transport(err)) => return classify_reqwest_error(method, err),
        };

        let parsed: Option<TelegramEnvelope<R>> = serde_json::from_slice(&bytes).ok();
        if status >= 400 {
            let description = parsed.as_ref().and_then(|e| e.description.as_deref());
            let retry_after = parsed
                .as_ref()
                .and_then(|e| e.parameters.as_ref())
                .and_then(|p| p.retry_after);
            return classify_api_failure(
                method,
                status,
                &headers,
                received_at,
                description,
                retry_after,
            );
        }

        let Some(envelope) = parsed else {
            return Tried::Defect(TelegramError::Api {
                method: method.to_owned(),
                cause: "invalid JSON response".to_owned(),
            });
        };

        if !envelope.ok {
            let effective_status = envelope.error_code.unwrap_or(status);
            let retry_after = envelope.parameters.as_ref().and_then(|p| p.retry_after);
            return classify_api_failure(
                method,
                effective_status,
                &headers,
                received_at,
                envelope.description.as_deref(),
                retry_after,
            );
        }

        match envelope.result {
            Some(result) => Tried::Done(result),
            None => Tried::Defect(TelegramError::Api {
                method: method.to_owned(),
                cause: "missing result in Telegram response".to_owned(),
            }),
        }
    }

    pub(crate) async fn get_me(&self) -> Result<TgUser, TelegramError> {
        self.call_json::<(), TgUser>("getMe", None, API_REQUEST_TIMEOUT)
            .await
    }

    pub(crate) async fn get_updates(
        &self,
        offset: Option<i64>,
        timeout_secs: u64,
    ) -> Result<Vec<TgUpdate>, TelegramError> {
        let payload = GetUpdatesPayload {
            offset,
            timeout: timeout_secs,
            allowed_updates: &["message"],
        };
        let http_timeout = if timeout_secs == 0 {
            API_REQUEST_TIMEOUT
        } else {
            POLL_REQUEST_TIMEOUT
        };
        self.call_json("getUpdates", Some(&payload), http_timeout)
            .await
    }

    pub(crate) async fn send_message(
        &self,
        chat_id: &str,
        text: &str,
        parse_mode: Option<&str>,
    ) -> Result<TgMessage, TelegramError> {
        let payload = SendMessagePayload {
            chat_id,
            text,
            parse_mode,
        };
        self.call_json("sendMessage", Some(&payload), API_REQUEST_TIMEOUT)
            .await
    }

    pub(crate) async fn send_chat_action(
        &self,
        chat_id: &str,
        action: &str,
    ) -> Result<bool, TelegramError> {
        let payload = SendChatActionPayload { chat_id, action };
        self.call_json("sendChatAction", Some(&payload), API_REQUEST_TIMEOUT)
            .await
    }

    pub(crate) async fn get_file_raw(
        &self,
        file_id: &str,
    ) -> Result<Result<TgFile, GetFileRejected>, TelegramError> {
        let url = self.endpoint.method_url(&self.bot_token, "getFile")?;
        let payload = GetFilePayload { file_id };
        match self.endpoint.mode {
            CallMode::OneShot => match self.execute_get_file_once(&url, &payload).await {
                Tried::Done(outcome) => Ok(outcome),
                Tried::Unavailable(_, err) | Tried::Defect(err) => Err(err),
            },
            CallMode::LongLived => {
                let key = method_key(&self.company, &self.connector, "getFile");
                let settings = Settings::default();
                let attempted = self
                    .endpoint
                    .gate
                    .attempt_async(&key, &settings, || {
                        self.execute_get_file_once(&url, &payload)
                    })
                    .await;
                match attempted {
                    Attempted::Done(outcome) => Ok(outcome),
                    Attempted::Defect(err) => Err(err),
                    Attempted::Wait { wait, error } => Err(TelegramError::Unavailable {
                        method: "getFile".to_owned(),
                        cause: error.map(|err| err.to_string()),
                        wait,
                    }),
                }
            }
        }
    }

    async fn execute_get_file_once(
        &self,
        url: &url::Url,
        payload: &GetFilePayload<'_>,
    ) -> Tried<Result<TgFile, GetFileRejected>, TelegramError> {
        let request = self
            .client
            .post(url.clone())
            .timeout(API_REQUEST_TIMEOUT)
            .json(payload);
        let response = match send_metered(
            request,
            &self.endpoint.meter,
            &self.call_key(),
            ChargeRule::AllCharged,
        )
        .await
        {
            Ok(resp) => resp,
            Err(err) => return classify_reqwest_error("getFile", err),
        };
        let status = response.status().as_u16();
        let headers: HeaderMap = response.headers().clone();
        let received_at = self.endpoint.gate.now();

        let bytes = match read_bounded_body(response, MAX_API_RESPONSE_BYTES).await {
            Ok(bytes) => bytes,
            Err(BodyReadError::TooLarge { .. }) => {
                return Tried::Defect(TelegramError::Api {
                    method: "getFile".to_owned(),
                    cause: "response exceeded maximum size".to_owned(),
                });
            }
            Err(BodyReadError::Transport(err)) => return classify_reqwest_error("getFile", err),
        };

        let parsed: Option<TelegramEnvelope<TgFile>> = serde_json::from_slice(&bytes).ok();
        let description = parsed.as_ref().and_then(|e| e.description.as_deref());
        let retry_after = parsed
            .as_ref()
            .and_then(|e| e.parameters.as_ref())
            .and_then(|p| p.retry_after);

        if status == 400 {
            if crate::_outside::is_file_too_big(description) {
                return Tried::Done(Err(GetFileRejected::TooLarge));
            }
            return Tried::Done(Err(GetFileRejected::NotPermitted));
        }
        if status == 403 || status == 404 {
            return Tried::Done(Err(GetFileRejected::NotPermitted));
        }
        if status >= 400 {
            return classify_api_failure(
                "getFile",
                status,
                &headers,
                received_at,
                description,
                retry_after,
            );
        }

        let Some(envelope) = parsed else {
            return Tried::Defect(TelegramError::Api {
                method: "getFile".to_owned(),
                cause: "invalid JSON response".to_owned(),
            });
        };
        if !envelope.ok {
            let code = envelope.error_code.unwrap_or(status);
            if code == 400 && crate::_outside::is_file_too_big(envelope.description.as_deref()) {
                return Tried::Done(Err(GetFileRejected::TooLarge));
            }
            if matches!(code, 400 | 403 | 404) {
                return Tried::Done(Err(GetFileRejected::NotPermitted));
            }
            return classify_api_failure(
                "getFile",
                code,
                &headers,
                received_at,
                envelope.description.as_deref(),
                retry_after,
            );
        }
        match envelope.result {
            Some(file) => Tried::Done(Ok(file)),
            None => Tried::Done(Err(GetFileRejected::NotPermitted)),
        }
    }
}

/// Non-transient file-lookup refusals from Telegram `getFile`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GetFileRejected {
    TooLarge,
    NotPermitted,
}
