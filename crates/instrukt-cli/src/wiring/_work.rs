//! Work's implementations (`instrukt_todos::work`). Core's todo-existence
//! question is answered only while `modules.todos` is on for the caller's
//! project; the runner's ports and the evidence read are always wired, and
//! the runner gates each project by its own effective switch.

use std::sync::Arc;

use anyhow::Context as _;
use instrukt_core::config::{self, Module};
use instrukt_core::git;
use instrukt_core::github::{AppError, Bot};
use instrukt_core::ids::{RoleName, SessionRef};
use instrukt_core::interfaces::{
    CommitExemption, GitHubActors, InterfaceError, SessionRoleLookup, TodoExistence,
    TodoTargetWorkspace,
};
use instrukt_runner::interfaces::WorkPorts;
use instrukt_todos::evidence::WorkEvidence;
use instrukt_todos::work::{Work, WorkError, WorkExistence};

use crate::context::Ctx;

/// Core's target-todo workspace lookup for targeted documentation reads.
pub(super) fn todo_target_workspace(
    ctx: &Ctx,
) -> anyhow::Result<Option<Arc<dyn TodoTargetWorkspace>>> {
    Ok(Some(Arc::new(work(ctx)?)))
}

/// Core's todo-existence question (docs pending slugs, repository
/// `Todo:` trailers), for the project the caller stands in.
pub(super) fn todo_existence(ctx: &Ctx) -> anyhow::Result<Option<Arc<dyn TodoExistence>>> {
    if !enabled(ctx)? {
        return Ok(None);
    }
    available_todo_existence(ctx)
}

