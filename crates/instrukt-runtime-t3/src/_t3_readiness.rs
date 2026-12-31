//! Protocol- and shape-validated T3 WebSocket RPC, HTTP project snapshot,
//! readiness, and shared `orchestration:read` token lease lifecycle.
mod _issuing;
mod _links;
mod _projects;
mod _rpc;
mod _snapshot;

use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_runtime::{ObservedSnapshot, RuntimeError};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

pub(crate) use _issuing::Issuing;
pub(crate) use _links::{Linked, Links, sign_ins};
pub(crate) use _projects::{
    LiveProject, admit_selection, canonical_root, environment, exact_project_id, launch,
    live_projects, project_id_at, resolve_launch,
};
pub(crate) use _rpc::{
    Access, Admission, ReadSession, RpcFailure, dispatch, get_thread_family, get_thread_projection,
    rpc_within, stream_while, stream_while_polling,
};
pub(crate) use _snapshot::{configured, snapshot};

use _rpc::Token;
use _snapshot::{acquire, read_rpc, translate};

/// Default limit on one T3 CLI launch and on one snapshot read.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);
/// Limit on the one attempt to revoke a token. It covers the start of T3's
/// command line, which alone takes one to two seconds on a busy computer.
const REVOKE_TIMEOUT: Duration = Duration::from_secs(5);
/// The lifetime T3 gives a readiness / live-read token (`--ttl`).
const TOKEN_LIFETIME: &str = "5m";
const TOKEN_LIFETIME_SECONDS: i64 = 300;
/// How long before its expiry a token is replaced.
const RENEW_BEFORE_SECONDS: i64 = 60;

pub(crate) type SharedSnapshot = Arc<RwLock<Option<Arc<ObservedSnapshot>>>>;

pub(crate) fn new_shared_snapshot() -> SharedSnapshot {
    Arc::new(RwLock::new(None))
}

