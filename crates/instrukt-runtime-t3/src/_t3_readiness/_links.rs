//! Connections to the T3 servers of linked computers.
//!
//! T3 hands a client of this computer's server a one-time credential for an
//! environment it is linked to with full access. With it the adapter signs
//! in there and makes the calls it makes here, at that server's address.
//! T3 keeps such a sign-in for 30 days and lets no client end its own, so
//! one is kept per environment for as long as the process runs and reused,
//! and a new one ends the earlier ones from here that nothing uses.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use instrukt_runtime::RuntimeError;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde_json::json;

use super::_rpc::{Token, rpc_within, sign_in_of, stream_while};
use super::{Access, TIMEOUT, refused, server_endpoint};

/// What a session elsewhere needs, and no more: T3 grants a client no scope
/// that the token asking for the credential lacks.
const WORK: &str = "orchestration:read orchestration:operate";
/// What ending earlier sign-ins needs.
const TIDYING: &str = "access:read access:write";
/// A sign-in from here that was not used for this long serves no process:
/// one that runs connects every minute.
const UNUSED: SignedDuration = SignedDuration::from_hours(24);

/// The sign-ins at linked computers this process holds.
#[derive(Default)]
pub(crate) struct Links(Mutex<BTreeMap<String, Arc<Linked>>>);

/// A linked computer's server, signed in to.
pub(crate) struct Linked {
    pub(super) endpoint: url::Url,
    pub(super) secret: String,
    /// Which sign-in this is, known here and at that server alone.
    pub(crate) sign_in: String,
    refused: AtomicBool,
}

impl Linked {
    /// The server no longer takes this sign-in; the next use makes a new one.
    pub(super) fn retire(&self) {
        self.refused.store(true, Ordering::Relaxed);
    }
}

/// T3's answer to a request for a credential.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Pairing {
    Credential {
        urls: Vec<String>,
        credential: String,
    },
    #[serde(other)]
    Unsupported,
}

#[derive(Deserialize)]
struct SignedIn {
    access_token: String,
}

impl Links {
    /// The server of `environment`, signed in to now or before.
    pub(crate) fn open(
        &self,
        here: Access<'_>,
        environment: &str,
    ) -> Result<Arc<Linked>, RuntimeError> {
        // Held while signing in, so that one process makes one sign-in.
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(linked) = kept
            .get(environment)
            .filter(|linked| !linked.refused.load(Ordering::Relaxed))
        {
            return Ok(Arc::clone(linked));
        }
        let linked = Arc::new(sign_in(here, environment)?);
        kept.insert(environment.to_owned(), Arc::clone(&linked));
        tracing::info!(event = "t3_link_signed_in", environment);
        Ok(linked)
    }
}

fn sign_in(here: Access<'_>, environment: &str) -> Result<Linked, RuntimeError> {
    let linked = sign_in_for(here, environment, WORK)?;
    if let Err(error) = tidy(here, environment) {
        tracing::warn!(event = "t3_link_sign_ins_untidied", environment, %error);
    }
    Ok(linked)
}

/// Ends the sign-ins of earlier processes here, which none could end itself.
/// The one this takes is ended by a later one the same way.
fn tidy(here: Access<'_>, environment: &str) -> Result<(), RuntimeError> {
    let access = sign_in_for(here, environment, TIDYING)?;
    let clients = clients(&access.endpoint, &access.secret)?;
    let unused = leftovers(&clients, Timestamp::now());
    let mut origin = at(&access.endpoint, "/api/auth/clients/revoke");
    let scheme = if origin.scheme() == "wss" {
        "https"
    } else {
        "http"
    };
    origin
        .set_scheme(scheme)
        .map_err(|()| refused("invalid address of a linked computer"))?;
    for session in unused {
        let answer = post(origin.clone(), |request| {
            request
                .bearer_auth(&access.secret)
                .json(&json!({ "sessionId": session }))
        })?;
        if !answer.status.is_success() {
            return Err(refused("the linked computer did not end an unused sign-in"));
        }
    }
    Ok(())
}