/// Core's todo-existence question whatever the caller's working-tree
/// switch: publication applies it only when the committed configuration
/// it publishes switches `todos` on.
pub(super) fn available_todo_existence(
    ctx: &Ctx,
) -> anyhow::Result<Option<Arc<dyn TodoExistence>>> {
    let Some(root) = git::worktree_root(&ctx.cwd)? else {
        return Ok(None);
    };
    let work = Arc::new(work(ctx)?);
    // On a build computer, and in a checkout that runs here for another one,
    // which todos exist is known on their home computers, so here none is
    // called unknown.
    if config::Configuration::load_global(&ctx.home)?.runner_build_computer()?
        || work.runs_for_another(&root)?
    {
        return Ok(None);
    }
    let project = match work.project_at(&root) {
        Ok(project) => project,
        // No project slug to ask about: the core context's no-answer case.
        Err(WorkError::NoProject) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    Ok(Some(Arc::new(WorkExistence::new(work, project))))
}

/// The author of the calling session's commits when the checkout runs here for
/// another computer, which alone knows the session's role.
pub(super) fn commit_author(ctx: &Ctx) -> anyhow::Result<Option<Arc<HomeAuthor>>> {
    Ok(work(ctx)?
        .author_elsewhere(&ctx.cwd)?
        .map(|author| Arc::new(HomeAuthor(author))))
}

/// The author a todo's home computer named for one session.
pub(super) struct HomeAuthor(instrukt_todos::work::CommitAuthor);

impl SessionRoleLookup for HomeAuthor {
    fn role(&self, _: &SessionRef) -> Result<Option<RoleName>, InterfaceError> {
        Ok(Some(self.0.role.clone()))
    }
}

impl GitHubActors for HomeAuthor {
    fn actor(&self, _: &str) -> Result<Bot, AppError> {
        Ok(self.0.bot.clone())
    }
}

/// Work's admission of a commit's exemption, for the repository's commit
/// command: wired whenever the caller stands in an adopted project, whatever
/// its todos switch, as `instrukt review exempt` is.
pub(super) fn commit_exemption(ctx: &Ctx) -> anyhow::Result<Option<Arc<dyn CommitExemption>>> {
    let Some(root) = git::worktree_root(&ctx.cwd)? else {
        return Ok(None);
    };
    let Some(slug) = config::Configuration::load(&ctx.home, Some(&root))?.project()? else {
        return Ok(None);
    };
    Ok(Some(Arc::new(ReviewExemption {
        home: ctx.home.clone(),
        project: instrukt_todos::work::review::project(slug, &root),
        clock: ctx.clock.clone(),
    })))
}

/// The commit command's exemption, admitted and recorded by
/// `instrukt_todos::work::review::exempt` exactly as `instrukt review
/// exempt` records it.
struct ReviewExemption {
    home: instrukt_core::home::Home,
    project: instrukt_todos::work::review::ReviewProject,
    clock: crate::clock::Clock,
}

impl CommitExemption for ReviewExemption {
    fn exempt(
        &self,
        commit: &instrukt_core::ids::CommitSha,
        basis: &str,
        caller: Option<&instrukt_core::ids::SessionRef>,
    ) -> Result<(), InterfaceError> {
        let request = instrukt_todos::work::review::ExemptRequest {
            commit: commit.as_str().to_owned(),
            basis: basis.to_owned(),
            caller: caller.cloned(),
        };
        instrukt_todos::work::review::exempt(&self.home, &self.project, &request, &|| {
            self.clock.now()
        })
        .map(|_| ())
        .map_err(|error| InterfaceError {
            module: "todos",
            message: error.to_string(),
        })
    }
}

/// The runner-declared work interfaces. Wired whatever the caller's own
/// switch: a scheduled tick runs from `$HOME`, and the runner considers
/// each project by its own effective `modules.todos` (`work-dispatch`,
/// "Execution contract"). The `todo` namespace keeps its own refusal.
pub(super) fn ports(ctx: &Ctx) -> anyhow::Result<WorkPorts> {
    let work = Arc::new(work(ctx)?);
    Ok(WorkPorts {
        pickup: work.clone(),
        claims: work.clone(),
        bindings: work.clone(),
        reflection: work.clone(),
        firings: work.clone(),
        holds: work.clone(),
        retention: work.clone(),
        reclamation: work.clone(),
        fleet: work.clone(),
        placements: work.clone(),
        open_sessions: work,
    })
}

/// Work's lock-free todo workspace/branch ownership lookup, wired
/// unconditionally regardless of caller cwd or `modules.todos`.
pub(super) fn todo_ownership(
    ctx: &Ctx,
) -> anyhow::Result<Arc<dyn instrukt_runner::interfaces::TodoWorkspaceOwnership>> {
    Ok(Arc::new(work(ctx)?))
}

/// Work's answers for automatic review, wired whether or not a project's
/// todos module is on.
pub(super) fn review(
    ctx: &Ctx,
) -> anyhow::Result<Arc<dyn instrukt_runner::interfaces::AutomaticReview>> {
    Ok(Arc::new(
        instrukt_todos::work::review::ReviewWork::new(
            ctx.home.clone(),
            ctx.github.clone(),
            Some(evidence(ctx)?),
        )
        .with_work(Arc::new(work(ctx)?)),
    ))
}

/// Work's session-attribution sink for runner-started/woken/rolled-over sessions.
pub(super) fn session_attribution(
    ctx: &Ctx,
) -> Arc<dyn instrukt_runner::interfaces::SessionAttribution> {
    Arc::new(instrukt_todos::activity::WorkSessionAttribution::new(
        ctx.home.clone(),
    ))
}

/// Work's behavioral extraction owner for background runtime-activity capture
/// and exact-revision retention completion.
pub(super) fn behavioral_extraction(
    ctx: &Ctx,
) -> anyhow::Result<Arc<dyn instrukt_runner::interfaces::BehavioralExtraction>> {
    Ok(Arc::new(
        instrukt_todos::activity::WorkBehavioralExtraction::new(
            ctx.home.clone(),
            super::environment(ctx)?,
            ctx.clock.shared(),
            ctx.runtimes.clone(),
        ),
    ))
}

/// Work's answers to other computers' evaluation requests, read from this
/// home with the process environment and this invocation's clock.
pub(super) fn evaluation(
    ctx: &Ctx,
) -> anyhow::Result<Arc<dyn instrukt_runner::interfaces::EvaluationAnswers>> {
    Ok(Arc::new(instrukt_todos::eval::EvaluationAnswering::new(
        ctx.home.clone(),
        super::environment(ctx)?,
        ctx.clock.shared(),
        ctx.runtimes.clone(),
    )))
}

/// Work's answers to commands on its todos from the computers they run on.
pub(super) fn peer_commands(
    ctx: &Ctx,
) -> anyhow::Result<Arc<dyn instrukt_runner::interfaces::PeerCommands>> {
    Ok(Arc::new(instrukt_todos::work::RemoteCommands::new(
        ctx.home.clone(),
        super::environment(ctx)?,
        ctx.clock.shared(),
        ctx.runtimes.clone(),
        ctx.github.clone(),
    )))
}

/// Work's evidence read contract for workflow, wired as the ports are: the
/// runner's workflow reads it per project.
pub(super) fn evidence(ctx: &Ctx) -> anyhow::Result<Arc<dyn WorkEvidence>> {
    Ok(Arc::new(work(ctx)?))
}

/// The work record of this invocation: the process environment supplies
/// credentials and the caller's session, the system clock the time.
pub(crate) fn work(ctx: &Ctx) -> anyhow::Result<Work> {
    Ok(Work::new(
        ctx.home.clone(),
        super::environment(ctx)?,
        ctx.clock.shared(),
        ctx.runtimes.clone(),
    )
    .with_github(ctx.github.clone())
    .with_screening_gate(ctx.screening_gate.clone()))
}

/// Whether `modules.todos` is on where the caller stands.
fn enabled(ctx: &Ctx) -> anyhow::Result<bool> {
    let root = git::worktree_root(&ctx.cwd)?;
    config::module_enabled(&ctx.home, root.as_deref(), Module::Todos)
        .context("cannot read the todos module switch")
}
