//! Retained consumer recording, for every session whose role starts on
//! something else now, that the session is to move to the role's current choice
//! (`project/instrukt/spec/feature/runner/session-continuity`). It calls no
//! runtime: the next delivery sets the selection.

use std::sync::Arc;

use instrukt_core::home::Home;
use serde_json::json;

use super::{Consumer, Interest, ReactionError, signal_wakeup};
use crate::events::{
    AgentsExhausted, AgentsReconfigured, AgentsRestored, ReferenceKind, TypePattern,
};
use crate::interfaces::{CompanyPorts, SessionBindings};
use crate::state::RunnerState;
use crate::transport::EventScope;

pub(crate) const AGENTS_RECONFIGURED_CONSUMER: &str = "agents-reconfigured";

pub(crate) fn consumer(
    home: &Home,
    state: &RunnerState,
    wakeup: tokio::sync::mpsc::Sender<()>,
    work: Option<Arc<dyn SessionBindings>>,
    company: Option<Arc<dyn CompanyPorts>>,
) -> Result<Consumer, crate::events::TypePatternError> {
    let home = home.clone();
    let state = state.clone();
    Ok(Consumer {
        name: AGENTS_RECONFIGURED_CONSUMER.into(),
        interest: Interest {
            patterns: vec![
                TypePattern::parse(AgentsReconfigured::EVENT_TYPE)?,
                TypePattern::parse(AgentsExhausted::EVENT_TYPE)?,
                TypePattern::parse(AgentsRestored::EVENT_TYPE)?,
            ],
            own_computer_only: true,
            external_on_reacting: false,
            subject_kinds: vec![ReferenceKind::Configuration, ReferenceKind::Account],
            home_kinds: Vec::new(),
        },
        scopes: vec![EventScope::Local],
        reaction: Arc::new(move |event, now| {
            let sessions = crate::reselection::retain(
                &home,
                &state,
                work.as_deref(),
                company.as_deref(),
                event,
                now,
            )
            .map_err(|error| ReactionError {
                stage: "agents-reconfigured".into(),
                detail: error.to_string(),
            })?;
            if sessions > 0 {
                signal_wakeup(&wakeup, AGENTS_RECONFIGURED_CONSUMER);
            }
            tracing::info!(event = "role_reselection_retained", subject = %event.subject, sessions);
            Ok(json!({"sessions": sessions}))
        }),
    })
}
