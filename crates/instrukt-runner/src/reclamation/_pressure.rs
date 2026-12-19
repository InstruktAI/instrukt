//! Synchronous disk-pressure owned reclamation (`project/instrukt/spec/feature/runner/host-resource-admission`,
//! `project/instrukt/spec/feature/runner/worktree-reclamation`):
//! reclaims owned regenerable build output from idle todo worktrees and waiting
//! submitted ad-hoc worktrees within a monotonic wall-clock budget, without
//! running delivered/merged worktree release, branch removal, remote
//! operations, submission retirement, or maintenance attention observations.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use instrukt_core::config::{Admitted, Env};
use instrukt_core::home::Home;

use crate::interfaces::RunnerWiring;
use crate::runner::Considered;

use super::_ad_hoc::AdHocContext;
use super::_observations::PassObservations;
use super::{Reported, StageMode, Swept, read_standings, stage_with_mode, sweep_todo};

/// Default wall-clock budget for synchronous disk-pressure owned reclamation.
pub const DEFAULT_PRESSURE_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// Monotonic deadline bounding synchronous disk-pressure owned reclamation.
#[derive(Debug, Clone, Copy)]
pub struct PressureBudget {
    deadline: std::time::Instant,
}

impl PressureBudget {
    /// Creates a budget expiring `duration` from now.
    pub fn from_now(duration: std::time::Duration) -> Self {
        Self {
            deadline: std::time::Instant::now() + duration,
        }
    }

    /// Whether the monotonic deadline has been reached.
    pub fn exhausted(&self) -> bool {
        std::time::Instant::now() >= self.deadline
    }
}

impl Default for PressureBudget {
    fn default() -> Self {
        Self::from_now(DEFAULT_PRESSURE_BUDGET)
    }
}

/// Summary of one synchronous disk-pressure owned-reclamation pass.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PressureReport {
    /// Number of declared paths staged out of idle todo worktrees.
    pub todo_paths_staged: usize,
    /// Number of verified todo staging remnants deleted outside work's section.
    pub todo_remnants_deleted: usize,
    /// Number of declared paths moved and swept from waiting submitted ad-hoc worktrees.
    pub ad_hoc_paths_moved: usize,
    /// True when `worktree-release.lock` was already held by another pass.
    pub ad_hoc_busy: bool,
    /// True when the wall-clock budget expired before all candidates finished.
    pub budget_exhausted: bool,
}

