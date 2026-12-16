//! Real-binary Microsoft Teams conversation harness: an ephemeral loopback
//! Microsoft boundary (`FakeTeams`) serving OpenID/JWKS, Entra tokens, Graph
//! directory/messages/files, SharePoint redirect downloads, and Bot Connector
//! posting while preserving fixed Microsoft HTTPS origins, RS256 signature
//! verification, redirect credential stripping, and outside-call metering.

use std::collections::{BTreeMap, HashMap};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair as RsaKeyPair, KeySize};
use aws_lc_rs::signature::KeyPair as _;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use instrukt_company::conversations::envelopes::{self, Span};
use instrukt_core::config::{
    COMPANY_SCHEMA_VERSION, GLOBAL_SCHEMA_VERSION, SecretSource, set_secret_in,
};
use instrukt_core::home::{Home, Opening};
use instrukt_core::ids::ProjectSlug;
use instrukt_core::index::GlobalIndex;
use instrukt_core::machine::machine_id;
use instrukt_core::state_db::StateRead;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};
use teams_protocol::{BOT_CONNECTOR_ISSUER, MSTEAMS_ENDORSEMENT};
use tiny_http::{Header as HttpHeader, Method, Request, Response, Server};

use crate::common::{self, TestEnv};
use crate::fixtures::conversing::{Running, wait_for_binding};
use crate::fixtures::documented;
use crate::fixtures::history::T3Store;
use crate::fixtures::t3::FakeT3;

pub const COMPANY: &str = "acme";
pub const ROUTE_TOKEN: &str = "teams-route-acme";
pub const TENANT_ID: &str = "11111111-1111-4111-8111-111111111111";
pub const APP_ID: &str = "22222222-2222-4222-8222-222222222222";
pub const BOT_ID: &str = "28:22222222-2222-4222-8222-222222222222";
pub const ADMIN_GROUP_ID: &str = "77777777-7777-4777-8777-777777777777";
pub const USER_ADA_ID: &str = "33333333-3333-4333-8333-333333333333";
pub const USER_BOB_ID: &str = "44444444-4444-4444-8444-444444444444";
pub const USER_GUEST_ID: &str = "55555555-5555-4555-8555-555555555555";
pub const SERVICE_URL: &str = "https://smba.trafficmanager.net/emea/";
pub const SHAREPOINT_ORIGIN: &str = "https://contoso.sharepoint.com";
pub const DRIVE_ADA_ID: &str = "b!drive-ada-001";
pub const TEST_NOW: &str = "2026-12-10T12:10:00Z";
const BOT_SECRET: &str = "synthetic-teams-bot-secret";
const KID: &str = "teams-test-kid-1";
const WAIT_BOUND: Duration = Duration::from_secs(45);

#[derive(Debug, Clone)]
pub struct TeamsPost {
    pub conversation_id: String,
    pub text: Option<String>,
    pub card_body_text: Option<String>,
    pub card_origin_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HostedFile {
    pub drive_id: String,
    pub item_id: String,
    pub unique_id: String,
    pub name: String,
    pub mime_type: String,
    pub web_url: String,
    pub bytes: Vec<u8>,
    pub permitted_user_ids: Vec<String>,
}

#[derive(Debug, Default)]
struct FakeTeamsState {
    posts: Vec<TeamsPost>,
    post_seq: usize,
    wire_counts: BTreeMap<String, usize>,
    total_wire_requests: usize,
    redirect_had_auth: bool,
    redirect_had_cookie: bool,
    fail_once_paths: Vec<String>,
    /// Channel thread messages keyed by `(team_id, channel_id, root_id)` -> `(root, replies)`.
    channel_threads: HashMap<(String, String, String), (Value, Vec<Value>)>,
    /// Chat messages keyed by `chat_id` -> list of Graph message JSONs.
    chat_messages: HashMap<String, Vec<Value>>,
    /// Chat rosters keyed by `chat_id` -> list of user object IDs.
    chat_members: HashMap<String, Vec<String>>,
    /// Hosted files keyed by `(drive_id, item_id)`.
    files: HashMap<(String, String), HostedFile>,
    /// User admin-group memberships keyed by user object ID.
    user_groups: HashMap<String, Vec<String>>,
}

struct EphemeralRsa {
    n_b64: String,
    e_b64: String,
    encoding_key: EncodingKey,
}

impl EphemeralRsa {
    fn generate() -> anyhow::Result<Self> {
        let key_pair = RsaKeyPair::generate(KeySize::Rsa2048)
            .map_err(|_| anyhow!("ephemeral RSA key generation failed"))?;
        let pkcs8: Pkcs8V1Der<'static> = key_pair
            .as_der()
            .map_err(|_| anyhow!("ephemeral RSA PKCS8 export failed"))?;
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
            n_b64,
            e_b64,
            encoding_key,
        })
    }

    fn sign_bot_jwt(&self, app_id: &str, service_url: &str) -> anyhow::Result<String> {
        let now: jiff::Timestamp = TEST_NOW.parse()?;
        let now = now.as_second();
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(KID.to_owned());
        let claims = json!({
            "iss": BOT_CONNECTOR_ISSUER,
            "aud": app_id,
            "serviceurl": service_url,
            "nbf": now - 60,
            "exp": now + 300,
        });
        Ok(encode(&header, &claims, &self.encoding_key)?)
    }
}

