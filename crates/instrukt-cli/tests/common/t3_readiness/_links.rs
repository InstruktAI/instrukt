//! T3's links between computers: this computer's server hands out a
//! credential for a linked one, which trades it once for a token.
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
/// T3.
pub fn link(env: &TestEnv, other: &TestEnv) {
    env.readiness_server();
    other.readiness_server();
    let there = other.path("t3-readiness");
    let links = json!({ environment(&there): {
        "dir": there,
        "descriptor": super::state_file(other),
    } });
    std::fs::write(env.path("t3-readiness/links.json"), links.to_string()).unwrap();
}

/// How often `env`'s server was signed in to from a linked computer.
pub fn sign_ins(env: &TestEnv) -> usize {
    std::fs::read_dir(env.path("t3-readiness/tokens")).map_or(0, |tokens| {
        tokens
            .filter(|token| {
                let name = token.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with("linked-")
            })
            .count()
    })
}

/// `peerLinks.pairClient`, asked under a session of `scopes`.
pub fn pair(dir: &Path, payload: &Value, scopes: &str) -> Value {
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
    std::fs::write(there.join("pairings").join(&credential), scopes).unwrap();
    json!({"_tag":"Success","value":{
        "type":"credential","environmentId":environment,"label":"Linked",
        "urls":[server["origin"]],"credential":credential,"expiresAt":"2126-11-06T10:03:00Z"}})
}

/// `POST /oauth/token`: a credential is good for one token, with no scope
/// its asker lacked.
pub fn exchange(dir: &Path, mut stream: TcpStream) {
    let mut head = Vec::new();
    let mut byte = [0; 1];
    while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    let form: std::collections::BTreeMap<String, String> =
        url::form_urlencoded::parse(&body).into_owned().collect();
    let pairing = dir.join("pairings").join(&form["subject_token"]);
    let granted = std::fs::read_to_string(&pairing).ok().filter(|scopes| {
        std::fs::remove_file(&pairing).unwrap();
        let asked = form["scope"].split(' ');
        asked
            .into_iter()
            .all(|one| scopes.split(' ').any(|s| s == one))
    });
    let (status, answer) = if granted.is_some() {
        let token = format!("token-of-{}", form["subject_token"]);
        std::fs::create_dir_all(dir.join("tokens")).unwrap();
        std::fs::write(
            dir.join(format!("tokens/linked-{}.json", form["subject_token"])),
            json!({"digest":hex::encode(Sha256::digest(token.as_bytes())),
                "expires":"2126-11-06T10:00:00Z","revoked":false,"scope":form["scope"],
                "owner":std::process::id(),"label":form["client_label"]})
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
