//! Provider-neutral message attachment classification, bounded post-admission
//! audio preparation, and member-envelope body composition
//! (`project/instrukt/spec/feature/company/message-attachments`).
use instrukt_connector::{Attachment, AttachmentFetchError, Connector};
use instrukt_core::config::LlmAdmission;
use instrukt_outside::Wait;

use super::_envelopes::control_field;
use super::_store::TurnKey;
use super::_transcribe::{AudioInput, TranscribeError, Transcriber};
use super::LOG_TARGET;

/// Structured log event emitted at WARN when an audio attachment falls back to
/// `PreparedAttachment::Untranscribable`.
const EVENT_ATTACHMENT_UNTRANSCRIBABLE: &str = "conversation_attachment_untranscribable";

/// Closed operator-facing reason classifying why a voice attachment could not
/// be transcribed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UntranscribableReason {
    /// No admitted `llm.transcription` endpoint (unconfigured or withheld).
    TranscriptionNotAdmitted,
    /// Declared or streamed audio size exceeded `MAX_TRANSCRIPTION_AUDIO_BYTES`.
    TooLarge,
    /// Connector refused to fetch the attachment.
    FetchNotPermitted,
    /// Speech-to-text endpoint or response parsing rejected the audio with a
    /// static diagnostic detail.
    TranscriptionRejected(&'static str),
}

impl UntranscribableReason {
    const fn as_str(self) -> &'static str {
        match self {
            Self::TranscriptionNotAdmitted => "transcription_not_admitted",
            Self::TooLarge => "too_large",
            Self::FetchNotPermitted => "fetch_not_permitted",
            Self::TranscriptionRejected(_) => "transcription_rejected",
        }
    }

    const fn detail(self) -> Option<&'static str> {
        match self {
            Self::TranscriptionRejected(detail) => Some(detail),
            Self::TranscriptionNotAdmitted | Self::TooLarge | Self::FetchNotPermitted => None,
        }
    }
}

/// Maximum audio attachment size (bytes) accepted for transcription (25 MB).
pub(super) const MAX_TRANSCRIPTION_AUDIO_BYTES: usize = 25_000_000;

/// Whether a normalized media type routes to speech-to-text transcription.
/// Only `audio/*` routes to transcription; `video/*` and all other types stay
/// non-audio files named by name and type.
pub(super) fn is_audio_media_type(media_type: &str) -> bool {
    let trimmed = media_type.trim();
    trimmed
        .get(..6)
        .is_some_and(|head| head.eq_ignore_ascii_case("audio/"))
}

/// Prepared attachment ready to render inside the member envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PreparedAttachment {
    Transcribed {
        name: String,
        media_type: String,
        transcript: String,
    },
    Untranscribable {
        name: String,
        media_type: String,
    },
    Named {
        name: String,
        media_type: String,
    },
}

/// Transient failure while fetching or transcribing an audio attachment; rides
/// the conversation consumer's bounded JetStream redelivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AttachmentPrepUnavailable {
    pub cause: String,
    pub wait: Option<Wait>,
}

fn untranscribable(
    k: &TurnKey<'_>,
    attachment: &Attachment,
    reason: UntranscribableReason,
) -> PreparedAttachment {
    match reason.detail() {
        Some(detail) => tracing::warn!(
            target: LOG_TARGET,
            event = EVENT_ATTACHMENT_UNTRANSCRIBABLE,
            company = %k.company,
            connector = k.connector,
            conversation = k.conversation,
            message = k.message,
            attachment = attachment.id.as_str(),
            reason = reason.as_str(),
            detail,
        ),
        None => tracing::warn!(
            target: LOG_TARGET,
            event = EVENT_ATTACHMENT_UNTRANSCRIBABLE,
            company = %k.company,
            connector = k.connector,
            conversation = k.conversation,
            message = k.message,
            attachment = attachment.id.as_str(),
            reason = reason.as_str(),
        ),
    }
    PreparedAttachment::Untranscribable {
        name: attachment.name.clone(),
        media_type: attachment.media_type.clone(),
    }
}

