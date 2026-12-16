//! Real collaboration tests between `instrukt-connector-teams` (`TeamsConnector`)
//! and `instrukt-company`'s shared attachment pipeline (`prepare_attachments`,
//! `compose_member_body`, `turn_files`): proves shared document delivery,
//! cross-audience refusal preserving display names & order without content reads,
//! voice transcription success, and voice degradation.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use instrukt_connector::{
    Attachment, ConnectorError, Declared, Kind, REPLY_REFERENCE_VERSION, ReplyReferenceEnvelope,
    RequestContext, SecretResolver,
};
use instrukt_connector_teams::{
    API_URL_SETTING, CallMode, LOOPBACK_TARGET_HOST_HEADER, TeamsConversationKind,
    TeamsDestination, TeamsEndpoint, TeamsKind, canonical_teams_registration,
};
use instrukt_core::config::{LlmAdmission, LlmEndpointConfig, TurnFileLimits};
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use serde_json::json;

use super::_attachments::{
    NotDeliveredCause, PreparedAttachment, compose_member_body, prepare_attachments, turn_files,
};
use super::_store::TurnKey;
use super::_transcribe::{AudioInput, TranscribeError, Transcriber};

const TENANT_ID: &str = "11111111-1111-4111-8111-111111111111";
const APP_ID: &str = "22222222-2222-4222-8222-222222222222";
const USER_ADA: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const USER_BRAM: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

struct StaticSecrets;

impl SecretResolver for StaticSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        if reference == "${TEAMS_APP_SECRET}" {
            Ok("test-secret".to_owned())
        } else {
            Err(ConnectorError::new("unknown secret"))
        }
    }
}

struct StubTranscriber {
    reply: Result<String, &'static str>,
}

#[async_trait]
impl Transcriber for StubTranscriber {
    async fn transcribe(
        &self,
        _endpoint: &LlmEndpointConfig,
        input: AudioInput,
    ) -> Result<String, TranscribeError> {
        assert_eq!(input.media_type, "audio/ogg");
        match &self.reply {
            Ok(text) => Ok(text.clone()),
            Err(detail) => Err(TranscribeError::CannotTranscribe { detail }),
        }
    }
}

const TEST_LIMITS: TurnFileLimits = TurnFileLimits {
    min_bytes: 1,
    max_bytes: 512,
    max_files: 10,
    max_name_units: 255,
    max_media_type_units: 100,
    media_type_totals: &[],
};

