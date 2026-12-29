//! T3's links between computers: this computer's server hands out a
//! credential for a linked one, which trades it once for a token.
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::TestEnv;

/// The scopes of a token at a linked computer.
pub const LINKED_SCOPES: &str = "orchestration:read orchestration:operate";

static CREDENTIALS: AtomicUsize = AtomicUsize::new(0);

/// The environment id of the server whose files are in `dir`.
pub fn environment(dir: &Path) -> String {
    format!(
        "environment-{}",
        hex::encode(Sha256::digest(dir.to_string_lossy().as_bytes()))
    )
}

/// Links `env`'s computer to `other` with full access, as its owner does in
/// T3, beside those it is linked to already.
pub fn link(env: &TestEnv, other: &TestEnv) {
    env.readiness_server();
    other.readiness_server();
    let there = other.path("t3-readiness");
    let kept = env.path("t3-readiness/links.json");
    let mut links: Value = std::fs::read(&kept)
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .unwrap_or_else(|_| json!({}));
    links[environment(&there)] = json!({
        "dir": there,
        "descriptor": super::state_file(other),
    });
    std::fs::write(kept, links.to_string()).unwrap();
}

/// How many sign-ins from linked computers `env`'s server holds.
pub fn sign_ins(env: &TestEnv) -> usize {
    std::fs::read_dir(env.path("t3-readiness/tokens")).map_or(0, |tokens| {
        tokens
            .filter(|token| {
                let path = token.as_ref().unwrap().path();
                let token: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
                token["issuedAt"].is_string() && token["revoked"] == false
            })
            .count()
    })
}

/// `peerLinks.pairClient`, asked under a session of `scopes`.
pub fn pair(dir: &Path, payload: &Value, asking: &Value) -> Value {
    let scopes = asking["scope"].as_str().unwrap();
    if !scopes.split(' ').any(|scope| scope == "access:write") {
        return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{
            "_tag":"EnvironmentAuthorizationError",
            "message":"The authenticated token is missing required scope: access:write."}}]});
    }
    let links: Value = std::fs::read(dir.join("links.json"))
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .unwrap_or_default();
    let environment = payload["environmentId"].as_str().unwrap();
    let Some(link) = links.get(environment) else {
        return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{
            "_tag":"PeerLinkError","message":"No link to that environment."}}]});
    };
    let there = PathBuf::from(link["dir"].as_str().unwrap());
    let server: Value =
        serde_json::from_slice(&std::fs::read(link["descriptor"].as_str().unwrap()).unwrap())
            .unwrap();
    let credential = format!("credential-{}", CREDENTIALS.fetch_add(1, Ordering::Relaxed));
    std::fs::create_dir_all(there.join("pairings")).unwrap();
    let label = format!(
        "{} · via {}",
        asking["label"].as_str().unwrap(),
        dir.display()
    );
    let pairing = json!({"scopes": scopes, "label": label});
    std::fs::write(
        there.join("pairings").join(&credential),
        pairing.to_string(),
    )
    .unwrap();
    json!({"_tag":"Success","value":{
        "type":"credential","environmentId":environment,"label":"Linked",
        "urls":[server["origin"]],"credential":credential,"expiresAt":"2126-11-06T10:03:00Z"}})
}

/// A request's lower-cased head and its body.
fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let mut head = Vec::new();
    let mut byte = [0; 1];
    while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
        head.push(byte[0]);
    }
    // Names of headers in lower case; what they hold as it came.
    let head: String = String::from_utf8(head)
        .unwrap()
        .lines()
        .map(|line| match line.split_once(": ") {
            Some((name, value)) => format!("{}: {value}\n", name.to_ascii_lowercase()),
            None => format!("{line}\n"),
        })
        .collect();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    (head, body)
}