/// Prepare every attachment on an admitted message in message order:
/// - Non-audio files are named without fetching.
/// - Audio files check `llm.transcription` admission and upfront size bounds
///   before fetching, then stream in memory under `MAX_TRANSCRIPTION_AUDIO_BYTES`
///   into `transcriber` and drop the audio bytes immediately afterwards.
pub(super) async fn prepare_attachments(
    connector: &dyn Connector,
    transcriber: &dyn Transcriber,
    transcription_admission: &LlmAdmission,
    k: &TurnKey<'_>,
    attachments: &[Attachment],
) -> Result<Vec<PreparedAttachment>, AttachmentPrepUnavailable> {
    let mut prepared = Vec::with_capacity(attachments.len());
    for attachment in attachments {
        if !is_audio_media_type(&attachment.media_type) {
            prepared.push(PreparedAttachment::Named {
                name: attachment.name.clone(),
                media_type: attachment.media_type.clone(),
            });
            continue;
        }
        let LlmAdmission::Admitted(endpoint) = transcription_admission else {
            prepared.push(untranscribable(
                k,
                attachment,
                UntranscribableReason::TranscriptionNotAdmitted,
            ));
            continue;
        };
        if attachment
            .size
            .is_some_and(|size| size > MAX_TRANSCRIPTION_AUDIO_BYTES as u64)
        {
            prepared.push(untranscribable(
                k,
                attachment,
                UntranscribableReason::TooLarge,
            ));
            continue;
        }
        let fetched = match connector
            .fetch_attachment(
                k.conversation,
                k.message,
                attachment,
                MAX_TRANSCRIPTION_AUDIO_BYTES,
            )
            .await
        {
            Ok(fetched) => fetched,
            Err(AttachmentFetchError::TooLarge) => {
                prepared.push(untranscribable(
                    k,
                    attachment,
                    UntranscribableReason::TooLarge,
                ));
                continue;
            }
            Err(AttachmentFetchError::NotPermitted) => {
                prepared.push(untranscribable(
                    k,
                    attachment,
                    UntranscribableReason::FetchNotPermitted,
                ));
                continue;
            }
            Err(AttachmentFetchError::Unavailable(error)) => {
                return Err(AttachmentPrepUnavailable {
                    cause: error.cause,
                    wait: error.wait,
                });
            }
        };
        let audio = AudioInput {
            bytes: fetched.bytes,
            filename: fetched.name.unwrap_or_else(|| attachment.name.clone()),
            media_type: fetched
                .media_type
                .filter(|ct| is_audio_media_type(ct))
                .unwrap_or_else(|| attachment.media_type.clone()),
        };
        match transcriber.transcribe(endpoint, audio).await {
            Ok(transcript) => prepared.push(PreparedAttachment::Transcribed {
                name: attachment.name.clone(),
                media_type: attachment.media_type.clone(),
                transcript,
            }),
            Err(TranscribeError::CannotTranscribe { detail }) => {
                prepared.push(untranscribable(
                    k,
                    attachment,
                    UntranscribableReason::TranscriptionRejected(detail),
                ));
            }
            Err(TranscribeError::Unavailable { cause, wait }) => {
                return Err(AttachmentPrepUnavailable { cause, wait });
            }
        }
    }
    Ok(prepared)
}

/// Compose the body inside `[Member (...)]` from typed text and prepared
/// attachments in message order. When `attachments` is empty, returns
/// `typed_text` verbatim.
pub(super) fn compose_member_body(typed_text: &str, attachments: &[PreparedAttachment]) -> String {
    if attachments.is_empty() {
        return typed_text.to_owned();
    }
    let mut parts = Vec::with_capacity(attachments.len() + usize::from(!typed_text.is_empty()));
    if !typed_text.is_empty() {
        parts.push(typed_text.to_owned());
    }
    for attachment in attachments {
        match attachment {
            PreparedAttachment::Transcribed {
                name,
                media_type,
                transcript,
            } => {
                let (safe_name, safe_type) = safe_metadata(name, media_type);
                parts.push(format!(
                    "Voice message ({safe_name}, {safe_type} — transcribed speech):\n{transcript}"
                ));
            }
            PreparedAttachment::Untranscribable { name, media_type } => {
                let (safe_name, safe_type) = safe_metadata(name, media_type);
                parts.push(format!(
                    "Voice message ({safe_name}, {safe_type}): could not be transcribed."
                ));
            }
            PreparedAttachment::Named { name, media_type } => {
                let (safe_name, safe_type) = safe_metadata(name, media_type);
                parts.push(format!("Attached file: {safe_name} ({safe_type})"));
            }
        }
    }
    parts.join("\n\n")
}

