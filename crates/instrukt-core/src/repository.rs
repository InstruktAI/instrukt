//! The repository context: adoption, hook sections and attributed commits
//! (`docs/project/spec/domain/repository.md`).
//!
//! - [`init`] adopts a repository: project layer, `docs/project/` with its
//!   index and schema, kept instructions, editor schemas, ignores
//!   and hook sections, never overwriting a file, and reports the claims
//!   its first sync will make.
//! - [`install_hooks`], [`remove_hooks`] and [`hooks_status`] manage
//!   instrukt's one marked section per hook file and touch nothing else.
//! - [`run_hook`] is what a section calls: it starts what acts on the hook
//!   point and returns without waiting; [`run_hook_worker`] is the detached
//!   process that waits for the sync it started and records the outcome.
//! - [`commit`] makes an attributed commit in an authoring worktree. Review
//!   binds the candidate head before the integrator advances canonical main.

mod _adoption;
mod _commit;
mod _company;
mod _contain;
mod _error;
mod _git;
mod _hook;
mod _hooks;
mod _run;
mod _section;
mod _shell;

pub use _adoption::{
    GENERATED_FILE, InitPart, InitReport, KEPT_INSTRUCTIONS, KeptInstructions, NotWritten,
    PROJECT_DOCS, PartOutcome, init,
};
pub use _commit::{CommitRequest, OWNED_TRAILERS, ReviewRouting, commit};
pub use _company::{
    CompanyOrigin, CompanyPorts, CompanyReport, CompanyRequest, CompanySync, adopt_company,
};
pub use _error::RepositoryError;
pub use _git::HooksDir;
pub use _git::primary_worktree;
pub use _hook::Hook;
pub use _hooks::{
    HookChange, HookStatus, HooksReport, HooksStatus, SectionChange, SectionStatus, hooks_status,
    install_hooks, remove_hooks,
};
pub use _run::{
    GenerationOutcome, HOOK_WORKER_COMMAND, HookInvocation, HookRunRecord, StagingOutcome,
    SyncOutcome, last_run, repository_key, run_hook, run_hook_worker,
};
pub use _section::{MisplacedReason, SECTION_END, SECTION_START, SectionError, hook_run_line};
pub use _shell::{EarlyExit, EarlyExitSite};
