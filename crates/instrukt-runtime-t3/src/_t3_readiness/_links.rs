//! Connections to the T3 servers of linked computers.
//!
//! T3 hands a client of this computer's server a one-time credential for an
//! environment it is linked to with full access. With it the adapter signs
//! in there and makes the calls it makes here, at that server's address.
//! T3 keeps such a sign-in for 30 days and lets no client end its own, so
//! one is kept per environment for as long as the process runs and reused.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use instrukt_runtime::RuntimeError;
use serde::Deserialize;
use serde_json::json;

use super::_rpc::{Token, rpc_within};
use super::{Access, TIMEOUT, refused, server_endpoint};

/// What a session elsewhere needs, and no more: T3 grants a client no scope
/// that the token asking for the credential lacks.
const SCOPES: &str = "orchestration:read orchestration:operate";
/// The name the sign-in carries in the linked computer's list of clients.
const CLIENT: &str = "instrukt";

/// The sign-ins at linked computers this process holds.
#[derive(Default)]
pub(crate) struct Links(Mutex<BTreeMap<String, Arc<Linked>>>);

/// A linked computer's server, signed in to.
pub(crate) struct Linked {
    pub(super) endpoint: url::Url,
    pub(super) secret: String,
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
    let endpoint = server_endpoint(here.home, here.env)?;
    let token = Token::issue_with_scopes(
        here.issuing,
        &[
            "orchestration:read",
            "orchestration:operate",
            // T3 hands out credentials on this scope alone.
            "access:write",
        ],
        "instrukt-link",
        TIMEOUT,
    )?;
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
        match exchange(&address, &credential) {
            Ok(linked) => return Ok(linked),
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

/// Trades the credential for a token at `address`.
fn exchange(address: &str, credential: &str) -> Result<Linked, RuntimeError> {
    let origin = url::Url::parse(address)
        .ok()
        .filter(protected)
        .ok_or_else(|| refused("a linked computer is reached over an encrypted address only"))?;
    let unreachable = || refused("the linked computer cannot be reached");
    let client = instrukt_outside::http::shared_no_redirect_client().map_err(|_| unreachable())?;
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
        ("scope", SCOPES),
        ("client_label", CLIENT),
    ];
    let token = at(&origin, "/oauth/token");
    let signed_in: SignedIn = instrukt_outside::runtime::block_on(async {
        let response = client
            .post(token)
            .timeout(TIMEOUT)
            .form(&form)
            .send()
            .await
            .map_err(|_| unreachable())?;
        if !response.status().is_success() {
            return Err(refused("the linked computer refused the sign-in"));
        }
        response
            .json()
            .await
            .map_err(|_| refused("unrecognized sign-in answer of a linked computer"))
    })
    .map_err(|_| unreachable())??;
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