fn safe_metadata(name: &str, media_type: &str) -> (String, String) {
    let safe_name = control_field(name);
    let safe_type = control_field(media_type);
    (
        if safe_name.is_empty() {
            "file".to_owned()
        } else {
            safe_name
        },
        if safe_type.is_empty() {
            "application/octet-stream".to_owned()
        } else {
            safe_type
        },
    )
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, VecDeque};
    use std::fmt;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    };
    use std::time::Duration;

    use async_trait::async_trait;
    use instrukt_connector::{
        Admission, Attachment, AttachmentFetchError, Captured, Connector, ConnectorError,
        FetchedAttachment, Inbox, Limits, Place, Status,
    };
    use instrukt_core::config::{LlmAdmission, LlmEndpointConfig};
    use instrukt_core::ids::ProjectSlug;
    use tokio::sync::watch;
    use tracing::field::{Field, Visit};
    use tracing::instrument::WithSubscriber as _;
    use tracing::{Event, Level, Metadata, Subscriber, span};

    use super::{
        EVENT_ATTACHMENT_UNTRANSCRIBABLE, LOG_TARGET, MAX_TRANSCRIPTION_AUDIO_BYTES,
        PreparedAttachment, TurnKey, UntranscribableReason, compose_member_body,
        is_audio_media_type, prepare_attachments,
    };
    use crate::conversations::_transcribe::{AudioInput, TranscribeError, Transcriber};

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct RecordedEvent {
        level: Level,
        target: String,
        fields: BTreeMap<String, String>,
    }

    #[derive(Default)]
    struct FieldCollector(BTreeMap<String, String>);

    impl Visit for FieldCollector {
        fn record_str(&mut self, field: &Field, value: &str) {
            self.0.insert(field.name().to_owned(), value.to_owned());
        }

        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            self.0.insert(field.name().to_owned(), format!("{value:?}"));
        }
    }

    #[derive(Clone, Default)]
    struct RecordingSubscriber {
        next_span_id: Arc<AtomicU64>,
        events: Arc<Mutex<Vec<RecordedEvent>>>,
    }

    impl RecordingSubscriber {
        fn events(&self) -> Vec<RecordedEvent> {
            self.events.lock().unwrap().clone()
        }
    }

    impl Subscriber for RecordingSubscriber {
        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &span::Attributes<'_>) -> span::Id {
            let id = self.next_span_id.fetch_add(1, Ordering::SeqCst) + 1;
            span::Id::from_u64(id)
        }

        fn record(&self, _span: &span::Id, _values: &span::Record<'_>) {}

        fn record_follows_from(&self, _span: &span::Id, _follows: &span::Id) {}

        fn event(&self, event: &Event<'_>) {
            let mut collector = FieldCollector::default();
            event.record(&mut collector);
            let meta = event.metadata();
            self.events.lock().unwrap().push(RecordedEvent {
                level: *meta.level(),
                target: meta.target().to_owned(),
                fields: collector.0,
            });
        }

        fn enter(&self, _span: &span::Id) {}

        fn exit(&self, _span: &span::Id) {}
    }

    fn test_company() -> ProjectSlug {
        ProjectSlug::parse("sunfield").unwrap()
    }

    fn expected_untranscribable_event(
        k: &TurnKey<'_>,
        attachment_id: &str,
        reason: UntranscribableReason,
    ) -> RecordedEvent {
        let mut fields = BTreeMap::from([
            ("attachment".to_owned(), attachment_id.to_owned()),
            ("company".to_owned(), k.company.as_str().to_owned()),
            ("connector".to_owned(), k.connector.to_owned()),
            ("conversation".to_owned(), k.conversation.to_owned()),
            (
                "event".to_owned(),
                EVENT_ATTACHMENT_UNTRANSCRIBABLE.to_owned(),
            ),
            ("message".to_owned(), k.message.to_owned()),
            ("reason".to_owned(), reason.as_str().to_owned()),
        ]);
        if let Some(detail) = reason.detail() {
            fields.insert("detail".to_owned(), detail.to_owned());
        }
        RecordedEvent {
            level: Level::WARN,
            target: LOG_TARGET.to_owned(),
            fields,
        }
    }

    struct StubConnector {
        fetches: AtomicUsize,
        replies: Mutex<VecDeque<Result<FetchedAttachment, AttachmentFetchError>>>,
    }

    impl StubConnector {
        fn new(replies: Vec<Result<FetchedAttachment, AttachmentFetchError>>) -> Self {
            Self {
                fetches: AtomicUsize::new(0),
                replies: Mutex::new(VecDeque::from(replies)),
            }
        }

        fn fetch_count(&self) -> usize {
            self.fetches.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl Connector for StubConnector {
        fn limits(&self) -> Limits {
            Limits {
                message_chars: 1000,
                working_refresh: None,
            }
        }
        async fn listen(
            &self,
            _: Arc<dyn Inbox>,
            _: watch::Receiver<bool>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        async fn admit(&self, _: &str) -> Admission {
            Admission::NotOwn
        }
        async fn capture(&self, _: &str, _: &str, text: &str) -> Result<Captured, ConnectorError> {
            Ok(Captured {
                display: None,
                text: text.to_owned(),
                accompanying: Default::default(),
            })
        }
        async fn answer(
            &self,
            _: &str,
            _: &str,
        ) -> Result<instrukt_connector::AnswerReceipt, instrukt_connector::AnswerError> {
            Ok(Default::default())
        }
        async fn turn_away(
            &self,
            _: &str,
            _: instrukt_connector::RefusalReason,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        async fn unavailable_notice(&self, _: &str, _: &str) -> Result<(), ConnectorError> {
            Ok(())
        }
        fn place(&self, c: &str, m: &str) -> Place {
            Place(c.into(), m.into())
        }
        async fn status(&self, _: &Place, _: Option<&Status>) -> Result<(), ConnectorError> {
            Ok(())
        }
        async fn fetch_attachment(
            &self,
            _: &str,
            _: &str,
            _: &Attachment,
            _: usize,
        ) -> Result<FetchedAttachment, AttachmentFetchError> {
            self.fetches.fetch_add(1, Ordering::SeqCst);
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Err(AttachmentFetchError::NotPermitted))
        }
    }

    struct StubTranscriber {
        calls: AtomicUsize,
        replies: Mutex<VecDeque<Result<String, TranscribeError>>>,
    }

    impl StubTranscriber {
        fn new(replies: Vec<Result<String, TranscribeError>>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                replies: Mutex::new(VecDeque::from(replies)),
            }
        }

        fn call_count(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl Transcriber for StubTranscriber {
        async fn transcribe(
            &self,
            _: &LlmEndpointConfig,
            _: AudioInput,
        ) -> Result<String, TranscribeError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.replies.lock().unwrap().pop_front().unwrap_or(Err(
                TranscribeError::CannotTranscribe {
                    detail: "unexpected",
                },
            ))
        }
    }

    fn admitted() -> LlmAdmission {
        LlmAdmission::Admitted(Box::new(LlmEndpointConfig {
            url: url::Url::parse("http://127.0.0.1:8000/v1").unwrap(),
            model: "whisper".into(),
            api_key: None,
            timeout: Duration::from_secs(30),
        }))
    }

    #[test]
    fn audio_media_type_classification_excludes_video() {
        assert!(is_audio_media_type("audio/mp4"));
        assert!(is_audio_media_type("  AUDIO/WEBM "));
        assert!(!is_audio_media_type("video/mp4"));
        assert!(!is_audio_media_type("application/pdf"));
    }

    #[tokio::test]
    async fn unconfigured_withheld_oversized_and_non_audio_make_zero_fetches() {
        let connector = StubConnector::new(vec![]);
        let transcriber = StubTranscriber::new(vec![]);
        let audio_att = Attachment {
            id: "F1".into(),
            name: "clip.m4a".into(),
            media_type: "audio/mp4".into(),
            size: Some(128),
            locator: None,
        };
        let video_att = Attachment {
            id: "F2".into(),
            name: "demo.mp4".into(),
            media_type: "video/mp4".into(),
            size: Some(128),
            locator: None,
        };
        let oversized_att = Attachment {
            id: "F3".into(),
            name: "huge.m4a".into(),
            media_type: "audio/mp4".into(),
            size: Some((MAX_TRANSCRIPTION_AUDIO_BYTES + 1) as u64),
            locator: None,
        };

        let company = test_company();
        let k = TurnKey {
            company: &company,
            connector: "slack",
            conversation: "D1",
            message: "1.0",
        };

        // Unconfigured skips fetch for audio and names video.
        let unconf = prepare_attachments(
            &connector,
            &transcriber,
            &LlmAdmission::Unconfigured,
            &k,
            &[audio_att.clone(), video_att.clone()],
        )
        .await
        .unwrap();
        assert_eq!(
            unconf,
            vec![
                PreparedAttachment::Untranscribable {
                    name: "clip.m4a".into(),
                    media_type: "audio/mp4".into(),
                },
                PreparedAttachment::Named {
                    name: "demo.mp4".into(),
                    media_type: "video/mp4".into(),
                },
            ]
        );

        // Withheld skips fetch for audio.
        let withheld = prepare_attachments(
            &connector,
            &transcriber,
            &LlmAdmission::Withheld(vec![]),
            &k,
            &[audio_att],
        )
        .await
        .unwrap();
        assert_eq!(
            withheld,
            vec![PreparedAttachment::Untranscribable {
                name: "clip.m4a".into(),
                media_type: "audio/mp4".into(),
            }]
        );

        // Oversized skips fetch even when admitted.
        let oversized =
            prepare_attachments(&connector, &transcriber, &admitted(), &k, &[oversized_att])
                .await
                .unwrap();
        assert_eq!(
            oversized,
            vec![PreparedAttachment::Untranscribable {
                name: "huge.m4a".into(),
                media_type: "audio/mp4".into(),
            }]
        );
        assert_eq!(connector.fetch_count(), 0);
        assert_eq!(transcriber.call_count(), 0);
    }

    #[tokio::test]
    async fn prepare_attachments_preserves_order_and_surfaces_transient_errors() {
        let company = test_company();
        let k = TurnKey {
            company: &company,
            connector: "slack",
            conversation: "D1",
            message: "1.0",
        };
        let connector = StubConnector::new(vec![
            Ok(FetchedAttachment {
                bytes: b"clip1".to_vec(),
                media_type: Some("audio/mp4".into()),
                name: Some("first.m4a".into()),
            }),
            Ok(FetchedAttachment {
                bytes: b"clip2".to_vec(),
                media_type: Some("audio/webm".into()),
                name: Some("second.webm".into()),
            }),
        ]);
        let transcriber = StubTranscriber::new(vec![
            Ok("First voice note.".into()),
            Ok("Second voice note.".into()),
        ]);
        let subscriber = RecordingSubscriber::default();
        let prepared = prepare_attachments(
            &connector,
            &transcriber,
            &admitted(),
            &k,
            &[
                Attachment {
                    id: "F1".into(),
                    name: "first.m4a".into(),
                    media_type: "audio/mp4".into(),
                    size: Some(5),
                    locator: None,
                },
                Attachment {
                    id: "F2".into(),
                    name: "notes.pdf".into(),
                    media_type: "application/pdf".into(),
                    size: Some(100),
                    locator: None,
                },
                Attachment {
                    id: "F3".into(),
                    name: "second.webm".into(),
                    media_type: "audio/webm".into(),
                    size: Some(5),
                    locator: None,
                },
            ],
        )
        .with_subscriber(subscriber.clone())
        .await
        .unwrap();
        assert!(subscriber.events().is_empty());
        let body = compose_member_body("Typed context.", &prepared);
        let file_only = compose_member_body(
            "",
            &[PreparedAttachment::Named {
                name: "invoice.pdf".into(),
                media_type: "application/pdf".into(),
            }],
        );
        insta::assert_snapshot!("composed-member-body", format!("{body}\n---\n{file_only}"));

        // Transient transcription error propagates as Err.
        let c2 = StubConnector::new(vec![Ok(FetchedAttachment {
            bytes: b"clip".to_vec(),
            media_type: None,
            name: None,
        })]);
        let t2 = StubTranscriber::new(vec![Err(TranscribeError::Unavailable {
            cause: "HTTP 503".into(),
            wait: None,
        })]);
        let err = prepare_attachments(
            &c2,
            &t2,
            &admitted(),
            &k,
            &[Attachment {
                id: "F4".into(),
                name: "v.m4a".into(),
                media_type: "audio/mp4".into(),
                size: Some(4),
                locator: None,
            }],
        )
        .await
        .unwrap_err();
        assert_eq!(err.cause, "HTTP 503");
    }

    #[tokio::test]
    async fn untranscribable_logs_transcription_not_admitted_for_unconfigured_and_withheld() {
        let company = test_company();
        let k = TurnKey {
            company: &company,
            connector: "slack",
            conversation: "D0CJCFNCGGN",
            message: "1796681460.000100",
        };
        let connector = StubConnector::new(vec![]);
        let transcriber = StubTranscriber::new(vec![]);
        let attachment = Attachment {
            id: "F01UNADMITTED".into(),
            name: "private-voice-note.m4a".into(),
            media_type: "audio/mp4".into(),
            size: Some(512),
            locator: Some("https://files.slack.com/files-pri/T1-F01/download/secret.m4a".into()),
        };

        for admission in [LlmAdmission::Unconfigured, LlmAdmission::Withheld(vec![])] {
            let subscriber = RecordingSubscriber::default();
            let prepared = prepare_attachments(
                &connector,
                &transcriber,
                &admission,
                &k,
                std::slice::from_ref(&attachment),
            )
            .with_subscriber(subscriber.clone())
            .await
            .unwrap();
            assert_eq!(
                prepared,
                vec![PreparedAttachment::Untranscribable {
                    name: attachment.name.clone(),
                    media_type: attachment.media_type.clone(),
                }]
            );
            assert_eq!(
                subscriber.events(),
                vec![expected_untranscribable_event(
                    &k,
                    &attachment.id,
                    UntranscribableReason::TranscriptionNotAdmitted,
                )]
            );
        }
    }

    #[tokio::test]
    async fn untranscribable_logs_too_large_for_declared_and_streamed_bounds() {
        let company = test_company();
        let k = TurnKey {
            company: &company,
            connector: "slack",
            conversation: "D0CJCFNCGGN",
            message: "1796681461.000200",
        };
        let transcriber = StubTranscriber::new(vec![]);

        let declared = Attachment {
            id: "F02DECLARED".into(),
            name: "declared-huge.m4a".into(),
            media_type: "audio/mp4".into(),
            size: Some((MAX_TRANSCRIPTION_AUDIO_BYTES + 1) as u64),
            locator: Some("https://files.slack.com/files-pri/T1-F02/download/secret.m4a".into()),
        };
        let declared_sub = RecordingSubscriber::default();
        let connector_none = StubConnector::new(vec![]);
        let prepared = prepare_attachments(
            &connector_none,
            &transcriber,
            &admitted(),
            &k,
            std::slice::from_ref(&declared),
        )
        .with_subscriber(declared_sub.clone())
        .await
        .unwrap();
        assert_eq!(
            prepared,
            vec![PreparedAttachment::Untranscribable {
                name: declared.name.clone(),
                media_type: declared.media_type.clone(),
            }]
        );
        assert_eq!(
            declared_sub.events(),
            vec![expected_untranscribable_event(
                &k,
                &declared.id,
                UntranscribableReason::TooLarge,
            )]
        );

        let streamed = Attachment {
            id: "F03STREAMED".into(),
            name: "streamed-huge.m4a".into(),
            media_type: "audio/mp4".into(),
            size: None,
            locator: Some("https://files.slack.com/files-pri/T1-F03/download/secret.m4a".into()),
        };
        let streamed_sub = RecordingSubscriber::default();
        let connector_too_large = StubConnector::new(vec![Err(AttachmentFetchError::TooLarge)]);
        let prepared = prepare_attachments(
            &connector_too_large,
            &transcriber,
            &admitted(),
            &k,
            std::slice::from_ref(&streamed),
        )
        .with_subscriber(streamed_sub.clone())
        .await
        .unwrap();
        assert_eq!(
            prepared,
            vec![PreparedAttachment::Untranscribable {
                name: streamed.name.clone(),
                media_type: streamed.media_type.clone(),
            }]
        );
        assert_eq!(
            streamed_sub.events(),
            vec![expected_untranscribable_event(
                &k,
                &streamed.id,
                UntranscribableReason::TooLarge,
            )]
        );
    }

    #[tokio::test]
    async fn untranscribable_logs_fetch_not_permitted() {
        let company = test_company();
        let k = TurnKey {
            company: &company,
            connector: "slack",
            conversation: "D0CJCFNCGGN",
            message: "1796681462.000300",
        };
        let connector = StubConnector::new(vec![Err(AttachmentFetchError::NotPermitted)]);
        let transcriber = StubTranscriber::new(vec![]);
        let attachment = Attachment {
            id: "F04FORBIDDEN".into(),
            name: "audio_message.m4a".into(),
            media_type: "audio/mp4".into(),
            size: Some(1024),
            locator: Some("https://files.slack.com/files-pri/T1-F04/download/secret.m4a".into()),
        };

        let subscriber = RecordingSubscriber::default();
        let prepared = prepare_attachments(
            &connector,
            &transcriber,
            &admitted(),
            &k,
            std::slice::from_ref(&attachment),
        )
        .with_subscriber(subscriber.clone())
        .await
        .unwrap();
        assert_eq!(
            prepared,
            vec![PreparedAttachment::Untranscribable {
                name: attachment.name.clone(),
                media_type: attachment.media_type.clone(),
            }]
        );
        assert_eq!(
            subscriber.events(),
            vec![expected_untranscribable_event(
                &k,
                &attachment.id,
                UntranscribableReason::FetchNotPermitted,
            )]
        );
    }

    #[tokio::test]
    async fn untranscribable_logs_transcription_rejected_with_static_detail() {
        let company = test_company();
        let k = TurnKey {
            company: &company,
            connector: "slack",
            conversation: "D0CJCFNCGGN",
            message: "1796681463.000400",
        };
        let detail = "transcription endpoint rejected request";
        let connector = StubConnector::new(vec![Ok(FetchedAttachment {
            bytes: b"RAW-AUDIO-SECRET-BYTES".to_vec(),
            media_type: Some("audio/mp4".into()),
            name: Some("audio_message.m4a".into()),
        })]);
        let transcriber =
            StubTranscriber::new(vec![Err(TranscribeError::CannotTranscribe { detail })]);
        let attachment = Attachment {
            id: "F05REJECTED".into(),
            name: "audio_message.m4a".into(),
            media_type: "audio/mp4".into(),
            size: Some(22),
            locator: Some("https://files.slack.com/files-pri/T1-F05/download/secret.m4a".into()),
        };

        let subscriber = RecordingSubscriber::default();
        let prepared = prepare_attachments(
            &connector,
            &transcriber,
            &admitted(),
            &k,
            std::slice::from_ref(&attachment),
        )
        .with_subscriber(subscriber.clone())
        .await
        .unwrap();
        assert_eq!(
            prepared,
            vec![PreparedAttachment::Untranscribable {
                name: attachment.name.clone(),
                media_type: attachment.media_type.clone(),
            }]
        );
        assert_eq!(
            subscriber.events(),
            vec![expected_untranscribable_event(
                &k,
                &attachment.id,
                UntranscribableReason::TranscriptionRejected(detail),
            )]
        );
    }
}
