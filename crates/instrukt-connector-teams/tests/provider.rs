//! Loopback HTTP integration tests for `instrukt-connector-teams`:
//! - Signed Bot Framework intake verification, mention stripping, ignoring
//!   lookalikes/service/self, warm zero-call ignores, and coalesced JWKS
//!   refresh (`_intake`).
//! - Startup withholding `check_permissions` (`_standing`).
//! - Fresh per-question Entra standing: removal between questions, disabled
//!   user, guest, active vs non-active/out-of-scope role, nested/assigned
//!   group, incomplete pagination, grant loss, and no reuse of prior positive
//!   standing (`_standing`).
//! - Metered outside calls (`ChargeRule::AllCharged`) distinguishing verifier,
//!   connector host, and one-shot callers, plus `Gate` `Retry-After` handling
//!   (`_outside`).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[path = "support/microsoft.rs"]
mod microsoft;
#[path = "support/rsa.rs"]
mod rsa;
#[path = "support/secrets.rs"]
mod secrets;

use aws_lc_rs::signature::KeyPair;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use instrukt_connector::{
    Admission, Attachment, CallMode, ConnectorError, ContextDecision, ContextSelector, Declared,
    EarlierFact, Edit, IngressRoute, Kind, OriginEvidence, PermissionCheck, PostOrigin,
    ReplyReferenceEnvelope, RequestContext, canonical_registration,
};
use instrukt_connector_teams::{
    API_URL_SETTING, IntakeError, IntakeOutcome, TEAMS, TeamsDestination, TeamsEndpoint,
    TeamsIngressVerifier, TeamsKind, TeamsRouteIdentity, TeamsTarget,
};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use microsoft::MockMicrosoftServer as BaseMockServer;
use secrets::MapSecrets;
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

fn provider_secrets() -> MapSecrets {
    MapSecrets::from_pairs([("${BOT_SECRET}", "synthetic-bot-secret-value")])
}

struct EphemeralRsa {
    kid: String,
    n_b64: String,
    e_b64: String,
    encoding_key: EncodingKey,
}

impl EphemeralRsa {
    fn generate(kid: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let (key_pair, pem) = rsa::generate_rsa_keypair()?;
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
    _inner: BaseMockServer,
}

impl MockMicrosoftServer {
    fn start(handler: RouteHandler) -> Result<Self, Box<dyn std::error::Error>> {
        let (inner, hits) = BaseMockServer::start(Arc::new(move |host, url, _headers, body| {
            let body = String::from_utf8_lossy(body);
            let (status, mut extra_headers, resp_body) = handler(host, url, &body);
            extra_headers.insert(0, ("Content-Type".into(), "application/json".into()));
            Some((status, extra_headers, resp_body.into_bytes()))
        }))?;
        Ok(Self {
            base_url: inner.base_url.clone(),
            hits,
            _inner: inner,
        })
    }
}

fn teams_reg() -> String {
    let mut map = BTreeMap::new();
    map.insert("app_id".to_owned(), APP_ID.to_owned());
    map.insert("tenant_id".to_owned(), TENANT_ID.to_owned());
    canonical_registration(TEAMS, &map)
}

fn make_endpoint(
    base_url: &str,
    now: Timestamp,
    meter: CallMeter,
    caller: &str,
    mode: CallMode,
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
        mode,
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

fn teams_route_identity() -> Result<TeamsRouteIdentity, Box<dyn std::error::Error>> {
    let mut registration = BTreeMap::new();
    registration.insert("tenant_id".to_owned(), TENANT_ID.to_owned());
    registration.insert("app_id".to_owned(), APP_ID.to_owned());
    let canonical = canonical_registration(TEAMS, &registration);
    Ok(TeamsRouteIdentity::from_route(IngressRoute {
        kind: TEAMS,
        connector: "teams",
        registration: &registration,
        canonical_registration: &canonical,
    })?)
}

struct IngressFixture {
    rsa: EphemeralRsa,
    now: Timestamp,
    jwks_hits: Arc<AtomicUsize>,
    server: MockMicrosoftServer,
    meter: CallMeter,
    verifier: TeamsIngressVerifier,
    route: TeamsRouteIdentity,
    auth: String,
}

impl IngressFixture {
    fn start() -> Result<Self, Box<dyn std::error::Error>> {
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
        let endpoint = make_endpoint(
            &server.base_url,
            now,
            meter.clone(),
            "ingress.teams",
            CallMode::LongLived,
        )?;
        let verifier = TeamsIngressVerifier::new(&endpoint)?;
        let route = teams_route_identity()?;
        let auth = rsa.sign_bot_jwt(APP_ID, SERVICE_URL, now)?;
        Ok(Self {
            rsa,
            now,
            jwks_hits,
            server,
            meter,
            verifier,
            route,
            auth,
        })
    }
}

fn sample_personal_activity_body() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    Ok(serde_json::to_vec(&json!({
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
    }))?)
}

#[tokio::test]
async fn ingress_personal_chat_translates_and_drops_download_urls_and_cards()
-> Result<(), Box<dyn std::error::Error>> {
    let f = IngressFixture::start()?;
    let outcome = f
        .verifier
        .verify_and_translate(
            &f.route,
            "teams",
            Some(&f.auth),
            &sample_personal_activity_body()?,
        )
        .await?;
    let IntakeOutcome::Message(incoming) = outcome else {
        return Err("expected Addressed personal message".into());
    };
    assert!(incoming.is_direct);
    assert_eq!(incoming.conversation, "a:1personalchat");
    assert_eq!(incoming.thread, None);
    assert_eq!(incoming.sender, USER_ADA);
    assert_eq!(incoming.text, "What is my leave balance?");
    assert_eq!(
        incoming.registration.as_deref(),
        Some(f.route.registration())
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
    envelope.validate(f.route.registration(), "a:1personalchat")?;
    let dest: TeamsDestination = serde_json::from_str(&envelope.destination)?;
    assert_eq!(dest.service_url, SERVICE_URL.trim_end_matches('/'));
    assert_eq!(dest.sender_aad_id, USER_ADA);
    Ok(())
}

#[tokio::test]
async fn ingress_warm_channel_lookalike_is_ignored_with_zero_microsoft_calls()
-> Result<(), Box<dyn std::error::Error>> {
    let f = IngressFixture::start()?;
    let _ = f
        .verifier
        .verify_and_translate(
            &f.route,
            "teams",
            Some(&f.auth),
            &sample_personal_activity_body()?,
        )
        .await?;
    let hits_before_ignore = f.server.hits.load(Ordering::SeqCst);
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
        f.verifier
            .verify_and_translate(&f.route, "teams", Some(&f.auth), &lookalike_body)
            .await?,
        IntakeOutcome::Ignored { .. }
    ));
    assert_eq!(
        f.server.hits.load(Ordering::SeqCst),
        hits_before_ignore,
        "warm ignored activity must cost zero Microsoft calls"
    );
    Ok(())
}