/// Bounded synchronous disk-pressure relief before host-resource admission
/// re-measures available space:
///
/// 1. stages admitted declared regenerable output from `Idle` todo worktrees
///    and immediately sweeps verified todo staging remnants outside work's
///    section (never releasing delivered worktrees);
/// 2. reclaims waiting submitted ad-hoc worktrees' admitted regenerable output
///    under non-blocking `state/worktree-release.lock` (never running merged
///    worktree release, branch removal, remote operations, or submission
///    retirement);
/// 3. never emits reclamation maintenance observations (which remain owned by
///    the full deferred pass).
pub fn reclaim_for_pressure(
    home: &Home,
    env: &Env,
    admitted: &Admitted,
    considered: &[Considered],
    wiring: &RunnerWiring,
    budget: PressureBudget,
) -> PressureReport {
    let mut report = PressureReport::default();
    if budget.exhausted() {
        report.budget_exhausted = true;
        return report;
    }
    let mut reported = Reported::default();
    let mut observations = PassObservations::default();
    let standings = read_standings(considered, wiring, &mut reported, &mut observations);
    if budget.exhausted() {
        report.budget_exhausted = true;
        return report;
    }
    report.todo_paths_staged = stage_with_mode(
        considered,
        &standings,
        wiring,
        &mut reported,
        &mut observations,
        StageMode::Pressure,
        Some(&budget),
    );
    if !budget.exhausted()
        && let Some(work) = &wiring.work
    {
        for (project, worktrees) in &standings.0 {
            if budget.exhausted() {
                report.budget_exhausted = true;
                break;
            }
            let beside: BTreeSet<PathBuf> = worktrees
                .iter()
                .filter_map(|todo| todo.worktree.as_ref()?.parent().map(Path::to_path_buf))
                .collect();
            let mut swept = Swept::default();
            for dir in beside {
                if budget.exhausted() {
                    report.budget_exhausted = true;
                    break;
                }
                report.todo_remnants_deleted += sweep_todo(
                    work.reclamation.as_ref(),
                    project,
                    &dir,
                    &mut reported,
                    &mut swept,
                    &mut observations,
                    Some(&budget),
                );
            }
        }
    }
    if !budget.exhausted() {
        let ad_hoc = AdHocContext::new(home, env, admitted, considered, wiring);
        ad_hoc.run_waiting_only(&mut reported, &mut observations, &budget, &mut report);
    }
    if budget.exhausted() {
        report.budget_exhausted = true;
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interfaces::{
        DeliveredRelease, DeliveredRemains, ProjectRef, SectionAdmission, SectionOutcome,
        TodoWorktree, WorkInterfaceError, WorktreeReclamation, WorktreeStanding,
    };
    use crate::reclamation::STAGING_PREFIX;
    use instrukt_core::ids::{ProjectSlug, TodoId};

    #[test]
    fn stage_mode_selects_idle_and_delivered_in_ordinary_and_idle_only_in_pressure() {
        let delivered = WorktreeStanding::Delivered(DeliveredRemains {
            worktree: true,
            local_branch: false,
            origin_branch: false,
        });
        assert!(!StageMode::Ordinary.selects(&WorktreeStanding::UnderWay));
        assert!(StageMode::Ordinary.selects(&WorktreeStanding::Idle));
        assert!(StageMode::Ordinary.selects(&delivered));

        assert!(!StageMode::Pressure.selects(&WorktreeStanding::UnderWay));
        assert!(StageMode::Pressure.selects(&WorktreeStanding::Idle));
        assert!(!StageMode::Pressure.selects(&delivered));
    }

    #[test]
    fn pressure_budget_distinguishes_zero_and_positive_deadlines() {
        let zero = PressureBudget::from_now(std::time::Duration::ZERO);
        assert!(zero.exhausted());
        let active = PressureBudget::from_now(std::time::Duration::from_secs(10));
        assert!(!active.exhausted());
    }

    struct StubReclamation {
        held: TodoId,
        release_calls: std::sync::atomic::AtomicUsize,
    }

    impl WorktreeReclamation for StubReclamation {
        fn attempt_free(
            &self,
            _: &ProjectRef,
            _: &TodoId,
            _: &SectionAdmission,
            body: &mut dyn FnMut(),
        ) -> Result<SectionOutcome, WorkInterfaceError> {
            body();
            Ok(SectionOutcome::Ran)
        }

        fn holds(&self, _: &ProjectRef, todo: &TodoId) -> Result<bool, WorkInterfaceError> {
            Ok(*todo == self.held)
        }

        fn release_delivered(
            &self,
            _: &ProjectRef,
            _: &TodoWorktree,
        ) -> Result<DeliveredRelease, WorkInterfaceError> {
            self.release_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(DeliveredRelease::Done {
                released: Vec::new(),
                kept: Vec::new(),
            })
        }
    }

    #[test]
    fn sweep_todo_respects_budget_and_deletes_verified_remnants_without_releasing_delivered()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let held = TodoId::parse("0123456789abcdef0123456789abcdef").ok_or("valid todo id")?;
        let remnant = dir.path().join(format!("{STAGING_PREFIX}{held}-42-17-0"));
        std::fs::create_dir_all(&remnant)?;
        std::fs::write(remnant.join("artifact.bin"), b"1234")?;

        let stub = StubReclamation {
            held,
            release_calls: std::sync::atomic::AtomicUsize::new(0),
        };
        let project = ProjectRef {
            slug: ProjectSlug::parse("demo")?,
            root: dir.path().to_path_buf(),
        };
        let mut reported = Reported::default();
        let mut swept = Swept::default();
        let mut observations = PassObservations::default();

        // Exhausted budget stops before deleting.
        let exhausted = PressureBudget::from_now(std::time::Duration::ZERO);
        let deleted = sweep_todo(
            &stub,
            &project,
            dir.path(),
            &mut reported,
            &mut swept,
            &mut observations,
            Some(&exhausted),
        );
        assert_eq!(deleted, 0);
        assert!(remnant.exists());

        // Active budget deletes verified staging remnant and never calls release_delivered.
        let active = PressureBudget::from_now(std::time::Duration::from_secs(10));
        let deleted = sweep_todo(
            &stub,
            &project,
            dir.path(),
            &mut reported,
            &mut swept,
            &mut observations,
            Some(&active),
        );
        assert_eq!(deleted, 1);
        assert!(!remnant.exists());
        assert_eq!(
            stub.release_calls.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        Ok(())
    }
}
