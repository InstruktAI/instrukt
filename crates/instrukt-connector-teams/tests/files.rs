//! Integration tests for audience-verified Teams file retrieval: binding
//! enforcement, personal GUID/path fallback, SharePoint selected-site
//! siteGroup inheritance vs Owners-only refusal, post-capture replacement
//! rejection, oversize caps, Connector media normalization, and transient
//! failure / outside-gate cooldown propagation (C2, C3).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeySize, PrivateDecryptingKey};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use instrukt_connector::{
    Attachment, AttachmentFetchError, CallMode, Connector, ConnectorError, Declared, Kind,
    REPLY_REFERENCE_VERSION, ReplyReferenceEnvelope, RequestContext, SecretResolver,
    canonical_registration,
};
use instrukt_connector_teams::{
    API_URL_SETTING, LOOPBACK_TARGET_HOST_HEADER, TEAMS, TeamsDestination, TeamsEndpoint,
    TeamsKind, TeamsTarget,
};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use serde_json::json;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const TENANT_ID: &str = "11111111-1111-4111-8111-111111111111";
const APP_ID: &str = "22222222-2222-4222-8222-222222222222";
const SITE_READER_APP_ID: &str = "33333333-3333-4333-8333-333333333333";
const TEAM_AAD_ID: &str = "44444444-4444-4444-8444-444444444444";
const SITE_GUID: &str = "55555555-5555-4555-8555-555555555555";
const USER_ADA: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const USER_BRAM: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const USER_CLARA: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const FILE_UNIQUE_GUID: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
const OTHER_UNIQUE_GUID: &str = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";

struct MapSecrets(HashMap<String, String>);

impl SecretResolver for MapSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        self.0
            .get(reference)
            .cloned()
            .ok_or_else(|| ConnectorError::new(format!("unknown secret {reference}")))
    }
}

fn teams_reg() -> String {
    let mut map = BTreeMap::new();
    map.insert("app_id".to_owned(), APP_ID.to_owned());
    map.insert("tenant_id".to_owned(), TENANT_ID.to_owned());
    canonical_registration(TEAMS, &map)
}

fn generate_rsa_pkcs8_pem() -> Result<String, Box<dyn std::error::Error>> {
    let key = PrivateDecryptingKey::generate(KeySize::Rsa2048)
        .map_err(|_| std::io::Error::other("RSA keygen failed"))?;
    let der = key
        .as_der()
        .map_err(|_| std::io::Error::other("PKCS8 export failed"))?;
    let b64 = STANDARD.encode(der.as_ref());
    let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(chunk)?);
        pem.push('\n');
    }
    pem.push_str("-----END PRIVATE KEY-----\n");
    Ok(pem)
}

type ByteRouteHandler = Arc<
    dyn Fn(&str, &str, &[(String, String)]) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync,
>;

struct MockServer {
    base_url: String,
    hits: Arc<AtomicUsize>,
    server: Arc<tiny_http::Server>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl MockServer {
    fn start(handler: ByteRouteHandler) -> Result<Self, Box<dyn std::error::Error>> {
        let server = Arc::new(
            tiny_http::Server::http("127.0.0.1:0")
                .map_err(|e| std::io::Error::other(e.to_string()))?,
        );
        let base_url = format!("http://{}", server.server_addr());
        let hits = Arc::new(AtomicUsize::new(0));
        let bg_server = Arc::clone(&server);
        let bg_hits = Arc::clone(&hits);
        let handle = std::thread::spawn(move || {
            for mut req in bg_server.incoming_requests() {
                bg_hits.fetch_add(1, Ordering::SeqCst);
                let host = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv(LOOPBACK_TARGET_HOST_HEADER))
                    .map(|h| h.value.as_str().to_owned())
                    .unwrap_or_default();
                let headers: Vec<(String, String)> = req
                    .headers()
                    .iter()
                    .map(|h| {
                        (
                            h.field.as_str().as_str().to_ascii_lowercase(),
                            h.value.as_str().to_owned(),
                        )
                    })
                    .collect();
                let url = req.url().to_owned();
                let mut discard = Vec::new();
                let _ = req.as_reader().read_to_end(&mut discard);
                let (status, extra_headers, body) = handler(&host, &url, &headers);
                let mut resp = tiny_http::Response::from_data(body).with_status_code(status);
                for (k, v) in extra_headers {
                    if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
                        resp = resp.with_header(h);
                    }
                }
                let _ = req.respond(resp);
            }
        });
        Ok(Self {
            base_url,
            hits,
            server,
            handle: Some(handle),
        })
    }
}

