//! The screening bounded context (`docs/project/spec/domain/screening.md`):
//!
//! - [`is_safe`] / [`is_safe_async`] — stateless safety screening of untrusted
//!   text over CSPRNG-shuffled 3-to-8-word fragments through two independent
//!   capability-free checks walking the admitted OpenAI-compatible endpoints in
//!   declared failover order.
//!
//! Screening creates no local database, lock file, or duplicate copy of
//! screened text. Every HTTP try routes through the host-supplied
//! [`instrukt_outside::Gate`].

mod _client;
mod _fragments;
mod _screen;

pub use _client::{
    CallDefect, CallOutcome, CallRefusal, DEFAULT_MAX_TOKENS, EntryRefusal, call, call_async,
};
pub use _screen::{MAX_REASON_CHARS, SafeOutcome, UnsafeCause, is_safe, is_safe_async};
