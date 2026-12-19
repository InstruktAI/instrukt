//! Native content purge, separate from universal live-spine admission.
mod _native;
mod _realization;

pub(crate) use _native::execution;

use instrukt_core::ids::SessionRef;
use instrukt_runtime::purge::{
    LossSet, Purge, PurgeCleanup, PurgeCommandId, PurgeInventory, PurgeObservation, PurgeOutcome,
};
use instrukt_runtime::{DispatchError, RuntimeAdapter, RuntimeError};
use jiff::Timestamp;

use crate::{_t3_readiness, T3};

impl Purge for T3 {
    fn inventory(&self, checkout: &std::path::Path) -> Result<PurgeInventory, RuntimeError> {
        let home = self.operation_home()?;
        let (environment, generation) =
            _t3_readiness::purge_realization(&home, &self.env, self.read_lease())?;
        if let Err(reason) = _realization::qualify(environment, &generation) {
            return Ok(PurgeInventory::Unsupported(reason));
        }
        let roots = self.list(checkout)?;
        _native::admitted_inventory(&home, &self.env, &roots).map(PurgeInventory::Threads)
    }

    fn observe(
        &self,
        target: &SessionRef,
        now: Timestamp,
    ) -> Result<PurgeObservation, RuntimeError> {
        if target.runtime.as_str() != "t3" {
            return Err(RuntimeError::UnknownRuntime(target.runtime.to_string()));
        }
        let home = self.operation_home()?;
        let (environment, generation) =
            _t3_readiness::purge_realization(&home, &self.env, self.read_lease())?;
        let qualified = match _realization::qualify(environment, &generation) {
            Ok(qualified) => qualified,
            Err(reason) => return Ok(PurgeObservation::Unsupported(reason)),
        };
        _native::observe(
            &home,
            &self.env,
            self.read_lease(),
            target,
            now,
            qualified.id,
        )
    }

    fn submit(
        &self,
        observed: &LossSet,
        command: &PurgeCommandId,
        now: Timestamp,
    ) -> Result<PurgeOutcome, RuntimeError> {
        // Eligibility belongs to the caller's retention owner; this guard only
        // compares its observation with native state immediately before dispatch.
        if observed.members.is_empty() || *command != PurgeCommandId::derive(observed)? {
            return Ok(PurgeOutcome::Changed);
        }
        let home = self.operation_home()?;
        let mut changed = false;
        let mut unsupported = None;
        let dispatched = _t3_readiness::dispatch(
            &home,
            &self.env,
            "instrukt-retention",
            "purge",
            serde_json::json!({"type":"thread.delete", "commandId":command.as_str(), "threadId":observed.root.id.as_str()}),
            &[],
            &mut || match self.observe(&observed.root, now)? {
                PurgeObservation::Unsupported(reason) => {
                    unsupported = Some(reason);
                    Err(RuntimeError::Refused(
                        "purge realization unsupported before dispatch".into(),
                    ))
                }
                PurgeObservation::Observed(current) if current == *observed => Ok(()),
                _ => {
                    changed = true;
                    Err(RuntimeError::Refused(
                        "purge observation changed before dispatch".into(),
                    ))
                }
            },
        );
        if let Some(reason) = unsupported {
            return Ok(PurgeOutcome::Unsupported { reason });
        }
        match dispatched {
            Ok(()) => _native::submitted(&home, &self.env, command, observed),
            Err(_) if changed => Ok(PurgeOutcome::Changed),
            Err(DispatchError::BeforeWrite(error) | DispatchError::BeforeFrame(error)) => {
                tracing::warn!(event="purge_dispatch_unsubmitted",command=%command.as_str(),session=%observed.root,%error);
                Ok(PurgeOutcome::Unsubmitted)
            }
            Err(DispatchError::AfterFrame(error)) => {
                let outcome = _native::submitted(&home, &self.env, command, observed)?;
                if outcome == PurgeOutcome::Uncertain {
                    tracing::warn!(event="purge_dispatch_uncertain",command=%command.as_str(),session=%observed.root,%error);
                }
                Ok(outcome)
            }
        }
    }

    fn outstanding(&self, bound: usize) -> Result<PurgeCleanup, RuntimeError> {
        let home = self.operation_home()?;
        let (environment, generation) =
            _t3_readiness::purge_realization(&home, &self.env, self.read_lease())?;
        let qualified = match _realization::qualify(environment, &generation) {
            Ok(qualified) => qualified,
            Err(reason) => return Ok(PurgeCleanup::Unsupported(reason)),
        };
        _native::outstanding(&home, &self.env, bound, qualified.id).map(PurgeCleanup::Observed)
    }
}
