//! The runner context: module-aware dispatch, standing agents, event
//! sources, the sessions facade and task timing
//! (`docs/project/spec/domain/runner.md`). Depends on core only.
//!
//! - [`interfaces`] — what the runner reads from work and workflow and
//!   writes through work's command contract. The todos crate implements
//!   them; the CLI wires them in when `todos` is on.
//! - [`events`] — the event vocabulary and the event-log append the runner
//!   implements and work's finalize-ready stamp uses.
//!
//! - [`runner`] — `tick` and `run`: the lock, the wake-up and the
//!   projects considered.
//! - [`sessions`] and [`launch`] — the sessions facade over the runtime
//!   mapping, and procedure launches.
//! - [`event_log`], [`sources`], [`ci`] and [`standing`] — the event log,
//!   the event sources and standing-agent delivery.
//! - [`dispatch`], [`agents`] and [`timing`] — todo pickup, the agent
//!   order and task due times.
//! - [`anomaly`], [`ticks`] and [`install`] — notification, wake-up
//!   accounting and the OS scheduler registration.
//! - [`fleet_attention`] — the conditions of a project's active work that
//!   need attention from outside one todo, and its attention episode.
//! - [`reclamation`] — worktree reclamation: declared regenerable output
//!   from idle todo worktrees, and delivered todos' worktrees.
//! - [`thread_retention`] — archiving long-quiet finished runtime threads.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "unit tests build their scratch trees directly"
    )
)]

mod absence;
mod active_todos;
pub mod agents;
pub mod anomaly;
pub mod backup;
pub mod build_computers;
pub mod build_readiness;
pub mod capacity;
pub mod ci;
pub mod computer_fleet;
pub mod consumers;
pub mod control;
pub mod dispatch;
pub mod event_log;
pub mod events;
pub mod executions;
pub mod feedback;
pub mod fleet_attention;
pub mod github;
pub mod github_mention;
pub mod history;
pub mod host_resources;
pub mod install;
pub mod interfaces;
pub mod jailed;
pub mod keyed;
pub mod launch;
pub mod maintenance;
pub mod outside_calls;
pub mod process;
pub mod reclamation;
pub mod review;
pub mod runner;
pub mod runtime;
pub mod self_update;
pub mod sessions;
pub mod sources;
pub mod standing;
pub mod state;
pub mod thread_retention;
pub mod ticks;
pub mod timing;
pub mod transport;
pub mod tunnel;
pub mod validators;
pub mod worktree_submission;

pub mod webhooks;

mod _attention;
mod _command_inputs;
mod _mention_dispatch;
mod _standing_knowledge;
mod _task_dispatch;
mod _task_interfaces;
pub mod inputs;
mod reselection;
mod role_choices;

pub use _attention::deliver_approval_attention;

pub mod assignments;

pub mod mcp;

pub mod installation;

#[cfg(test)]
pub(crate) mod test_doubles;