#[tokio::test]
async fn ingress_channel_bot_mention_strips_only_bot_span_and_preserves_thread_key()
-> Result<(), Box<dyn std::error::Error>> {
    let f = IngressFixture::start()?;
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
    let IntakeOutcome::Message(chan_in) = f
        .verifier
        .verify_and_translate(&f.route, "teams", Some(&f.auth), &chan_addressed)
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
    Ok(())
}

/// A message update of kind `event`, without a mention of the bot.
fn unmentioned_update_body(event: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    Ok(serde_json::to_vec(&json!({
        "type": "messageUpdate",
        "id": "1796896200000",
        "timestamp": "2026-12-10T09:59:57Z",
        "serviceUrl": SERVICE_URL,
        "channelId": "msteams",
        "from": {"id": "29:user-1", "name": "Ada", "aadObjectId": USER_ADA},
        "recipient": {"id": format!("28:{APP_ID}"), "name": "Office"},
        "conversation": {"id": "19:chan@thread.tacv2;messageid=17000001", "conversationType": "channel", "tenantId": TENANT_ID},
        "channelData": {
            "tenant": {"id": TENANT_ID},
            "channel": {"id": "19:chan@thread.tacv2"},
            "team": {"id": "19:team@thread.tacv2"},
            "eventType": event
        },
        "text": "for the team only"
    }))?)
}

#[tokio::test]
async fn ingress_passes_on_an_unmentioned_edit_without_its_text()
-> Result<(), Box<dyn std::error::Error>> {
    let f = IngressFixture::start()?;
    let IntakeOutcome::Message(incoming) = f
        .verifier
        .verify_and_translate(
            &f.route,
            "teams",
            Some(&f.auth),
            &unmentioned_update_body("editMessage")?,
        )
        .await?
    else {
        return Err("expected the edit".into());
    };
    assert_eq!(
        incoming.edit,
        Some(Edit {
            at: "2026-12-10T09:59:57Z".parse()?,
            addressed: false
        })
    );
    assert_eq!(incoming.text, "");
    // Teams names the message by its creation time.
    assert_eq!(incoming.written_at, "2026-12-10T09:50:00Z".parse()?);
    Ok(())
}

#[tokio::test]
async fn ingress_ignores_a_restored_message() -> Result<(), Box<dyn std::error::Error>> {
    let f = IngressFixture::start()?;
    assert!(matches!(
        f.verifier
            .verify_and_translate(
                &f.route,
                "teams",
                Some(&f.auth),
                &unmentioned_update_body("undeleteMessage")?,
            )
            .await?,
        IntakeOutcome::Ignored { .. }
    ));
    Ok(())
}

#[tokio::test]
async fn ingress_wrong_audience_token_is_unauthorized() -> Result<(), Box<dyn std::error::Error>> {
    let f = IngressFixture::start()?;
    let wrong_aud_auth =
        f.rsa
            .sign_bot_jwt("ffffffff-ffff-4fff-8fff-ffffffffffff", SERVICE_URL, f.now)?;
    assert!(matches!(
        f.verifier
            .verify_and_translate(
                &f.route,
                "teams",
                Some(&wrong_aud_auth),
                &sample_personal_activity_body()?,
            )
            .await,
        Err(IntakeError::Unauthorized(_))
    ));
    Ok(())
}

#[tokio::test]
async fn ingress_discovery_and_jwks_are_metered_under_ingress_caller()
-> Result<(), Box<dyn std::error::Error>> {
    let f = IngressFixture::start()?;
    let _ = f
        .verifier
        .verify_and_translate(
            &f.route,
            "teams",
            Some(&f.auth),
            &sample_personal_activity_body()?,
        )
        .await?;
    let snap = f.meter.drain();
    assert_eq!(f.jwks_hits.load(Ordering::SeqCst), 1);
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

struct StandingFixture {
    now: Timestamp,
    state: Arc<Mutex<DirectoryState>>,
    server: MockMicrosoftServer,
    meter: CallMeter,
    kind: TeamsKind,
}

impl StandingFixture {
    fn start() -> Result<Self, Box<dyn std::error::Error>> {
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
        let endpoint = make_endpoint(
            &server.base_url,
            now,
            meter.clone(),
            "connector.teams",
            CallMode::LongLived,
        )?;
        let kind = TeamsKind::new(endpoint);
        Ok(Self {
            now,
            state,
            server,
            meter,
            kind,
        })
    }

    fn open_default_admin_connector(
        &self,
    ) -> Result<Box<dyn instrukt_connector::Connector>, Box<dyn std::error::Error>> {
        Ok(self.kind.open(
            "acme",
            "teams",
            &declared_teams(&[GROUP_ADMINS], &[ROLE_COMPANY_ADMIN]),
            &provider_secrets(),
        )?)
    }
}

#[tokio::test]
async fn check_permissions_withholds_non_security_enabled_group()
-> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    let conn = f.kind.open(
        "acme",
        "teams",
        &declared_teams(&[GROUP_NON_SECURITY], &[]),
        &provider_secrets(),
    )?;
    assert!(conn.check_permissions().await.is_err());
    Ok(())
}

#[tokio::test]
async fn check_permissions_returns_ready_for_valid_security_group_and_role()
-> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    let conn = f.open_default_admin_connector()?;
    assert_eq!(conn.check_permissions().await?, PermissionCheck::Ready);
    Ok(())
}

#[tokio::test]
async fn admit_grants_admin_for_member_in_designated_security_group()
-> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    let conn = f.open_default_admin_connector()?;
    match conn.admit(USER_ADA).await {
        Admission::Admitted(sender) => {
            assert_eq!(sender.name, "Ada Lovelace");
            assert_eq!(sender.email.as_deref(), Some("ada@acme.example"));
            assert!(sender.is_admin);
        }
        other => return Err(format!("expected Admitted admin, got {other:?}").into()),
    }
    Ok(())
}

#[tokio::test]
async fn admit_reflects_admin_group_removal_on_next_question()
-> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    let conn = f.open_default_admin_connector()?;
    assert!(matches!(
        conn.admit(USER_ADA).await,
        Admission::Admitted(sender) if sender.is_admin
    ));
    f.state
        .lock()
        .map_err(|_| std::io::Error::other("lock poisoned"))?
        .member_groups
        .insert(USER_ADA.to_owned(), vec![]);
    match conn.admit(USER_ADA).await {
        Admission::Admitted(sender) => assert!(!sender.is_admin),
        other => return Err(format!("expected non-admin after removal, got {other:?}").into()),
    }
    Ok(())
}