fn make_connector(
    base_url: &str,
    now: Timestamp,
    with_site_reader: bool,
    site_reader_pem: &str,
    mode: CallMode,
) -> Result<Box<dyn Connector>, Box<dyn std::error::Error>> {
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        Report::to(|_| {}),
    );
    let lookup = |k: &str| (k == API_URL_SETTING).then(|| base_url.to_owned());
    let endpoint = TeamsEndpoint::from_lookup_metered(
        &lookup,
        gate,
        CallMeter::new(),
        "connector.teams",
        mode,
    )?;
    let kind = TeamsKind::new(endpoint);

    let mut declared = Declared::default();
    declared.insert_text("tenant_id", TENANT_ID);
    declared.insert_text("app_id", APP_ID);
    declared.insert_text("app_secret", "${TEAMS_APP_SECRET}");
    if with_site_reader {
        declared.insert_text("site_reader_app_id", SITE_READER_APP_ID);
        declared.insert_text("site_reader_cert_thumbprint", "thumbprint-sha256-b64url");
        declared.insert_text("site_reader_private_key", "${TEAMS_SITE_READER_KEY}");
        declared.insert_text("sharepoint_origin", "https://contoso.sharepoint.com");
        declared.insert_set("allowed_site_ids", vec![SITE_GUID.to_owned()]);
    }
    let mut secrets_map = HashMap::new();
    secrets_map.insert("${TEAMS_APP_SECRET}".to_owned(), "bot-secret".to_owned());
    secrets_map.insert(
        "${TEAMS_SITE_READER_KEY}".to_owned(),
        site_reader_pem.to_owned(),
    );
    Ok(kind.open("acme", "teams", &declared, &MapSecrets(secrets_map))?)
}

fn make_reply_ref(
    reg: &str,
    conversation: &str,
    now: Timestamp,
    dest: &TeamsDestination,
) -> Result<String, Box<dyn std::error::Error>> {
    let env = ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: reg.to_owned(),
        conversation: conversation.to_owned(),
        activity_at: now,
        destination: serde_json::to_string(dest)?,
    };
    Ok(serde_json::to_string(&env)?)
}

#[derive(Default)]
struct FileFixtureState {
    personal_id_status: u16,
    personal_path_guid: String,
    personal_etag_on_recheck: String,
    content_reads: usize,
    storage_auth_seen: bool,
    storage_cookie_seen: bool,
    group_shared_with_clara: bool,
    group_link_expired: bool,
    channel_owners_only: bool,
    unbounded_oversize: bool,
    sender_drive_status: u16,
    channel_item_status: u16,
}