/// The sign-ins at this computer's own server.
pub(crate) fn sign_ins(here: Access<'_>) -> Result<Vec<String>, RuntimeError> {
    let endpoint = server_endpoint(here.home, here.env)?;
    let token = Token::issue_scoped(here.issuing, "access:read", "instrukt-sign-ins")?;
    let known = clients(&endpoint, &token.secret);
    if let Err(cleanup) = token.revoke_quick() {
        tracing::warn!(event = "t3_link_token_cleanup_failed", %cleanup);
    }
    Ok(known?.into_iter().map(|client| client.session_id).collect())
}

/// The sign-ins the server at `endpoint` lists.
fn clients(endpoint: &url::Url, secret: &str) -> Result<Vec<Client>, RuntimeError> {
    let deadline = Instant::now() + TIMEOUT;
    let known = RefCell::new(None);
    stream_while(
        endpoint,
        secret,
        "subscribeAuthAccess",
        &json!({}),
        &|| known.borrow().is_none() && Instant::now() < deadline,
        &mut |event| {
            if event["type"] == "snapshot" {
                let clients = Vec::<Client>::deserialize(&event["payload"]["clientSessions"])
                    .map_err(|_| refused("unrecognized sign-ins of a linked computer"))?;
                *known.borrow_mut() = Some(clients);
            }
            Ok(())
        },
    )
    .map_err(|error| error.into_dispatch().into_inner())?;
    // An unanswered question is no empty list.
    known
        .into_inner()
        .ok_or_else(|| refused("no answer about the sign-ins of a computer"))
}

/// A sign-in as the server lists it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Client {
    session_id: String,
    client: ClientName,
    issued_at: Timestamp,
    last_connected_at: Option<Timestamp>,
    connected: bool,
    /// The one that asked.
    current: bool,
}

/// T3 names a sign-in after the token that asked for it and the computer it
/// asked from, so one name is one program on one computer.
#[derive(Deserialize)]
struct ClientName {
    label: Option<String>,
}

/// The sign-ins of this program on this computer that nothing uses.
fn leftovers(clients: &[Client], now: Timestamp) -> Vec<&str> {
    let mine = clients
        .iter()
        .find(|client| client.current)
        .and_then(|client| client.client.label.as_deref());
    let Some(mine) = mine else {
        return Vec::new();
    };
    clients
        .iter()
        .filter(|client| {
            let used = client.last_connected_at.unwrap_or(client.issued_at);
            !client.current
                && !client.connected
                && client.client.label.as_deref() == Some(mine)
                && now.duration_since(used) >= UNUSED
        })
        .map(|client| client.session_id.as_str())
        .collect()
}