#[tokio::test]
async fn teams_connector_collaborates_with_attachment_pipeline_for_files_and_voice() {
    let denied_content_hits = Arc::new(AtomicUsize::new(0));
    let bg_denied_hits = Arc::clone(&denied_content_hits);

    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").expect("bind loopback"));
    let base_url = format!("http://{}", server.server_addr());
    let bg_server = Arc::clone(&server);
    let handle = std::thread::spawn(move || {
        for mut req in bg_server.incoming_requests() {
            let host = req
                .headers()
                .iter()
                .find(|h| h.field.equiv(LOOPBACK_TARGET_HOST_HEADER))
                .map(|h| h.value.as_str().to_owned())
                .unwrap_or_default();
            let url = req.url().to_owned();
            let mut discard = Vec::new();
            let _ = req.as_reader().read_to_end(&mut discard);

            let (status, ct, location, body): (u16, &str, Option<&str>, Vec<u8>) = if host
                == "login.microsoftonline.com"
                && url.contains("/oauth2/v2.0/token")
            {
                (
                    200,
                    "application/json",
                    None,
                    json!({"token_type": "Bearer", "expires_in": 3600, "access_token": "tok"})
                        .to_string()
                        .into_bytes(),
                )
            } else if host == "smba.trafficmanager.net"
                && url.contains("/v3/attachments/voice-1/views/original")
            {
                (200, "audio/ogg; codecs=opus", None, b"OGG-DATA".to_vec())
            } else if host == "contoso-my.sharepoint.com" && url.starts_with("/dl/ok") {
                (200, "application/pdf", None, b"%PDF-SHARED-OK".to_vec())
            } else if host == "graph.microsoft.com"
                && url.starts_with(&format!("/v1.0/users/{USER_ADA}/drive"))
            {
                (
                        200,
                        "application/json",
                        None,
                        json!({
                            "id": "drive-ada",
                            "webUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents",
                            "owner": {"user": {"id": USER_ADA}}
                        })
                        .to_string()
                        .into_bytes(),
                    )
            } else if host == "graph.microsoft.com"
                && url.starts_with("/v1.0/chats/19%3Agroup%40thread.v2/members")
            {
                (
                    200,
                    "application/json",
                    None,
                    json!({
                        "value": [
                            {"id": "m1", "userId": USER_ADA, "tenantId": TENANT_ID},
                            {"id": "m2", "userId": USER_BRAM, "tenantId": TENANT_ID}
                        ]
                    })
                    .to_string()
                    .into_bytes(),
                )
            } else if host == "graph.microsoft.com"
                && url.starts_with("/v1.0/drives/drive-ada/items/item-ok/permissions")
            {
                (
                    200,
                    "application/json",
                    None,
                    json!({
                        "value": [{
                            "id": "p1",
                            "roles": ["read"],
                            "grantedToV2": {"user": {"id": USER_BRAM}}
                        }]
                    })
                    .to_string()
                    .into_bytes(),
                )
            } else if host == "graph.microsoft.com"
                && url.starts_with("/v1.0/drives/drive-ada/items/item-ok/content")
            {
                (
                    302,
                    "application/octet-stream",
                    Some("https://contoso-my.sharepoint.com/dl/ok?sig=1"),
                    Vec::new(),
                )
            } else if host == "graph.microsoft.com"
                && url.starts_with("/v1.0/drives/drive-ada/items/item-ok")
            {
                (
                        200,
                        "application/json",
                        None,
                        json!({
                            "id": "item-ok",
                            "name": "shared-plan.pdf",
                            "size": 14,
                            "eTag": "\"v1\"",
                            "cTag": "\"c1\"",
                            "webUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/shared-plan.pdf",
                            "file": {"mimeType": "application/pdf"},
                            "parentReference": {"driveId": "drive-ada"}
                        })
                        .to_string()
                        .into_bytes(),
                    )
            } else if host == "graph.microsoft.com"
                && url.starts_with("/v1.0/drives/drive-ada/items/item-denied/permissions")
            {
                // Bram is missing from grants -> cross-audience denial!
                (
                    200,
                    "application/json",
                    None,
                    json!({"value": []}).to_string().into_bytes(),
                )
            } else if host == "graph.microsoft.com"
                && url.starts_with("/v1.0/drives/drive-ada/items/item-denied/content")
            {
                bg_denied_hits.fetch_add(1, Ordering::SeqCst);
                (200, "application/pdf", None, b"SECRET".to_vec())
            } else if host == "graph.microsoft.com"
                && url.starts_with("/v1.0/drives/drive-ada/items/item-denied")
            {
                (
                        200,
                        "application/json",
                        None,
                        json!({
                            "id": "item-denied",
                            "name": "private-notes.pdf",
                            "size": 6,
                            "eTag": "\"v1\"",
                            "cTag": "\"c1\"",
                            "webUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/private-notes.pdf",
                            "file": {"mimeType": "application/pdf"},
                            "parentReference": {"driveId": "drive-ada"}
                        })
                        .to_string()
                        .into_bytes(),
                    )
            } else {
                (404, "application/json", None, b"{}".to_vec())
            };

            let mut resp = tiny_http::Response::from_data(body).with_status_code(status);
            if let Ok(h) = tiny_http::Header::from_bytes("Content-Type", ct) {
                resp = resp.with_header(h);
            }
            if let Some(loc) = location
                && let Ok(h) = tiny_http::Header::from_bytes("Location", loc)
            {
                resp = resp.with_header(h);
            }
            let _ = req.respond(resp);
        }
    });

    let now: Timestamp = "2026-12-10T10:00:00Z".parse().expect("ts");
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        Report::to(|_| {}),
    );
    let lookup = |k: &str| (k == API_URL_SETTING).then(|| base_url.clone());
    let endpoint =
        TeamsEndpoint::from_lookup_metered(&lookup, gate, CallMeter::new(), "connector.teams")
            .expect("endpoint")
            .with_mode(CallMode::OneShot);
    let kind = TeamsKind::new(endpoint);
    let mut declared = Declared::default();
    declared.insert_text("tenant_id", TENANT_ID);
    declared.insert_text("app_id", APP_ID);
    declared.insert_text("app_secret", "${TEAMS_APP_SECRET}");
    let conn = kind
        .open("acme", "teams", &declared, &StaticSecrets)
        .expect("open teams");

    let reg = canonical_teams_registration(TENANT_ID, APP_ID);
    let dest = TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        kind: TeamsConversationKind::GroupChat,
        conversation_id: "19:group@thread.v2".to_owned(),
        channel_id: None,
        team_id: None,
        team_aad_group_id: None,
        thread_root_id: None,
        reply_to_activity_id: "msg-1".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        tenant_id: TENANT_ID.to_owned(),
    };
    let reply_ref = serde_json::to_string(&ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: reg.clone(),
        conversation: "19:group@thread.v2".to_owned(),
        activity_at: now,
        destination: serde_json::to_string(&dest).expect("dest json"),
    })
    .expect("env json");

    let attachments = vec![
        Attachment {
            id: "item-ok".to_owned(),
            name: "shared-plan.pdf".to_owned(),
            media_type: "application/pdf".to_owned(),
            size: None,
            locator: Some(
                "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/shared-plan.pdf"
                    .to_owned(),
            ),
        },
        Attachment {
            id: "item-denied".to_owned(),
            name: "private-notes.pdf".to_owned(),
            media_type: "application/pdf".to_owned(),
            size: None,
            locator: Some(
                "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/private-notes.pdf"
                    .to_owned(),
            ),
        },
        Attachment {
            id: "voice-1".to_owned(),
            name: "voice-note.ogg".to_owned(),
            media_type: "audio/ogg".to_owned(),
            size: None,
            locator: Some("teams-media:voice-1".to_owned()),
        },
    ];

    let company = ProjectSlug::parse("acme").expect("slug");
    let turn_key = TurnKey {
        company: &company,
        connector: "teams",
        conversation: "19:group@thread.v2",
        message: "msg-1",
    };
    let ctx = RequestContext::new(Some(&reg), Some(&reply_ref));
    let admitted_llm = LlmAdmission::Admitted(Box::new(LlmEndpointConfig {
        url: url::Url::parse("https://api.openai.com/v1/audio/transcriptions").expect("url"),
        model: "whisper-1".to_owned(),
        api_key: None,
        timeout: Duration::from_secs(30),
    }));

    // 1. Voice success + shared file delivered + cross-audience file omitted without content read.
    let prepared = prepare_attachments(
        conn.as_ref(),
        &StubTranscriber {
            reply: Ok("Approve the Q4 budget".to_owned()),
        },
        &admitted_llm,
        Some(&TEST_LIMITS),
        &turn_key,
        &attachments,
        ctx,
    )
    .await
    .expect("prepare attachments");

    assert_eq!(denied_content_hits.load(Ordering::SeqCst), 0);
    assert_eq!(prepared.len(), 3);
    assert!(matches!(
        &prepared[0],
        PreparedAttachment::Delivered { name, media_type, bytes }
            if name == "shared-plan.pdf" && media_type == "application/pdf" && bytes.as_ref() == b"%PDF-SHARED-OK"
    ));
    assert!(matches!(
        &prepared[1],
        PreparedAttachment::NotDelivered {
            name,
            cause: NotDeliveredCause::FetchNotPermitted,
            ..
        } if name == "private-notes.pdf"
    ));
    assert!(matches!(
        &prepared[2],
        PreparedAttachment::Transcribed { name, transcript, .. }
            if name == "voice-note.ogg" && transcript == "Approve the Q4 budget"
    ));

    let files = turn_files(&prepared);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "shared-plan.pdf");

    let body = compose_member_body("Please review", &prepared);
    assert!(body.contains("private-notes.pdf"));
    assert!(body.contains("Approve the Q4 budget"));

    // 2. Voice degradation when transcription is rejected preserves ordered file staging.
    let degraded = prepare_attachments(
        conn.as_ref(),
        &StubTranscriber {
            reply: Err("unsupported audio"),
        },
        &admitted_llm,
        Some(&TEST_LIMITS),
        &turn_key,
        &attachments[2..3],
        ctx,
    )
    .await
    .expect("degraded voice");
    assert!(matches!(
        &degraded[0],
        PreparedAttachment::Untranscribable { name, .. } if name == "voice-note.ogg"
    ));

    server.unblock();
    let _ = handle.join();
}