fn start_file_fixture(
    state: Arc<Mutex<FileFixtureState>>,
) -> Result<MockServer, Box<dyn std::error::Error>> {
    let bg = Arc::clone(&state);
    MockServer::start(Arc::new(move |host, url, headers| {
        if host == "login.microsoftonline.com" && url.contains("/oauth2/v2.0/token") {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({"token_type": "Bearer", "expires_in": 3600, "access_token": "tok-file"})
                    .to_string()
                    .into_bytes(),
            );
        }

        if host == "smba.trafficmanager.net" && url.contains("/v3/attachments/media-voice-1/") {
            return (
                200,
                vec![("Content-Type".into(), "audio/ogg; codecs=opus".into())],
                b"OGG-VOICE-BYTES".to_vec(),
            );
        }

        if host == "contoso.sharepoint.com" || host == "contoso-my.sharepoint.com" {
            if url.starts_with("/sites/eng/_api/web/sitegroups(7)/users") {
                let owners_only = bg.lock().map(|s| s.channel_owners_only).unwrap_or(false);
                let claim = if owners_only {
                    format!("c:0o.c|federateddirectoryclaimprovider|{TEAM_AAD_ID}_o")
                } else {
                    format!("c:0o.c|federateddirectoryclaimprovider|{TEAM_AAD_ID}")
                };
                return (
                    200,
                    vec![("Content-Type".into(), "application/json".into())],
                    json!({
                        "value": [{
                            "Id": 101,
                            "LoginName": claim,
                            "PrincipalType": 4,
                            "IsHiddenInUI": false
                        }]
                    })
                    .to_string()
                    .into_bytes(),
                );
            }
            if url.starts_with("/storage/download/") {
                if let Ok(mut s) = bg.lock() {
                    if headers.iter().any(|(k, _)| k == "authorization") {
                        s.storage_auth_seen = true;
                    }
                    if headers.iter().any(|(k, _)| k == "cookie") {
                        s.storage_cookie_seen = true;
                    }
                    if s.unbounded_oversize {
                        return (
                            200,
                            vec![("Content-Type".into(), "application/octet-stream".into())],
                            vec![b'X'; 2048],
                        );
                    }
                }
                return (
                    200,
                    vec![(
                        "Content-Type".into(),
                        "application/pdf; charset=binary".into(),
                    )],
                    b"%PDF-1.7-VERIFIED".to_vec(),
                );
            }
        }

        if host != "graph.microsoft.com" {
            return (404, vec![], b"{}".to_vec());
        }

        if url.starts_with(&format!("/v1.0/users/{USER_ADA}/drive")) {
            let status = bg.lock().map(|s| s.sender_drive_status).unwrap_or(200);
            if status == 429 {
                return (
                    429,
                    vec![("Retry-After".into(), "15".into())],
                    b"{}".to_vec(),
                );
            }
            if status != 0 && status != 200 {
                return (status, vec![], b"{}".to_vec());
            }
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "id": "drive-ada",
                    "webUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents",
                    "driveType": "business",
                    "owner": {"user": {"id": USER_ADA}}
                })
                .to_string()
                .into_bytes(),
            );
        }

        if url.contains(&format!(
            "/v1.0/teams/{TEAM_AAD_ID}/channels/19%3Achan%40thread.tacv2/filesFolder"
        )) {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "id": "folder-general",
                    "name": "General",
                    "webUrl": "https://contoso.sharepoint.com/sites/eng/Shared%20Documents/General",
                    "parentReference": {
                        "driveId": "drive-chan",
                        "siteId": format!("contoso.sharepoint.com,{SITE_GUID},66666666-6666-4666-8666-666666666666")
                    }
                })
                .to_string()
                .into_bytes(),
            );
        }

        if url.contains("/hostedContents/hc-img-1/$value") {
            return (
                200,
                vec![("Content-Type".into(), "image/png".into())],
                b"PNG-HOSTED".to_vec(),
            );
        }

        if url.starts_with(&format!("/v1.0/drives/drive-ada/items/{FILE_UNIQUE_GUID}")) {
            let status = bg.lock().map(|s| s.personal_id_status).unwrap_or(200);
            if status != 0 && status != 200 {
                return (status, vec![], b"{}".to_vec());
            }
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "id": "opaque-item-1",
                    "name": "budget.pdf",
                    "size": 17,
                    "eTag": "\"v1\"",
                    "cTag": "\"c1\"",
                    "webUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/Microsoft%20Teams%20Chat%20Files/budget.pdf",
                    "file": {"mimeType": "application/pdf"},
                    "parentReference": {"driveId": "drive-ada"},
                    "sharepointIds": {"listItemUniqueId": FILE_UNIQUE_GUID}
                })
                .to_string()
                .into_bytes(),
            );
        }
        if url.starts_with(
            "/v1.0/drives/drive-ada/root:/Microsoft%20Teams%20Chat%20Files/budget.pdf:",
        ) {
            let guid = bg
                .lock()
                .map(|s| s.personal_path_guid.clone())
                .unwrap_or_else(|_| FILE_UNIQUE_GUID.to_owned());
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "id": "opaque-item-1",
                    "name": "budget.pdf",
                    "size": 17,
                    "eTag": "\"v1\"",
                    "cTag": "\"c1\"",
                    "webUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/Microsoft%20Teams%20Chat%20Files/budget.pdf",
                    "file": {"mimeType": "application/pdf"},
                    "parentReference": {"driveId": "drive-ada"},
                    "sharepointIds": {"listItemUniqueId": guid}
                })
                .to_string()
                .into_bytes(),
            );
        }
        if url.starts_with("/v1.0/drives/drive-ada/items/opaque-item-1/permissions") {
            let (with_clara, expired) = bg
                .lock()
                .map(|s| (s.group_shared_with_clara, s.group_link_expired))
                .unwrap_or((false, false));
            let mut perms = vec![json!({
                "id": "p-bram",
                "roles": ["read"],
                "grantedToV2": {"user": {"id": USER_BRAM}}
            })];
            if with_clara {
                let mut clara_perm = json!({
                    "id": "p-clara",
                    "roles": ["read"],
                    "grantedToV2": {"user": {"id": USER_CLARA}}
                });
                if expired && let Some(obj) = clara_perm.as_object_mut() {
                    obj.insert(
                        "expirationDateTime".to_owned(),
                        json!("2026-12-10T09:00:00Z"),
                    );
                }
                perms.push(clara_perm);
            }
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({"value": perms}).to_string().into_bytes(),
            );
        }
        if url.starts_with("/v1.0/drives/drive-ada/items/opaque-item-1/content") {
            if let Ok(mut s) = bg.lock() {
                s.content_reads += 1;
            }
            return (
                302,
                vec![(
                    "Location".into(),
                    "https://contoso-my.sharepoint.com/storage/download/opaque-item-1?sig=temp"
                        .into(),
                )],
                Vec::new(),
            );
        }
        if url.starts_with("/v1.0/drives/drive-ada/items/opaque-item-1") {
            let etag = bg
                .lock()
                .map(|s| s.personal_etag_on_recheck.clone())
                .unwrap_or_else(|_| "\"v1\"".to_owned());
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "id": "opaque-item-1",
                    "name": "budget.pdf",
                    "size": 17,
                    "eTag": etag,
                    "cTag": "\"c1\"",
                    "webUrl": "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/Microsoft%20Teams%20Chat%20Files/budget.pdf",
                    "file": {"mimeType": "application/pdf"},
                    "parentReference": {"driveId": "drive-ada"},
                    "sharepointIds": {"listItemUniqueId": FILE_UNIQUE_GUID}
                })
                .to_string()
                .into_bytes(),
            );
        }

        if url.starts_with("/v1.0/drives/drive-chan/items/chan-item-1/permissions") {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "value": [{
                        "id": "p-sitegroup",
                        "roles": ["read"],
                        "grantedToV2": {
                            "siteGroup": {"id": "7", "loginName": "Engineering Members"}
                        }
                    }]
                })
                .to_string()
                .into_bytes(),
            );
        }
        if url.starts_with("/v1.0/drives/drive-chan/items/chan-item-1/content") {
            if let Ok(mut s) = bg.lock() {
                s.content_reads += 1;
            }
            return (
                302,
                vec![(
                    "Location".into(),
                    "https://contoso.sharepoint.com/storage/download/chan-item-1?sig=temp".into(),
                )],
                Vec::new(),
            );
        }
        if url.starts_with("/v1.0/drives/drive-chan/items/chan-item-1") {
            let status = bg.lock().map(|s| s.channel_item_status).unwrap_or(200);
            if status != 0 && status != 200 {
                return (status, vec![], b"{}".to_vec());
            }
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "id": "chan-item-1",
                    "name": "q4-plan.pdf",
                    "size": 17,
                    "eTag": "\"cv1\"",
                    "cTag": "\"cc1\"",
                    "webUrl": "https://contoso.sharepoint.com/sites/eng/Shared%20Documents/General/q4-plan.pdf",
                    "file": {"mimeType": "application/pdf"},
                    "parentReference": {
                        "driveId": "drive-chan",
                        "siteId": format!("contoso.sharepoint.com,{SITE_GUID},66666666-6666-4666-8666-666666666666")
                    }
                })
                .to_string()
                .into_bytes(),
            );
        }

        if url.starts_with("/v1.0/chats/19%3Agroup%40thread.v2/members") {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "value": [
                        {"id": "m1", "userId": USER_ADA, "tenantId": TENANT_ID},
                        {"id": "m2", "userId": USER_BRAM, "tenantId": TENANT_ID},
                        {"id": "m3", "userId": USER_CLARA, "tenantId": TENANT_ID}
                    ]
                })
                .to_string()
                .into_bytes(),
            );
        }
        if url.starts_with(&format!(
            "/v1.0/teams/{TEAM_AAD_ID}/channels/19%3Achan%40thread.tacv2/members"
        )) {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "value": [
                        {"id": "cm1", "userId": USER_ADA, "tenantId": TENANT_ID},
                        {"id": "cm2", "userId": USER_BRAM, "tenantId": TENANT_ID}
                    ]
                })
                .to_string()
                .into_bytes(),
            );
        }
        if url.starts_with(&format!("/v1.0/groups/{TEAM_AAD_ID}/members")) {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "value": [
                        {"id": USER_ADA, "@odata.type": "#microsoft.graph.user"},
                        {"id": USER_BRAM, "@odata.type": "#microsoft.graph.user"}
                    ]
                })
                .to_string()
                .into_bytes(),
            );
        }
        if url.starts_with(&format!("/v1.0/groups/{TEAM_AAD_ID}/owners")) {
            return (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                json!({
                    "value": [
                        {"id": USER_ADA, "@odata.type": "#microsoft.graph.user"}
                    ]
                })
                .to_string()
                .into_bytes(),
            );
        }

        (404, vec![], b"{}".to_vec())
    }))
}

