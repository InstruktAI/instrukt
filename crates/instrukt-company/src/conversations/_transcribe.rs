//! Internal speech-to-text port and direct OpenAI-compatible multipart HTTP
//! adapter (`project/instrukt/adr/0006-direct-openai-compatible-audio-transcription-client`).
use std::fmt;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use instrukt_core::config::LlmEndpointConfig;
use instrukt_outside::http::{
    BodyReadError, ClientConfig, Judgment, build_client, judge_reqwest_error, judge_response,
    read_bounded_body, redact_url,
};
use instrukt_outside::{Attempted, Gate, Key, Settings, Tried, Wait};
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
/// host-constructed `instrukt-outside::Gate`.
pub(super) struct OpenAiTranscriber {
    gate: Gate,
}

impl OpenAiTranscriber {
    pub(super) fn new(gate: Gate) -> Self {
        Self { gate }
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
            let response = match request.send().await {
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
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use instrukt_core::config::{LlmEndpointConfig, SecretValue};
    use instrukt_outside::{Gate, Report};
    use jiff::Timestamp;

    use super::{
        AudioInput, MAX_RESPONSE_BODY_BYTES, OpenAiTranscriber, TranscribeError, Transcriber,
    };

    #[derive(Clone)]
    struct Reply {
        status: u16,
        headers: Vec<(&'static str, &'static str)>,
        body: Vec<u8>,
    }

    struct Seen {
        url: String,
        authorization: Option<String>,
        content_type: Option<String>,
        body: Vec<u8>,
    }

    struct StubServer {
        url: url::Url,
        seen: Arc<Mutex<Vec<Seen>>>,
        server: Arc<tiny_http::Server>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for StubServer {
        fn drop(&mut self) {
            self.server.unblock();
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn spawn_stub(replies: Vec<Reply>) -> StubServer {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let url = url::Url::parse(&format!("http://{}/v1", server.server_addr())).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        let server_bg = Arc::clone(&server);
        let seen_bg = Arc::clone(&seen);
        let handle = std::thread::spawn(move || {
            for mut req in server_bg.incoming_requests() {
                let mut body = Vec::new();
                let _ = req.as_reader().read_to_end(&mut body);
                let authorization = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map(|h| h.value.as_str().to_owned());
                let content_type = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Content-Type"))
                    .map(|h| h.value.as_str().to_owned());
                seen_bg.lock().unwrap().push(Seen {
                    url: req.url().to_owned(),
                    authorization,
                    content_type,
                    body,
                });
                let reply = queue.lock().unwrap().pop_front().unwrap_or(Reply {
                    status: 500,
                    headers: vec![],
                    body: b"unexpected".to_vec(),
                });
                let mut resp =
                    tiny_http::Response::from_data(reply.body).with_status_code(reply.status);
                for (name, value) in reply.headers {
                    resp = resp.with_header(
                        tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap(),
                    );
                }
                let _ = req.respond(resp);
            }
        });
        StubServer {
            url,
            seen,
            server,
            handle: Some(handle),
        }
    }

    fn gate() -> Gate {
        let now: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
        let base = Instant::now();
        Gate::new(
            Arc::new(move || now),
            Arc::new(move || base),
            Report::to(|_| {}),
        )
    }

    fn endpoint(url: url::Url, api_key: Option<&str>) -> LlmEndpointConfig {
        LlmEndpointConfig {
            url,
            model: "whisper-large-v3".into(),
            api_key: api_key.map(|s| SecretValue::new(s.into())),
            timeout: Duration::from_secs(15),
        }
    }

    fn audio() -> AudioInput {
        AudioInput {
            bytes: b"RAW-AUDIO-SECRET-PAYLOAD".to_vec(),
            filename: "voice".into(),
            media_type: "audio/webm".into(),
        }
    }

    #[tokio::test]
    async fn transcribe_sends_multipart_with_json_format_and_optional_bearer() {
        let stub = spawn_stub(vec![
            Reply {
                status: 200,
                headers: vec![("Content-Type", "application/json")],
                body: br#"{"text":"  Ship on Friday. ","duration":1.2}"#.to_vec(),
            },
            Reply {
                status: 200,
                headers: vec![("Content-Type", "application/json")],
                body: br#"{"text":"Local transcript"}"#.to_vec(),
            },
        ]);
        let transcriber = OpenAiTranscriber::new(gate());
        let transcript = transcriber
            .transcribe(&endpoint(stub.url.clone(), Some("stt-secret-key")), audio())
            .await
            .unwrap();
        assert_eq!(transcript, "Ship on Friday.");

        let local = transcriber
            .transcribe(&endpoint(stub.url.clone(), None), audio())
            .await
            .unwrap();
        assert_eq!(local, "Local transcript");

        let captured = stub.seen.lock().unwrap();
        assert_eq!(captured.len(), 2);
        assert_eq!(captured[0].url, "/v1/audio/transcriptions");
        assert_eq!(
            captured[0].authorization.as_deref(),
            Some("Bearer stt-secret-key")
        );
        assert!(
            captured[0]
                .content_type
                .as_deref()
                .is_some_and(|ct| ct.starts_with("multipart/form-data"))
        );
        let body_text = String::from_utf8_lossy(&captured[0].body);
        assert!(body_text.contains("name=\"file\"; filename=\"voice.webm\""));
        assert!(body_text.contains("RAW-AUDIO-SECRET-PAYLOAD"));
        assert!(body_text.contains("name=\"model\"\r\n\r\nwhisper-large-v3"));
        assert!(body_text.contains("name=\"response_format\"\r\n\r\njson"));
        assert_eq!(captured[1].authorization, None);
    }

    #[tokio::test]
    async fn transcribe_classifies_rejections_malformed_oversized_and_transient_without_leaks() {
        let huge = vec![b'a'; MAX_RESPONSE_BODY_BYTES + 16];
        let stub = spawn_stub(vec![
            Reply {
                status: 422,
                headers: vec![],
                body: b"RAW-SERVER-BODY-422-SECRET".to_vec(),
            },
            Reply {
                status: 413,
                headers: vec![],
                body: b"RAW-SERVER-BODY-413".to_vec(),
            },
            Reply {
                status: 200,
                headers: vec![("Content-Type", "application/json")],
                body: br#"{"text":"   "}"#.to_vec(),
            },
            Reply {
                status: 200,
                headers: vec![("Content-Type", "application/json")],
                body: huge,
            },
            Reply {
                status: 429,
                headers: vec![("Retry-After", "5")],
                body: b"RAW-RATE-LIMIT-BODY-LEAK".to_vec(),
            },
        ]);
        let ep = endpoint(stub.url.clone(), Some("top-secret-api-key"));
        let transcriber = OpenAiTranscriber::new(gate());

        // 422 and 413 -> CannotTranscribe
        for _ in 0..2 {
            let err = transcriber.transcribe(&ep, audio()).await.unwrap_err();
            assert!(matches!(err, TranscribeError::CannotTranscribe { .. }));
            let dbg = format!("{err:?}");
            assert!(!dbg.contains("RAW-SERVER-BODY"));
            assert!(!dbg.contains("top-secret-api-key"));
            assert!(!dbg.contains("RAW-AUDIO-SECRET-PAYLOAD"));
        }
        // Empty text and oversized >1 MiB 200 responses -> CannotTranscribe
        for _ in 0..2 {
            let err = transcriber.transcribe(&ep, audio()).await.unwrap_err();
            assert!(matches!(err, TranscribeError::CannotTranscribe { .. }));
        }
        // 429 with Retry-After -> Unavailable with Gate wait and scrubbed cause
        let err = transcriber.transcribe(&ep, audio()).await.unwrap_err();
        let TranscribeError::Unavailable { cause, wait } = err else {
            panic!("expected Unavailable on 429");
        };
        assert!(wait.is_some());
        assert!(!cause.contains("RAW-RATE-LIMIT-BODY-LEAK"));
        assert!(!cause.contains("top-secret-api-key"));

        // AudioInput Debug never includes raw audio bytes.
        let audio_dbg = format!("{:?}", audio());
        assert!(audio_dbg.contains("bytes_len: 24"));
        assert!(!audio_dbg.contains("RAW-AUDIO-SECRET-PAYLOAD"));
    }
}
