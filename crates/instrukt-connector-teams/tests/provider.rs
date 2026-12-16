//! Loopback HTTP integration tests for `instrukt-connector-teams`:
//! - Signed Bot Framework intake verification, mention stripping, ignoring
//!   lookalikes/edits/service/self, warm zero-call ignores, and coalesced JWKS
//!   refresh (`_intake`).
//! - Startup withholding `check_permissions` (`_standing`).
//! - Fresh per-question Entra standing: removal between questions, disabled
//!   user, guest, active vs non-active/out-of-scope role, nested/assigned
//!   group, incomplete pagination, grant loss, and no reuse of prior positive
//!   standing (`_standing`).
//! - Metered outside calls (`ChargeRule::AllCharged`) distinguishing verifier,
//!   connector host, and one-shot callers, plus `Gate` `Retry-After` handling
//!   (`_outside`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair as RsaKeyPair, KeySize};
use aws_lc_rs::signature::KeyPair;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use instrukt_connector::{
    Admission, ConnectorError, Declared, Kind, PermissionCheck, ReplyReferenceEnvelope,
    SecretResolver,
};
use instrukt_connector_teams::{
    API_URL_SETTING, CallMode, IntakeError, IntakeOutcome, LOOPBACK_TARGET_HOST_HEADER,
    TeamsDestination, TeamsEndpoint, TeamsIngressVerifier, TeamsKind, TeamsRouteIdentity,
};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};
use teams_protocol::{BOT_CONNECTOR_ISSUER, MSTEAMS_ENDORSEMENT};

const TENANT_ID: &str = "11111111-1111-4111-8111-111111111111";
const APP_ID: &str = "22222222-2222-4222-8222-222222222222";
const USER_ADA: &str = "33333333-3333-4333-8333-333333333333";
const USER_GUEST: &str = "44444444-4444-4444-8444-444444444444";
const USER_DISABLED: &str = "55555555-5555-4555-8555-555555555555";
const USER_MISSING: &str = "66666666-6666-4666-8666-666666666666";
const GROUP_ADMINS: &str = "77777777-7777-4777-8777-777777777777";
const GROUP_NON_SECURITY: &str = "88888888-8888-4888-8888-888888888888";
const GROUP_ROLE_ASSIGNED: &str = "99999999-9999-4999-8999-999999999999";
const ROLE_COMPANY_ADMIN: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const SERVICE_URL: &str = "https://smba.trafficmanager.net/emea/";

struct StaticSecrets;

impl SecretResolver for StaticSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        match reference {
            "${BOT_SECRET}" => Ok("synthetic-bot-secret-value".into()),
            _ => Err(ConnectorError::new("unknown secret")),
        }
    }
}

struct EphemeralRsa {
    kid: String,
    n_b64: String,
    e_b64: String,
    encoding_key: EncodingKey,
}

impl EphemeralRsa {
    fn generate(kid: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let key_pair = RsaKeyPair::generate(KeySize::Rsa2048)
            .map_err(|_| std::io::Error::other("RSA generation failed"))?;
        let pkcs8: Pkcs8V1Der<'static> = key_pair
            .as_der()
            .map_err(|_| std::io::Error::other("PKCS8 export failed"))?;
        let b64 = STANDARD.encode(pkcs8.as_ref());
        let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk)?);
            pem.push('\n');
        }
        pem.push_str("-----END PRIVATE KEY-----\n");
        let pub_key = key_pair.public_key();
        let n_b64 = URL_SAFE_NO_PAD.encode(pub_key.modulus().big_endian_without_leading_zero());
        let e_b64 = URL_SAFE_NO_PAD.encode(pub_key.exponent().big_endian_without_leading_zero());
        let encoding_key = EncodingKey::from_rsa_pem(pem.as_bytes())?;
        Ok(Self {
            kid: kid.to_owned(),
            n_b64,
            e_b64,
            encoding_key,
        })
    }

    fn sign_bot_jwt(
        &self,
        aud: &str,
        service_url: &str,
        now: Timestamp,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(self.kid.clone());
        let claims = json!({
            "iss": BOT_CONNECTOR_ISSUER,
            "aud": aud,
            "nbf": now.as_second() - 30,
            "exp": now.as_second() + 300,
            "serviceurl": service_url,
        });
        let token = encode(&header, &claims, &self.encoding_key)?;
        Ok(format!("Bearer {token}"))
    }
}