fn personal_dest() -> TeamsDestination {
    TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        target: TeamsTarget::Personal {
            chat_id: "a:personal-ada".to_owned(),
        },
        reply_to_activity_id: "act-p-1".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        tenant_id: TENANT_ID.to_owned(),
    }
}

fn personal_att() -> Attachment {
    Attachment {
        id: FILE_UNIQUE_GUID.to_owned(),
        name: "budget.pdf".to_owned(),
        media_type: "application/pdf".to_owned(),
        size: None,
        locator: Some(
            "https://contoso-my.sharepoint.com/personal/ada_contoso_com/Documents/Microsoft%20Teams%20Chat%20Files/budget.pdf"
                .to_owned(),
        ),
    }
}

fn group_dest() -> TeamsDestination {
    TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        target: TeamsTarget::GroupChat {
            chat_id: "19:group@thread.v2".to_owned(),
        },
        reply_to_activity_id: "act-g-1".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        tenant_id: TENANT_ID.to_owned(),
    }
}

fn channel_dest() -> TeamsDestination {
    TeamsDestination {
        service_url: "https://smba.trafficmanager.net/emea".to_owned(),
        target: TeamsTarget::Channel {
            team_id: "19:team@thread.tacv2".to_owned(),
            team_aad_group_id: Some(TEAM_AAD_ID.to_owned()),
            channel_id: "19:chan@thread.tacv2".to_owned(),
            thread_root_id: "17000001".to_owned(),
        },
        reply_to_activity_id: "17000005".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        tenant_id: TENANT_ID.to_owned(),
    }
}

