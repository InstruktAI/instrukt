//! Workflow's implementations (`instrukt_todos::workflow`). Owned by the
//! workflow builder in wave 3.

use std::path::Path;
use std::sync::Arc;

use instrukt_core::interfaces::FlavorRoles;
use instrukt_todos::evidence::WorkEvidence;
use instrukt_todos::workflow::{SelectedFlavorRoles, Workflow, todos_enabled};

use crate::context::Ctx;

/// Core's flavor-role lookup (docs procedure-role validation), only while
/// `modules.todos` is on for the caller's project: with it off, no role
/// membership is checked.
pub(super) fn flavor_roles(
    ctx: &Ctx,
    root: Option<&Path>,
) -> anyhow::Result<Option<Arc<dyn FlavorRoles>>> {
    if !todos_enabled(&ctx.home, root)? {
        return Ok(None);
    }
    Ok(Some(available_flavor_roles(ctx)))
}

/// Core's flavor-role lookup whatever the caller's working-tree switch:
/// publication applies it only when the committed configuration it
/// publishes switches `todos` on.
pub(super) fn available_flavor_roles(ctx: &Ctx) -> Arc<dyn FlavorRoles> {
    Arc::new(SelectedFlavorRoles::new(ctx.home.clone()))
}

/// Shared workflow instance serving both `WorkflowAssignments` and
/// `WorktreeStandings` in the runner.
pub(super) fn runner_workflow(
    ctx: &Ctx,
    evidence: Arc<dyn WorkEvidence>,
) -> anyhow::Result<Arc<Workflow>> {
    let env = super::environment(ctx)?;
    Ok(Arc::new(Workflow::new(ctx.home.clone(), evidence, env)))
}
