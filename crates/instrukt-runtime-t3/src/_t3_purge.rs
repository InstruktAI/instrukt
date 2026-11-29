//! Native content purge, separate from universal live-spine admission.
mod _native;
mod _realization;

use instrukt_core::ids::SessionRef;
use instrukt_runtime::purge::{
    ParentDependency, Purge, PurgeCommand, PurgeInventory, PurgeObservation, PurgeOutcome,
};
use instrukt_runtime::{DispatchError, RuntimeAdapter, RuntimeError};
use jiff::Timestamp;

use crate::{_t3_readiness, T3};

impl Purge for T3 {
    fn inventory(&self, checkout: &std::path::Path) -> Result<PurgeInventory, RuntimeError> {
        let home = self.operation_home()?;
        let (environment, generation) = _t3_readiness::purge_realization(&home, &self.env)?;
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
        let (environment, generation) = _t3_readiness::purge_realization(&home, &self.env)?;
        let qualified = match _realization::qualify(environment, &generation) {
            Ok(qualified) => qualified,
            Err(reason) => return Ok(PurgeObservation::Unsupported(reason)),
        };
        let family = _t3_readiness::get_thread_family(&home, &self.env, target.id.as_str())?;
        _native::observe(&home, &self.env, target, now, qualified.id, &family)
    }

    fn submit(&self, command: &PurgeCommand, now: Timestamp) -> Result<PurgeOutcome, RuntimeError> {
        if command.observed.members.is_empty()
            || command.observed.members.iter().any(|member| {
                member.quiet != Some(true)
                    || member.pinned != Some(false)
                    || member.finished_at.is_none()
                    || member.parent_dependency != ParentDependency::Independent
            })
        {
            return Ok(PurgeOutcome::Changed);
        }
        match self.observe(&command.observed.root, now)? {
            PurgeObservation::Unsupported(reason) => {
                return Ok(PurgeOutcome::Unsupported { reason });
            }
            PurgeObservation::Observed(current) if current == command.observed => {}
            _ => return Ok(PurgeOutcome::Changed),
        }
        let home = self.operation_home()?;
        let mut changed = false;
        let dispatched = _t3_readiness::dispatch(
            &home,
            &self.env,
            "instrukt-retention",
            "purge",
            serde_json::json!({"type":"thread.delete", "commandId":command.id.as_str(), "threadId":command.observed.root.id.as_str()}),
            &mut || {
                let current = self.observe(&command.observed.root, now)?;
                if current != PurgeObservation::Observed(command.observed.clone()) {
                    changed = true;
                    return Err(RuntimeError::Refused(
                        "purge observation changed before dispatch".into(),
                    ));
                }
                Ok(())
            },
        );
        match dispatched {
            Ok(()) => self.reconcile(command),
            Err(_) if changed => Ok(PurgeOutcome::Changed),
            Err(DispatchError::BeforeWrite(error) | DispatchError::BeforeFrame(error)) => {
                tracing::warn!(event="purge_dispatch_unsubmitted",command=%command.id.as_str(),session=%command.observed.root,%error);
                Ok(PurgeOutcome::Unsubmitted)
            }
            Err(DispatchError::AfterFrame(error)) => {
                tracing::warn!(event="purge_dispatch_uncertain",command=%command.id.as_str(),session=%command.observed.root,%error);
                self.reconcile(command)
            }
        }
    }

    fn reconcile(&self, command: &PurgeCommand) -> Result<PurgeOutcome, RuntimeError> {
        let home = self.operation_home()?;
        let (environment, generation) = _t3_readiness::purge_realization(&home, &self.env)?;
        if let Err(reason) = _realization::qualify(environment, &generation) {
            return Ok(PurgeOutcome::Unsupported { reason });
        }
        _native::reconcile(&home, &self.env, command)
    }
}