fn default_state() -> Arc<Mutex<FileFixtureState>> {
    Arc::new(Mutex::new(FileFixtureState {
        personal_id_status: 200,
        personal_path_guid: FILE_UNIQUE_GUID.to_owned(),
        personal_etag_on_recheck: "\"v1\"".to_owned(),
        sender_drive_status: 200,
        channel_item_status: 200,
        ..Default::default()
    }))
}

#[tokio::test]
async fn mismatched_registration_binding_refuses_before_provider_call() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    let server = start_file_fixture(state)?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;

    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_dest())?;
    let wrong_ctx = RequestContext::new(
        Some("teams:app_id=other&tenant_id=other"),
        Some(&personal_ref),
    );
    let err = conn
        .fetch_attachment(
            "a:personal-ada",
            "act-p-1",
            &personal_att(),
            1024,
            wrong_ctx,
        )
        .await
        .expect_err("wrong registration must refuse");
    assert_eq!(err, AttachmentFetchError::NotPermitted);
    assert_eq!(server.hits.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn personal_file_fetches_via_redirect_stripping_auth_and_cookies() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    let server = start_file_fixture(Arc::clone(&state))?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;

    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_dest())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));
    let fetched = conn
        .fetch_attachment(
            "a:personal-ada",
            "act-p-1",
            &personal_att(),
            1024,
            personal_ctx,
        )
        .await?;
    assert_eq!(fetched.bytes, b"%PDF-1.7-VERIFIED");
    assert_eq!(fetched.media_type.as_deref(), Some("application/pdf"));
    let s = state.lock().map_err(|_| std::io::Error::other("lock"))?;
    assert!(!s.storage_auth_seen);
    assert!(!s.storage_cookie_seen);
    Ok(())
}