/// `POST /oauth/token`: a credential is good for one token, with no scope
/// its asker lacked.
pub fn exchange(dir: &Path, mut stream: TcpStream) {
    let (_, body) = read_request(&mut stream);
    let form: std::collections::BTreeMap<String, String> =
        url::form_urlencoded::parse(&body).into_owned().collect();
    let pairing = dir.join("pairings").join(&form["subject_token"]);
    let granted = std::fs::read(&pairing).ok().and_then(|bytes| {
        std::fs::remove_file(&pairing).unwrap();
        let granted: Value = serde_json::from_slice(&bytes).unwrap();
        let mut scopes = granted["scopes"].as_str().unwrap().split(' ');
        let all = form["scope"]
            .split(' ')
            .all(|one| scopes.clone().any(|s| s == one));
        scopes.next().filter(|_| all)?;
        Some(granted["label"].clone())
    });
    let (status, answer) = if let Some(label) = granted {
        let id = format!("linked-{}", form["subject_token"]);
        let claims = json!({"v":1,"kind":"session","sid":id}).to_string();
        let token = format!("{}.signature", URL_SAFE_NO_PAD.encode(claims));
        std::fs::create_dir_all(dir.join("tokens")).unwrap();
        std::fs::write(
            dir.join(format!("tokens/{id}.json")),
            json!({"digest":hex::encode(Sha256::digest(token.as_bytes())),
                "expires":"2126-11-06T10:00:00Z","revoked":false,"scope":form["scope"],
                "owner":std::process::id(),"label":label,
                "issuedAt":jiff::Timestamp::now().to_string()})
            .to_string(),
        )
        .unwrap();
        (
            "200 OK",
            json!({"access_token":token,"token_type":"Bearer","expires_in":2_592_000,
                "issued_token_type":"urn:ietf:params:oauth:token-type:access_token",
                "scope":form["scope"]}),
        )
    } else {
        ("401 Unauthorized", json!({"error":"invalid_grant"}))
    };
    let answer = answer.to_string();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    )
    .unwrap();
}

/// `subscribeAuthAccess`: the sign-ins of the server, `current` the one that
/// asks.
pub fn sign_in_list(dir: &Path, current: &str) -> Value {
    let clients: Vec<Value> = std::fs::read_dir(dir.join("tokens"))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let id = path.file_stem()?.to_string_lossy().into_owned();
            let token: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
            let issued = token["issuedAt"].as_str()?;
            (token["revoked"] == false).then(|| {
                json!({"sessionId":id,"client":{"label":token["label"]},"issuedAt":issued,
                    "lastConnectedAt":null,"connected":false,"current":id == current})
            })
        })
        .collect();
    json!({"version":1,"revision":1,"type":"snapshot",
        "payload":{"pairingLinks":[],"clientSessions":clients}})
}

/// Dates every sign-in at `env`'s server back by `days`.
pub fn age_sign_ins(env: &TestEnv, days: i64) {
    let issued = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24 * days);
    for entry in std::fs::read_dir(env.path("t3-readiness/tokens")).unwrap() {
        let path = entry.unwrap().path();
        let mut token: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if token["issuedAt"].is_string() {
            token["issuedAt"] = issued.to_string().into();
            std::fs::write(&path, token.to_string()).unwrap();
        }
    }
}

/// `POST /api/auth/clients/revoke`.
pub fn revoke(dir: &Path, mut stream: TcpStream) {
    let (head, body) = read_request(&mut stream);
    let session = head
        .lines()
        .find_map(|line| line.strip_prefix("authorization: Bearer "))
        .and_then(|token| super::session(dir, token));
    let asked: Value = serde_json::from_slice(&body).unwrap();
    let status = if session.is_some() {
        let id = asked["sessionId"].as_str().unwrap();
        let path = dir.join(format!("tokens/{id}.json"));
        let mut token: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        token["revoked"] = true.into();
        std::fs::write(&path, token.to_string()).unwrap();
        "200 OK"
    } else {
        "401 Unauthorized"
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    )
    .unwrap();
}