#[tokio::test]
async fn admit_refuses_guest_user_as_not_own() -> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    let conn = f.open_default_admin_connector()?;
    assert!(matches!(conn.admit(USER_GUEST).await, Admission::NotOwn));
    Ok(())
}

#[tokio::test]
async fn admit_refuses_disabled_member_as_not_own() -> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    let conn = f.open_default_admin_connector()?;
    assert!(matches!(conn.admit(USER_DISABLED).await, Admission::NotOwn));
    Ok(())
}

#[tokio::test]
async fn admit_refuses_missing_user_as_not_own() -> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    let conn = f.open_default_admin_connector()?;
    assert!(matches!(conn.admit(USER_MISSING).await, Admission::NotOwn));
    Ok(())
}

#[tokio::test]
async fn admit_ignores_active_role_assignment_outside_configured_scope()
-> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    {
        let mut s = f
            .state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.member_groups.insert(USER_ADA.to_owned(), vec![]);
        s.role_assignments = vec![json!({
            "id": "ra-wrong-scope",
            "principalId": USER_ADA,
            "roleDefinitionId": ROLE_COMPANY_ADMIN,
            "directoryScopeId": "/administrativeUnits/au-1"
        })];
    }
    let conn = f.open_default_admin_connector()?;
    match conn.admit(USER_ADA).await {
        Admission::Admitted(sender) => {
            assert!(!sender.is_admin, "out-of-scope role must not grant admin")
        }
        other => {
            return Err(format!("expected non-admin for out-of-scope role, got {other:?}").into());
        }
    }
    Ok(())
}

#[tokio::test]
async fn admit_grants_admin_via_transitive_member_of_role_assigned_group()
-> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    {
        let mut s = f
            .state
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
    let conn = f.open_default_admin_connector()?;
    match conn.admit(USER_ADA).await {
        Admission::Admitted(sender) => assert!(sender.is_admin),
        other => {
            return Err(format!("expected admin via role-assigned group, got {other:?}").into());
        }
    }
    Ok(())
}

#[tokio::test]
async fn admit_returns_undecided_on_role_pagination_cycle() -> Result<(), Box<dyn std::error::Error>>
{
    let f = StandingFixture::start()?;
    {
        let mut s = f
            .state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.member_groups.insert(USER_ADA.to_owned(), vec![]);
        s.cycle_role_pagination = true;
    }
    let conn = f.open_default_admin_connector()?;
    assert!(matches!(
        conn.admit(USER_ADA).await,
        Admission::Undecided { .. }
    ));
    Ok(())
}

#[tokio::test]
async fn role_grant_loss_withholds_check_permissions() -> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    f.state
        .lock()
        .map_err(|_| std::io::Error::other("lock poisoned"))?
        .fail_roles_with = Some((403, None));
    let conn = f.open_default_admin_connector()?;
    assert!(conn.check_permissions().await.is_err());
    Ok(())
}

#[tokio::test]
async fn role_grant_loss_leaves_admit_undecided() -> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    {
        let mut s = f
            .state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.member_groups.insert(USER_ADA.to_owned(), vec![]);
        s.fail_roles_with = Some((403, None));
    }
    let conn = f.open_default_admin_connector()?;
    assert!(matches!(
        conn.admit(USER_ADA).await,
        Admission::Undecided { .. }
    ));
    Ok(())
}

#[tokio::test]
async fn admit_propagates_gate_wait_on_429_retry_after() -> Result<(), Box<dyn std::error::Error>> {
    let f = StandingFixture::start()?;
    {
        let mut s = f
            .state
            .lock()
            .map_err(|_| std::io::Error::other("lock poisoned"))?;
        s.member_groups.insert(USER_ADA.to_owned(), vec![]);
        s.fail_roles_with = Some((429, Some("45".to_owned())));
    }
    let conn = f.open_default_admin_connector()?;
    match conn.admit(USER_ADA).await {
        Admission::Undecided { wait, .. } => {
            assert!(wait.is_some(), "429 Retry-After must propagate Gate wait");
        }
        other => return Err(format!("expected Undecided with wait on 429, got {other:?}").into()),
    }
    Ok(())
}