#[tokio::test]
async fn personal_path_fallback_accepts_matching_guid_on_404() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    state
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?
        .personal_id_status = 404;
    let server = start_file_fixture(state)?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_dest())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));

    let fetched_path = conn
        .fetch_attachment(
            "a:personal-ada",
            "act-p-1",
            &personal_att(),
            1024,
            personal_ctx,
        )
        .await?;
    assert_eq!(fetched_path.bytes, b"%PDF-1.7-VERIFIED");
    Ok(())
}

#[tokio::test]
async fn personal_path_fallback_rejects_mismatched_guid_without_content_read() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    {
        let mut s = state.lock().map_err(|_| std::io::Error::other("lock"))?;
        s.personal_id_status = 404;
        s.personal_path_guid = OTHER_UNIQUE_GUID.to_owned();
    }
    let server = start_file_fixture(Arc::clone(&state))?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_dest())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));

    assert_eq!(
        conn.fetch_attachment(
            "a:personal-ada",
            "act-p-1",
            &personal_att(),
            1024,
            personal_ctx
        )
        .await,
        Err(AttachmentFetchError::NotPermitted)
    );
    assert_eq!(
        state
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .content_reads,
        0
    );
    Ok(())
}

#[tokio::test]
async fn personal_id_lookup_403_refuses_without_path_fallback() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    state
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?
        .personal_id_status = 403;
    let server = start_file_fixture(Arc::clone(&state))?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_dest())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));

    assert_eq!(
        conn.fetch_attachment(
            "a:personal-ada",
            "act-p-1",
            &personal_att(),
            1024,
            personal_ctx
        )
        .await,
        Err(AttachmentFetchError::NotPermitted)
    );
    assert_eq!(
        state
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .content_reads,
        0
    );
    Ok(())
}

#[tokio::test]
async fn post_capture_etag_drift_refuses_without_content_read() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    state
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?
        .personal_etag_on_recheck = "\"v2-replaced\"".to_owned();
    let server = start_file_fixture(Arc::clone(&state))?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_dest())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));

    assert_eq!(
        conn.fetch_attachment(
            "a:personal-ada",
            "act-p-1",
            &personal_att(),
            1024,
            personal_ctx
        )
        .await,
        Err(AttachmentFetchError::NotPermitted)
    );
    assert_eq!(
        state
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .content_reads,
        0
    );
    Ok(())
}

