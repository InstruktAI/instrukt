//! T3's stream of thread changes (`orchestration.subscribeShell`), read for
//! one thing: a thread whose latest run ended on a usage limit. What the row
//! says is only a sign; the run itself is read from the thread's projection,
//! by the same translation every other capacity read takes.
use std::sync::Arc;

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use instrukt_runtime::{CapacityReport, CapacityResult, CapacityWatch, NativeCause, RuntimeError};
use serde::Deserialize;

use crate::_t3_readiness::{
    Access, Issuing, ReadTokenLease, RpcFailure, TIMEOUT, get_thread_family, get_thread_projection,
    server_endpoint, stream_while,
};

/// A thread T3 does not have: its family is empty and still names the head of
/// the event sequence, for a fraction of what a snapshot costs.
const NO_THREAD: &str = "instrukt-event-head";

#[derive(Deserialize)]
#[serde(tag = "kind")]
enum Item {
    /// The server caught up with the requested sequence.
    #[serde(rename = "synchronized")]
    Synchronized,
    /// The server cannot replay from the requested sequence.
    #[serde(rename = "snapshot-required")]
    SnapshotRequired,
    #[serde(rename = "thread.updated")]
    ThreadUpdated { sequence: u64, thread: Row },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
    last_error_class: Option<String>,
}

pub(crate) struct Watch {
    env: Env,
    /// A lease of its own: T3 closes a stream whose token is revoked, and the
    /// adapter's shared one is replaced by any read.
    lease: Arc<ReadTokenLease>,
    /// The last event read, so that a renewed connection goes on from it.
    /// Never stored: a new process starts at the head.
    read_through: Option<u64>,
}

impl Watch {
    pub(crate) fn new(env: Env, issuing: Issuing) -> Self {
        Self {
            env,
            lease: Arc::new(ReadTokenLease::with_label("instrukt-run-watch", issuing)),
            read_through: None,
        }
    }

    fn head(&self, home: &Home) -> Result<u64, RuntimeError> {
        get_thread_family(home, &self.env, Some(&self.lease), NO_THREAD, TIMEOUT)?
            ["snapshotSequence"]
            .as_u64()
            .ok_or_else(|| unavailable("the event sequence is missing from a thread family"))
    }

    /// Reads one connection's worth of changes: until its token is due.
    fn read(
        &mut self,
        home: &Home,
        report: &mut dyn FnMut(CapacityReport<'_>),
    ) -> Result<(), RuntimeError> {
        let (after, gap) = match self.read_through {
            Some(sequence) => (sequence, false),
            None => (self.head(home)?, true),
        };
        let endpoint = server_endpoint(home, &self.env)?;
        let token = self.lease.get_or_issue(TIMEOUT)?;
        let Self {
            env,
            lease,
            read_through,
        } = self;
        *read_through = Some(after);
        let outcome = stream_while(
            &endpoint,
            &token.secret,
            "orchestration.subscribeShell",
            &serde_json::json!({
                "afterSequence": after,
                "httpSnapshotFallback": true,
                "requestCompletionMarker": true,
            }),
            &|| lease.holds(&token.secret),
            &mut |value| {
                let item = Item::deserialize(value)
                    .map_err(|_| unavailable("unrecognized thread change"))?;
                match item {
                    Item::Synchronized => report(CapacityReport::Watching { gap }),
                    Item::SnapshotRequired => {
                        *read_through = None;
                        return Err(unavailable("too far behind to replay thread changes"));
                    }
                    Item::ThreadUpdated { sequence, thread } => {
                        if thread.last_error_class.as_deref() == Some("usage_limit") {
                            exhausted(home, env, lease, &thread.id, report);
                        }
                        // Only these are replayed in order: what T3 sends about
                        // projects first already carries its newest sequence.
                        *read_through = Some(sequence);
                    }
                    Item::Other => {}
                }
                Ok(())
            },
        );
        match outcome {
            Ok(()) => Ok(()),
            // The next connection starts at the head, with a gap.
            Err(_) if self.read_through.is_none() => Ok(()),
            Err(RpcFailure::Unauthorized(error)) => {
                self.lease.invalidate_if_matching(&token.secret);
                Err(error)
            }
            Err(error) => Err(error.into_dispatch().into_inner()),
        }
    }
}

/// Reports the run of `thread` that ended on its quota. One that cannot be
/// read is left to the runner's own reads: the stream goes on.
fn exhausted(
    home: &Home,
    env: &Env,
    lease: &ReadTokenLease,
    thread: &str,
    report: &mut dyn FnMut(CapacityReport<'_>),
) {
    let issuing = Issuing::default();
    let here = Access::here(home, env, &issuing);
    let read = SessionRef::parse(&format!("t3:{thread}"))
        .map_err(|error| RuntimeError::Refused(error.to_string()))
        .and_then(|session| {
            let value = get_thread_projection(here, Some(lease), thread, TIMEOUT)?;
            Ok((crate::_t3_capacity::outcome(value, &session)?, session))
        });
    match read {
        Ok((Some(outcome), session))
            if matches!(outcome.result, CapacityResult::QuotaExhausted { .. }) =>
        {
            report(CapacityReport::Exhausted(&session, &outcome));
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(event = "t3_exhausted_run_unread", thread, %error),
    }
}

fn unavailable(cause: &'static str) -> RuntimeError {
    RuntimeError::Unavailable {
        cause: NativeCause::Refused { cause },
    }
}

impl CapacityWatch for Watch {
    fn watch(
        &mut self,
        home: &Home,
        report: &mut dyn FnMut(CapacityReport<'_>),
    ) -> Result<(), RuntimeError> {
        while !self.lease.is_shut_down() {
            if let Err(error) = self.read(home, report)
                && !self.lease.is_shut_down()
            {
                return Err(error);
            }
        }
        Ok(())
    }

    fn stopper(&self) -> Box<dyn Fn() + Send + Sync> {
        let lease = Arc::clone(&self.lease);
        Box::new(move || lease.shutdown())
    }
}