pub struct FakeTeams {
    pub api_url: String,
    rsa: EphemeralRsa,
    state: Arc<Mutex<FakeTeamsState>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeTeams {
    pub fn start() -> anyhow::Result<Self> {
        let rsa = EphemeralRsa::generate()?;
        let n_b64 = rsa.n_b64.clone();
        let e_b64 = rsa.e_b64.clone();

        let mut initial = FakeTeamsState::default();
        initial
            .user_groups
            .insert(USER_ADA_ID.to_owned(), vec![ADMIN_GROUP_ID.to_owned()]);
        initial.user_groups.insert(USER_BOB_ID.to_owned(), vec![]);
        let state = Arc::new(Mutex::new(initial));
        let stop = Arc::new(AtomicBool::new(false));

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = Server::from_listener(listener, None)
            .map_err(|err| anyhow!("failed to start FakeTeams HTTP server: {err}"))?;

        let state_bg = Arc::clone(&state);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Acquire) {
                match server.recv_timeout(Duration::from_millis(50)) {
                    Ok(Some(req)) => {
                        handle_mock_request(req, &state_bg, &n_b64, &e_b64);
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            api_url: format!("http://127.0.0.1:{port}"),
            rsa,
            state,
            stop,
            handle: Some(handle),
        })
    }

    pub fn sign_bot_jwt(&self, app_id: &str) -> anyhow::Result<String> {
        self.rsa.sign_bot_jwt(app_id, SERVICE_URL)
    }

    pub fn set_channel_thread(
        &self,
        team_id: &str,
        channel_id: &str,
        root_id: &str,
        root: Value,
        replies: Vec<Value>,
    ) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.channel_threads.insert(
            (
                team_id.to_owned(),
                channel_id.to_owned(),
                root_id.to_owned(),
            ),
            (root, replies),
        );
    }

    pub fn set_chat_messages(&self, chat_id: &str, messages: Vec<Value>) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.chat_messages.insert(chat_id.to_owned(), messages);
    }

    pub fn set_chat_members(&self, chat_id: &str, member_ids: Vec<&str>) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.chat_members.insert(
            chat_id.to_owned(),
            member_ids.into_iter().map(str::to_owned).collect(),
        );
    }

    pub fn host_file(&self, file: HostedFile) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.files
            .insert((file.drive_id.clone(), file.item_id.clone()), file);
    }

    pub fn fail_next_once(&self, path_fragment: &str) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.fail_once_paths.push(path_fragment.to_owned());
    }

    pub fn posts(&self) -> Vec<TeamsPost> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .posts
            .clone()
    }

    pub fn total_wire_requests(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .total_wire_requests
    }

    pub fn wire_counts(&self) -> BTreeMap<String, usize> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .wire_counts
            .clone()
    }

    pub fn redirect_leaked_credentials(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.redirect_had_auth || st.redirect_had_cookie
    }
}

impl Drop for FakeTeams {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn respond_json(req: Request, status: u16, value: &Value) {
    let body = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned());
    let mut resp = Response::from_string(body).with_status_code(status);
    if let Ok(hdr) = HttpHeader::from_bytes("Content-Type", "application/json") {
        resp = resp.with_header(hdr);
    }
    let _ = req.respond(resp);
}

fn read_body(req: &mut Request) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = req.as_reader().read_to_end(&mut buf);
    buf
}

fn target_host(req: &Request) -> String {
    req.headers()
        .iter()
        .find(|h| {
            h.field
                .as_str()
                .as_str()
                .eq_ignore_ascii_case("x-instrukt-target-host")
        })
        .map(|h| h.value.as_str().to_ascii_lowercase())
        .unwrap_or_default()
}

