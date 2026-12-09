//! Internal speech-to-text port and direct OpenAI-compatible multipart HTTP
//! adapter (`project/instrukt/adr/0006-direct-openai-compatible-audio-transcription-client`).
use std::fmt;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use instrukt_core::config::LlmEndpointConfig;
use instrukt_outside::http::{
    BodyReadError, ClientConfig, Judgment, build_client, judge_reqwest_error, judge_response,
    read_bounded_body, redact_url, send_metered,
};
use instrukt_outside::{
    Attempted, CallKey, CallMeter, ChargeRule, Gate, Key, Settings, Tried, Wait,
};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;

use super::LOG_TARGET;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BODY_BYTES: usize = 1024 * 1024;
/// Maximum pre-existing `Gate` backoff absorbed before making the single HTTP
/// attempt for this delivery (avoids wasting a JetStream redelivery on a brief
/// host backoff set by an earlier delivery or another conversation).
const BRIEF_GATE_WAIT: Duration = Duration::from_secs(2);

/// Bounded in-memory audio payload for one transcription request.
/// `Debug` prints only the byte length so audio bytes never enter logs.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct AudioInput {
    pub bytes: Vec<u8>,
    pub filename: String,
    pub media_type: String,
}

impl fmt::Debug for AudioInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioInput")
            .field("bytes_len", &self.bytes.len())
            .field("filename", &self.filename)
            .field("media_type", &self.media_type)
            .finish()
    }
}

/// Classified outcome when speech-to-text does not return a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TranscribeError {
    /// Terminal failure: the turn still starts with the untranscribable notice.
    CannotTranscribe { detail: &'static str },
    /// Transient failure judged by `Gate`: rides JetStream's bounded redelivery.
    Unavailable { cause: String, wait: Option<Wait> },
}

/// Company-owned internal speech-to-text port.
#[async_trait]
pub(super) trait Transcriber: Send + Sync {
    async fn transcribe(
        &self,
        endpoint: &LlmEndpointConfig,
        audio: AudioInput,
    ) -> Result<String, TranscribeError>;
}

/// Direct `POST {url}/audio/transcriptions` multipart client judged by the
/// host-constructed `instrukt-outside::Gate` and counted by `CallMeter`.
pub(super) struct OpenAiTranscriber {
    gate: Gate,
    meter: CallMeter,
}

impl OpenAiTranscriber {
    pub(super) fn new(gate: Gate, meter: CallMeter) -> Self {
        Self { gate, meter }
    }
}

#[derive(Deserialize)]
struct TranscriptionResponse {
    #[serde(default)]
    text: Option<String>,
}

