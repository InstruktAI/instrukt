//! One command module per context. Each owns its argument types and its
//! `run` functions, and translates between the command line and its
//! context's library API; behavior lives in the libraries.

pub mod agents;
pub mod backup;
pub mod blueprint;
pub mod company;
mod company_customer_channel;
mod company_mail;
pub mod config;
pub mod docs;
pub mod eval;
pub mod events;
pub mod feedback;
pub mod fleet;
pub mod helpdesk;
pub mod history;
pub mod ingress;
pub mod is_safe;
pub mod jail;
pub mod mcp;
pub mod repository;
pub mod review;
pub mod review_outside;
pub mod runner;
pub mod specs;
pub mod specs_trace;
pub mod sync;
pub mod todo;
pub mod todo_flow;
pub mod todo_reply;
pub mod webhooks;
pub mod workspace;

pub mod secrets;

pub mod bugs;

pub mod status;