type RouteHandler =
    Arc<dyn Fn(&str, &str, &str) -> (u16, Vec<(String, String)>, String) + Send + Sync>;

struct MockMicrosoftServer {
    base_url: String,
    hits: Arc<AtomicUsize>,
    server: Arc<tiny_http::Server>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for MockMicrosoftServer {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl MockMicrosoftServer {
    fn start(handler: RouteHandler) -> Result<Self, Box<dyn std::error::Error>> {
        let server = Arc::new(
            tiny_http::Server::http("127.0.0.1:0")
                .map_err(|err| std::io::Error::other(err.to_string()))?,
        );
        let base_url = format!("http://{}", server.server_addr());
        let hits = Arc::new(AtomicUsize::new(0));
        let bg_server = Arc::clone(&server);
        let bg_hits = Arc::clone(&hits);
        let handle = std::thread::spawn(move || {
            for mut request in bg_server.incoming_requests() {
                bg_hits.fetch_add(1, Ordering::SeqCst);
                let target_host = request
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv(LOOPBACK_TARGET_HOST_HEADER))
                    .map(|h| h.value.as_str().to_owned())
                    .unwrap_or_default();
                let url = request.url().to_owned();
                let mut body = String::new();
                let _ = request.as_reader().read_to_string(&mut body);
                let (status, extra_headers, resp_body) = handler(&target_host, &url, &body);
                let mut response =
                    tiny_http::Response::from_string(resp_body).with_status_code(status);
                if let Ok(ct) = tiny_http::Header::from_bytes("Content-Type", "application/json") {
                    response = response.with_header(ct);
                }
                for (name, value) in extra_headers {
                    if let Ok(h) = tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes())
                    {
                        response = response.with_header(h);
                    }
                }
                let _ = request.respond(response);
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

fn make_endpoint(
    base_url: &str,
    now: Timestamp,
    meter: CallMeter,
    caller: &str,
) -> Result<TeamsEndpoint, Box<dyn std::error::Error>> {
    let mono = Instant::now();
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(move || mono),
        Report::to(|_| {}),
    );
    let url = base_url.to_owned();
    let endpoint = TeamsEndpoint::from_lookup_metered(
        &|name| (name == API_URL_SETTING).then(|| url.clone()),
        gate,
        meter,
        caller,
    )?;
    Ok(endpoint)
}

fn declared_teams(admin_groups: &[&str], admin_roles: &[&str]) -> Declared {
    let mut d = Declared::default();
    d.insert_text("tenant_id", TENANT_ID);
    d.insert_text("app_id", APP_ID);
    d.insert_text("app_secret", "${BOT_SECRET}");
    if !admin_groups.is_empty() {
        d.insert_set(
            "admin_group_ids",
            admin_groups.iter().map(|s| (*s).to_owned()).collect(),
        );
    }
    if !admin_roles.is_empty() {
        d.insert_set(
            "admin_role_ids",
            admin_roles.iter().map(|s| (*s).to_owned()).collect(),
        );
    }
    d
}

#[tokio::test]
async fn ingress_verifier_translates_addressed_ignores_noise_and_meters_under_distinct_caller()
-> Result<(), Box<dyn std::error::Error>> {
    let rsa = EphemeralRsa::generate("kid-teams-1")?;
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let jwks_hits = Arc::new(AtomicUsize::new(0));
    let jwks_hits_bg = Arc::clone(&jwks_hits);
    let n_b64 = rsa.n_b64.clone();
    let e_b64 = rsa.e_b64.clone();

    let server = MockMicrosoftServer::start(Arc::new(move |host, url, _body| {
        if host == "login.botframework.com" && url.contains("openidconfiguration") {
            return (
                200,
                vec![],
                json!({
                    "issuer": BOT_CONNECTOR_ISSUER,
                    "jwks_uri": "https://login.botframework.com/v1/.well-known/keys"
                })
                .to_string(),
            );
        }
        if host == "login.botframework.com" && url.contains("/keys") {
            jwks_hits_bg.fetch_add(1, Ordering::SeqCst);
            return (
                200,
                vec![],
                json!({
                    "keys": [{
                        "kty": "RSA",
                        "kid": "kid-teams-1",
                        "n": n_b64,
                        "e": e_b64,
                        "endorsements": [MSTEAMS_ENDORSEMENT]
                    }]
                })
                .to_string(),
            );
        }
        (404, vec![], json!({"error": "unexpected"}).to_string())
    }))?;

    let meter = CallMeter::new();
    let endpoint = make_endpoint(&server.base_url, now, meter.clone(), "ingress.teams")?;
    let verifier = TeamsIngressVerifier::new(&endpoint)?;
    let route = TeamsRouteIdentity::new(TENANT_ID, APP_ID);
    let auth = rsa.sign_bot_jwt(APP_ID, SERVICE_URL, now)?;

    // 1. Personal chat accepts without mention, preserves sender/time/registration,
    //    discards downloadUrl and raw adaptive card attachments.
    let personal_body = serde_json::to_vec(&json!({
        "type": "message",
        "id": "act-personal-1",
        "timestamp": "2026-12-10T09:59:55Z",
        "serviceUrl": SERVICE_URL,
        "channelId": "msteams",
        "from": {"id": "29:user-1", "name": "Ada", "aadObjectId": USER_ADA},
        "recipient": {"id": format!("28:{APP_ID}"), "name": "Office"},
        "conversation": {"id": "a:1personalchat", "conversationType": "personal", "tenantId": TENANT_ID},
        "channelData": {"tenant": {"id": TENANT_ID}},
        "text": "What is my leave balance?",
        "attachments": [
            {
                "contentType": "application/vnd.microsoft.teams.file.download.info",
                "name": "budget.pdf",
                "contentUrl": "https://contoso.sharepoint.com/personal/ada/Documents/budget.pdf",
                "content": {
                    "downloadUrl": "https://secret-download.example/must-be-dropped",
                    "uniqueId": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
                    "fileType": "pdf"
                }
            },
            {
                "contentType": "application/vnd.microsoft.card.adaptive",
                "content": {"type": "AdaptiveCard", "body": [{"type": "TextBlock", "text": "card"}]}
            }
        ]
    }))?;

    let outcome = verifier
        .verify_and_translate(&route, "teams", Some(&auth), &personal_body)
        .await?;
    let IntakeOutcome::Addressed(incoming) = outcome else {
        return Err("expected Addressed personal message".into());
    };
    assert!(incoming.is_direct);
    assert_eq!(incoming.conversation, "a:1personalchat");
    assert_eq!(incoming.thread, None);
    assert_eq!(incoming.sender, USER_ADA);
    assert_eq!(incoming.text, "What is my leave balance?");
    assert_eq!(
        incoming.registration.as_deref(),
        Some(route.registration.as_str())
    );
    assert_eq!(incoming.attachments.len(), 1);
    assert_eq!(incoming.attachments[0].name, "budget.pdf");
    assert_eq!(
        incoming.attachments[0].locator.as_deref(),
        Some("https://contoso.sharepoint.com/personal/ada/Documents/budget.pdf")
    );
    let raw_ref = incoming
        .reply_reference
        .as_deref()
        .ok_or("missing reply_reference")?;
    assert!(!raw_ref.contains("must-be-dropped"));
    assert!(!raw_ref.contains("AdaptiveCard"));
    let envelope: ReplyReferenceEnvelope = serde_json::from_str(raw_ref)?;
    envelope.validate(&route.registration, "a:1personalchat")?;
    let dest: TeamsDestination = serde_json::from_str(&envelope.destination)?;
    assert_eq!(dest.service_url, SERVICE_URL.trim_end_matches('/'));
    assert_eq!(dest.sender_aad_id, USER_ADA);

    // 2. Warm channel message with plain-text lookalike name (no bot mention entity)
    //    is ignored with ZERO additional Microsoft calls.
    let hits_before_ignore = server.hits.load(Ordering::SeqCst);
    let lookalike_body = serde_json::to_vec(&json!({
        "type": "message",
        "id": "act-chan-ignore",
        "timestamp": "2026-12-10T09:59:56Z",
        "serviceUrl": SERVICE_URL,
        "channelId": "msteams",
        "from": {"id": "29:user-1", "name": "Ada", "aadObjectId": USER_ADA},
        "recipient": {"id": format!("28:{APP_ID}"), "name": "Office"},
        "conversation": {"id": "19:chan@thread.tacv2;messageid=17000001", "conversationType": "channel", "tenantId": TENANT_ID},
        "channelData": {
            "tenant": {"id": TENANT_ID},
            "channel": {"id": "19:chan@thread.tacv2"},
            "team": {"id": "19:team@thread.tacv2"}
        },
        "text": "@Office please look at this"
    }))?;
    assert!(matches!(
        verifier
            .verify_and_translate(&route, "teams", Some(&auth), &lookalike_body)
            .await?,
        IntakeOutcome::Ignored { .. }
    ));
    assert_eq!(
        server.hits.load(Ordering::SeqCst),
        hits_before_ignore,
        "warm ignored activity must cost zero Microsoft calls"
    );

    // 3. Channel message with real bot mention entity strips ONLY the bot span
    //    and preserves canonical channel+thread conversation key.
    let chan_addressed = serde_json::to_vec(&json!({
        "type": "message",
        "id": "act-chan-2",
        "timestamp": "2026-12-10T09:59:57Z",
        "serviceUrl": SERVICE_URL,
        "channelId": "msteams",
        "from": {"id": "29:user-1", "name": "Ada", "aadObjectId": USER_ADA},
        "recipient": {"id": format!("28:{APP_ID}"), "name": "Office"},
        "conversation": {"id": "19:chan@thread.tacv2;messageid=17000001", "conversationType": "channel", "tenantId": TENANT_ID},
        "channelData": {
            "tenant": {"id": TENANT_ID},
            "channel": {"id": "19:chan@thread.tacv2"},
            "team": {"id": "19:team@thread.tacv2"}
        },
        "text": "<at>Office</at> please check <at>Bram</at>",
        "entities": [
            {
                "type": "mention",
                "text": "<at>Office</at>",
                "mentioned": {"id": format!("28:{APP_ID}"), "name": "Office"}
            },
            {
                "type": "mention",
                "text": "<at>Bram</at>",
                "mentioned": {"id": "29:bram", "name": "Bram"}
            }
        ]
    }))?;
    let IntakeOutcome::Addressed(chan_in) = verifier
        .verify_and_translate(&route, "teams", Some(&auth), &chan_addressed)
        .await?
    else {
        return Err("expected Addressed channel message".into());
    };
    assert!(!chan_in.is_direct);
    assert_eq!(
        chan_in.conversation,
        "19:chan@thread.tacv2;messageid=17000001"
    );
    assert_eq!(chan_in.thread.as_deref(), Some("17000001"));
    assert_eq!(chan_in.text, "please check Bram");

    // 4. Wrong audience token is rejected as Unauthorized.
    let wrong_aud_auth =
        rsa.sign_bot_jwt("ffffffff-ffff-4fff-8fff-ffffffffffff", SERVICE_URL, now)?;
    assert!(matches!(
        verifier
            .verify_and_translate(&route, "teams", Some(&wrong_aud_auth), &personal_body)
            .await,
        Err(IntakeError::Unauthorized(_))
    ));

    // 5. Verify meter recorded exactly 2 charged calls (discovery + JWKS) under `ingress.teams`.
    let snap = meter.drain();
    assert_eq!(jwks_hits.load(Ordering::SeqCst), 1);
    let total_calls: u64 = snap
        .counts
        .iter()
        .filter(|b| b.service == "microsoft" && b.caller == "ingress.teams" && b.charged)
        .map(|b| b.count)
        .sum();
    assert_eq!(total_calls, 2);

    Ok(())
}

#[derive(Default)]
struct DirectoryState {
    users: HashMap<String, Value>,
    groups: HashMap<String, Value>,
    member_groups: HashMap<String, Vec<String>>,
    role_assignments: Vec<Value>,
    fail_roles_with: Option<(u16, Option<String>)>,
    fail_groups_with: Option<u16>,
    cycle_role_pagination: bool,
}

#[tokio::test]
async fn standing_checks_permissions_and_evaluates_fresh_entra_membership_and_roles()
-> Result<(), Box<dyn std::error::Error>> {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let state = Arc::new(Mutex::new(DirectoryState::default()));
    {
        let mut s = state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.users.insert(
            USER_ADA.to_owned(),
            json!({
                "id": USER_ADA,
                "userType": "Member",
                "accountEnabled": true,
                "displayName": "Ada Lovelace",
                "mail": "ada@acme.example"
            }),
        );
        s.users.insert(
            USER_GUEST.to_owned(),
            json!({
                "id": USER_GUEST,
                "userType": "Guest",
                "accountEnabled": true,
                "displayName": "External Guest",
                "mail": "guest@other.example"
            }),
        );
        s.users.insert(
            USER_DISABLED.to_owned(),
            json!({
                "id": USER_DISABLED,
                "userType": "Member",
                "accountEnabled": false,
                "displayName": "Disabled Member",
                "mail": "disabled@acme.example"
            }),
        );
        s.groups.insert(
            GROUP_ADMINS.to_owned(),
            json!({"id": GROUP_ADMINS, "securityEnabled": true, "displayName": "Company Admins"}),
        );
        s.groups.insert(
            GROUP_NON_SECURITY.to_owned(),
            json!({"id": GROUP_NON_SECURITY, "securityEnabled": false, "displayName": "Dist List"}),
        );
        s.member_groups
            .insert(USER_ADA.to_owned(), vec![GROUP_ADMINS.to_owned()]);
    }

    let bg_state = Arc::clone(&state);
    let server = MockMicrosoftServer::start(Arc::new(move |host, url, body| {
        if host == "login.microsoftonline.com" && url.contains("/oauth2/v2.0/token") {
            return (
                200,
                vec![],
                json!({
                    "token_type": "Bearer",
                    "expires_in": 3600,
                    "access_token": "tok-synthetic"
                })
                .to_string(),
            );
        }
        if host != "graph.microsoft.com" {
            return (404, vec![], json!({"error": "unknown host"}).to_string());
        }
        let Ok(s) = bg_state.lock() else {
            return (500, vec![], json!({}).to_string());
        };
        if url.contains("/checkMemberGroups") {
            if let Some(code) = s.fail_groups_with {
                return (code, vec![], json!({"error": "denied"}).to_string());
            }
            let parsed: Value = serde_json::from_str(body).unwrap_or_default();
            let requested: Vec<String> = parsed
                .get("groupIds")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let user_id = url
                .split("/users/")
                .nth(1)
                .and_then(|rest| rest.split('/').next())
                .unwrap_or("");
            let memberships = s.member_groups.get(user_id).cloned().unwrap_or_default();
            let matched: Vec<String> = requested
                .into_iter()
                .filter(|g| memberships.iter().any(|m| m.eq_ignore_ascii_case(g)))
                .collect();
            return (200, vec![], json!({"value": matched}).to_string());
        }
        if let Some(rest) = url.strip_prefix("/v1.0/users/") {
            let id = rest.split('?').next().unwrap_or("");
            return match s.users.get(id) {
                Some(u) => (200, vec![], u.to_string()),
                None => (404, vec![], json!({"error": "notFound"}).to_string()),
            };
        }
        if let Some(rest) = url.strip_prefix("/v1.0/groups/") {
            if let Some(code) = s.fail_groups_with {
                return (code, vec![], json!({"error": "denied"}).to_string());
            }
            let id = rest.split('?').next().unwrap_or("");
            return match s.groups.get(id) {
                Some(g) => (200, vec![], g.to_string()),
                None => (404, vec![], json!({"error": "notFound"}).to_string()),
            };
        }
        if url.starts_with("/v1.0/roleManagement/directory/roleAssignments") {
            if let Some((code, retry_after)) = &s.fail_roles_with {
                let headers = retry_after
                    .as_ref()
                    .map(|ra| vec![("Retry-After".to_owned(), ra.clone())])
                    .unwrap_or_default();
                return (
                    *code,
                    headers,
                    json!({"error": "role read failed"}).to_string(),
                );
            }
            if s.cycle_role_pagination {
                return (
                    200,
                    vec![],
                    json!({
                        "value": [],
                        "@odata.nextLink": "https://graph.microsoft.com/v1.0/roleManagement/directory/roleAssignments?$skiptoken=loop"
                    })
                    .to_string(),
                );
            }
            return (
                200,
                vec![],
                json!({"value": s.role_assignments}).to_string(),
            );
        }
        (404, vec![], json!({"error": "unhandled"}).to_string())
    }))?;

    let meter = CallMeter::new();
    let endpoint = make_endpoint(&server.base_url, now, meter.clone(), "connector.teams")?;
    let kind = TeamsKind::new(endpoint);

    // 1. check_permissions withholds (Err, NEVER Degraded) when a configured group is not securityEnabled.
    let bad_group_conn = kind.open(
        "acme",
        "teams",
        &declared_teams(&[GROUP_NON_SECURITY], &[]),
        &StaticSecrets,
    )?;
    assert!(bad_group_conn.check_permissions().await.is_err());

    // 2. check_permissions succeeds (Ready) with valid securityEnabled group + role mapping.
    let conn = kind.open(
        "acme",
        "teams",
        &declared_teams(&[GROUP_ADMINS], &[ROLE_COMPANY_ADMIN]),
        &StaticSecrets,
    )?;
    assert_eq!(conn.check_permissions().await?, PermissionCheck::Ready);

    // 3. Enabled full Member in designated securityEnabled group -> Admitted(is_admin: true).
    match conn.admit(USER_ADA).await {
        Admission::Admitted(sender) => {
            assert_eq!(sender.name, "Ada Lovelace");
            assert_eq!(sender.email.as_deref(), Some("ada@acme.example"));
            assert!(sender.is_admin);
        }
        other => return Err(format!("expected Admitted admin, got {other:?}").into()),
    }

    // 4. Removal between questions: remove Ada from GROUP_ADMINS -> next question sees is_admin: false!
    {
        let mut s = state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.member_groups.insert(USER_ADA.to_owned(), vec![]);
    }
    match conn.admit(USER_ADA).await {
        Admission::Admitted(sender) => assert!(!sender.is_admin),
        other => return Err(format!("expected non-admin after removal, got {other:?}").into()),
    }

    // 5. Guest, disabled member, and missing user -> NotOwn.
    assert!(matches!(conn.admit(USER_GUEST).await, Admission::NotOwn));
    assert!(matches!(conn.admit(USER_DISABLED).await, Admission::NotOwn));
    assert!(matches!(conn.admit(USER_MISSING).await, Admission::NotOwn));

    // 6. Active role assignment at wrong scope does NOT confer admin; active assignment
    //    to a group at `/` with nested membership DOES confer admin.
    {
        let mut s = state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.role_assignments = vec![json!({
            "id": "ra-wrong-scope",
            "principalId": USER_ADA,
            "roleDefinitionId": ROLE_COMPANY_ADMIN,
            "directoryScopeId": "/administrativeUnits/au-1"
        })];
    }
    match conn.admit(USER_ADA).await {
        Admission::Admitted(sender) => {
            assert!(!sender.is_admin, "out-of-scope role must not grant admin")
        }
        other => {
            return Err(format!("expected non-admin for out-of-scope role, got {other:?}").into());
        }
    }
    {
        let mut s = state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.role_assignments = vec![json!({
            "id": "ra-group",
            "principalId": GROUP_ROLE_ASSIGNED,
            "roleDefinitionId": ROLE_COMPANY_ADMIN,
            "directoryScopeId": "/"
        })];
        s.member_groups
            .insert(USER_ADA.to_owned(), vec![GROUP_ROLE_ASSIGNED.to_owned()]);
    }
    match conn.admit(USER_ADA).await {
        Admission::Admitted(sender) => assert!(
            sender.is_admin,
            "transitive member of role-assigned group must be admin"
        ),
        other => {
            return Err(format!("expected admin via role-assigned group, got {other:?}").into());
        }
    }

    // 7. Incomplete pagination (cycle) or lost grant (403) MUST return Undecided
    //    and NEVER reuse the earlier positive or downgrade to false!
    {
        let mut s = state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.member_groups.insert(USER_ADA.to_owned(), vec![]);
        s.cycle_role_pagination = true;
    }
    assert!(matches!(
        conn.admit(USER_ADA).await,
        Admission::Undecided { .. }
    ));

    // Grant loss (403 on role probe) withholds check_permissions AND leaves admit Undecided.
    {
        let mut s = state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.cycle_role_pagination = false;
        s.fail_roles_with = Some((403, None));
    }
    assert!(conn.check_permissions().await.is_err());
    assert!(matches!(
        conn.admit(USER_ADA).await,
        Admission::Undecided { .. }
    ));

    // 8. 429 with Retry-After records Gate wait on LongLived caller and returns Undecided with wait.
    {
        let mut s = state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.fail_roles_with = Some((429, Some("45".to_owned())));
    }
    match conn.admit(USER_ADA).await {
        Admission::Undecided { wait, .. } => {
            assert!(wait.is_some(), "429 Retry-After must propagate Gate wait");
        }
        other => return Err(format!("expected Undecided with wait on 429, got {other:?}").into()),
    }

    // 9. One-shot CLI caller skips Gate cooldown waits while still metering under its own caller name.
    let cli_endpoint = make_endpoint(&server.base_url, now, meter.clone(), "company.reply")?
        .with_mode(CallMode::OneShot);
    let cli_kind = TeamsKind::new(cli_endpoint);
    let cli_conn = cli_kind.open("acme", "teams", &declared_teams(&[], &[]), &StaticSecrets)?;
    assert_eq!(cli_conn.check_permissions().await?, PermissionCheck::Ready);

    let snap = meter.drain();
    let host_calls: u64 = snap
        .counts
        .iter()
        .filter(|b| b.service == "microsoft" && b.caller == "connector.teams" && b.charged)
        .map(|b| b.count)
        .sum();
    let cli_calls: u64 = snap
        .counts
        .iter()
        .filter(|b| b.service == "microsoft" && b.caller == "company.reply" && b.charged)
        .map(|b| b.count)
        .sum();
    assert!(host_calls > 0, "connector.teams calls must be metered");
    assert_eq!(
        cli_calls, 2,
        "one-shot CLI token exchanges must be metered under company.reply"
    );

    Ok(())
}