#[tokio::test]
async fn oneshot_caller_meters_under_distinct_caller_name() -> Result<(), Box<dyn std::error::Error>>
{
    let f = StandingFixture::start()?;
    let host_conn = f.open_default_admin_connector()?;
    assert_eq!(host_conn.check_permissions().await?, PermissionCheck::Ready);

    let cli_endpoint = make_endpoint(
        &f.server.base_url,
        f.now,
        f.meter.clone(),
        "company.reply",
        CallMode::OneShot,
    )?;
    let cli_kind = TeamsKind::new(cli_endpoint);
    let cli_conn = cli_kind.open(
        "acme",
        "teams",
        &declared_teams(&[], &[]),
        &provider_secrets(),
    )?;
    assert_eq!(cli_conn.check_permissions().await?, PermissionCheck::Ready);

    let snap = f.meter.drain();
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

/// Minimal test selector mimicking core's boundary & limit rules to verify
/// connector-side streaming, origin evidence, enrichment-only-on-Take, and Stop.
struct RecordingSelector {
    limit: Option<usize>,
    stop_at_origin: Option<PostOrigin>,
    taken: usize,
    left_out: bool,
    stopped: bool,
    seen_origins: Vec<(Option<String>, bool, OriginEvidence, bool)>,
}

impl RecordingSelector {
    fn new(stop_at_origin: Option<PostOrigin>) -> Self {
        Self {
            limit: None,
            stop_at_origin,
            taken: 0,
            left_out: false,
            stopped: false,
            seen_origins: Vec::new(),
        }
    }
}

impl ContextSelector for RecordingSelector {
    fn set_limit(&mut self, limit: usize) {
        self.limit = Some(limit);
    }

    fn consider(&mut self, fact: &EarlierFact<'_>) -> ContextDecision {
        if self.stopped {
            return ContextDecision::Stop;
        }
        self.seen_origins.push((
            fact.id.map(str::to_owned),
            fact.own,
            fact.origin.clone(),
            fact.addressed,
        ));
        if fact.own
            && let (OriginEvidence::Present(origin), Some(target)) =
                (fact.origin, &self.stop_at_origin)
            && origin == target
        {
            self.stopped = true;
            return ContextDecision::Stop;
        }
        if !fact.own && fact.addressed {
            self.stopped = true;
            return ContextDecision::Stop;
        }
        if self.limit.is_none_or(|l| self.taken < l) {
            self.taken += 1;
            ContextDecision::Take
        } else {
            self.left_out = true;
            self.stopped = true;
            ContextDecision::Stop
        }
    }
}

struct CaptureFixture {
    now: Timestamp,
    reg: String,
    own_origin: PostOrigin,
    user_lookups: Arc<Mutex<Vec<String>>>,
    _server: MockMicrosoftServer,
    conn: Box<dyn instrukt_connector::Connector>,
}

impl CaptureFixture {
    const TEAM_AAD_ID: &'static str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    const USER_BRAM: &'static str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    const USER_CLARA: &'static str = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";

    fn start(fail_replies_once: bool) -> Result<Self, Box<dyn std::error::Error>> {
        let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
        let reg = teams_reg();
        let own_origin = PostOrigin {
            version: 1,
            nonce: "0123456789abcdef0123456789abcdef".to_owned(),
            digest: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            answer_to: None,
        };
        let origin_marker_id = format!(
            "instrukt:origin:v{}:{}:{}",
            own_origin.version, own_origin.nonce, own_origin.digest
        );

        let fail_once = Arc::new(AtomicUsize::new(usize::from(fail_replies_once)));
        let user_lookups = Arc::new(Mutex::new(Vec::<String>::new()));
        let bg_fail_once = Arc::clone(&fail_once);
        let bg_user_lookups = Arc::clone(&user_lookups);
        let bg_marker = origin_marker_id;

        let server = MockMicrosoftServer::start(Arc::new(move |host, url, _body| {
            if host == "login.microsoftonline.com" && url.contains("/oauth2/v2.0/token") {
                return (
                    200,
                    vec![],
                    json!({
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "access_token": "tok-capture"
                    })
                    .to_string(),
                );
            }
            if host == "smba.trafficmanager.net" && url.contains("/v3/teams/") {
                return (
                    200,
                    vec![],
                    json!({
                        "id": "19:team@thread.tacv2",
                        "name": "Engineering",
                        "aadGroupId": Self::TEAM_AAD_ID
                    })
                    .to_string(),
                );
            }
            if host != "graph.microsoft.com" {
                return (404, vec![], json!({}).to_string());
            }
            if let Some(rest) = url.strip_prefix("/v1.0/users/") {
                let uid = rest.split('?').next().unwrap_or("").to_owned();
                if let Ok(mut list) = bg_user_lookups.lock() {
                    list.push(uid.clone());
                }
                let mail = if uid.eq_ignore_ascii_case(Self::USER_BRAM) {
                    "bram@acme.example"
                } else {
                    "other@acme.example"
                };
                return (
                    200,
                    vec![],
                    json!({
                        "id": uid,
                        "userType": "Member",
                        "accountEnabled": true,
                        "displayName": "Member",
                        "mail": mail
                    })
                    .to_string(),
                );
            }
            if url.contains(&format!("/v1.0/teams/{}/channels/", Self::TEAM_AAD_ID))
                && !url.contains("/replies")
            {
                return (
                    200,
                    vec![],
                    json!({
                        "id": "17000001",
                        "messageType": "message",
                        "createdDateTime": "2026-12-10T09:50:00Z",
                        "channelIdentity": {
                            "teamId": Self::TEAM_AAD_ID,
                            "channelId": "19:chan@thread.tacv2"
                        },
                        "from": {"user": {"id": Self::USER_CLARA, "displayName": "Clara"}},
                        "body": {"contentType": "text", "content": "Root message behind bot boundary"},
                        "mentions": [],
                        "attachments": []
                    })
                    .to_string(),
                );
            }
            if url.contains("/replies") {
                if bg_fail_once.swap(0, Ordering::SeqCst) > 0 {
                    return (503, vec![], json!({"error": "temporary"}).to_string());
                }
                if !url.contains("page=2") {
                    return (
                        200,
                        vec![],
                        json!({
                            "value": [
                                {
                                    "id": "17000005",
                                    "replyToId": "17000001",
                                    "messageType": "message",
                                    "createdDateTime": "2026-12-10T09:59:00Z",
                                    "channelIdentity": {
                                        "teamId": Self::TEAM_AAD_ID,
                                        "channelId": "19:chan@thread.tacv2"
                                    },
                                    "from": {"user": {"id": USER_ADA, "displayName": "Ada"}},
                                    "body": {"contentType": "html", "content": "<p><at id=\"0\">Office</at> review this file</p>"},
                                    "mentions": [{
                                        "id": 0,
                                        "mentionText": "Office",
                                        "mentioned": {"application": {"id": APP_ID, "applicationIdentityType": "bot"}}
                                    }],
                                    "attachments": [{
                                        "id": "ref-doc-1",
                                        "contentType": "reference",
                                        "name": "q4-plan.pdf",
                                        "contentUrl": "https://contoso.sharepoint.com/sites/eng/Shared%20Documents/q4-plan.pdf"
                                    }]
                                },
                                {
                                    "id": "17000002",
                                    "replyToId": "17000001",
                                    "messageType": "message",
                                    "createdDateTime": "2026-12-10T09:55:00Z",
                                    "channelIdentity": {
                                        "teamId": Self::TEAM_AAD_ID,
                                        "channelId": "19:chan@thread.tacv2"
                                    },
                                    "from": {"application": {"id": APP_ID, "displayName": "Office", "applicationIdentityType": "bot"}},
                                    "body": {"contentType": "html", "content": "<attachment id=\"card-1\"></attachment>"},
                                    "mentions": [],
                                    "attachments": [{
                                        "id": "card-1",
                                        "contentType": "application/vnd.microsoft.card.adaptive",
                                        "content": serde_json::to_string(&json!({
                                            "type": "AdaptiveCard",
                                            "version": "1.5",
                                            "body": [{"type": "TextBlock", "id": bg_marker, "text": "Earlier bot answer"}]
                                        })).unwrap_or_default()
                                    }]
                                },
                                {
                                    "id": "17009999",
                                    "replyToId": "OTHER-ROOT",
                                    "messageType": "message",
                                    "createdDateTime": "2026-12-10T09:58:00Z",
                                    "channelIdentity": {
                                        "teamId": Self::TEAM_AAD_ID,
                                        "channelId": "19:chan@thread.tacv2"
                                    },
                                    "from": {"user": {"id": Self::USER_BRAM, "displayName": "Bram"}},
                                    "body": {"contentType": "text", "content": "Unrelated thread must be excluded"},
                                    "mentions": [],
                                    "attachments": []
                                }
                            ],
                            "@odata.nextLink": format!("https://graph.microsoft.com/v1.0/teams/{}/channels/19%3Achan%40thread.tacv2/messages/17000001/replies?page=2", Self::TEAM_AAD_ID)
                        })
                        .to_string(),
                    );
                }
                return (
                    200,
                    vec![],
                    json!({
                        "value": [
                            {
                                "id": "17000004",
                                "replyToId": "17000001",
                                "messageType": "message",
                                "createdDateTime": "2026-12-10T09:57:00Z",
                                "channelIdentity": {
                                    "teamId": Self::TEAM_AAD_ID,
                                    "channelId": "19:chan@thread.tacv2"
                                },
                                "from": {"user": {"id": Self::USER_BRAM, "displayName": "Bram"}},
                                "body": {"contentType": "text", "content": "Bram's follow-up with copied marker"},
                                "mentions": [],
                                "attachments": [{
                                    "id": "spoofed-card",
                                    "contentType": "application/vnd.microsoft.card.adaptive",
                                    "content": serde_json::to_string(&json!({
                                        "type": "AdaptiveCard",
                                        "body": [{"type": "TextBlock", "id": bg_marker, "text": "spoof"}]
                                    })).unwrap_or_default()
                                }]
                            },
                            {
                                "id": "17000003",
                                "replyToId": "17000001",
                                "messageType": "systemEventMessage",
                                "createdDateTime": "2026-12-10T09:56:00Z",
                                "channelIdentity": {
                                    "teamId": Self::TEAM_AAD_ID,
                                    "channelId": "19:chan@thread.tacv2"
                                },
                                "from": {"user": {"id": Self::USER_BRAM, "displayName": "Bram"}},
                                "body": {"contentType": "text", "content": "system event"},
                                "mentions": [],
                                "attachments": []
                            }
                        ]
                    })
                    .to_string(),
                );
            }
            if url.contains("/v1.0/chats/19%3Agroup%40thread.v2/messages") {
                return (
                    200,
                    vec![],
                    json!({
                        "value": [
                            {
                                "id": "g-3",
                                "chatId": "19:group@thread.v2",
                                "messageType": "message",
                                "createdDateTime": "2026-12-10T09:59:00Z",
                                "from": {"user": {"id": USER_ADA, "displayName": "Ada"}},
                                "body": {"contentType": "html", "content": "<p><at id=\"0\">Office</at> summarize</p>"},
                                "mentions": [{
                                    "id": 0,
                                    "mentionText": "Office",
                                    "mentioned": {"application": {"id": APP_ID, "applicationIdentityType": "bot"}}
                                }],
                                "attachments": []
                            },
                            {
                                "id": "g-2",
                                "chatId": "19:group@thread.v2",
                                "messageType": "message",
                                "createdDateTime": "2026-12-10T09:58:00Z",
                                "from": {"user": {"id": Self::USER_BRAM, "displayName": "Bram"}},
                                "body": {"contentType": "text", "content": "First context message"},
                                "mentions": [],
                                "attachments": []
                            },
                            {
                                "id": "g-1",
                                "chatId": "19:group@thread.v2",
                                "messageType": "message",
                                "createdDateTime": "2026-12-10T09:57:00Z",
                                "from": {"user": {"id": Self::USER_CLARA, "displayName": "Clara"}},
                                "body": {"contentType": "text", "content": "Exceeds limit=1; must NOT be enriched"},
                                "mentions": [],
                                "attachments": []
                            }
                        ]
                    })
                    .to_string(),
                );
            }
            (404, vec![], json!({}).to_string())
        }))?;

        let endpoint = make_endpoint(
            &server.base_url,
            now,
            CallMeter::new(),
            "connector.teams",
            CallMode::OneShot,
        )?;
        let kind = TeamsKind::new(endpoint);
        let mut declared = declared_teams(&[], &[]);
        declared.insert_count("context_messages", 1);
        let conn = kind.open("acme", "teams", &declared, &provider_secrets())?;
        Ok(Self {
            now,
            reg,
            own_origin,
            user_lookups,
            _server: server,
            conn,
        })
    }

    fn channel_envelope(&self) -> Result<String, Box<dyn std::error::Error>> {
        let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
        let chan_dest = TeamsDestination {
            service_url: SERVICE_URL.trim_end_matches('/').to_owned(),
            target: TeamsTarget::Channel {
                team_id: "19:team@thread.tacv2".to_owned(),
                team_aad_group_id: None,
                channel_id: "19:chan@thread.tacv2".to_owned(),
                thread_root_id: "17000001".to_owned(),
            },
            reply_to_activity_id: "17000005".to_owned(),
            bot_app_id: APP_ID.to_owned(),
            sender_aad_id: USER_ADA.to_owned(),
            sender_name: None,
            tenant_id: TENANT_ID.to_owned(),
        };
        Ok(serde_json::to_string(&ReplyReferenceEnvelope {
            version: 1,
            registration: self.reg.clone(),
            conversation: chan_conv.to_owned(),
            activity_at: self.now,
            destination: serde_json::to_string(&chan_dest)?,
        })?)
    }
}

#[tokio::test]
async fn channel_capture_fails_on_transient_reply_page_outage()
-> Result<(), Box<dyn std::error::Error>> {
    let f = CaptureFixture::start(true)?;
    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_env = f.channel_envelope()?;
    let ctx = RequestContext::new(Some(&f.reg), Some(&chan_env));
    let mut sel = RecordingSelector::new(Some(f.own_origin.clone()));
    assert!(
        f.conn
            .capture(chan_conv, "17000005", "fallback", ctx, &mut sel)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn channel_capture_enforces_thread_boundaries_and_ignores_spoofed_origin_markers()
-> Result<(), Box<dyn std::error::Error>> {
    let f = CaptureFixture::start(false)?;
    let chan_conv = "19:chan@thread.tacv2;messageid=17000001";
    let chan_env = f.channel_envelope()?;
    let ctx = RequestContext::new(Some(&f.reg), Some(&chan_env));
    let mut sel = RecordingSelector::new(Some(f.own_origin.clone()));
    let captured = f
        .conn
        .capture(chan_conv, "17000005", "fallback", ctx, &mut sel)
        .await?;
    assert_eq!(captured.text, "review this file");
    assert_eq!(captured.selected_newest_first.len(), 1);
    assert_eq!(
        captured.selected_newest_first[0].id.as_deref(),
        Some("17000004")
    );
    assert_eq!(
        captured.selected_newest_first[0].email.as_deref(),
        Some("bram@acme.example")
    );
    assert_eq!(sel.seen_origins[0].0.as_deref(), Some("17000004"));
    assert_eq!(sel.seen_origins[0].2, OriginEvidence::Absent);
    assert_eq!(sel.seen_origins[1].0.as_deref(), Some("17000002"));
    assert_eq!(
        sel.seen_origins[1].2,
        OriginEvidence::Present(f.own_origin.clone())
    );
    assert!(!sel.left_out);
    let atts = captured
        .attachments
        .ok_or("expected authoritative Some(attachments)")?;
    assert_eq!(atts.len(), 1);
    assert_eq!(atts[0].name, "q4-plan.pdf");
    assert_eq!(atts[0].media_type, "application/pdf");
    Ok(())
}

#[tokio::test]
async fn group_chat_capture_enriches_only_taken_messages_and_sets_empty_attachments()
-> Result<(), Box<dyn std::error::Error>> {
    let f = CaptureFixture::start(false)?;
    let grp_conv = "19:group@thread.v2";
    let grp_dest = TeamsDestination {
        service_url: SERVICE_URL.trim_end_matches('/').to_owned(),
        target: TeamsTarget::GroupChat {
            chat_id: grp_conv.to_owned(),
        },
        reply_to_activity_id: "g-3".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        sender_name: None,
        tenant_id: TENANT_ID.to_owned(),
    };
    let grp_env = serde_json::to_string(&ReplyReferenceEnvelope {
        version: 1,
        registration: f.reg.clone(),
        conversation: grp_conv.to_owned(),
        activity_at: f.now,
        destination: serde_json::to_string(&grp_dest)?,
    })?;
    let grp_ctx = RequestContext::new(Some(&f.reg), Some(&grp_env));
    let mut sel_grp = RecordingSelector::new(None);
    let grp_captured = f
        .conn
        .capture(grp_conv, "g-3", "fallback", grp_ctx, &mut sel_grp)
        .await?;
    assert_eq!(grp_captured.text, "summarize");
    assert_eq!(grp_captured.selected_newest_first.len(), 1);
    assert_eq!(
        grp_captured.selected_newest_first[0].id.as_deref(),
        Some("g-2")
    );
    assert!(sel_grp.left_out);
    assert_eq!(grp_captured.attachments, Some(vec![]));
    let looked_up = f
        .user_lookups
        .lock()
        .map_err(|_| std::io::Error::other("lock poisoned"))?
        .clone();
    assert_eq!(
        looked_up,
        vec![CaptureFixture::USER_BRAM.to_owned()],
        "only Take messages may trigger speaker directory enrichment"
    );
    Ok(())
}

#[tokio::test]
async fn group_chat_capture_preserves_verified_connector_media()
-> Result<(), Box<dyn std::error::Error>> {
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();

    let server = MockMicrosoftServer::start(Arc::new(move |host, url, _body| {
        if host == "login.microsoftonline.com" && url.contains("/oauth2/v2.0/token") {
            return (
                200,
                vec![],
                json!({"token_type": "Bearer", "expires_in": 3600, "access_token": "tok"})
                    .to_string(),
            );
        }
        if host == "graph.microsoft.com"
            && url.starts_with("/v1.0/chats/19%3Agroup%40thread.v2/messages")
        {
            return (
                200,
                vec![],
                json!({
                    "value": [{
                        "id": "g-3",
                        "chatId": "19:group@thread.v2",
                        "messageType": "message",
                        "createdDateTime": "2026-12-10T10:00:00Z",
                        "from": {"user": {"id": USER_ADA, "displayName": "Ada"}},
                        "body": {"contentType": "html", "content": "<p><at id=\"0\">Office</at> check voice note</p>"},
                        "mentions": [{
                            "id": 0,
                            "mentionText": "Office",
                            "mentioned": {"application": {"id": APP_ID, "applicationIdentityType": "bot"}}
                        }],
                        "attachments": []
                    }]
                })
                .to_string(),
            );
        }
        (404, vec![], json!({}).to_string())
    }))?;

    let endpoint = make_endpoint(
        &server.base_url,
        now,
        CallMeter::new(),
        "connector.teams",
        CallMode::OneShot,
    )?;
    let kind = TeamsKind::new(endpoint);
    let conn = kind.open(
        "acme",
        "teams",
        &declared_teams(&[], &[]),
        &provider_secrets(),
    )?;
    let grp_conv = "19:group@thread.v2";
    let grp_dest = TeamsDestination {
        service_url: SERVICE_URL.trim_end_matches('/').to_owned(),
        target: TeamsTarget::GroupChat {
            chat_id: grp_conv.to_owned(),
        },
        reply_to_activity_id: "g-3".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        sender_name: None,
        tenant_id: TENANT_ID.to_owned(),
    };
    let grp_env = serde_json::to_string(&ReplyReferenceEnvelope {
        version: 1,
        registration: reg.clone(),
        conversation: grp_conv.to_owned(),
        activity_at: now,
        destination: serde_json::to_string(&grp_dest)?,
    })?;
    let voice_att = Attachment {
        id: "voice-99".to_owned(),
        name: "note.ogg".to_owned(),
        media_type: "audio/ogg".to_owned(),
        size: None,
        locator: Some("teams-media:voice-99".to_owned()),
    };
    let incoming_atts = [voice_att.clone()];
    let grp_ctx =
        RequestContext::new(Some(&reg), Some(&grp_env)).with_incoming_attachments(&incoming_atts);

    let mut sel = RecordingSelector::new(None);
    let captured = conn
        .capture(grp_conv, "g-3", "unused", grp_ctx, &mut sel)
        .await?;
    assert_eq!(
        captured.attachments,
        Some(vec![voice_att]),
        "verified teams-media attachment must survive Graph group-chat capture"
    );
    Ok(())
}

#[tokio::test]
async fn group_chat_capture_excludes_earlier_messages_without_timestamp()
-> Result<(), Box<dyn std::error::Error>> {
    const USER_BRAM: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();

    let server = MockMicrosoftServer::start(Arc::new(move |host, url, _body| {
        if host == "login.microsoftonline.com" && url.contains("/oauth2/v2.0/token") {
            return (
                200,
                vec![],
                json!({"token_type": "Bearer", "expires_in": 3600, "access_token": "tok"})
                    .to_string(),
            );
        }
        if host == "graph.microsoft.com"
            && url.starts_with("/v1.0/chats/19%3Agroup%40thread.v2/messages")
        {
            return (
                200,
                vec![],
                json!({
                    "value": [
                        {
                            "id": "g-3",
                            "chatId": "19:group@thread.v2",
                            "messageType": "message",
                            "createdDateTime": "2026-12-10T10:00:00Z",
                            "from": {"user": {"id": USER_ADA, "displayName": "Ada"}},
                            "body": {"contentType": "html", "content": "<p><at id=\"0\">Office</at> summarize</p>"},
                            "mentions": [{
                                "id": 0,
                                "mentionText": "Office",
                                "mentioned": {"application": {"id": APP_ID, "applicationIdentityType": "bot"}}
                            }],
                            "attachments": []
                        },
                        {
                            "id": "g-no-ts",
                            "chatId": "19:group@thread.v2",
                            "messageType": "message",
                            "from": {"user": {"id": USER_BRAM, "displayName": "Bram"}},
                            "body": {"contentType": "text", "content": "Missing createdDateTime must be excluded"},
                            "mentions": [],
                            "attachments": []
                        }
                    ]
                })
                .to_string(),
            );
        }
        (404, vec![], json!({}).to_string())
    }))?;

    let endpoint = make_endpoint(
        &server.base_url,
        now,
        CallMeter::new(),
        "connector.teams",
        CallMode::OneShot,
    )?;
    let kind = TeamsKind::new(endpoint);
    let conn = kind.open(
        "acme",
        "teams",
        &declared_teams(&[], &[]),
        &provider_secrets(),
    )?;
    let grp_conv = "19:group@thread.v2";
    let grp_dest = TeamsDestination {
        service_url: SERVICE_URL.trim_end_matches('/').to_owned(),
        target: TeamsTarget::GroupChat {
            chat_id: grp_conv.to_owned(),
        },
        reply_to_activity_id: "g-3".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        sender_name: None,
        tenant_id: TENANT_ID.to_owned(),
    };
    let grp_env = serde_json::to_string(&ReplyReferenceEnvelope {
        version: 1,
        registration: reg.clone(),
        conversation: grp_conv.to_owned(),
        activity_at: now,
        destination: serde_json::to_string(&grp_dest)?,
    })?;
    let grp_ctx = RequestContext::new(Some(&reg), Some(&grp_env));

    let mut sel = RecordingSelector::new(None);
    let captured = conn
        .capture(grp_conv, "g-3", "unused", grp_ctx, &mut sel)
        .await?;
    assert!(
        captured.selected_newest_first.is_empty(),
        "earlier message with missing timestamp must be excluded"
    );
    Ok(())
}

#[tokio::test]
async fn speaker_email_enrichment_surfaces_forbidden_directory_failure()
-> Result<(), Box<dyn std::error::Error>> {
    const USER_BRAM: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let reg = teams_reg();

    let server = MockMicrosoftServer::start(Arc::new(move |host, url, _body| {
        if host == "login.microsoftonline.com" && url.contains("/oauth2/v2.0/token") {
            return (
                200,
                vec![],
                json!({"token_type": "Bearer", "expires_in": 3600, "access_token": "tok"})
                    .to_string(),
            );
        }
        if host == "graph.microsoft.com"
            && url.starts_with("/v1.0/chats/19%3Agroup%40thread.v2/messages")
        {
            return (
                200,
                vec![],
                json!({
                    "value": [
                        {
                            "id": "g-3",
                            "chatId": "19:group@thread.v2",
                            "messageType": "message",
                            "createdDateTime": "2026-12-10T10:00:00Z",
                            "from": {"user": {"id": USER_ADA, "displayName": "Ada"}},
                            "body": {"contentType": "html", "content": "<p><at id=\"0\">Office</at> hi</p>"},
                            "mentions": [{
                                "id": 0,
                                "mentionText": "Office",
                                "mentioned": {"application": {"id": APP_ID, "applicationIdentityType": "bot"}}
                            }],
                            "attachments": []
                        },
                        {
                            "id": "g-2",
                            "chatId": "19:group@thread.v2",
                            "messageType": "message",
                            "createdDateTime": "2026-12-10T09:59:00Z",
                            "from": {"user": {"id": USER_BRAM, "displayName": "Bram"}},
                            "body": {"contentType": "text", "content": "Earlier message"},
                            "mentions": [],
                            "attachments": []
                        }
                    ]
                })
                .to_string(),
            );
        }
        if host == "graph.microsoft.com" && url.starts_with(&format!("/v1.0/users/{USER_BRAM}")) {
            return (403, vec![], json!({"error": "forbidden"}).to_string());
        }
        (404, vec![], json!({}).to_string())
    }))?;

    let endpoint = make_endpoint(
        &server.base_url,
        now,
        CallMeter::new(),
        "connector.teams",
        CallMode::OneShot,
    )?;
    let kind = TeamsKind::new(endpoint);
    let conn = kind.open(
        "acme",
        "teams",
        &declared_teams(&[], &[]),
        &provider_secrets(),
    )?;
    let grp_conv = "19:group@thread.v2";
    let grp_dest = TeamsDestination {
        service_url: SERVICE_URL.trim_end_matches('/').to_owned(),
        target: TeamsTarget::GroupChat {
            chat_id: grp_conv.to_owned(),
        },
        reply_to_activity_id: "g-3".to_owned(),
        bot_app_id: APP_ID.to_owned(),
        sender_aad_id: USER_ADA.to_owned(),
        sender_name: None,
        tenant_id: TENANT_ID.to_owned(),
    };
    let grp_env = serde_json::to_string(&ReplyReferenceEnvelope {
        version: 1,
        registration: reg.clone(),
        conversation: grp_conv.to_owned(),
        activity_at: now,
        destination: serde_json::to_string(&grp_dest)?,
    })?;
    let grp_ctx = RequestContext::new(Some(&reg), Some(&grp_env));
    let mut sel = RecordingSelector::new(None);
    assert!(
        conn.capture(grp_conv, "g-3", "unused", grp_ctx, &mut sel)
            .await
            .is_err(),
        "403 directory error during speaker email enrichment must surface"
    );
    Ok(())
}

/// A connector whose Graph reads are answered by `graph`.
struct DiscussionFixture {
    conn: Box<dyn instrukt_connector::Connector>,
    _server: MockMicrosoftServer,
}

const EDITED_ID: &str = "1796896200000";
const GROUP: &str = "19:group@thread.v2";
const CHANNEL: &str = "19:chan@thread.tacv2";

impl DiscussionFixture {
    fn start(
        graph: impl Fn(&str) -> serde_json::Value + Send + Sync + 'static,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let server = MockMicrosoftServer::start(Arc::new(move |host, url, _body| {
            let body = if host == "login.microsoftonline.com" {
                json!({"token_type": "Bearer", "expires_in": 3600, "access_token": "tok"})
            } else {
                graph(url)
            };
            (200, vec![], body.to_string())
        }))?;
        let endpoint = make_endpoint(
            &server.base_url,
            "2026-12-10T10:00:00Z".parse()?,
            CallMeter::new(),
            "connector.teams",
            CallMode::OneShot,
        )?;
        let conn = TeamsKind::new(endpoint).open(
            "acme",
            "teams",
            &declared_teams(&[], &[]),
            &provider_secrets(),
        )?;
        Ok(Self {
            conn,
            _server: server,
        })
    }

    fn envelope(
        conversation: &str,
        target: TeamsTarget,
    ) -> Result<String, Box<dyn std::error::Error>> {
        Ok(serde_json::to_string(&ReplyReferenceEnvelope {
            version: 1,
            registration: teams_reg(),
            conversation: conversation.to_owned(),
            activity_at: "2026-12-10T09:59:00Z".parse()?,
            destination: serde_json::to_string(&TeamsDestination {
                service_url: SERVICE_URL.trim_end_matches('/').to_owned(),
                target,
                reply_to_activity_id: EDITED_ID.to_owned(),
                bot_app_id: APP_ID.to_owned(),
                sender_aad_id: USER_ADA.to_owned(),
                sender_name: None,
                tenant_id: TENANT_ID.to_owned(),
            })?,
        })?)
    }

    fn group_envelope() -> Result<String, Box<dyn std::error::Error>> {
        Self::envelope(
            GROUP,
            TeamsTarget::GroupChat {
                chat_id: GROUP.to_owned(),
            },
        )
    }

    /// Whether the message written at 09:50 was the latest in the group chat
    /// at its edit, 09:59.
    async fn latest_in_group(
        &self,
    ) -> Result<Result<bool, ConnectorError>, Box<dyn std::error::Error>> {
        let registration = teams_reg();
        let envelope = Self::group_envelope()?;
        let context = RequestContext::new(Some(&registration), Some(&envelope));
        Ok(self
            .conn
            .latest_when_edited(GROUP, EDITED_ID, "2026-12-10T09:59:00Z".parse()?, context)
            .await)
    }

    /// The same for a post at the top of the channel.
    async fn latest_in_channel(
        &self,
    ) -> Result<Result<bool, ConnectorError>, Box<dyn std::error::Error>> {
        let conversation = format!("{CHANNEL};messageid={EDITED_ID}");
        let registration = teams_reg();
        let envelope = Self::envelope(
            &conversation,
            TeamsTarget::Channel {
                team_id: "19:team@thread.tacv2".to_owned(),
                team_aad_group_id: Some(CaptureFixture::TEAM_AAD_ID.to_owned()),
                channel_id: CHANNEL.to_owned(),
                thread_root_id: EDITED_ID.to_owned(),
            },
        )?;
        let context = RequestContext::new(Some(&registration), Some(&envelope));
        Ok(self
            .conn
            .latest_when_edited(
                &conversation,
                EDITED_ID,
                "2026-12-10T09:59:00Z".parse()?,
                context,
            )
            .await)
    }
}

