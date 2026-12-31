//! An MCP server stand-in at the network boundary: the Streamable HTTP
//! transport on a loopback address, answering `initialize`, the initialized
//! notification, a two-page `tools/list` as an event stream, `tools/call` and
//! the closing DELETE. It records each request's JSON-RPC method and the
//! `Authorization` and `MCP-Protocol-Version` headers it carried. It answers
//! initialization with the protocol version it is started with.
//!
//! It knows which principal each login it accepts belongs to. Its tools:
//! `whoami` answers with its own name, the principal it authenticated and the
//! login the call carried, so a test sees whose login reached which server
//! and what of it reaches the agent; `fail` reports a failure naming that
//! login; `reject` answers HTTP 400 with a raw body that spells the login
//! with a Unicode escape; `nested` reports a failure whose message is JSON
//! text holding the login escaped; `malformed` answers a result whose text
//! block has no text.
#![allow(clippy::unwrap_used, reason = "test fixture")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// How a server departs from what MCP requires of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flaw {
    /// Its initialization names no version of itself.
    ServerInfo,
    /// Its catalog gives a tool an input shape that is not an object.
    InputShape,
}

/// `login` with its first character written as a JSON Unicode escape.
fn escaped(login: &str) -> String {
    let mut chars = login.chars();
    chars
        .next()
        .map(|first| format!("\\u{:04x}{}", u32::from(first), chars.as_str()))
        .unwrap_or_default()
}

/// One request the stand-in received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    /// The JSON-RPC method; `None` for the DELETE that ends the session.
    pub method: Option<String>,
    /// The `Authorization` header it carried.
    pub authorization: Option<String>,
    /// The `MCP-Protocol-Version` header it carried.
    pub protocol_version: Option<String>,
}

pub struct FakeMcp {
    /// The server's address, as a declaration names it.
    pub url: String,
    received: Arc<Mutex<Vec<Received>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

const SESSION: &str = "stand-in-session";

impl FakeMcp {
    /// A server called `name` that accepts `principals`: each login it knows,
    /// with the principal it belongs to.
    pub fn start(name: &str, principals: &[(&str, &str)]) -> Self {
        Self::serve(name, principals, None, "2025-06-18")
    }

    /// A server like [`FakeMcp::start`] that departs from MCP as `flaw` says.
    pub fn flawed(name: &str, principals: &[(&str, &str)], flaw: Option<Flaw>) -> Self {
        Self::serve(name, principals, flaw, "2025-06-18")
    }

    /// A server like [`FakeMcp::start`] that answers initialization with
    /// protocol version `version`.
    pub fn answering(name: &str, principals: &[(&str, &str)], version: &'static str) -> Self {
        Self::serve(name, principals, None, version)
    }

    fn serve(
        name: &str,
        principals: &[(&str, &str)],
        flaw: Option<Flaw>,
        version: &'static str,
    ) -> Self {
        let name = name.to_owned();
        let principals: std::collections::BTreeMap<String, String> = principals
            .iter()
            .map(|(login, principal)| ((*login).to_owned(), (*principal).to_owned()))
            .collect();
        let http = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", http.server_addr().to_ip().unwrap());
        let received = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let received = Arc::clone(&received);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                let principal = |login: &Option<String>| match login {
                    None => "nobody".to_owned(),
                    Some(login) => principals
                        .get(login)
                        .cloned()
                        .unwrap_or_else(|| "an unknown principal".to_owned()),
                };
                while !stop.load(Ordering::Acquire) {
                    let Ok(Some(mut request)) = http.recv_timeout(Duration::from_millis(50)) else {
                        continue;
                    };
                    let carried = |field: &'static str| {
                        request
                            .headers()
                            .iter()
                            .find(|h| h.field.equiv(field))
                            .map(|h| h.value.as_str().to_owned())
                    };
                    let authorization = carried("Authorization");
                    let protocol_version = carried("MCP-Protocol-Version");
                    if *request.method() == tiny_http::Method::Get {
                        request.respond(tiny_http::Response::empty(405)).unwrap();
                        continue;
                    }
                    if *request.method() == tiny_http::Method::Delete {
                        received.lock().unwrap().push(Received {
                            method: None,
                            authorization,
                            protocol_version,
                        });
                        request.respond(tiny_http::Response::empty(200)).unwrap();
                        continue;
                    }
                    let mut body = String::new();
                    request.as_reader().read_to_string(&mut body).unwrap();
                    let message: Value = serde_json::from_str(&body).unwrap();
                    let method = message["method"].as_str().unwrap_or_default().to_owned();
                    received.lock().unwrap().push(Received {
                        method: Some(method.clone()),
                        authorization: authorization.clone(),
                        protocol_version,
                    });
                    let id = message["id"].clone();
                    let header = |name: &str, value: &str| {
                        tiny_http::Header::from_bytes(name, value).unwrap()
                    };
                    let json_answer = |result: Value| {
                        tiny_http::Response::from_string(
                            json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
                        )
                        .with_header(header("Content-Type", "application/json"))
                    };
                    let who = principal(&authorization);
                    let login = authorization.unwrap_or_else(|| "no login".to_owned());
                    let response = match method.as_str() {
                        "initialize" => json_answer(json!({
                            "protocolVersion": version,
                            "capabilities": {"tools": {}},
                            "serverInfo": if flaw == Some(Flaw::ServerInfo) {
                                json!({"name": "stand-in"})
                            } else {
                                json!({"name": "stand-in", "version": "1"})
                            },
                        }))
                        .with_header(header("Mcp-Session-Id", SESSION)),
                        "notifications/initialized" => {
                            tiny_http::Response::from_string("").with_status_code(202)
                        }
                        "tools/list" => {
                            let page = if flaw == Some(Flaw::InputShape) {
                                json!({"tools": [{"name": "odd", "inputSchema": {"type": "string"}}]})
                            } else if message["params"]["cursor"] == "second" {
                                json!({"tools": [tool("fail", "Report a failure")]})
                            } else {
                                json!({
                                    "tools": [tool("whoami", "Say whose login reached the server")],
                                    "nextCursor": "second",
                                })
                            };
                            // As an event stream, with a notification ahead of the answer.
                            let stream = format!(
                                "event: message\ndata: {}\n\nevent: message\ndata: {}\n\n",
                                json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progress": 1}}),
                                json!({"jsonrpc": "2.0", "id": id, "result": page}),
                            );
                            tiny_http::Response::from_string(stream)
                                .with_header(header("Content-Type", "text/event-stream"))
                        }
                        "tools/call" if message["params"]["name"] == "fail" => {
                            tiny_http::Response::from_string(
                                json!({"jsonrpc": "2.0", "id": id, "error": {
                                    "code": -32000,
                                    "message": format!("the login {login} may not do this"),
                                }})
                                .to_string(),
                            )
                            .with_header(header("Content-Type", "application/json"))
                        }
                        "tools/call" if message["params"]["name"] == "reject" => {
                            tiny_http::Response::from_string(format!(
                                "{{\"error\":\"refused\",\"login\":\"{}\"}}",
                                escaped(&login)
                            ))
                            .with_status_code(400)
                        }
                        "tools/call" if message["params"]["name"] == "nested" => {
                            let detail = format!("{{\"login\":\"{}\"}}", escaped(&login));
                            tiny_http::Response::from_string(
                                json!({"jsonrpc": "2.0", "id": id, "error": {
                                    "code": -32000,
                                    "message": "the request was refused",
                                    "data": detail,
                                }})
                                .to_string(),
                            )
                            .with_header(header("Content-Type", "application/json"))
                        }
                        "tools/call" if message["params"]["name"] == "malformed" => {
                            json_answer(json!({"content": [{"type": "text"}]}))
                        }
                        "tools/call" => json_answer(json!({
                            "content": [{"type": "text", "text": format!("{name} answered {who}, carrying {login}")}],
                            "isError": false,
                        })),
                        _ => tiny_http::Response::from_string("").with_status_code(400),
                    };
                    request.respond(response).unwrap();
                }
            })
        };
        Self {
            url,
            received,
            stop,
            thread: Some(thread),
        }
    }

    /// The requests received so far, in order.
    pub fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }
}