#[tokio::test]
async fn oversize_file_content_returns_too_large() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    state
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?
        .unbounded_oversize = true;
    let server = start_file_fixture(state)?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;
    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_dest())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));

    assert_eq!(
        conn.fetch_attachment(
            "a:personal-ada",
            "act-p-1",
            &personal_att(),
            512,
            personal_ctx
        )
        .await,
        Err(AttachmentFetchError::TooLarge)
    );
    Ok(())
}

#[tokio::test]
async fn group_chat_file_requires_complete_unexpired_audience_coverage() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    let server = start_file_fixture(Arc::clone(&state))?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;

    let group_ref = make_reply_ref(&reg, "19:group@thread.v2", now, &group_dest())?;
    let group_ctx = RequestContext::new(Some(&reg), Some(&group_ref));
    let att = personal_att();

    // Clara missing from grants -> NotPermitted with 0 content reads.
    assert_eq!(
        conn.fetch_attachment("19:group@thread.v2", "act-g-1", &att, 1024, group_ctx)
            .await,
        Err(AttachmentFetchError::NotPermitted)
    );
    assert_eq!(
        state
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .content_reads,
        0
    );

    // Expired grant for Clara -> NotPermitted with 0 content reads.
    {
        let mut s = state.lock().map_err(|_| std::io::Error::other("lock"))?;
        s.group_shared_with_clara = true;
        s.group_link_expired = true;
    }
    assert_eq!(
        conn.fetch_attachment("19:group@thread.v2", "act-g-1", &att, 1024, group_ctx)
            .await,
        Err(AttachmentFetchError::NotPermitted)
    );
    assert_eq!(
        state
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .content_reads,
        0
    );

    // Active grant covering all members succeeds.
    state
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?
        .group_link_expired = false;
    let group_ok = conn
        .fetch_attachment("19:group@thread.v2", "act-g-1", &att, 1024, group_ctx)
        .await?;
    assert_eq!(group_ok.bytes, b"%PDF-1.7-VERIFIED");
    Ok(())
}

#[tokio::test]
async fn channel_site_group_accepts_members_claim() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    let server = start_file_fixture(state)?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;

    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &channel_dest())?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));
    let chan_att = Attachment {
        id: "chan-item-1".to_owned(),
        name: "q4-plan.pdf".to_owned(),
        media_type: "application/pdf".to_owned(),
        size: None,
        locator: Some(
            "https://contoso.sharepoint.com/sites/eng/Shared%20Documents/General/q4-plan.pdf"
                .to_owned(),
        ),
    };

    let chan_ok = conn
        .fetch_attachment(chan_conv, "17000005", &chan_att, 1024, chan_ctx)
        .await?;
    assert_eq!(chan_ok.bytes, b"%PDF-1.7-VERIFIED");
    Ok(())
}

#[tokio::test]
async fn channel_site_group_refuses_owners_only_claim_without_content_read() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    state
        .lock()
        .map_err(|_| std::io::Error::other("lock"))?
        .channel_owners_only = true;
    let server = start_file_fixture(Arc::clone(&state))?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;

    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &channel_dest())?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));
    let chan_att = Attachment {
        id: "chan-item-1".to_owned(),
        name: "q4-plan.pdf".to_owned(),
        media_type: "application/pdf".to_owned(),
        size: None,
        locator: Some(
            "https://contoso.sharepoint.com/sites/eng/Shared%20Documents/General/q4-plan.pdf"
                .to_owned(),
        ),
    };

    assert_eq!(
        conn.fetch_attachment(chan_conv, "17000005", &chan_att, 1024, chan_ctx)
            .await,
        Err(AttachmentFetchError::NotPermitted)
    );
    assert_eq!(
        state
            .lock()
            .map_err(|_| std::io::Error::other("lock"))?
            .content_reads,
        0
    );
    Ok(())
}