fn sign_in_for(here: Access<'_>, environment: &str, scopes: &str) -> Result<Linked, RuntimeError> {
    let endpoint = server_endpoint(here.home, here.env)?;
    // T3 hands out credentials on `access:write` alone, and passes on no
    // scope the asking token lacks.
    let mut asking: Vec<&str> = scopes.split(' ').collect();
    if !asking.contains(&"access:write") {
        asking.push("access:write");
    }
    let token = Token::issue_with_scopes(here.issuing, &asking, "instrukt-link", TIMEOUT)?;
    let answer = rpc_within(
        &endpoint,
        &token.secret,
        "peerLinks.pairClient",
        "sign-in at a linked computer",
        json!({ "environmentId": environment }),
        TIMEOUT,
        &mut || Ok(()),
    )
    .map_err(|error| error.into_dispatch().into_inner());
    if let Err(cleanup) = token.revoke_quick() {
        tracing::warn!(event = "t3_link_token_cleanup_failed", %cleanup);
    }
    let Pairing::Credential { urls, credential } = serde_json::from_value(answer?)
        .map_err(|_| refused("unrecognized answer about a linked computer"))?
    else {
        return Err(refused("the linked computer admits no client from here"));
    };
    let mut failure = refused("the linked computer has no address to reach it at");
    for address in urls {
        match exchange(&address, &credential, scopes) {
            Ok(linked) => return Ok(linked),
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

/// An answer of a linked computer, read whole.
struct Answer {
    status: reqwest::StatusCode,
    body: String,
}

fn post(
    url: url::Url,
    fill: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
) -> Result<Answer, RuntimeError> {
    let unreachable = || refused("the linked computer cannot be reached");
    let client = instrukt_outside::http::shared_no_redirect_client().map_err(|_| unreachable())?;
    let request = fill(client.post(url).timeout(TIMEOUT));
    instrukt_outside::runtime::block_on(async {
        let response = request.send().await.map_err(|_| unreachable())?;
        let status = response.status();
        let body = response.text().await.map_err(|_| unreachable())?;
        Ok(Answer { status, body })
    })
    .map_err(|_| unreachable())?
}

/// Trades the credential for a token at `address`.
fn exchange(address: &str, credential: &str, scopes: &str) -> Result<Linked, RuntimeError> {
    let origin = url::Url::parse(address)
        .ok()
        .filter(protected)
        .ok_or_else(|| refused("a linked computer is reached over an encrypted address only"))?;
    let form = [
        (
            "grant_type",
            "urn:ietf:params:oauth:grant-type:token-exchange",
        ),
        ("subject_token", credential),
        (
            "subject_token_type",
            "urn:t3:params:oauth:token-type:environment-bootstrap",
        ),
        (
            "requested_token_type",
            "urn:ietf:params:oauth:token-type:access_token",
        ),
        ("scope", scopes),
    ];
    let answer = post(at(&origin, "/oauth/token"), |request| request.form(&form))?;
    if !answer.status.is_success() {
        return Err(refused("the linked computer refused the sign-in"));
    }
    let signed_in: SignedIn = serde_json::from_str(&answer.body)
        .map_err(|_| refused("unrecognized sign-in answer of a linked computer"))?;
    let sign_in = sign_in_of(&signed_in.access_token)
        .ok_or_else(|| refused("unrecognized token of a linked computer"))?;
    let mut endpoint = at(&origin, "/ws");
    let scheme = if origin.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    endpoint
        .set_scheme(scheme)
        .map_err(|()| refused("invalid address of a linked computer"))?;
    endpoint.set_query(Some("orchestrationProtocol=2"));
    Ok(Linked {
        endpoint,
        secret: signed_in.access_token,
        sign_in,
        refused: AtomicBool::new(false),
    })
}

fn at(origin: &url::Url, path: &str) -> url::Url {
    let mut url = origin.clone();
    url.set_path(path);
    url.set_query(None);
    url.set_fragment(None);
    url
}

/// Whether what is sent to `origin` stays private on its way: encrypted, or
/// never leaving this computer.
fn protected(origin: &url::Url) -> bool {
    match (origin.scheme(), origin.host()) {
        ("https", Some(_)) => true,
        ("http", Some(url::Host::Ipv4(address))) => address.is_loopback(),
        ("http", Some(url::Host::Ipv6(address))) => address.is_loopback(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(id: &str, label: &str, used_hours_ago: i64) -> Client {
        Client {
            session_id: id.into(),
            client: ClientName {
                label: Some(label.into()),
            },
            issued_at: Timestamp::UNIX_EPOCH,
            last_connected_at: Some(now() - SignedDuration::from_hours(used_hours_ago)),
            connected: false,
            current: id == "current",
        }
    }

    fn now() -> Timestamp {
        Timestamp::UNIX_EPOCH + SignedDuration::from_hours(1000)
    }

    #[test]
    fn only_unused_sign_ins_of_this_program_on_this_computer_are_left_over() {
        let mut connected = client("connected", "instrukt-link · via Home", 48);
        connected.connected = true;
        let clients = [
            client("current", "instrukt-link · via Home", 0),
            client("old", "instrukt-link · via Home", 48),
            client("in use", "instrukt-link · via Home", 1),
            connected,
            client("another computer's", "instrukt-link · via Laptop", 48),
            client("the developer's phone", "Phone", 48),
        ];
        assert_eq!(leftovers(&clients, now()), ["old"]);
    }
}