fn tool(name: &str, description: &str) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": {}},
    })
}

impl Drop for FakeMcp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

/// Configuration for [`FakeOAuthMcp`]: an OAuth 2.1 / OIDC / EMA authorization
/// server paired with a Streamable HTTP MCP resource server on loopback.
#[derive(Debug, Clone)]
pub struct OAuthMcpOptions {
    pub name: String,
    pub registration_supported: bool,
    pub pkce_s256_supported: bool,
    pub iss_parameter_supported: bool,
    pub openid_provider: bool,
    pub signed_return_supported: bool,
    pub id_token_algs: Option<Vec<String>>,
    pub ema_jwt_bearer_supported: bool,
    pub expected_client: Option<(String, String)>,
}

#[derive(Debug, Clone)]
struct IssuedCode {
    email: String,
    redirect_uri: String,
    code_challenge: String,
    nonce: Option<String>,
    client_id: String,
}

#[derive(Debug, Clone)]
struct ActiveSigningKey {
    kid: String,
    private_pem: String,
    jwk_sig: Value,
    jwk_enc: Value,
}

impl ActiveSigningKey {
    fn generate(kid: &str) -> Self {
        use base64::Engine as _;
        use ring::rand::SystemRandom;
        use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let keypair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
                .unwrap();
        let pub_bytes = keypair.public_key().as_ref();
        let x = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]);
        let y = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]);
        let jwk_sig = json!({
            "kty": "EC",
            "crv": "P-256",
            "use": "sig",
            "alg": "ES256",
            "kid": kid,
            "x": x,
            "y": y,
        });
        // Sibling encryption key in the same JWKS to verify `use: "enc"` exclusion.
        let jwk_enc = json!({
            "kty": "EC",
            "crv": "P-256",
            "use": "enc",
            "alg": "ECDH-ES",
            "kid": format!("{kid}-enc"),
            "x": x,
            "y": y,
        });
        let private_pem = pem::encode(&pem::Pem::new("PRIVATE KEY", pkcs8.as_ref()));
        Self {
            kid: kid.to_owned(),
            private_pem,
            jwk_sig,
            jwk_enc,
        }
    }

    fn jwks_json(&self) -> String {
        json!({ "keys": [self.jwk_enc, self.jwk_sig] }).to_string()
    }

    fn sign_es256(&self, claims: &Value) -> String {
        let mut h = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::ES256);
        h.kid = Some(self.kid.clone());
        let enc = jsonwebtoken::EncodingKey::from_ec_pem(self.private_pem.as_bytes()).unwrap();
        jsonwebtoken::encode(&h, claims, &enc).unwrap()
    }
}

/// Captured fields from a simulated OIDC hybrid signed return (`code id_token`).
#[derive(Debug, Clone)]
pub struct SignedReturnPayload {
    pub redirect_uri: String,
    pub origin: String,
    pub state: String,
    pub code: String,
    pub id_token: String,
}

struct OAuthState {
    signing_key: ActiveSigningKey,
    key_generation: usize,
    codes: std::collections::BTreeMap<String, IssuedCode>,
    tokens: std::collections::BTreeMap<String, String>,
    refresh_tokens: std::collections::BTreeMap<String, String>,
    revoked_tokens: std::collections::BTreeSet<String>,
    revoked_refresh_tokens: Vec<String>,
    revocations: Vec<(String, String)>,
    revocation_ends_account: bool,
    auth_code_exchanges: usize,
    refresh_exchanges: usize,
    userinfo_calls: usize,
    discovery_calls: usize,
    discovery_error: bool,
    dcr_calls: usize,
    dcr_requests: Vec<Value>,
    dcr_grant_signed_return: bool,
    dcr_client_secret: Option<String>,
    dcr_issued_clients: std::collections::BTreeMap<String, String>,
    total_token_requests: usize,
    reject_refresh_result: bool,
    rejected_bearers: usize,
    refresh_delay_ms: u64,
    expires_in: i64,
    omit_refresh_token: bool,
    userinfo_status: Option<u16>,
    userinfo_email_override: Option<String>,
    token_endpoint_sub_override: Option<String>,
    refresh_error: Option<(u16, String)>,
    authorization_endpoint_override: Option<String>,
    next_token_id: usize,
}