enum AttemptFailure {
    CannotTranscribe(&'static str),
    Transport(String),
    Status(u16),
}

#[async_trait]
impl Transcriber for OpenAiTranscriber {
    async fn transcribe(
        &self,
        endpoint: &LlmEndpointConfig,
        audio: AudioInput,
    ) -> Result<String, TranscribeError> {
        let started = Instant::now();
        let request_url = transcriptions_url(&endpoint.url);
        let safe_url = redact_url(&request_url);
        let client = build_client(&ClientConfig {
            connect_timeout: CONNECT_TIMEOUT,
            request_timeout: endpoint.timeout,
            follow_redirects: false,
            ..ClientConfig::default()
        })
        .map_err(|_| TranscribeError::CannotTranscribe {
            detail: "failed to build transcription HTTP client",
        })?;

        let key = Key::new("transcription", [host_port(&endpoint.url)]).item(&endpoint.model);
        let settings = Settings::default();
        let file_name = safe_filename(&audio.filename, &audio.media_type);
        let mime_type = clean_mime(&audio.media_type);
        let mut payload = Some((audio.bytes, file_name));

        let send_once = |bytes: Vec<u8>, file_name: String| async {
            let part = Part::bytes(bytes).file_name(file_name);
            let part = match part.mime_str(&mime_type) {
                Ok(typed) => typed,
                Err(_) => {
                    return Tried::Defect(AttemptFailure::CannotTranscribe(
                        "invalid audio MIME type",
                    ));
                }
            };
            // `mlx-audio` defaults `response_format` to `ndjson`, so send
            // `response_format=json` explicitly for OpenAI-compatible
            // `{"text": "..."}` responses across local and cloud servers.
            let form = Form::new()
                .part("file", part)
                .text("model", endpoint.model.clone())
                .text("response_format", "json");
            let mut request = client.post(request_url.as_str()).multipart(form);
            if let Some(secret) = endpoint.api_key.as_ref() {
                request = request.bearer_auth(secret.expose());
            }
            let call_key = CallKey::new(
                "llm",
                redact_url(endpoint.url.as_str())
                    .trim_end_matches('/')
                    .to_owned(),
                "company.transcription",
            );
            let response =
                match send_metered(request, &self.meter, &call_key, ChargeRule::AllCharged).await {
                    Ok(response) => response,
                    Err(error) => {
                        let scrubbed = error.without_url();
                        return match judge_reqwest_error(&scrubbed, &settings) {
                            Judgment::Unavailable(unavailable) => Tried::Unavailable(
                                unavailable,
                                AttemptFailure::Transport(scrubbed.to_string()),
                            ),
                            Judgment::Defect | Judgment::Success => Tried::Defect(
                                AttemptFailure::CannotTranscribe("transcription transport error"),
                            ),
                        };
                    }
                };
            // Judge `(status, headers, received_at)` BEFORE reading any body.
            let received_at = self.gate.now();
            let status = response.status().as_u16();
            if status == 200 {
                let body = match read_bounded_body(response, MAX_RESPONSE_BODY_BYTES).await {
                    Ok(body) => body,
                    Err(BodyReadError::TooLarge { .. }) => {
                        return Tried::Defect(AttemptFailure::CannotTranscribe(
                            "transcription response exceeded maximum size",
                        ));
                    }
                    Err(BodyReadError::Transport(error)) => {
                        return match judge_reqwest_error(&error, &settings) {
                            Judgment::Unavailable(unavailable) => Tried::Unavailable(
                                unavailable,
                                AttemptFailure::Transport(error.to_string()),
                            ),
                            Judgment::Defect | Judgment::Success => {
                                Tried::Defect(AttemptFailure::CannotTranscribe(
                                    "unreadable transcription response",
                                ))
                            }
                        };
                    }
                };
                return match parse_transcript(&body) {
                    Ok(text) => Tried::Done(text),
                    Err(detail) => Tried::Defect(AttemptFailure::CannotTranscribe(detail)),
                };
            }
            match judge_response(status, response.headers(), received_at, None, &settings) {
                Judgment::Unavailable(unavailable) => {
                    Tried::Unavailable(unavailable, AttemptFailure::Status(status))
                }
                Judgment::Defect | Judgment::Success => Tried::Defect(
                    AttemptFailure::CannotTranscribe("transcription endpoint rejected request"),
                ),
            }
        };

        let mut attempted = self
            .gate
            .attempt_async(&key, &settings, || async {
                let Some((bytes, file_name)) = payload.take() else {
                    return Tried::Defect(AttemptFailure::CannotTranscribe(
                        "missing transcription payload",
                    ));
                };
                send_once(bytes, file_name).await
            })
            .await;

        if let Attempted::Wait {
            ref wait,
            error: None,
        } = attempted
            && payload.is_some()
            && wait.until().saturating_duration_since(Instant::now()) <= BRIEF_GATE_WAIT
        {
            tokio::time::sleep_until(wait.until().into()).await;
            attempted = self
                .gate
                .attempt_async(&key, &settings, || async {
                    let Some((bytes, file_name)) = payload.take() else {
                        return Tried::Defect(AttemptFailure::CannotTranscribe(
                            "missing transcription payload",
                        ));
                    };
                    send_once(bytes, file_name).await
                })
                .await;
        }

        let duration_ms = started.elapsed().as_millis() as u64;
        match attempted {
            Attempted::Done(transcript) => {
                tracing::debug!(
                    target: LOG_TARGET,
                    event = "voice_transcription_completed",
                    endpoint = %safe_url,
                    model = %endpoint.model,
                    duration_ms,
                );
                Ok(transcript)
            }
            Attempted::Defect(AttemptFailure::CannotTranscribe(detail)) => {
                tracing::warn!(
                    target: LOG_TARGET,
                    event = "voice_transcription_untranscribable",
                    endpoint = %safe_url,
                    model = %endpoint.model,
                    reason = detail,
                    duration_ms,
                );
                Err(TranscribeError::CannotTranscribe { detail })
            }
            Attempted::Defect(_) => Err(TranscribeError::CannotTranscribe {
                detail: "transcription failed",
            }),
            Attempted::Wait { wait, error } => {
                let (kind, cause) = match error {
                    Some(AttemptFailure::Status(status)) => (
                        "http_status",
                        format!("transcription endpoint {safe_url}: HTTP {status}"),
                    ),
                    Some(AttemptFailure::Transport(msg)) => (
                        "transport",
                        format!("transcription endpoint {safe_url}: {msg}"),
                    ),
                    _ => (
                        "cooldown",
                        format!("transcription endpoint {safe_url} is temporarily unavailable"),
                    ),
                };
                tracing::warn!(
                    target: LOG_TARGET,
                    event = "voice_transcription_unavailable",
                    endpoint = %safe_url,
                    model = %endpoint.model,
                    kind,
                    duration_ms,
                );
                Err(TranscribeError::Unavailable {
                    cause,
                    wait: Some(wait),
                })
            }
        }
    }
}

fn transcriptions_url(base: &url::Url) -> String {
    format!(
        "{}/audio/transcriptions",
        base.as_str().trim_end_matches('/')
    )
}

fn host_port(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or("");
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    }
}