/// A person's message `id`, written at `at` on the test's day.
fn said(id: &str, at: &str) -> serde_json::Value {
    json!({
        "id": id,
        "messageType": "message",
        "createdDateTime": format!("2026-12-10T{at}Z"),
        "from": {"user": {"id": USER_ADA, "displayName": "Ada"}},
        "body": {"contentType": "text", "content": "Hello"}
    })
}

#[tokio::test]
async fn an_edited_group_message_is_the_latest_when_only_the_bot_or_nobody_wrote_after_it()
-> Result<(), Box<dyn std::error::Error>> {
    let f = DiscussionFixture::start(|url| {
        if url.contains("page=2") {
            return json!({"value": [said(EDITED_ID, "09:50:00"), said("earlier", "09:49:00")]});
        }
        let mut bot = said("bot", "09:55:00");
        bot["from"] = json!({"application": {"id": APP_ID, "applicationIdentityType": "bot"}});
        let mut deleted = said("deleted", "09:54:00");
        deleted["deletedDateTime"] = json!("2026-12-10T09:54:30Z");
        json!({
            "value": [said("after-the-edit", "09:59:30"), bot, deleted],
            "@odata.nextLink": format!("https://graph.microsoft.com/v1.0/chats/{}/messages?page=2", GROUP.replace(':', "%3A").replace('@', "%40"))
        })
    })?;
    assert_eq!(f.latest_in_group().await?, Ok(true));
    Ok(())
}

