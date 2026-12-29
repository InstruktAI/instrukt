//! The computer fleet's query (`project/instrukt/spec/domain/runner`, "Fleet
//! query and membership"): a bounded request/reply over the cluster NATS
//! endpoint between the computers that share it, one queue per query kind
//! and per computer. The endpoint holds a request until it is taken or its
//! lifetime ends, never stores an answer, and keeps nothing of a kind's data
//! beyond that.
//!
//! The query carries requests and answers; what they mean, which computers
//! answer a kind, and how a consumer words a missing answer are the kind's
//! owner's: merged history search's (`project/instrukt/spec/feature/runner/
//! history`) and the evaluation report's (`project/instrukt/spec/feature/
//! work/eval-report`). The name keeps it apart from fleet attention's fleet,
//! a project's active todos and their sessions.
//!
//! Computers on different versions share it as the steady state
//! (`project/instrukt/spec/feature/runner/computer-fleet-compatibility`):
//! each advertises its version, channel, wire protocol and capabilities on
//! the membership record, and a capability's retirement is decided from
//! what every member advertises.

mod _commands;
mod _compatibility;
mod _evaluation;
mod _failure;
mod _hosting;
mod _members;
mod _query;
mod _responder;

pub(crate) use _commands::CommandHost;
pub(crate) use _evaluation::{EvaluationHost, fleet_allowed, tick_step};
pub(crate) use _failure::{FailureFile, status as failure_status};

pub use _compatibility::{
    Advertisement, CAPABILITY_REFUSED, Capability, ChannelToken, LOCAL_CAPABILITIES,
    LOCAL_PROTOCOL_VERSION, PROTOCOL_REFUSED, VersionString,
};
pub use _members::{
    Blocking, Compatibility, LastSeen, Member, Members, MembersUnread, RemovalAssessment,
    RemovalView, evaluate_removal,
};

pub(crate) use _query::HISTORY;
pub use _query::{
    AskError, CompatibilityRefusal, EVALUATION, Fleet, Kind, MAX_DEADLINE, Outcome, OutdatedSide,
    QueryOptions, QueryRequirements, Unopened, open,
};
pub(crate) use _responder::{Answering, Responder, ResponderSpec, StartError};