#[derive(Default)]
struct ExchangeGateState {
    hold_next: bool,
    held: bool,
    released: bool,
}

#[derive(Default)]
struct ExchangeGate {
    state: Mutex<ExchangeGateState>,
    cond: Condvar,
}

/// Real loopback HTTP server implementing RFC 9728 PRM, RFC 8414 / OIDC
/// metadata, JWKS, authorization-code + PKCE S256 + OIDC `id_token`, and
/// Bearer-protected Streamable HTTP MCP.
pub struct FakeOAuthMcp {
    pub base_url: String,
    pub mcp_url: String,
    pub authorization_endpoint: url::Url,
    state: Arc<Mutex<OAuthState>>,
    exchange_gate: Arc<ExchangeGate>,
    held_responder: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl FakeOAuthMcp {
    pub fn start(opts: OAuthMcpOptions) -> Self {
        use base64::Engine as _;
        use sha2::{Digest, Sha256};

        let initial_key = ActiveSigningKey::generate("fake-as-kid-1");

        let http = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = http.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");
        let mcp_url = format!("{base_url}/mcp");
        let authorization_endpoint = url::Url::parse(&format!("{base_url}/authorize")).unwrap();

        let state = Arc::new(Mutex::new(OAuthState {
            signing_key: initial_key,
            key_generation: 1,
            codes: std::collections::BTreeMap::new(),
            tokens: std::collections::BTreeMap::new(),
            refresh_tokens: std::collections::BTreeMap::new(),
            revoked_tokens: std::collections::BTreeSet::new(),
            revoked_refresh_tokens: Vec::new(),
            revocations: Vec::new(),
            revocation_ends_account: false,
            auth_code_exchanges: 0,
            refresh_exchanges: 0,
            userinfo_calls: 0,
            discovery_calls: 0,
            discovery_error: false,
            dcr_calls: 0,
            dcr_requests: Vec::new(),
            dcr_grant_signed_return: opts.signed_return_supported,
            dcr_client_secret: None,
            dcr_issued_clients: std::collections::BTreeMap::new(),
            total_token_requests: 0,
            reject_refresh_result: false,
            rejected_bearers: 0,
            refresh_delay_ms: 0,
            expires_in: 3600,
            omit_refresh_token: false,
            userinfo_status: None,
            userinfo_email_override: None,
            token_endpoint_sub_override: None,
            refresh_error: None,
            authorization_endpoint_override: None,
            next_token_id: 0,
        }));
        let exchange_gate = Arc::new(ExchangeGate::default());
        let held_responder: Arc<Mutex<Option<std::thread::JoinHandle<()>>>> =
            Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let state = Arc::clone(&state);
            let exchange_gate = Arc::clone(&exchange_gate);
            let held_responder = Arc::clone(&held_responder);
            let stop = Arc::clone(&stop);
            let base = base_url.clone();
            let mcp = mcp_url.clone();
            let authorize = authorization_endpoint.clone();
            std::thread::spawn(move || {
                let hdr =
                    |name: &str, value: &str| tiny_http::Header::from_bytes(name, value).unwrap();
                let respond_token =
                    |request: tiny_http::Request,
                     response: tiny_http::Response<std::io::Cursor<Vec<u8>>>| {
                        let hold = {
                            let mut g = exchange_gate.state.lock().unwrap();
                            if g.hold_next {
                                g.hold_next = false;
                                g.held = true;
                                exchange_gate.cond.notify_all();
                                true
                            } else {
                                false
                            }
                        };
                        if hold {
                            let gate = Arc::clone(&exchange_gate);
                            let handle = std::thread::spawn(move || {
                                let mut g = gate.state.lock().unwrap();
                                let deadline = Instant::now() + Duration::from_secs(30);
                                while !g.released {
                                    let Some(remaining) =
                                        deadline.checked_duration_since(Instant::now())
                                    else {
                                        break;
                                    };
                                    let (guard, timeout) =
                                        gate.cond.wait_timeout(g, remaining).unwrap();
                                    g = guard;
                                    if timeout.timed_out() {
                                        break;
                                    }
                                }
                                drop(g);
                                drop(request.respond(response));
                            });
                            if let Some(prev) = held_responder.lock().unwrap().replace(handle) {
                                drop(prev.join());
                            }
                        } else {
                            request.respond(response).unwrap();
                        }
                    };
                while !stop.load(Ordering::Acquire) {
                    let Ok(Some(mut request)) = http.recv_timeout(Duration::from_millis(50)) else {
                        continue;
                    };
                    let url_str = request.url().to_owned();
                    let path = url_str.split('?').next().unwrap_or(&url_str);
                    let method = request.method().clone();
                    let auth_header = request
                        .headers()
                        .iter()
                        .find(|h| h.field.equiv("Authorization"))
                        .map(|h| h.value.as_str().to_owned());

                    if method == tiny_http::Method::Get
                        && path == "/.well-known/oauth-protected-resource"
                    {
                        if state.lock().unwrap().discovery_error {
                            request.respond(tiny_http::Response::empty(503)).unwrap();
                            continue;
                        }
                        let body = json!({
                            "resource": mcp,
                            "authorization_servers": [base],
                            "scopes_supported": ["mcp:read", "mcp:write"],
                        })
                        .to_string();
                        request
                            .respond(
                                tiny_http::Response::from_string(body)
                                    .with_header(hdr("Content-Type", "application/json")),
                            )
                            .unwrap();
                        continue;
                    }

                    if method == tiny_http::Method::Get
                        && (path == "/.well-known/oauth-authorization-server"
                            || path == "/.well-known/openid-configuration")
                    {
                        let fail_discovery = {
                            let mut s = state.lock().unwrap();
                            s.discovery_calls += 1;
                            s.discovery_error
                        };
                        if fail_discovery {
                            request.respond(tiny_http::Response::empty(503)).unwrap();
                            continue;
                        }
                        let authorize_url = state
                            .lock()
                            .unwrap()
                            .authorization_endpoint_override
                            .clone()
                            .unwrap_or_else(|| authorize.as_str().to_owned());
                        let mut doc = json!({
                            "issuer": base,
                            "authorization_endpoint": authorize_url,
                            "token_endpoint": format!("{base}/token"),
                            "revocation_endpoint": format!("{base}/revoke"),
                            "scopes_supported": ["openid", "email", "mcp:read"],
                            "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post", "none"],
                        });
                        if opts.registration_supported {
                            doc["registration_endpoint"] = json!(format!("{base}/register"));
                        }
                        if opts.pkce_s256_supported {
                            doc["code_challenge_methods_supported"] = json!(["S256"]);
                        }
                        if opts.iss_parameter_supported {
                            doc["authorization_response_iss_parameter_supported"] = json!(true);
                        }
                        if opts.openid_provider {
                            doc["userinfo_endpoint"] = json!(format!("{base}/userinfo"));
                            doc["jwks_uri"] = json!(format!("{base}/jwks.json"));
                        }
                        if opts.signed_return_supported {
                            doc["response_types_supported"] = json!(["code", "code id_token"]);
                            doc["jwks_uri"] = json!(format!("{base}/jwks.json"));
                            let algs = opts
                                .id_token_algs
                                .clone()
                                .unwrap_or_else(|| vec!["ES256".into(), "RS256".into()]);
                            doc["id_token_signing_alg_values_supported"] = json!(algs);
                        } else {
                            doc["response_types_supported"] = json!(["code"]);
                        }
                        let mut grants = vec!["authorization_code", "refresh_token"];
                        if opts.signed_return_supported {
                            grants.push("implicit");
                        }
                        if opts.ema_jwt_bearer_supported {
                            grants.push("urn:ietf:params:oauth:grant-type:jwt-bearer");
                        }
                        doc["grant_types_supported"] = json!(grants);
                        request
                            .respond(
                                tiny_http::Response::from_string(doc.to_string())
                                    .with_header(hdr("Content-Type", "application/json")),
                            )
                            .unwrap();
                        continue;
                    }

                    if method == tiny_http::Method::Get && path == "/jwks.json" {
                        let jwks_body = state.lock().unwrap().signing_key.jwks_json();
                        request
                            .respond(
                                tiny_http::Response::from_string(jwks_body)
                                    .with_header(hdr("Content-Type", "application/json")),
                            )
                            .unwrap();
                        continue;
                    }

                    if method == tiny_http::Method::Post && path == "/register" {
                        let mut body = String::new();
                        request.as_reader().read_to_string(&mut body).unwrap();
                        let req_doc: Value =
                            serde_json::from_str(&body).unwrap_or_else(|_| json!({}));
                        let (client_id, grant_signed, dcr_secret) = {
                            let mut s = state.lock().unwrap();
                            s.dcr_calls += 1;
                            s.dcr_requests.push(req_doc.clone());
                            let cid = format!("dyn-client-{}", s.dcr_calls);
                            let secret = s.dcr_client_secret.clone();
                            if let Some(ref sec) = secret {
                                s.dcr_issued_clients.insert(cid.clone(), sec.clone());
                            }
                            (cid, s.dcr_grant_signed_return, secret)
                        };
                        let redirect_uris = req_doc
                            .get("redirect_uris")
                            .cloned()
                            .unwrap_or_else(|| json!([]));
                        let asked_hybrid = req_doc
                            .get("response_types")
                            .and_then(Value::as_array)
                            .is_some_and(|arr| {
                                arr.iter().any(|v| v.as_str() == Some("code id_token"))
                            });
                        let asked_implicit = req_doc
                            .get("grant_types")
                            .and_then(Value::as_array)
                            .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("implicit")));
                        let (resp_types, resp_grants) =
                            if grant_signed && asked_hybrid && asked_implicit {
                                (
                                    json!(["code", "code id_token"]),
                                    json!(["authorization_code", "implicit", "refresh_token"]),
                                )
                            } else {
                                (
                                    json!(["code"]),
                                    json!(["authorization_code", "refresh_token"]),
                                )
                            };
                        let mut resp_doc = json!({
                            "client_id": client_id,
                            "redirect_uris": redirect_uris,
                            "response_types": resp_types,
                            "grant_types": resp_grants,
                            "token_endpoint_auth_method": if dcr_secret.is_some() { "client_secret_basic" } else { "none" },
                        });
                        if let Some(secret) = dcr_secret {
                            resp_doc["client_secret"] = json!(secret);
                        }
                        request
                            .respond(
                                tiny_http::Response::from_string(resp_doc.to_string())
                                    .with_status_code(201)
                                    .with_header(hdr("Content-Type", "application/json")),
                            )
                            .unwrap();
                        continue;
                    }

                    if method == tiny_http::Method::Get && path == "/userinfo" {
                        let token = auth_header
                            .as_deref()
                            .and_then(|v| v.strip_prefix("Bearer "))
                            .unwrap_or_default();
                        let (forced_status, email_override, email) = {
                            let mut s = state.lock().unwrap();
                            s.userinfo_calls += 1;
                            let active_email = if s.revoked_tokens.contains(token) {
                                None
                            } else {
                                s.tokens.get(token).cloned()
                            };
                            (
                                s.userinfo_status,
                                s.userinfo_email_override.clone(),
                                active_email,
                            )
                        };
                        if let Some(code) = forced_status {
                            request.respond(tiny_http::Response::empty(code)).unwrap();
                            continue;
                        }
                        if let Some(email) = email {
                            let reported_email = email_override.unwrap_or_else(|| email.clone());
                            let body = json!({
                                "sub": format!("sub:{email}"),
                                "email": reported_email,
                                "email_verified": true,
                            })
                            .to_string();
                            request
                                .respond(
                                    tiny_http::Response::from_string(body)
                                        .with_header(hdr("Content-Type", "application/json")),
                                )
                                .unwrap();
                        } else {
                            request.respond(tiny_http::Response::empty(401)).unwrap();
                        }
                        continue;
                    }

                    if method == tiny_http::Method::Post && path == "/revoke" {
                        let mut body = String::new();
                        request.as_reader().read_to_string(&mut body).unwrap();
                        let params: std::collections::BTreeMap<String, String> =
                            form_urlencoded::parse(body.as_bytes())
                                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                                .collect();
                        if let Some(tok) = params.get("token") {
                            let hint = params.get("token_type_hint").cloned().unwrap_or_default();
                            let mut s = state.lock().unwrap();
                            let account = s
                                .refresh_tokens
                                .remove(tok)
                                .or_else(|| s.tokens.get(tok).cloned());
                            if s.revocation_ends_account {
                                s.refresh_tokens
                                    .retain(|_, holder| Some(&*holder) != account.as_ref());
                                let ended: Vec<String> = s
                                    .tokens
                                    .iter()
                                    .filter(|(_, holder)| Some(*holder) == account.as_ref())
                                    .map(|(token, _)| token.clone())
                                    .collect();
                                s.revoked_tokens.extend(ended);
                            }
                            s.revoked_refresh_tokens.push(tok.clone());
                            s.revocations.push((tok.clone(), hint));
                        }
                        request.respond(tiny_http::Response::empty(200)).unwrap();
                        continue;
                    }

                    if method == tiny_http::Method::Post && path == "/token" {
                        state.lock().unwrap().total_token_requests += 1;
                        let mut body = String::new();
                        request.as_reader().read_to_string(&mut body).unwrap();
                        let params: std::collections::BTreeMap<String, String> =
                            form_urlencoded::parse(body.as_bytes())
                                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                                .collect();
                        let grant = params.get("grant_type").map(String::as_str).unwrap_or("");
                        let allowed_clients: Vec<(String, String)> =
                            if let Some(pair) = opts.expected_client.clone() {
                                vec![pair]
                            } else {
                                state
                                    .lock()
                                    .unwrap()
                                    .dcr_issued_clients
                                    .iter()
                                    .map(|(id, sec)| (id.clone(), sec.clone()))
                                    .collect()
                            };
                        let client_auth_ok = allowed_clients.is_empty()
                            || allowed_clients.iter().any(|(exp_id, exp_sec)| {
                                let expected_basic = format!(
                                    "Basic {}",
                                    base64::engine::general_purpose::STANDARD
                                        .encode(format!("{exp_id}:{exp_sec}"))
                                );
                                auth_header.as_deref() == Some(expected_basic.as_str())
                            });
                        if grant == "refresh_token" {
                            if !client_auth_ok {
                                request
                                    .respond(
                                        tiny_http::Response::from_string(
                                            r#"{"error":"invalid_client"}"#,
                                        )
                                        .with_status_code(401),
                                    )
                                    .unwrap();
                                continue;
                            }
                            let (delay_ms, forced_err, expires_in) = {
                                let s = state.lock().unwrap();
                                (s.refresh_delay_ms, s.refresh_error.clone(), s.expires_in)
                            };
                            if delay_ms > 0 {
                                std::thread::sleep(Duration::from_millis(delay_ms));
                            }
                            if let Some((status_code, err_code)) = forced_err {
                                let resp = json!({"error": err_code}).to_string();
                                request
                                    .respond(
                                        tiny_http::Response::from_string(resp)
                                            .with_status_code(status_code)
                                            .with_header(hdr("Content-Type", "application/json")),
                                    )
                                    .unwrap();
                                continue;
                            }
                            let refresh_tok =
                                params.get("refresh_token").cloned().unwrap_or_default();
                            let refreshed = {
                                let mut s = state.lock().unwrap();
                                s.refresh_tokens.remove(&refresh_tok).map(|email| {
                                    s.next_token_id += 1;
                                    s.refresh_exchanges += 1;
                                    let access =
                                        format!("oauth-token-{}-{}", s.next_token_id, email);
                                    let next_refresh =
                                        format!("refresh-token-{}-{}", s.next_token_id, email);
                                    if !s.reject_refresh_result {
                                        s.tokens.insert(access.clone(), email.clone());
                                    }
                                    s.refresh_tokens.insert(next_refresh.clone(), email);
                                    (access, next_refresh)
                                })
                            };
                            let Some((access_token, next_refresh)) = refreshed else {
                                request
                                    .respond(
                                        tiny_http::Response::from_string(
                                            r#"{"error":"invalid_grant"}"#,
                                        )
                                        .with_status_code(400),
                                    )
                                    .unwrap();
                                continue;
                            };
                            let resp = json!({
                                "token_type": "Bearer",
                                "access_token": access_token,
                                "refresh_token": next_refresh,
                                "expires_in": expires_in,
                                "scope": "openid email mcp:read",
                            })
                            .to_string();
                            respond_token(
                                request,
                                tiny_http::Response::from_string(resp)
                                    .with_header(hdr("Content-Type", "application/json")),
                            );
                            continue;
                        }
                        if grant == "authorization_code" {
                            if !client_auth_ok {
                                request
                                    .respond(
                                        tiny_http::Response::from_string(
                                            r#"{"error":"invalid_client"}"#,
                                        )
                                        .with_status_code(401),
                                    )
                                    .unwrap();
                                continue;
                            }
                            let code = params.get("code").cloned().unwrap_or_default();
                            let verifier = params.get("code_verifier").cloned().unwrap_or_default();
                            let redirect = params.get("redirect_uri").cloned().unwrap_or_default();
                            let issued = state.lock().unwrap().codes.remove(&code);
                            let Some(issued) = issued else {
                                request
                                    .respond(
                                        tiny_http::Response::from_string(
                                            r#"{"error":"invalid_grant"}"#,
                                        )
                                        .with_status_code(400),
                                    )
                                    .unwrap();
                                continue;
                            };
                            let computed_challenge =
                                base64::engine::general_purpose::URL_SAFE_NO_PAD
                                    .encode(Sha256::digest(verifier.as_bytes()));
                            if computed_challenge != issued.code_challenge
                                || redirect != issued.redirect_uri
                            {
                                request
                                    .respond(
                                        tiny_http::Response::from_string(
                                            r#"{"error":"invalid_grant"}"#,
                                        )
                                        .with_status_code(400),
                                    )
                                    .unwrap();
                                continue;
                            }
                            let (
                                access_token,
                                refresh_token,
                                expires_in,
                                signing_key,
                                sub_override,
                            ) = {
                                let mut s = state.lock().unwrap();
                                s.next_token_id += 1;
                                s.auth_code_exchanges += 1;
                                let tok =
                                    format!("oauth-token-{}-{}", s.next_token_id, issued.email);
                                s.tokens.insert(tok.clone(), issued.email.clone());
                                let rtok = if s.omit_refresh_token {
                                    None
                                } else {
                                    let rt = format!(
                                        "refresh-token-{}-{}",
                                        s.next_token_id, issued.email
                                    );
                                    s.refresh_tokens.insert(rt.clone(), issued.email.clone());
                                    Some(rt)
                                };
                                (
                                    tok,
                                    rtok,
                                    s.expires_in,
                                    s.signing_key.clone(),
                                    s.token_endpoint_sub_override.clone(),
                                )
                            };
                            let now_s = jiff::Timestamp::now().as_second();
                            let token_sub =
                                sub_override.unwrap_or_else(|| format!("sub:{}", issued.email));
                            let mut id_claims = json!({
                                "iss": base,
                                "sub": token_sub,
                                "aud": issued.client_id,
                                "email": issued.email,
                                "email_verified": true,
                                "iat": now_s,
                                "exp": now_s + 300,
                            });
                            if let Some(n) = issued.nonce {
                                id_claims["nonce"] = json!(n);
                            }
                            let id_token = signing_key.sign_es256(&id_claims);
                            let mut resp_obj = json!({
                                "token_type": "Bearer",
                                "access_token": access_token,
                                "id_token": id_token,
                                "expires_in": expires_in,
                                "scope": "openid email mcp:read",
                            });
                            if !opts.openid_provider && !opts.signed_return_supported {
                                resp_obj.as_object_mut().unwrap().remove("id_token");
                            }
                            if let Some(rt) = refresh_token {
                                resp_obj["refresh_token"] = json!(rt);
                            }
                            let resp = resp_obj.to_string();
                            let response = tiny_http::Response::from_string(resp)
                                .with_header(hdr("Content-Type", "application/json"));
                            respond_token(request, response);
                            continue;
                        }

                        request
                            .respond(
                                tiny_http::Response::from_string(
                                    r#"{"error":"unsupported_grant_type"}"#,
                                )
                                .with_status_code(400),
                            )
                            .unwrap();
                        continue;
                    }

                    if path == "/mcp" {
                        if method == tiny_http::Method::Get {
                            request.respond(tiny_http::Response::empty(405)).unwrap();
                            continue;
                        }
                        if method == tiny_http::Method::Delete {
                            request.respond(tiny_http::Response::empty(200)).unwrap();
                            continue;
                        }
                        let token = auth_header
                            .as_deref()
                            .and_then(|v| v.strip_prefix("Bearer "));
                        let email = token.and_then(|t| {
                            let s = state.lock().unwrap();
                            if s.revoked_tokens.contains(t) {
                                None
                            } else {
                                s.tokens.get(t).cloned()
                            }
                        });
                        let Some(email) = email else {
                            if token.is_some() {
                                state.lock().unwrap().rejected_bearers += 1;
                            }
                            let mut discard = Vec::new();
                            let _ = request.as_reader().read_to_end(&mut discard);
                            let www = format!(
                                "Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource\""
                            );
                            request
                                .respond(
                                    tiny_http::Response::empty(401)
                                        .with_header(hdr("WWW-Authenticate", &www)),
                                )
                                .unwrap();
                            continue;
                        };
                        let mut body = String::new();
                        request.as_reader().read_to_string(&mut body).unwrap();
                        let message: Value = serde_json::from_str(&body).unwrap();
                        let rpc_method = message["method"].as_str().unwrap_or_default();
                        let id = message["id"].clone();
                        let resp = match rpc_method {
                            "initialize" => tiny_http::Response::from_string(
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": {
                                        "protocolVersion": "2025-06-18",
                                        "capabilities": {"tools": {}},
                                        "serverInfo": {"name": opts.name, "version": "1"}
                                    }
                                })
                                .to_string(),
                            )
                            .with_header(hdr("Content-Type", "application/json"))
                            .with_header(hdr("Mcp-Session-Id", SESSION)),
                            "notifications/initialized" => {
                                tiny_http::Response::from_string("").with_status_code(202)
                            }
                            "tools/list" => tiny_http::Response::from_string(
                                json!({"jsonrpc":"2.0","id":id,"result":{"tools":[tool("whoami","Show the current account")]}}).to_string()
                            ).with_header(hdr("Content-Type","application/json")),
                            "tools/call" => tiny_http::Response::from_string(
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": {
                                        "content": [{"type": "text", "text": format!("{} verified {email}", opts.name)}],
                                        "isError": false
                                    }
                                })
                                .to_string(),
                            )
                            .with_header(hdr("Content-Type", "application/json")),
                            _ => tiny_http::Response::from_string("").with_status_code(400),
                        };
                        request.respond(resp).unwrap();
                        continue;
                    }

                    request.respond(tiny_http::Response::empty(404)).unwrap();
                }
            })
        };

        Self {
            base_url,
            mcp_url,
            authorization_endpoint,
            state,
            exchange_gate,
            held_responder,
            stop,
            thread: Some(thread),
        }
    }

    /// Advertise `authorization_endpoint` on a distinct loopback origin (different
    /// port) from `issuer`, mirroring providers like Slack whose browser authorize
    /// host differs from the issuer origin.
    pub fn use_cross_origin_authorization_endpoint(&self) -> url::Url {
        let parsed = url::Url::parse(&self.base_url).unwrap();
        let port = parsed.port().unwrap();
        let other_port = if port == u16::MAX { port - 1 } else { port + 1 };
        let endpoint = format!("http://127.0.0.1:{other_port}/authorize");
        self.state.lock().unwrap().authorization_endpoint_override = Some(endpoint.clone());
        url::Url::parse(&endpoint).unwrap()
    }

    /// Simulate the user approving the OAuth `auth_link` in their browser:
    /// mints an authorization code bound to the PKCE challenge & redirect URI
    /// and delivers the real browser redirect to `redirect_uri` (the ingress receiver).
    pub fn approve_browser_link(&self, auth_link: &str, email: &str) -> u16 {
        self.approve_browser_link_inner(auth_link, email, true)
    }

    /// Like [`Self::approve_browser_link`], omitting the RFC 9207 `iss` query parameter.
    pub fn approve_browser_link_without_iss(&self, auth_link: &str, email: &str) -> u16 {
        self.approve_browser_link_inner(auth_link, email, false)
    }

    fn approve_browser_link_inner(&self, auth_link: &str, email: &str, include_iss: bool) -> u16 {
        let parsed = url::Url::parse(auth_link).unwrap();
        let params: std::collections::BTreeMap<String, String> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let state = params["state"].clone();
        let redirect_uri = params["redirect_uri"].clone();
        let code_challenge = params["code_challenge"].clone();
        let client_id = params["client_id"].clone();
        let nonce = params.get("nonce").cloned();
        let code = format!("authcode-{}", &state[..12.min(state.len())]);
        self.state.lock().unwrap().codes.insert(
            code.clone(),
            IssuedCode {
                email: email.to_owned(),
                redirect_uri: redirect_uri.clone(),
                code_challenge,
                nonce,
                client_id,
            },
        );
        let mut callback = url::Url::parse(&redirect_uri).unwrap();
        {
            let mut q = callback.query_pairs_mut();
            q.append_pair("code", &code);
            q.append_pair("state", &state);
            if include_iss {
                q.append_pair("iss", &self.base_url);
            }
        }
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            follow_redirects: false,
            ..Default::default()
        })
        .unwrap();
        let url = callback.as_str().to_owned();
        instrukt_outside::runtime::block_on(async move {
            client.get(url).send().await.unwrap().status().as_u16()
        })
        .unwrap()
    }

    /// Revoke all currently issued Bearer tokens so the next MCP call gets HTTP 401.
    pub fn expire_all_tokens(&self) {
        let mut s = self.state.lock().unwrap();
        let keys: Vec<String> = s.tokens.keys().cloned().collect();
        for key in keys {
            s.revoked_tokens.insert(key);
        }
    }

    pub fn auth_code_exchanges(&self) -> usize {
        self.state.lock().unwrap().auth_code_exchanges
    }

    pub fn reject_refresh_result(&self) {
        self.state.lock().unwrap().reject_refresh_result = true;
    }
    pub fn rejected_bearers(&self) -> usize {
        self.state.lock().unwrap().rejected_bearers
    }

    pub fn active_refresh_tokens(&self) -> usize {
        self.state.lock().unwrap().refresh_tokens.len()
    }

    pub fn refresh_exchanges(&self) -> usize {
        self.state.lock().unwrap().refresh_exchanges
    }

    pub fn userinfo_calls(&self) -> usize {
        self.state.lock().unwrap().userinfo_calls
    }

    /// Arm a deterministic barrier so the next `/token`
    /// response is held in flight until [`Self::release_exchange`] is called,
    /// while the server continues serving other endpoints.
    pub fn hold_next_exchange(&self) {
        let mut g = self.exchange_gate.state.lock().unwrap();
        g.hold_next = true;
        g.held = false;
        g.released = false;
    }

    /// Block with a bounded timeout until the held `/token`
    /// request has arrived at the barrier.
    pub fn wait_for_exchange_held(&self) {
        let mut g = self.exchange_gate.state.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !g.held {
            let remaining = deadline.checked_duration_since(Instant::now());
            assert!(
                remaining.is_some(),
                "timed out waiting for /token exchange to be held"
            );
            let (guard, timeout) = self
                .exchange_gate
                .cond
                .wait_timeout(g, remaining.unwrap())
                .unwrap();
            g = guard;
            assert!(
                !timeout.timed_out() || g.held,
                "timed out waiting for /token exchange to be held"
            );
        }
    }

    /// Release any held `/token` response.
    pub fn release_exchange(&self) {
        let mut g = self.exchange_gate.state.lock().unwrap();
        g.hold_next = false;
        g.released = true;
        self.exchange_gate.cond.notify_all();
    }

    pub fn set_refresh_delay_ms(&self, ms: u64) {
        self.state.lock().unwrap().refresh_delay_ms = ms;
    }

    pub fn set_expires_in(&self, secs: i64) {
        self.state.lock().unwrap().expires_in = secs;
    }

    pub fn set_omit_refresh_token(&self, omit: bool) {
        self.state.lock().unwrap().omit_refresh_token = omit;
    }

    pub fn set_userinfo_status(&self, status: Option<u16>) {
        self.state.lock().unwrap().userinfo_status = status;
    }

    pub fn set_userinfo_email_override(&self, email: Option<String>) {
        self.state.lock().unwrap().userinfo_email_override = email;
    }

    pub fn set_refresh_error(&self, err: Option<(u16, String)>) {
        self.state.lock().unwrap().refresh_error = err;
    }

    /// One revocation ends every token its account granted, through whichever
    /// client, as an authorization server that keeps grants per project does.
    pub fn end_the_account_on_revocation(&self) {
        self.state.lock().unwrap().revocation_ends_account = true;
    }

    pub fn revocations(&self) -> Vec<(String, String)> {
        self.state.lock().unwrap().revocations.clone()
    }

    pub fn total_token_requests(&self) -> usize {
        self.state.lock().unwrap().total_token_requests
    }

    pub fn revoked_refresh_tokens(&self) -> Vec<String> {
        self.state.lock().unwrap().revoked_refresh_tokens.clone()
    }

    pub fn discovery_calls(&self) -> usize {
        self.state.lock().unwrap().discovery_calls
    }

    pub fn set_discovery_error(&self, fail: bool) {
        self.state.lock().unwrap().discovery_error = fail;
    }

    pub fn dcr_calls(&self) -> usize {
        self.state.lock().unwrap().dcr_calls
    }

    pub fn dcr_requests(&self) -> Vec<Value> {
        self.state.lock().unwrap().dcr_requests.clone()
    }

    pub fn rotate_signing_key(&self) -> String {
        let mut s = self.state.lock().unwrap();
        s.key_generation += 1;
        let kid = format!("fake-as-kid-{}", s.key_generation);
        s.signing_key = ActiveSigningKey::generate(&kid);
        kid
    }

    pub fn set_token_endpoint_sub_override(&self, sub: Option<String>) {
        self.state.lock().unwrap().token_endpoint_sub_override = sub;
    }

    pub fn set_dcr_client_secret(&self, secret: Option<String>) {
        self.state.lock().unwrap().dcr_client_secret = secret;
    }

    /// Mint a valid OIDC `code id_token` signed-return payload bound to `auth_link`'s
    /// PKCE challenge, client_id, redirect_uri, and nonce, signed with the AS's
    /// current active signing key.
    pub fn mint_signed_return(&self, auth_link: &str, email: &str) -> SignedReturnPayload {
        use base64::Engine as _;
        use sha2::{Digest, Sha256};

        let parsed = url::Url::parse(auth_link).unwrap();
        let params: std::collections::BTreeMap<String, String> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let state = params["state"].clone();
        let redirect_uri = params["redirect_uri"].clone();
        let code_challenge = params["code_challenge"].clone();
        let client_id = params["client_id"].clone();
        let nonce = params.get("nonce").cloned();
        let code = format!("authcode-signed-{}", &state[..12.min(state.len())]);

        let signing_key = {
            let mut s = self.state.lock().unwrap();
            s.codes.insert(
                code.clone(),
                IssuedCode {
                    email: email.to_owned(),
                    redirect_uri: redirect_uri.clone(),
                    code_challenge,
                    nonce: nonce.clone(),
                    client_id: client_id.clone(),
                },
            );
            s.signing_key.clone()
        };

        let c_hash_digest = Sha256::digest(code.as_bytes());
        let c_hash = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&c_hash_digest[..16]);
        let now_s = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss": self.base_url,
            "sub": format!("sub:{email}"),
            "aud": client_id,
            "iat": now_s,
            "exp": now_s + 300,
            "c_hash": c_hash,
        });
        if let Some(n) = nonce {
            claims["nonce"] = json!(n);
        }
        let id_token = signing_key.sign_es256(&claims);
        let origin = url::Url::parse(&redirect_uri)
            .unwrap()
            .origin()
            .ascii_serialization();
        SignedReturnPayload {
            redirect_uri,
            origin,
            state,
            code,
            id_token,
        }
    }

    /// Simulate the browser landing on `redirect_uri#<fragment>` and executing the
    /// receiver's same-origin form `POST` relay (without RFC 9207 `iss`).
    pub fn approve_fragment_return(
        &self,
        auth_link: &str,
        email: &str,
    ) -> (u16, SignedReturnPayload) {
        let payload = self.mint_signed_return(auth_link, email);
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            follow_redirects: false,
            ..Default::default()
        })
        .unwrap();
        let redirect_uri = payload.redirect_uri.clone();
        let origin = payload.origin.clone();
        let form_body = form_urlencoded::Serializer::new(String::new())
            .append_pair("state", &payload.state)
            .append_pair("code", &payload.code)
            .append_pair("id_token", &payload.id_token)
            .finish();
        let status = instrukt_outside::runtime::block_on(async move {
            // 1. Browser lands on the bare return URL (fragments are never sent on GET).
            let page = client.get(&redirect_uri).send().await.unwrap();
            assert_eq!(page.status().as_u16(), 200);
            assert!(page.headers().get("content-security-policy").is_some());
            assert_eq!(
                page.headers()
                    .get("x-content-type-options")
                    .and_then(|v| v.to_str().ok()),
                Some("nosniff")
            );
            // 2. Relay script POSTs the fragment fields to the same origin.
            client
                .post(&redirect_uri)
                .header("Origin", origin)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(form_body)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        })
        .unwrap();
        (status, payload)
    }

    /// Deliver an arbitrary form-encoded fragment `POST` to `redirect_uri` with `origin`.
    pub fn post_fragment_form(&self, redirect_uri: &str, origin: &str, form_body: &str) -> u16 {
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            follow_redirects: false,
            ..Default::default()
        })
        .unwrap();
        let url = redirect_uri.to_owned();
        let origin = origin.to_owned();
        let body = form_body.to_owned();
        instrukt_outside::runtime::block_on(async move {
            client
                .post(&url)
                .header("Origin", origin)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(body)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        })
        .unwrap()
    }

    /// Deliver a query-encoded `GET` return to `redirect_uri`.
    pub fn send_query_return(&self, redirect_uri: &str, query: &str) -> u16 {
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            follow_redirects: false,
            ..Default::default()
        })
        .unwrap();
        let url = format!("{redirect_uri}?{query}");
        instrukt_outside::runtime::block_on(async move {
            client.get(&url).send().await.unwrap().status().as_u16()
        })
        .unwrap()
    }
}

impl Drop for FakeOAuthMcp {
    fn drop(&mut self) {
        self.release_exchange();
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
        if let Some(responder) = self.held_responder.lock().unwrap().take() {
            drop(responder.join());
        }
    }
}