#[tokio::test]
async fn an_edited_group_message_is_not_the_latest_once_someone_wrote_after_it()
-> Result<(), Box<dyn std::error::Error>> {
    let f = DiscussionFixture::start(
        |_url| json!({"value": [said("later", "09:55:00"), said(EDITED_ID, "09:50:00")]}),
    )?;
    assert_eq!(f.latest_in_group().await?, Ok(false));
    Ok(())
}

#[tokio::test]
async fn an_edited_channel_post_is_the_latest_when_only_older_posts_surround_it()
-> Result<(), Box<dyn std::error::Error>> {
    let f = DiscussionFixture::start(|url| {
        if url.contains("/replies") {
            return json!({"value": []});
        }
        json!({"value": [said("older", "09:40:00"), said(EDITED_ID, "09:50:00")]})
    })?;
    assert_eq!(f.latest_in_channel().await?, Ok(true));
    Ok(())
}

#[tokio::test]
async fn an_edited_channel_post_is_not_the_latest_once_someone_posted_after_it()
-> Result<(), Box<dyn std::error::Error>> {
    let f = DiscussionFixture::start(|url| {
        if url.contains("/replies") {
            return json!({"value": []});
        }
        json!({"value": [said(EDITED_ID, "09:50:00"), said("later", "09:55:00")]})
    })?;
    assert_eq!(f.latest_in_channel().await?, Ok(false));
    Ok(())
}

