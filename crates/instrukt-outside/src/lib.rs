//! The outside gate (`docs/project/design/architecture/outside-gate.md`): the
//! one mechanism a part brings each call to an outside service through. The
//! part's own client makes the request; the gate judges the outcome
//! temporarily unavailable or a defect, keeps the wait per key and per scope,
//! and tells the operator once that it waits and why. It depends on nothing
//! of instrukt, so every crate reaches it.
//!
//! - [`Gate`] — made once by the host of the parts and handed down;
//!   [`Gate::attempt`] / [`Gate::attempt_async`] try at most once and never
//!   pause, [`Gate::call_ordered_async`] coordinates ordered alternatives.
//! - [`Key`] — what a call reaches: a service, a scope and optionally an item
//!   within it.
//! - [`Tried`] — what a part's try returns; [`Attempted`] — what the gate
//!   answers, a [`Wait`] among it.
//! - [`http`] — the HTTP adapter: status semantics and `Retry-After`.
//! - [`Report`] — where the episode records go.
mod _gate;
mod _http;
mod _judgment;
mod _key;
mod _meter;
mod _report;
mod _runtime;

pub use _gate::{
    Backoff, BackoffError, Clock, Gate, Monotonic, Ordered, OrderedBudget, OrderedDecision,
    OrderedFailure, Settings, Wait,
};
pub use _judgment::{Attempted, Extent, Named, Reason, Tried, Unavailable};
pub use _key::Key;
pub use _meter::{
    AllowanceMark, CallBucket, CallKey, CallMeter, ChargeRule, MeterSnapshot, format_hour_utc,
    github_allowance_low_until,
};
pub use _report::{Episode, Record, Report};

/// The HTTP adapter of the outside gate.
pub mod http {
    pub use crate::_http::{
        BodyReadError, ClientConfig, HttpAnswer, Judgment, Rule, TransportFailure, build_client,
        build_direct_single_send_client, build_single_send_client, ensure_crypto_provider,
        error_chain_reached_wire, execute_metered, judge, judge_reqwest_error, judge_response,
        origin_scope, platform_tls_config, read_bounded_body, redact_text, redact_url,
        reqwest_error_reached_wire, retry_after, send_metered, shared_no_redirect_client,
        shared_single_send_no_redirect_client,
    };
}

/// Shared Tokio runtime bridge for sync callers driving async SDK clients.
pub mod runtime {
    pub use crate::_runtime::{block_on, runtime};
}