pub(crate) fn read_shared_snapshot(slot: &SharedSnapshot) -> Option<Arc<ObservedSnapshot>> {
    match slot.read() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

fn publish_shared_snapshot(slot: &SharedSnapshot, observed: &Arc<ObservedSnapshot>) {
    let next = Some(Arc::clone(observed));
    match slot.write() {
        Ok(mut guard) => *guard = next,
        Err(poisoned) => *poisoned.into_inner() = next,
    }
}

fn refused(cause: &'static str) -> RuntimeError {
    RuntimeError::Unavailable {
        cause: instrukt_runtime::NativeCause::Refused { cause },
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeState {
    version: u64,
    pid: u32,
    port: u16,
    origin: String,
    server_version: Option<String>,
}

#[derive(Default)]
struct LeaseSlot {
    kept: Option<(Arc<Token>, Timestamp)>,
    closed: bool,
}

/// Shared `orchestration:read` session-token lease held by long-lived `T3` adapters
/// and readiness refreshers, eliminating per-poll auth subprocesses while refreshing
/// once on HTTP 401 and revoking cleanly on shutdown or drop. A token it replaces
/// is revoked once its last reader is done with it.
pub(crate) struct ReadTokenLease {
    label: &'static str,
    issuing: Issuing,
    slot: Mutex<LeaseSlot>,
    /// Held while a token is issued, so that concurrent readers wait for the
    /// one issue instead of starting their own.
    turn: Mutex<()>,
}

impl ReadTokenLease {
    pub(crate) fn new(issuing: Issuing) -> Self {
        Self::with_label("instrukt-live-read", issuing)
    }

    pub(crate) fn for_readiness(issuing: Issuing) -> Self {
        Self::with_label("instrukt-readiness", issuing)
    }

    pub(crate) fn with_label(label: &'static str, issuing: Issuing) -> Self {
        Self {
            label,
            issuing,
            slot: Mutex::default(),
            turn: Mutex::default(),
        }
    }

    fn lock_slot(&self) -> MutexGuard<'_, LeaseSlot> {
        match self.slot.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// The kept token while it is not due for renewal.
    fn current(&self, now: Timestamp) -> Result<Option<Arc<Token>>, RuntimeError> {
        let slot = self.lock_slot();
        if slot.closed {
            return Err(refused("the runner is stopping"));
        }
        Ok(slot
            .kept
            .as_ref()
            .filter(|(_, renew_at)| now < *renew_at)
            .map(|(token, _)| Arc::clone(token)))
    }

    pub(crate) fn get_or_issue(&self, timeout: Duration) -> Result<Arc<Token>, RuntimeError> {
        self.get_or_issue_at(Timestamp::now(), timeout)
    }

    pub(crate) fn get_or_issue_at(
        &self,
        now: Timestamp,
        timeout: Duration,
    ) -> Result<Arc<Token>, RuntimeError> {
        if let Some(token) = self.current(now)? {
            return Ok(token);
        }
        let _turn = match self.turn.lock() {
            Ok(turn) => turn,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(token) = self.current(now)? {
            return Ok(token);
        }
        let next = Arc::new(Token::issue_scoped_within(
            &self.issuing,
            "orchestration:read",
            self.label,
            timeout,
        )?);
        let renew_at = now
            .checked_add(SignedDuration::from_secs(
                TOKEN_LIFETIME_SECONDS - RENEW_BEFORE_SECONDS,
            ))
            .map_err(|_| refused("cannot compute the token's renewal time"))?;
        let earlier = {
            let mut slot = self.lock_slot();
            if slot.closed {
                drop(slot);
                drop(next);
                return Err(refused("the runner is stopping"));
            }
            slot.kept.replace((Arc::clone(&next), renew_at))
        };
        drop(earlier);
        Ok(next)
    }

    /// Whether `secret` is still the token to use: not replaced, not due for
    /// renewal, and the lease not shut down.
    pub(crate) fn holds(&self, secret: &str) -> bool {
        let slot = self.lock_slot();
        !slot.closed
            && slot.kept.as_ref().is_some_and(|(token, renew_at)| {
                token.secret == secret && Timestamp::now() < *renew_at
            })
    }

    pub(crate) fn is_shut_down(&self) -> bool {
        self.lock_slot().closed
    }

    pub(crate) fn invalidate_if_matching(&self, stale: &str) {
        let stale_token = {
            let mut slot = self.lock_slot();
            if slot
                .kept
                .as_ref()
                .is_some_and(|(token, _)| token.secret == stale)
            {
                slot.kept.take()
            } else {
                None
            }
        };
        if let Some((token, _)) = stale_token
            && let Err(error) = token.revoke_quick()
        {
            tracing::warn!(event = "t3_live_read_token_cleanup_failed", %error);
        }
    }

    pub(crate) fn shutdown(&self) {
        let kept = {
            let mut slot = self.lock_slot();
            slot.closed = true;
            slot.kept.take()
        };
        if let Some((token, _)) = kept
            && let Err(error) = token.revoke_quick()
        {
            tracing::warn!(event = "t3_live_read_token_cleanup_failed", %error);
        }
    }
}

impl Drop for ReadTokenLease {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) fn server_endpoint(home: &Home, env: &Env) -> Result<url::Url, RuntimeError> {
    let location = crate::_t3_home::T3Home::discover(home, env);
    let bytes = std::fs::read(location.descriptor())
        .map_err(|_| refused("cannot discover the local running server"))?;
    let state: RuntimeState =
        serde_json::from_slice(&bytes).map_err(|_| refused("unrecognized server runtime state"))?;
    if state.version != 1 || state.pid == 0 || state.port == 0 {
        return Err(refused("unsupported server runtime descriptor shape"));
    }
    tracing::debug!(
        event = "t3_readiness_releases",
        server_release = ?state.server_version,
        descriptor_version = state.version,
        orchestration_protocol = 2
    );
    let mut endpoint =
        url::Url::parse(&state.origin).map_err(|_| refused("invalid local server address"))?;
    if endpoint.scheme() != "http"
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.port_or_known_default() != Some(state.port)
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
        || endpoint.path() != "/"
    {
        return Err(refused("unrecognized local server address"));
    }
    endpoint
        .set_scheme("ws")
        .map_err(|_| refused("invalid server transport"))?;
    endpoint.set_path("/ws");
    endpoint.set_query(Some("orchestrationProtocol=2"));
    Ok(endpoint)
}

pub(crate) struct Readiness {
    env: Env,
    lease: Arc<ReadTokenLease>,
    last_snapshot: SharedSnapshot,
}

impl Readiness {
    pub(crate) fn new(env: Env, lease: Arc<ReadTokenLease>, last_snapshot: SharedSnapshot) -> Self {
        Self {
            env,
            lease,
            last_snapshot,
        }
    }
}

impl instrukt_runtime::Readiness for Readiness {
    fn refresh(
        &mut self,
        home: &Home,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<Arc<ObservedSnapshot>, RuntimeError> {
        let endpoint = server_endpoint(home, &self.env)?;
        let token = self.lease.get_or_issue_at(clock(), TIMEOUT)?;
        let source = match read_rpc(&endpoint, &token.secret) {
            Ok(snapshot) => snapshot,
            Err(RpcFailure::Unauthorized(_)) => {
                self.lease.invalidate_if_matching(&token.secret);
                let fresh = self.lease.get_or_issue_at(clock(), TIMEOUT)?;
                read_rpc(&endpoint, &fresh.secret)
                    .map_err(|err| err.into_dispatch().into_inner())?
            }
            Err(err) => return Err(err.into_dispatch().into_inner()),
        };
        let observed = Arc::new(ObservedSnapshot {
            snapshot: translate(source),
            at: clock(),
        });
        publish_shared_snapshot(&self.last_snapshot, &observed);
        Ok(observed)
    }

    fn stopper(&self) -> Box<dyn Fn() + Send + Sync> {
        let lease = Arc::clone(&self.lease);
        Box::new(move || lease.shutdown())
    }
}

pub(crate) fn purge_realization(
    home: &Home,
    env: &Env,
    lease: Option<&ReadTokenLease>,
) -> Result<(serde_json::Value, String), RuntimeError> {
    let location = crate::_t3_home::T3Home::discover(home, env);
    let descriptor = location.descriptor();
    let generation = || -> Result<String, RuntimeError> {
        let bytes = std::fs::read(&descriptor)
            .map_err(|_| refused("cannot read the addressed server generation"))?;
        let modified = std::fs::metadata(&descriptor)
            .and_then(|metadata| metadata.modified())
            .map_err(|_| refused("cannot read the addressed server generation"))?;
        Ok(instrukt_runtime::reference(
            format!("{}:{modified:?}", instrukt_runtime::reference(&bytes)).as_bytes(),
        ))
    };
    let before = generation()?;
    let snapshot = acquire(home, env, lease)?;
    if generation()? != before {
        return Err(refused("the addressed server changed during observation"));
    }
    Ok((snapshot.environment, before))
}