#[tokio::test]
async fn an_edited_channel_post_is_not_the_latest_once_someone_replied_to_it()
-> Result<(), Box<dyn std::error::Error>> {
    let f = DiscussionFixture::start(|url| {
        if url.contains("/replies") {
            return json!({"value": [said("reply", "09:55:00")]});
        }
        json!({"value": [said(EDITED_ID, "09:50:00")]})
    })?;
    assert_eq!(f.latest_in_channel().await?, Ok(false));
    Ok(())
}

#[tokio::test]
async fn an_edited_group_message_missing_from_the_chat_is_an_error_that_is_not_waited_out()
-> Result<(), Box<dyn std::error::Error>> {
    let f = DiscussionFixture::start(|_url| json!({"value": []}))?;
    let error = f.latest_in_group().await?.err();
    assert_eq!(error.map(|error| error.wait), Some(None));
    Ok(())
}

#[tokio::test]
async fn an_edited_channel_post_missing_from_the_posts_read_is_an_error_that_is_not_waited_out()
-> Result<(), Box<dyn std::error::Error>> {
    let f = DiscussionFixture::start(|_url| json!({"value": [said("later", "09:55:00")]}))?;
    let error = f.latest_in_channel().await?.err();
    assert_eq!(error.map(|error| error.wait), Some(None));
    Ok(())
}

#[tokio::test]
async fn capture_keeps_the_notified_text_when_a_later_edit_removed_the_mention()
-> Result<(), Box<dyn std::error::Error>> {
    let f = DiscussionFixture::start(|_url| {
        let mut rewritten = said(EDITED_ID, "09:50:00");
        rewritten["lastEditedDateTime"] = json!("2026-12-10T09:59:30Z");
        json!({"value": [rewritten]})
    })?;
    let registration = teams_reg();
    let envelope = DiscussionFixture::group_envelope()?;
    let captured = f
        .conn
        .capture(
            GROUP,
            EDITED_ID,
            "Pay the invoice.",
            RequestContext::new(Some(&registration), Some(&envelope)),
            &mut RecordingSelector::new(None),
        )
        .await?;
    assert_eq!(captured.text, "Pay the invoice.");
    Ok(())
}