#[tokio::test]
async fn channel_hosted_content_normalizes_media_type() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let server = start_file_fixture(default_state())?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;

    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &channel_dest())?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));
    let hosted_att = Attachment {
        id: "hc-img-1".to_owned(),
        name: "hosted-hc-img-1".to_owned(),
        media_type: "image/png".to_owned(),
        size: None,
        locator: Some(format!(
            "teams-hosted:{TEAM_AAD_ID}|19:chan@thread.tacv2|17000001|17000005|hc-img-1"
        )),
    };
    let hosted_ok = conn
        .fetch_attachment(chan_conv, "17000005", &hosted_att, 1024, chan_ctx)
        .await?;
    assert_eq!(hosted_ok.bytes, b"PNG-HOSTED");
    assert_eq!(hosted_ok.media_type.as_deref(), Some("image/png"));
    Ok(())
}

#[tokio::test]
async fn connector_media_download_normalizes_media_type() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let server = start_file_fixture(default_state())?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::OneShot)?;

    let personal_ref = make_reply_ref(&reg, "a:personal-ada", now, &personal_dest())?;
    let personal_ctx = RequestContext::new(Some(&reg), Some(&personal_ref));
    let voice_att = Attachment {
        id: "media-voice-1".to_owned(),
        name: "note.ogg".to_owned(),
        media_type: "audio/ogg".to_owned(),
        size: None,
        locator: Some("teams-media:media-voice-1".to_owned()),
    };
    let voice_ok = conn
        .fetch_attachment("a:personal-ada", "act-p-1", &voice_att, 1024, personal_ctx)
        .await?;
    assert_eq!(voice_ok.bytes, b"OGG-VOICE-BYTES");
    assert_eq!(voice_ok.media_type.as_deref(), Some("audio/ogg"));
    Ok(())
}

#[tokio::test]
async fn channel_sender_drive_fallback_propagates_transient_outage() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    {
        let mut s = state.lock().map_err(|_| std::io::Error::other("lock"))?;
        s.channel_item_status = 404;
        s.sender_drive_status = 429;
    }
    let server = start_file_fixture(state)?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::LongLived)?;

    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &channel_dest())?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));
    let chan_att = Attachment {
        id: "chan-item-1".to_owned(),
        name: "q4-plan.pdf".to_owned(),
        media_type: "application/pdf".to_owned(),
        size: None,
        locator: None,
    };

    let err = conn
        .fetch_attachment(chan_conv, "17000005", &chan_att, 1024, chan_ctx)
        .await;
    assert!(matches!(
        err,
        Err(AttachmentFetchError::Unavailable(ref e)) if e.wait.is_some()
    ));
    Ok(())
}

#[tokio::test]
async fn channel_attachment_fetch_returns_unavailable_during_active_gate_cooldown() -> TestResult {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();
    let pem = generate_rsa_pkcs8_pem()?;
    let state = default_state();
    {
        let mut s = state.lock().map_err(|_| std::io::Error::other("lock"))?;
        s.channel_item_status = 404;
        s.sender_drive_status = 429;
    }
    let server = start_file_fixture(state)?;
    let conn = make_connector(&server.base_url, now, true, &pem, CallMode::LongLived)?;

    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_ref = make_reply_ref(&reg, chan_conv, now, &channel_dest())?;
    let chan_ctx = RequestContext::new(Some(&reg), Some(&chan_ref));
    let chan_att = Attachment {
        id: "chan-item-1".to_owned(),
        name: "q4-plan.pdf".to_owned(),
        media_type: "application/pdf".to_owned(),
        size: None,
        locator: None,
    };

    // Prime the outside Gate cooldown via the initial 429 response.
    let _ = conn
        .fetch_attachment(chan_conv, "17000005", &chan_att, 1024, chan_ctx)
        .await;

    // A subsequent call during active Gate cooldown fails closed as Unavailable, never NotPermitted.
    let during_cooldown = conn
        .fetch_attachment(chan_conv, "17000005", &chan_att, 1024, chan_ctx)
        .await;
    assert!(matches!(
        during_cooldown,
        Err(AttachmentFetchError::Unavailable(ref e)) if e.wait.is_some()
    ));
    Ok(())
}