fn has_header(req: &Request, name: &str) -> bool {
    req.headers()
        .iter()
        .any(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
}

fn path_without_query(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

fn url_decode_segment(seg: &str) -> String {
    url::form_urlencoded::parse(format!("k={seg}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_else(|| seg.to_owned())
}

fn handle_mock_request(
    mut req: Request,
    state: &Arc<Mutex<FakeTeamsState>>,
    n_b64: &str,
    e_b64: &str,
) {
    let method = req.method().clone();
    let raw_url = req.url().to_owned();
    let path = path_without_query(&raw_url).to_owned();
    let host = target_host(&req);

    {
        let mut st = state.lock().unwrap_or_else(PoisonError::into_inner);
        st.total_wire_requests += 1;
        let bucket = format!("{host}:{path}");
        *st.wire_counts.entry(bucket).or_insert(0) += 1;
        if let Some(pos) = st
            .fail_once_paths
            .iter()
            .position(|frag| path.contains(frag.as_str()))
        {
            st.fail_once_paths.remove(pos);
            respond_json(req, 503, &json!({"error": "injected transient failure"}));
            return;
        }
    }

    // 1. OpenID / JWKS on login.botframework.com
    if host == "login.botframework.com" && path == "/v1/.well-known/openidconfiguration" {
        respond_json(
            req,
            200,
            &json!({
                "issuer": BOT_CONNECTOR_ISSUER,
                "jwks_uri": "https://login.botframework.com/v1/.well-known/keys",
            }),
        );
        return;
    }
    if host == "login.botframework.com" && path == "/v1/.well-known/keys" {
        respond_json(
            req,
            200,
            &json!({
                "keys": [{
                    "kty": "RSA",
                    "use": "sig",
                    "alg": "RS256",
                    "kid": KID,
                    "n": n_b64,
                    "e": e_b64,
                    "endorsements": [MSTEAMS_ENDORSEMENT],
                }]
            }),
        );
        return;
    }

    // 2. Entra client-credentials token endpoint on login.microsoftonline.com
    if host == "login.microsoftonline.com"
        && method == Method::Post
        && path == format!("/{TENANT_ID}/oauth2/v2.0/token")
    {
        let body = String::from_utf8_lossy(&read_body(&mut req)).into_owned();
        let token = if body.contains("api.botframework.com") {
            "synthetic-bot-access-token"
        } else {
            "synthetic-graph-access-token"
        };
        respond_json(
            req,
            200,
            &json!({
                "token_type": "Bearer",
                "expires_in": 3600,
                "access_token": token,
            }),
        );
        return;
    }

    // 3. Approved SharePoint redirect download on contoso.sharepoint.com
    if host == "contoso.sharepoint.com" && method == Method::Get && path.starts_with("/download/") {
        let had_auth = has_header(&req, "authorization");
        let had_cookie = has_header(&req, "cookie");
        let item_id = path.trim_start_matches("/download/");
        let payload = {
            let mut st = state.lock().unwrap_or_else(PoisonError::into_inner);
            if had_auth {
                st.redirect_had_auth = true;
            }
            if had_cookie {
                st.redirect_had_cookie = true;
            }
            st.files
                .values()
                .find(|f| f.item_id == item_id)
                .map(|f| (f.mime_type.clone(), f.bytes.clone()))
        };
        match payload {
            Some((mime, bytes)) => {
                let mut resp = Response::from_data(bytes).with_status_code(200);
                if let Ok(hdr) = HttpHeader::from_bytes("Content-Type", mime.as_bytes()) {
                    resp = resp.with_header(hdr);
                }
                let _ = req.respond(resp);
            }
            None => respond_json(req, 404, &json!({"error": "file not found"})),
        }
        return;
    }

    // 4. Bot Connector outbound sends on smba.trafficmanager.net
    if host == "smba.trafficmanager.net" && method == Method::Post {
        let body_bytes = read_body(&mut req);
        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
        let activity_type = parsed
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("message");
        let trimmed = path.trim_start_matches("/emea/v3/conversations/");
        let conv_id = trimmed
            .split('/')
            .next()
            .map(url_decode_segment)
            .unwrap_or_default();
        let text = parsed
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let card_body_text = parsed
            .pointer("/attachments/0/content/body/0/text")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let card_origin_id = parsed
            .pointer("/attachments/0/content/body/0/id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let id = {
            let mut st = state.lock().unwrap_or_else(PoisonError::into_inner);
            st.post_seq += 1;
            let seq = st.post_seq;
            if activity_type != "typing" {
                st.posts.push(TeamsPost {
                    conversation_id: conv_id,
                    text,
                    card_body_text,
                    card_origin_id,
                });
            }
            format!("bot-msg-{seq}")
        };
        respond_json(req, 200, &json!({"id": id}));
        return;
    }

    // 5. Microsoft Graph endpoints on graph.microsoft.com
    if host == "graph.microsoft.com" {
        handle_graph_request(req, method, &path, state);
        return;
    }

    respond_json(
        req,
        404,
        &json!({"error": format!("unhandled mock request: {host}{path}")}),
    );
}

fn handle_graph_request(
    mut req: Request,
    method: Method,
    path: &str,
    state: &Arc<Mutex<FakeTeamsState>>,
) {
    // Groups lookup (startup check_permissions)
    if method == Method::Get && path == format!("/v1.0/groups/{ADMIN_GROUP_ID}") {
        respond_json(
            req,
            200,
            &json!({"id": ADMIN_GROUP_ID, "securityEnabled": true}),
        );
        return;
    }

    // User lookups
    if method == Method::Get && path == format!("/v1.0/users/{USER_ADA_ID}") {
        respond_json(
            req,
            200,
            &json!({
                "id": USER_ADA_ID,
                "userType": "Member",
                "accountEnabled": true,
                "displayName": "Ada Example",
                "mail": "ada@example.com",
            }),
        );
        return;
    }
    if method == Method::Get && path == format!("/v1.0/users/{USER_BOB_ID}") {
        respond_json(
            req,
            200,
            &json!({
                "id": USER_BOB_ID,
                "userType": "Member",
                "accountEnabled": true,
                "displayName": "Bob Example",
                "mail": "bob@example.com",
            }),
        );
        return;
    }
    if method == Method::Get && path == format!("/v1.0/users/{USER_GUEST_ID}") {
        respond_json(
            req,
            200,
            &json!({
                "id": USER_GUEST_ID,
                "userType": "Guest",
                "accountEnabled": true,
                "displayName": "Guest Example",
                "mail": "guest@outside.example",
            }),
        );
        return;
    }

    // User checkMemberGroups
    if method == Method::Post
        && path.starts_with("/v1.0/users/")
        && path.ends_with("/checkMemberGroups")
    {
        let user_id = path
            .trim_start_matches("/v1.0/users/")
            .trim_end_matches("/checkMemberGroups");
        let body_bytes = read_body(&mut req);
        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
        let requested: Vec<String> = parsed
            .get("groupIds")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let member_of = {
            let st = state.lock().unwrap_or_else(PoisonError::into_inner);
            st.user_groups.get(user_id).cloned().unwrap_or_default()
        };
        let matched: Vec<String> = requested
            .into_iter()
            .filter(|g| member_of.iter().any(|m| m.eq_ignore_ascii_case(g)))
            .collect();
        respond_json(req, 200, &json!({"value": matched}));
        return;
    }

    // Sender drive lookup: /v1.0/users/{uid}/drive
    if method == Method::Get && path.starts_with("/v1.0/users/") && path.ends_with("/drive") {
        respond_json(
            req,
            200,
            &json!({
                "id": DRIVE_ADA_ID,
                "webUrl": format!("{SHAREPOINT_ORIGIN}/personal/ada_example_com/Documents"),
                "owner": { "user": { "id": USER_ADA_ID } },
            }),
        );
        return;
    }

    // Channel thread root & replies: /v1.0/teams/{team}/channels/{chan}/messages/{root}[/replies]
    if method == Method::Get && path.starts_with("/v1.0/teams/") {
        let rest = path.trim_start_matches("/v1.0/teams/");
        let segs: Vec<&str> = rest.split('/').collect();
        if segs.len() >= 5 && segs[1] == "channels" && segs[3] == "messages" {
            let team_id = url_decode_segment(segs[0]);
            let chan_id = url_decode_segment(segs[2]);
            let root_id = url_decode_segment(segs[4]);
            let entry = {
                let st = state.lock().unwrap_or_else(PoisonError::into_inner);
                st.channel_threads
                    .get(&(team_id, chan_id, root_id))
                    .cloned()
            };
            if let Some((root, replies)) = entry {
                if segs.len() == 5 {
                    respond_json(req, 200, &root);
                    return;
                }
                if segs.len() == 6 && segs[5] == "replies" {
                    respond_json(req, 200, &json!({"value": replies}));
                    return;
                }
            }
        }
    }

    // Chat messages and roster: /v1.0/chats/{chat}/messages[/{msg}] or /members
    if method == Method::Get && path.starts_with("/v1.0/chats/") {
        let rest = path.trim_start_matches("/v1.0/chats/");
        let segs: Vec<&str> = rest.split('/').collect();
        if segs.len() >= 2 {
            let chat_id = url_decode_segment(segs[0]);
            if segs[1] == "members" {
                let members = {
                    let st = state.lock().unwrap_or_else(PoisonError::into_inner);
                    st.chat_members.get(&chat_id).cloned().unwrap_or_default()
                };
                let value: Vec<Value> = members
                    .into_iter()
                    .map(|uid| {
                        json!({
                            "id": format!("mem-{uid}"),
                            "userId": uid,
                            "roles": [],
                        })
                    })
                    .collect();
                respond_json(req, 200, &json!({"value": value}));
                return;
            }
            if segs[1] == "messages" {
                let msgs = {
                    let st = state.lock().unwrap_or_else(PoisonError::into_inner);
                    st.chat_messages.get(&chat_id).cloned().unwrap_or_default()
                };
                if segs.len() == 2 {
                    respond_json(req, 200, &json!({"value": msgs}));
                    return;
                }
                if segs.len() == 3 {
                    let msg_id = url_decode_segment(segs[2]);
                    if let Some(found) = msgs
                        .into_iter()
                        .find(|m| m.get("id").and_then(Value::as_str) == Some(msg_id.as_str()))
                    {
                        respond_json(req, 200, &found);
                        return;
                    }
                }
            }
        }
    }

    // Drive item metadata, permissions, and content redirect:
    // /v1.0/drives/{drive}/items/{item}[/permissions|/content]
    if method == Method::Get && path.starts_with("/v1.0/drives/") {
        let rest = path.trim_start_matches("/v1.0/drives/");
        let segs: Vec<&str> = rest.split('/').collect();
        if segs.len() >= 3 && segs[1] == "items" {
            let drive_id = url_decode_segment(segs[0]);
            let item_key = url_decode_segment(segs[2]);
            let hosted = {
                let st = state.lock().unwrap_or_else(PoisonError::into_inner);
                st.files
                    .get(&(drive_id.clone(), item_key.clone()))
                    .or_else(|| {
                        st.files.values().find(|f| {
                            f.drive_id == drive_id
                                && (f.item_id == item_key
                                    || f.unique_id.eq_ignore_ascii_case(&item_key))
                        })
                    })
                    .cloned()
            };
            if let Some(file) = hosted {
                if segs.len() == 3 {
                    respond_json(
                        req,
                        200,
                        &json!({
                            "id": file.item_id,
                            "name": file.name,
                            "size": file.bytes.len(),
                            "eTag": "\"etag-v1\"",
                            "cTag": "\"ctag-v1\"",
                            "webUrl": file.web_url,
                            "file": { "mimeType": file.mime_type },
                            "parentReference": { "driveId": file.drive_id },
                            "sharepointIds": { "listItemUniqueId": file.unique_id },
                        }),
                    );
                    return;
                }
                if segs.len() == 4 && segs[3] == "permissions" {
                    let perms: Vec<Value> = file
                        .permitted_user_ids
                        .iter()
                        .enumerate()
                        .map(|(idx, uid)| {
                            json!({
                                "id": format!("perm-{idx}"),
                                "roles": ["read"],
                                "grantedToV2": { "user": { "id": uid } },
                            })
                        })
                        .collect();
                    respond_json(req, 200, &json!({"value": perms}));
                    return;
                }
                if segs.len() == 4 && segs[3] == "content" {
                    let location = format!(
                        "{SHAREPOINT_ORIGIN}/download/{}?sig=preauth-token",
                        file.item_id
                    );
                    let mut resp = Response::empty(302);
                    if let Ok(hdr) = HttpHeader::from_bytes("Location", location.as_bytes()) {
                        resp = resp.with_header(hdr);
                    }
                    let _ = req.respond(resp);
                    return;
                }
            }
        }
    }

    respond_json(
        req,
        404,
        &json!({"error": {"code": "itemNotFound", "message": path}}),
    );
}

/// Real-binary Teams company environment: `instrukt webhooks serve` +
/// `instrukt run` + `FakeT3` + `NatsServer` + `FakeTeams`.
pub struct TeamsCompany {
    receiver: Option<Running>,
    runner: Option<Running>,
    _nats: common::nats::NatsServer,
    pub env: TestEnv,
    pub clock: common::clock::OperatorClock,
    _store: T3Store,
    pub runtime: FakeT3,
    pub teams: FakeTeams,
    pub webhook_port: u16,
    http: reqwest::Client,
}

impl TeamsCompany {
    pub fn start(admit_admins_only: bool) -> anyhow::Result<Self> {
        let mut env = TestEnv::new();
        let teams = FakeTeams::start()?;
        let clock = common::clock::OperatorClock::on(&mut env, TEST_NOW);
        env.set_env("INSTRUKT_TEAMS_API_URL", &teams.api_url);

        let store = T3Store::new(&env);
        let runtime = FakeT3::create(&env);
        let nats = common::nats::NatsServer::new();
        let nats_decl = nats.declaration(&env, None);
        let home = Home::at_user_home(env.home().into());
        let computer = machine_id(&home)?;

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let webhook_port = listener.local_addr()?.port();
        drop(listener);

        std::fs::write(
            home.global_config(),
            format!(
                concat!(
                    "schema_version: {g}\n",
                    "runner: {{runtime: t3}}\n",
                    "modules: {{history: false}}\n",
                    "{nats_decl}",
                    "ingress:\n",
                    "  computer: '{comp}'\n",
                    "  port: {port}\n",
                    "  url: 'https://ingress.example.test'\n",
                    "  conversations:\n",
                    "    {route}:\n",
                    "      kind: teams\n",
                    "      computer: '{comp}'\n",
                    "      company: {company}\n",
                    "      connector: teams\n",
                    "      registration:\n",
                    "        tenant_id: '{tenant}'\n",
                    "        app_id: '{app}'\n",
                ),
                g = GLOBAL_SCHEMA_VERSION,
                nats_decl = nats_decl,
                comp = computer.as_str(),
                port = webhook_port,
                route = ROUTE_TOKEN,
                company = COMPANY,
                tenant = TENANT_ID,
                app = APP_ID,
            ),
        )?;

        // Prepare committed company home `acme` with Teams connector.
        let slug = ProjectSlug::parse(COMPANY)?;
        let company_path = home.company_dir(&slug);
        std::fs::create_dir_all(&company_path)?;
        env.place_company_project(COMPANY);
        let identity = format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: {COMPANY}\n");
        std::fs::write(company_path.join("company.yaml"), &identity)?;
        set_secret_in(
            &home,
            &SecretSource::Company(slug.clone()),
            "TEAMS_APP_SECRET",
            BOT_SECRET,
        )?;
        let admit_line = if admit_admins_only {
            "    admit: admins_only\n"
        } else {
            ""
        };
        std::fs::write(
            company_path.join("company.yaml"),
            format!(
                concat!(
                    "{identity}",
                    "members:\n",
                    "  ada: {{name: Ada Example, email: ada@example.com}}\n",
                    "  bob: {{name: Bob Example, email: bob@example.com}}\n",
                    "connectors:\n",
                    "  teams:\n",
                    "    handle: '@office'\n",
                    "{admit}",
                    "    tenant_id: '{tenant}'\n",
                    "    app_id: '{app}'\n",
                    "    app_secret: '${{TEAMS_APP_SECRET}}'\n",
                    "    admin_group_ids:\n",
                    "      - '{admin_group}'\n",
                ),
                identity = identity,
                admit = admit_line,
                tenant = TENANT_ID,
                app = APP_ID,
                admin_group = ADMIN_GROUP_ID,
            ),
        )?;
        instrukt_core::config::write_company_settings(&company_path, &slug)?;
        env.git(&company_path, ["init", "--quiet", "--initial-branch=main"]);
        env.git(&company_path, ["add", ".gitignore", "company.yaml"]);
        env.git(
            &company_path,
            [
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "init acme teams",
            ],
        );

        // Publish minimal global `company-agent` procedure.
        let procedure = "assistance/procedure/company-assistance.md";
        let snippet = home.root().join("docs").join(procedure);
        if let Some(parent) = snippet.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(
            snippet,
            documented::snippet(
                "procedure",
                "Company Assistance",
                "Assist a company's people in their conversations.",
                "role: company-agent\n",
                &[],
                "Carry out the message that addresses you.\n",
            ),
        )?;
        let mut index = GlobalIndex::default();
        index.snippets.push(serde_yaml_ng::from_str(concat!(
            "id: assistance/procedure/company-assistance\n",
            "description: Assist a company's people in their conversations.\n",
            "type: procedure\n",
            "scope: global\n",
            "domain: assistance\n",
            "path: assistance/procedure/company-assistance.md\n",
            "source_project: assistance-docs\n",
            "role: company-agent\n",
        ))?);
        let state_dir = home.root().join("state");
        std::fs::create_dir_all(&state_dir)?;
        std::fs::write(
            state_dir.join("index.yaml"),
            serde_yaml_ng::to_string(&index)?,
        )?;

        // Start real `instrukt run` and wait for push connector readiness (`connected`).
        let mut run_cmd = env.instrukt_process(env.home());
        run_cmd
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let runner = Running::spawn(&mut run_cmd);

        wait_condition("Teams connector Connected", WAIT_BOUND, || {
            let Ok(Some(read)) = StateRead::open(&home) else {
                return false;
            };
            let state: Option<String> = read
                .conn()
                .query_row(
                    "SELECT state FROM connector_states WHERE company = ?1 AND connector = 'teams'",
                    [COMPANY],
                    |r| r.get(0),
                )
                .ok();
            state.as_deref() == Some("connected")
        })?;

        // Start real `instrukt webhooks serve` and wait for loopback TCP listener.
        let mut wh_cmd = env.instrukt_process(env.home());
        wh_cmd
            .args(["webhooks", "serve"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let receiver = Running::spawn(&mut wh_cmd);
        wait_condition("webhooks serve listening", Duration::from_secs(15), || {
            std::net::TcpStream::connect(("127.0.0.1", webhook_port)).is_ok()
        })?;

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;

        Ok(Self {
            receiver: Some(receiver),
            runner: Some(runner),
            _nats: nats,
            env,
            clock,
            _store: store,
            runtime,
            teams,
            webhook_port,
            http,
        })
    }

    pub fn restart_processes(&mut self) -> anyhow::Result<()> {
        if let Some(mut r) = self.receiver.take() {
            r.stop();
        }
        if let Some(mut r) = self.runner.take() {
            r.stop();
        }
        let home = self.home();
        let mut run_cmd = self.env.instrukt_process(self.env.home());
        run_cmd
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        self.runner = Some(Running::spawn(&mut run_cmd));
        wait_condition(
            "Teams connector Connected after restart",
            WAIT_BOUND,
            || {
                let Ok(Some(read)) = StateRead::open(&home) else {
                    return false;
                };
                let state: Option<String> = read
                .conn()
                .query_row(
                    "SELECT state FROM connector_states WHERE company = ?1 AND connector = 'teams'",
                    [COMPANY],
                    |r| r.get(0),
                )
                .ok();
                state.as_deref() == Some("connected")
            },
        )?;

        let mut wh_cmd = self.env.instrukt_process(self.env.home());
        wh_cmd
            .args(["webhooks", "serve"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        self.receiver = Some(Running::spawn(&mut wh_cmd));
        let port = self.webhook_port;
        wait_condition(
            "webhooks serve listening after restart",
            Duration::from_secs(15),
            || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok(),
        )?;
        Ok(())
    }

    pub fn home(&self) -> Home {
        Home::at_user_home(self.env.home().into()).opened(Opening::Diagnostic)
    }

    pub fn deliver_activity(&self, activity: &Value, jwt: Option<&str>) -> anyhow::Result<u16> {
        let url = format!(
            "http://127.0.0.1:{}/hooks/inbound/conversations/{ROUTE_TOKEN}",
            self.webhook_port
        );
        let body = serde_json::to_vec(activity)?;
        let rt = instrukt_outside::runtime::runtime()?;
        let status = rt.block_on(async {
            let mut req = self
                .http
                .post(&url)
                .header("Content-Type", "application/json")
                .body(body);
            if let Some(token) = jwt {
                req = req.header("Authorization", format!("Bearer {token}"));
            }
            let resp = req.send().await?;
            Ok::<u16, reqwest::Error>(resp.status().as_u16())
        })?;
        Ok(status)
    }

    pub fn wait_for_session(&self, before: &[String]) -> anyhow::Result<String> {
        let mut found = None;
        wait_condition("Teams conversation session started", WAIT_BOUND, || {
            let after = self.runtime.threads();
            if after.len() > before.len() {
                found = after.into_iter().find(|s| !before.contains(s));
            }
            found.is_some()
        })?;
        found.ok_or_else(|| anyhow!("session did not start"))
    }

    pub fn input(&self, session: &str, n: usize) -> anyhow::Result<String> {
        let input = self.runtime.message(session, n);
        let boundary = envelopes::segment(&input)
            .iter()
            .find_map(|span| match span {
                Span::Member { boundary, .. } => Some((*boundary).to_owned()),
                _ => None,
            })
            .ok_or_else(|| anyhow!("delivered input missing Member envelope boundary"))?;
        let normalized = input.replace(&boundary, "[BOUNDARY]");
        let start = normalized
            .find("[Instrukt Conversation Context")
            .ok_or_else(|| anyhow!("delivered input missing conversation context frame"))?;
        Ok(normalized[start..].to_owned())
    }

    /// Invoke the real separate `instrukt company reply` CLI process bound to `session`.
    pub fn reply_via_cli(&self, session: &str, text: &str) -> anyhow::Result<()> {
        let native = self.runtime.native_id(session);
        wait_for_binding(&self.env, &native);
        let here = self.env.path("");
        self.env
            .instrukt(&here)
            .env("T3CODE_THREAD_ID", &native)
            .args(["company", "reply", "--text", "-"])
            .write_stdin(text)
            .assert()
            .success();
        self.runtime.set_status(&native, "idle");
        Ok(())
    }

    pub fn wait_for_posts(&self, expected: usize) -> anyhow::Result<Vec<TeamsPost>> {
        wait_condition("expected Teams Bot Connector posts", WAIT_BOUND, || {
            self.teams.posts().len() >= expected
        })?;
        Ok(self.teams.posts())
    }

    pub fn outside_call_totals(&self) -> anyhow::Result<BTreeMap<String, i64>> {
        let home = self.home();
        let Some(read) = StateRead::open(&home)? else {
            return Ok(BTreeMap::new());
        };
        let mut stmt = read.conn().prepare(
            "SELECT caller, COALESCE(SUM(count), 0) FROM outside_call_counts WHERE service = 'microsoft' GROUP BY caller",
        )?;
        let mut out = BTreeMap::new();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (caller, total) = row?;
            out.insert(caller, total);
        }
        Ok(out)
    }

    pub fn wait_for_caller_count(&self, caller: &str, min_count: i64) -> anyhow::Result<i64> {
        let mut current = 0;
        wait_condition(
            &format!("outside_call_counts for {caller} >= {min_count}"),
            Duration::from_secs(15),
            || {
                current = self
                    .outside_call_totals()
                    .ok()
                    .and_then(|m| m.get(caller).copied())
                    .unwrap_or(0);
                current >= min_count
            },
        )?;
        Ok(current)
    }
}

impl Drop for TeamsCompany {
    fn drop(&mut self) {
        if let Some(mut r) = self.receiver.take() {
            r.stop();
        }
        if let Some(mut r) = self.runner.take() {
            r.stop();
        }
    }
}

pub fn wait_condition(
    what: &str,
    bound: Duration,
    mut condition: impl FnMut() -> bool,
) -> anyhow::Result<()> {
    let deadline = Instant::now() + bound;
    while Instant::now() < deadline {
        if condition() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    if condition() {
        return Ok(());
    }
    Err(anyhow!("timed out waiting for {what}"))
}

static ACTIVITY_SEQ: AtomicUsize = AtomicUsize::new(1);

pub fn next_activity_id(prefix: &str) -> String {
    let n = ACTIVITY_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{n}")
}

pub fn personal_activity(id: &str, conv_id: &str, user_oid: &str, name: &str, text: &str) -> Value {
    json!({
        "type": "message",
        "id": id,
        "timestamp": "2026-12-10T12:00:00Z",
        "serviceUrl": SERVICE_URL,
        "channelId": "msteams",
        "from": { "id": format!("29:{user_oid}"), "name": name, "aadObjectId": user_oid },
        "recipient": { "id": BOT_ID, "name": "office" },
        "conversation": {
            "id": conv_id,
            "conversationType": "personal",
            "tenantId": TENANT_ID,
        },
        "channelData": { "tenant": { "id": TENANT_ID } },
        "text": text,
    })
}

pub struct ChannelThread<'a> {
    pub team_aad_id: &'a str,
    pub channel_id: &'a str,
    pub root_id: &'a str,
}

pub fn channel_activity(
    id: &str,
    thread: ChannelThread<'_>,
    user_oid: &str,
    name: &str,
    text: &str,
    mention_bot: bool,
) -> Value {
    let conv_id = format!("{};messageid={}", thread.channel_id, thread.root_id);
    let entities = if mention_bot {
        json!([{
            "type": "mention",
            "mentioned": { "id": BOT_ID, "name": "office" },
            "text": "<at>office</at>",
        }])
    } else {
        json!([])
    };
    json!({
        "type": "message",
        "id": id,
        "timestamp": "2026-12-10T12:05:00Z",
        "serviceUrl": SERVICE_URL,
        "channelId": "msteams",
        "from": { "id": format!("29:{user_oid}"), "name": name, "aadObjectId": user_oid },
        "recipient": { "id": BOT_ID, "name": "office" },
        "conversation": {
            "id": conv_id,
            "conversationType": "channel",
            "isGroup": true,
            "tenantId": TENANT_ID,
        },
        "channelData": {
            "tenant": { "id": TENANT_ID },
            "team": { "id": "19:team-internal@thread.tacv2", "aadGroupId": thread.team_aad_id },
            "channel": { "id": thread.channel_id },
        },
        "text": text,
        "entities": entities,
    })
}

pub fn group_chat_activity(
    id: &str,
    chat_id: &str,
    user_oid: &str,
    name: &str,
    text: &str,
    mention_bot: bool,
) -> Value {
    let entities = if mention_bot {
        json!([{
            "type": "mention",
            "mentioned": { "id": BOT_ID, "name": "office" },
            "text": "<at>office</at>",
        }])
    } else {
        json!([])
    };
    json!({
        "type": "message",
        "id": id,
        "timestamp": "2026-12-10T12:10:00Z",
        "serviceUrl": SERVICE_URL,
        "channelId": "msteams",
        "from": { "id": format!("29:{user_oid}"), "name": name, "aadObjectId": user_oid },
        "recipient": { "id": BOT_ID, "name": "office" },
        "conversation": {
            "id": chat_id,
            "conversationType": "groupChat",
            "isGroup": true,
            "tenantId": TENANT_ID,
        },
        "channelData": { "tenant": { "id": TENANT_ID } },
        "text": text,
        "entities": entities,
    })
}