fn clean_mime(raw: &str) -> String {
    let base = raw.split(';').next().unwrap_or(raw).trim();
    if base.is_empty() {
        "audio/mp4".to_owned()
    } else {
        base.to_owned()
    }
}

fn safe_filename(raw: &str, media_type: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | '"' | '\0' | '\r' | '\n'))
        .collect();
    let trimmed = cleaned.trim();
    let base = if trimmed.is_empty() { "voice" } else { trimmed };
    let has_ext = base.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())
    });
    if has_ext {
        return base.to_owned();
    }
    let mime = media_type
        .split(';')
        .next()
        .unwrap_or(media_type)
        .trim()
        .to_ascii_lowercase();
    let ext = match mime.as_str() {
        "audio/webm" => "webm",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/ogg" | "audio/opus" => "ogg",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/flac" | "audio/x-flac" => "flac",
        _ => "m4a",
    };
    format!("{base}.{ext}")
}

fn parse_transcript(bytes: &[u8]) -> Result<String, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "transcription response is not UTF-8")?;
    let parsed: TranscriptionResponse =
        serde_json::from_str(text).map_err(|_| "transcription response is not valid JSON")?;
    let Some(transcript) = parsed.text.map(|t| t.trim().to_owned()) else {
        return Err("transcription response omitted text");
    };
    if transcript.is_empty() {
        return Err("transcription response was empty");
    }
    Ok(transcript)
}

#[cfg(test)]
mod tests {
    use super::{AudioInput, clean_mime, parse_transcript, safe_filename, transcriptions_url};

    #[test]
    fn transcription_helpers_normalize_url_filename_mime_and_parse_json() {
        let base = url::Url::parse("http://127.0.0.1:8000/v1/").unwrap();
        assert_eq!(
            transcriptions_url(&base).as_str(),
            "http://127.0.0.1:8000/v1/audio/transcriptions"
        );
        assert_eq!(safe_filename("voice", "audio/webm"), "voice.webm");
        assert_eq!(safe_filename("clip.m4a", "audio/mp4"), "clip.m4a");
        assert_eq!(clean_mime("audio/ogg; codecs=opus"), "audio/ogg");

        let parsed = parse_transcript(br#"{"text":"  Ship on Friday. ","duration":1.2}"#).unwrap();
        insta::assert_snapshot!("parsed-transcript", parsed);
        assert!(parse_transcript(br#"{"text":"   "}"#).is_err());
        assert!(parse_transcript(br#"{"duration":1.2}"#).is_err());
        assert!(parse_transcript(b"not-json").is_err());
    }

    #[test]
    fn audio_input_debug_redacts_raw_bytes() {
        let audio = AudioInput {
            bytes: b"RAW-AUDIO-SECRET-PAYLOAD".to_vec(),
            filename: "voice.webm".into(),
            media_type: "audio/webm".into(),
        };
        let rendered = format!("{audio:?}");
        assert!(!rendered.is_empty());
        assert!(!rendered.contains("RAW-AUDIO-SECRET-PAYLOAD"));
    }
}
