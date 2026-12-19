//! Verified installation handoff, post-build revalidation, service convergence,
//! restart checkpointing, and deterministic post-install health assessment
//! (`project/instrukt/spec/feature/runner/self-update`).

use std::path::Path;

use instrukt_core::config::{Admitted, Configuration, ReleaseChannel};
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage};
use instrukt_core::process::Limit;

use super::_admit::{Ancestry, BuildIdentityVersion, parse_build_identity};
use super::_ancestry::{
    compare_local_commits, prove_published_against_local_remote, resolve_unique_short_commit,
};
use super::_build::StagedLocalArtifact;
use super::_checkout::{
    CheckoutEligibility, GitRemoteError, PrivateCanonicalRepo, check_adopted_checkout,
};
use super::_host::{DiskHeadroomError, HostToolchain, check_volume_headroom};
use super::_install::{self, InstallDestination, TargetSnapshot, verify_and_install_staged_binary};
use super::_local_pass::{EdgePassContext, log_local_git_error, record_local_obstruction};
use super::_poll;
use super::_state::{
    ConvergenceStage, FailedLocalBuild, InstallFailureSource, LocalFailureCause,
    PendingConvergence, PreflightCheck, RecordedFailureStage, SelfUpdateState, Sha1Commit,
    UpdateOutcome, read_state, redact_error,
};
use super::{
    EdgeObservation, InstallTarget, ObservedEdgeRelease, PassContext, PassMode,
    acquire_self_update_lock, clear_superseded_hold, notify_failure, observe_edge_release,
    persist_state, record_install_failure, record_state,
};

/// Shared published-release swap preamble used by both the published-only pass
/// and the combined `edge` pass: checks live-holder yield, revalidates the
/// destination confinement, and performs verified download + replacement.
pub(super) fn apply_verified_published_install(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    destination: &InstallDestination,
    target: InstallTarget,
    mode: PassMode<'_>,
    initial_snapshot: Option<&TargetSnapshot>,
    clear_failed_local: bool,
) -> bool {
    let PassContext { home, env, .. } = *cx;
    if mode.is_worker() && crate::runner::live_run_or_service_active(home) {
        tracing::info!(
            event = "self_update_worker_yielded_to_run",
            stage = "pre_swap"
        );
        return false;
    }
    if let Err(reason) = destination.revalidate(home, env) {
        let redacted = redact_error(&reason);
        record_install_failure(
            cx,
            state,
            InstallFailureSource::Published,
            &redacted,
            &target.expected_release,
        );
        record_state(home, state, "target_revalidation_failed");
        return false;
    }
    apply_published_target(
        cx,
        state,
        destination,
        target,
        mode,
        initial_snapshot,
        clear_failed_local,
    )
}

pub(super) fn apply_published_target(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    destination: &InstallDestination,
    target: InstallTarget,
    mode: PassMode<'_>,
    initial_snapshot: Option<&TargetSnapshot>,
    clear_failed_local: bool,
) -> bool {
    let PassContext {
        home,
        config,
        now,
        meter,
        ..
    } = *cx;
    let target_binary = destination.path();
    let api_url = config
        .github_api_url()
        .map(|url| url.trim().trim_end_matches('/').to_owned())
        .unwrap_or_default();
    state.last_attempt_at = Some(now);
    if !persist_state(home, state, "pre_install") {
        return false;
    }

    if let Some(expected_snap) = initial_snapshot {
        match TargetSnapshot::capture(target_binary) {
            Ok(current_snap) if &current_snap != expected_snap => {
                tracing::warn!(
                    event = "self_update_target_changed_underneath",
                    target = %target.expected_release,
                );
                return false;
            }
            Ok(_) => {}
            Err(reason) => {
                tracing::warn!(
                    event = "self_update_target_snapshot_unreadable",
                    target = %target.expected_release,
                    reason = %redact_error(&reason),
                );
            }
        }
    }
    if mode.is_worker() && crate::runner::live_run_or_service_active(home) {
        tracing::info!(
            event = "self_update_worker_yielded_to_run",
            stage = "pre_replace"
        );
        return false;
    }

    if let Err(reason) = _install::download_and_install_binary(
        home,
        &api_url,
        destination,
        &target,
        initial_snapshot,
        meter,
    ) {
        let redacted = redact_error(&reason);
        record_install_failure(
            cx,
            state,
            InstallFailureSource::Published,
            &redacted,
            &target.expected_release,
        );
        record_state(home, state, "install_failed");
        return false;
    }

    state.etag = target.response_etag;
    if clear_failed_local {
        state.failed_local_build = None;
    }
    if target.channel == ReleaseChannel::Edge {
        state.record_applied_edge(
            target.expected_release.clone(),
            target.asset_updated_at.clone(),
        );
    }
    converge_and_assess_installed_binary(
        cx,
        state,
        target_binary,
        &target.expected_release,
        mode.is_from_service(),
    )
}

pub(super) struct RevalidationContext<'a> {
    pub epx: &'a EdgePassContext<'a>,
    pub repo: &'a PrivateCanonicalRepo,
    pub tc: &'a HostToolchain,
    pub api_base: &'a str,
    pub commit: &'a Sha1Commit,
    pub active_id: &'a BuildIdentityVersion,
    pub limit: Limit,
}

pub(super) fn revalidate_and_install_local(
    rv: &RevalidationContext<'_>,
    state: &mut SelfUpdateState,
    staged: StagedLocalArtifact,
) -> bool {
    let cx = rv.epx.cx;
    let home = cx.home;
    let opts = rv.epx.opts;
    let target_binary = rv.epx.destination.path();

    // 1. Live-holder takeover guard for finite maintenance workers.
    if opts.mode.is_worker() && crate::runner::live_run_or_service_active(home) {
        tracing::info!(
            event = "self_update_worker_yielded_to_run",
            stage = "post_build_revalidation"
        );
        return false;
    }

    // 2. Revalidate target path and confinement.
    if let Err(reason) = rv.epx.destination.revalidate(home, cx.env) {
        let redacted = redact_error(&reason);
        let cx_now = PassContext {
            now: (opts.clock)(),
            ..*cx
        };
        record_install_failure(
            &cx_now,
            state,
            InstallFailureSource::Local,
            &redacted,
            &staged.expected_identity,
        );
        record_state(home, state, "local_target_revalidation_failed");
        return false;
    }

    // 3. Revalidate target binary did not change underneath us.
    if let Some(expected_snap) = rv.epx.target_snapshot {
        match TargetSnapshot::capture(target_binary) {
            Ok(current_snap) if &current_snap != expected_snap => {
                tracing::warn!(
                    event = "self_update_target_changed_underneath",
                    target = %staged.expected_identity,
                );
                return false;
            }
            Ok(_) => {}
            Err(reason) => {
                tracing::warn!(
                    event = "self_update_target_snapshot_unreadable",
                    target = %staged.expected_identity,
                    reason = %redact_error(&reason),
                );
                return false;
            }
        }
    }

    // 4. Revalidate global channel is still `edge`.
    let reloaded_cfg = match Configuration::load_global(home) {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::warn!(
                event = "self_update_local_revalidation_config_unreadable",
                target = %staged.expected_identity,
                reason = %redact_error(&err.to_string()),
            );
            return false;
        }
    };
    match reloaded_cfg.release_channel() {
        Ok(ReleaseChannel::Edge) => {}
        Ok(other) => {
            tracing::info!(
                event = "self_update_local_discarded_channel_changed",
                target = %staged.expected_identity,
                channel = other.as_str(),
            );
            return false;
        }
        Err(err) => {
            tracing::warn!(
                event = "self_update_local_revalidation_channel_invalid",
                target = %staged.expected_identity,
                reason = %redact_error(&err.to_string()),
            );
            return false;
        }
    }

    // 5. Revalidate adopted checkout registration and hooks are still current.
    let reloaded_admitted = match Admitted::load(home) {
        Ok(loaded) => loaded,
        Err(err) => {
            tracing::warn!(
                event = "self_update_local_revalidation_admission_unreadable",
                target = %staged.expected_identity,
                reason = %redact_error(&err.to_string()),
            );
            return false;
        }
    };
    match check_adopted_checkout(home, &reloaded_admitted.generation, rv.api_base) {
        CheckoutEligibility::Eligible => {}
        CheckoutEligibility::NotEligible => {
            tracing::info!(
                event = "self_update_local_discarded_checkout_ineligible",
                target = %staged.expected_identity,
            );
            return false;
        }
        CheckoutEligibility::HooksBlocked(reason) => {
            let redacted = redact_error(&reason);
            tracing::warn!(
                event = "self_update_local_discarded_checkout_hooks_blocked",
                target = %staged.expected_identity,
                reason = %redacted,
            );
            let cx_now = PassContext {
                now: (opts.clock)(),
                ..*cx
            };
            record_local_obstruction(&cx_now, state, &redacted, &staged.expected_identity);
            record_state(home, state, "local_revalidation_hooks_blocked");
            return false;
        }
        CheckoutEligibility::Unreadable(reason) => {
            tracing::warn!(
                event = "self_update_local_revalidation_checkout_unreadable",
                target = %staged.expected_identity,
                reason = %redact_error(&reason),
            );
            return false;
        }
    }

    // 6. Final canonical remote ancestry recheck (descendant-only movement authorizes
    //    the pinned ancestor; side-branch or error discards).
    match rv
        .repo
        .recheck_canonical_main_membership(rv.commit, opts.gate, cx.meter, rv.limit)
    {
        Ok(true) => {}
        Ok(false) => {
            tracing::warn!(
                event = "self_update_local_discarded_off_main",
                commit = %rv.commit,
            );
            return false;
        }
        Err(GitRemoteError::TemporaryUnavailable(reason) | GitRemoteError::Defect(reason)) => {
            tracing::warn!(
                event = "self_update_local_discarded_recheck_failed",
                commit = %rv.commit,
                reason = %redact_error(&reason),
            );
            return false;
        }
    }

    // 7. Sample actual completion time and refresh published edge release once
    //    if a poll became due during the build; if a published build caught up
    //    to or surpassed `rv.commit`, discard the local artifact and install
    //    the published edge release instead.
    let now_after = (opts.clock)();
    let cx_after = PassContext {
        now: now_after,
        ..*cx
    };
    if _poll::poll_is_due(state, ReleaseChannel::Edge, rv.api_base, now_after) {
        match observe_edge_release(&cx_after, state, rv.api_base, opts.gate, false) {
            EdgeObservation::Observed(obs) => {
                if let Some(caught_up) = published_caught_up_to_commit(rv, &cx_after, &obs) {
                    tracing::info!(
                        event = "self_update_local_superseded_by_published",
                        local = %staged.expected_identity,
                        published = %caught_up.expected_release,
                    );
                    drop(staged);
                    return apply_verified_published_install(
                        &cx_after,
                        state,
                        rv.epx.destination,
                        caught_up,
                        opts.mode,
                        rv.epx.target_snapshot,
                        true,
                    );
                }
            }
            EdgeObservation::Failed(reason) => {
                tracing::warn!(
                    event = "self_update_local_recheck_edge_poll_failed",
                    commit = %rv.commit,
                    reason = %reason,
                );
            }
            EdgeObservation::NotDue
            | EdgeObservation::NotModified
            | EdgeObservation::TemporaryUnavailable(_) => {}
        }
    }

    // 8. Re-check destination volume free space before atomic replacement.
    if let Err(err) = check_volume_headroom(target_binary, staged.binary_size.saturating_mul(2)) {
        let (cause, reason) = match err {
            DiskHeadroomError::Insufficient { required_bytes, .. } => (
                LocalFailureCause::Disk {
                    required_free_bytes: required_bytes,
                },
                "insufficient free disk space on destination volume before local swap".to_owned(),
            ),
            DiskHeadroomError::Unreadable(detail) => (
                LocalFailureCause::Preflight {
                    check: PreflightCheck::VolumeHeadroom,
                },
                detail,
            ),
        };
        state.failed_local_build = Some(FailedLocalBuild {
            commit: rv.commit.clone(),
            cause,
        });
        record_install_failure(
            &cx_after,
            state,
            InstallFailureSource::Local,
            &redact_error(&reason),
            &staged.expected_identity,
        );
        record_state(home, state, "local_destination_headroom_failed");
        return false;
    }

    // 9. Final live-holder yield right before swap.
    if opts.mode.is_worker() && crate::runner::live_run_or_service_active(home) {
        tracing::info!(
            event = "self_update_worker_yielded_to_run",
            stage = "pre_local_swap"
        );
        return false;
    }

    // 10. Hand verified regular executable to the shared atomic swap boundary.
    if let Err(reason) = verify_and_install_staged_binary(
        home,
        &staged.binary_path,
        rv.epx.destination,
        &staged.expected_identity,
        rv.epx.target_snapshot,
        Some(rv.limit),
    ) {
        let redacted = redact_error(&reason);
        record_install_failure(
            &cx_after,
            state,
            InstallFailureSource::Local,
            &redacted,
            &staged.expected_identity,
        );
        record_state(home, state, "local_swap_failed");
        return false;
    }

    let installed_identity = staged.expected_identity.clone();
    // Free scratch staging before `instrukt install` runs pre-migration backup.
    drop(staged);

    // After local replacement clear the published validator while retaining
    // published history intact.
    state.etag = None;
    state.failed_local_build = None;

    converge_and_assess_installed_binary(
        &cx_after,
        state,
        target_binary,
        &installed_identity,
        opts.mode.is_from_service(),
    )
}

fn published_caught_up_to_commit(
    rv: &RevalidationContext<'_>,
    cx_after: &PassContext<'_>,
    obs: &ObservedEdgeRelease,
) -> Option<InstallTarget> {
    let pub_id = match parse_build_identity(&obs.manifest.identity) {
        Ok(id) => id,
        Err(err) => {
            tracing::warn!(
                event = "self_update_published_identity_invalid",
                identity = %obs.manifest.identity,
                reason = %redact_error(&err.to_string()),
            );
            return None;
        }
    };
    let BuildIdentityVersion::PublishedEdge { core, sha12 } = pub_id else {
        return None;
    };
    if core < *rv.active_id.core() {
        return None;
    }
    let local_sha = match resolve_unique_short_commit(
        rv.repo.git_dir(),
        &rv.tc.git,
        &rv.tc.trusted_path,
        &sha12,
    ) {
        Ok(found) => found,
        Err(err) => {
            log_local_git_error("recheck_resolve_published_short_commit", &err);
            None
        }
    };
    let caught_up = if let Some(pub_sha) = local_sha {
        match compare_local_commits(
            rv.repo.git_dir(),
            &rv.tc.git,
            &rv.tc.trusted_path,
            rv.commit,
            &pub_sha,
        ) {
            Ok(Ancestry::Equal | Ancestry::CandidateNewer) => true,
            Ok(_) => false,
            Err(err) => {
                log_local_git_error("recheck_compare_published_vs_pinned", &err);
                false
            }
        }
    } else {
        // Published commit may have arrived after our initial fetch; verify remotely.
        match prove_published_against_local_remote(
            rv.api_base,
            rv.commit,
            &sha12,
            cx_after.now,
            cx_after.meter,
        ) {
            Ok(proof) => {
                proof.published_on_main
                    && matches!(
                        proof.published_vs_active,
                        Ancestry::Equal | Ancestry::CandidateNewer
                    )
            }
            Err(
                super::_ancestry::RemoteAncestryError::TemporaryUnavailable { reason, .. }
                | super::_ancestry::RemoteAncestryError::Defect { reason, .. },
            ) => {
                tracing::warn!(
                    event = "self_update_local_recheck_remote_proof_failed",
                    commit = %rv.commit,
                    reason = %redact_error(&reason),
                );
                false
            }
        }
    };
    caught_up.then(|| obs.clone().into_install_target(obs.manifest.clone()))
}

/// Completes a `pending_convergence` record left by a previous in-service
/// binary replacement when `instrukt run` starts on the newly installed binary.
/// Always clears `pending_convergence` and never triggers a self-stop.
pub fn complete_pending_convergence(cx: &PassContext<'_>) {
    let PassContext { home, env, now, .. } = *cx;
    let peek = match read_state(home) {
        Ok(Some(state)) => state,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(
                event = "self_update_state_unreadable",
                context = "complete_pending_convergence_peek",
                %error,
            );
            return;
        }
    };
    let Some(pending_peek) = peek.pending_convergence else {
        return;
    };
    if pending_peek.target_release != instrukt_core::BUILD_VERSION {
        return;
    }
    let destination = match _install::resolve_install_destination(home, env) {
        Ok(Some(dest)) => dest,
        Ok(None) => match std::env::current_exe().and_then(std::fs::canonicalize) {
            Ok(exe) => _install::InstallDestination::Isolated { path: exe },
            Err(error) => {
                tracing::warn!(
                    event = "self_update_pending_exe_unavailable",
                    %error,
                );
                return;
            }
        },
        Err(reason) => {
            tracing::warn!(event = "self_update_pending_target_refused", reason = %reason);
            return;
        }
    };
    let target_binary = destination.path().to_path_buf();
    let Some(_lock) = acquire_self_update_lock(home, "complete_pending_convergence") else {
        return;
    };
    let mut state = match read_state(home) {
        Ok(Some(state)) => state,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(
                event = "self_update_state_unreadable",
                context = "complete_pending_convergence",
                %error,
            );
            return;
        }
    };
    let Some(pending) = state.pending_convergence.clone() else {
        return;
    };
    if pending.target_release != instrukt_core::BUILD_VERSION {
        return;
    }

    let before_inventory = (pending.stage == ConvergenceStage::Converge)
        .then(|| crate::installation::_rotation::capture_baseline(home));
    if pending.stage == ConvergenceStage::Converge
        && let Err(reason) = _install::invoke_install(&target_binary, home, true)
    {
        let redacted = redact_error(&reason);
        state.last_outcome = Some(UpdateOutcome::Failed);
        state.failure_stage = Some(RecordedFailureStage::Converge);
        state.assessment = Some(UpdateAssessment::Unhealthy);
        state.last_error = Some(redacted.clone());
        state.pending_convergence = None;
        notify_failure(
            cx,
            &mut state,
            UpdateFailureStage::Converge,
            &pending.target_release,
        );
        record_state(home, &state, "post_restart_converge_failed");
        tracing::error!(
            event = "self_update_post_restart_converge_failed",
            target = %pending.target_release,
            reason = %redacted,
        );
        return;
    }

    let rotation_plan = if let Some(baseline) = before_inventory {
        crate::installation::_rotation::identify_inline_successor(home, baseline)
    } else {
        crate::installation::_rotation::identify_restart_successor(home, pending.installed_at, now)
    };
    let assessed_healthy =
        match _install::assess_installed_binary(&target_binary, home, &pending.target_release) {
            Ok(()) => {
                state.last_outcome = Some(UpdateOutcome::Ok);
                state.assessment = Some(UpdateAssessment::Healthy);
                state.assessed_release = Some(pending.target_release.clone());
                state.last_assessed_at = Some(now);
                state.last_success_at = Some(now);
                state.failure_stage = None;
                state.last_error = None;
                state.notified_failure_episode = None;
                state.pending_convergence = None;
                clear_superseded_hold(&mut state, &pending.target_release);
                tracing::info!(
                    event = "self_update_post_restart_assessed_healthy",
                    target = %pending.target_release,
                );
                true
            }
            Err(reason) => {
                let redacted = redact_error(&reason);
                state.last_outcome = Some(UpdateOutcome::Failed);
                state.failure_stage = Some(RecordedFailureStage::Assessment);
                state.assessment = Some(UpdateAssessment::Unhealthy);
                state.assessed_release = Some(pending.target_release.clone());
                state.last_assessed_at = Some(now);
                state.last_error = Some(redacted.clone());
                state.pending_convergence = None;
                notify_failure(
                    cx,
                    &mut state,
                    UpdateFailureStage::Assessment,
                    &pending.target_release,
                );
                tracing::error!(
                    event = "self_update_post_restart_assessment_failed",
                    target = %pending.target_release,
                    reason = %redacted,
                );
                false
            }
        };
    let persisted = persist_state(home, &state, "post_restart_assessment");
    if assessed_healthy
        && persisted
        && let Some(plan) = rotation_plan
        && settled_healthy_for(home, &pending.target_release)
    {
        crate::installation::_rotation::retire_after_self_update(home, plan);
    }
}

/// Persists the post-swap convergence checkpoint, runs `instrukt install`
/// (returning `true` when the owned service should restart onto the newly
/// installed binary), and assesses the converged installation on non-service
/// passes.
pub(super) fn converge_and_assess_installed_binary(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    target_binary: &Path,
    installed_release: &str,
    from_service: bool,
) -> bool {
    let PassContext { home, now, .. } = *cx;
    state.pending_convergence = Some(PendingConvergence {
        target_release: installed_release.to_owned(),
        installed_at: now,
        stage: ConvergenceStage::Converge,
    });
    state.assessment = Some(UpdateAssessment::Pending);
    let pending_persisted = persist_state(home, state, "pending_converge");

    if from_service {
        match _install::invoke_install(target_binary, home, true) {
            Ok(()) => {
                state.pending_convergence = Some(PendingConvergence {
                    target_release: installed_release.to_owned(),
                    installed_at: now,
                    stage: ConvergenceStage::Assess,
                });
                state.assessment = Some(UpdateAssessment::Pending);
                if persist_state(home, state, "pending_assess") {
                    tracing::info!(
                        event = "self_update_restart_requested",
                        target = %installed_release,
                    );
                    return true;
                }
                tracing::error!(
                    event = "self_update_restart_withheld",
                    target = %installed_release,
                    reason = "failed to persist pending_convergence checkpoint",
                );
                return false;
            }
            Err(reason) => {
                let redacted = redact_error(&reason);
                state.last_outcome = Some(UpdateOutcome::Failed);
                state.failure_stage = Some(RecordedFailureStage::Converge);
                state.assessment = Some(UpdateAssessment::Unhealthy);
                state.last_error = Some(redacted.clone());
                state.pending_convergence = None;
                notify_failure(cx, state, UpdateFailureStage::Converge, installed_release);
                let persisted = persist_state(home, state, "converge_failed");
                tracing::error!(
                    event = "self_update_converge_failed",
                    target = %installed_release,
                    reason = %redacted,
                );
                return persisted;
            }
        }
    }

    let before_inventory = crate::installation::_rotation::capture_baseline(home);
    if let Err(reason) = _install::invoke_install(target_binary, home, false) {
        let redacted = redact_error(&reason);
        state.last_outcome = Some(UpdateOutcome::Failed);
        state.failure_stage = Some(RecordedFailureStage::Converge);
        state.assessment = Some(UpdateAssessment::Unhealthy);
        state.last_error = Some(redacted.clone());
        state.pending_convergence = None;
        notify_failure(cx, state, UpdateFailureStage::Converge, installed_release);
        record_state(home, state, "converge_failed");
        tracing::error!(
            event = "self_update_converge_failed",
            target = %installed_release,
            reason = %redacted,
        );
        return false;
    }

    let rotation_plan =
        crate::installation::_rotation::identify_inline_successor(home, before_inventory);
    let assessed_healthy =
        match _install::assess_installed_binary(target_binary, home, installed_release) {
            Ok(()) => {
                state.last_outcome = Some(UpdateOutcome::Ok);
                state.assessment = Some(UpdateAssessment::Healthy);
                state.assessed_release = Some(installed_release.to_owned());
                state.last_assessed_at = Some(now);
                state.last_success_at = Some(now);
                state.failure_stage = None;
                state.last_error = None;
                state.notified_failure_episode = None;
                state.pending_convergence = None;
                clear_superseded_hold(state, installed_release);
                tracing::info!(
                    event = "self_update_applied",
                    target = %installed_release,
                );
                true
            }
            Err(reason) => {
                let redacted = redact_error(&reason);
                state.last_outcome = Some(UpdateOutcome::Failed);
                state.failure_stage = Some(RecordedFailureStage::Assessment);
                state.assessment = Some(UpdateAssessment::Unhealthy);
                state.assessed_release = Some(installed_release.to_owned());
                state.last_assessed_at = Some(now);
                state.last_error = Some(redacted.clone());
                state.pending_convergence = None;
                notify_failure(cx, state, UpdateFailureStage::Assessment, installed_release);
                tracing::error!(
                    event = "self_update_assessment_failed",
                    target = %installed_release,
                    reason = %redacted,
                );
                false
            }
        };
    let persisted = persist_state(home, state, "install_settled");
    if pending_persisted
        && assessed_healthy
        && persisted
        && let Some(plan) = rotation_plan
        && settled_healthy_for(home, installed_release)
    {
        crate::installation::_rotation::retire_after_self_update(home, plan);
    }
    false
}

fn settled_healthy_for(home: &instrukt_core::home::Home, expected_release: &str) -> bool {
    matches!(
        read_state(home),
        Ok(Some(state))
            if state.pending_convergence.is_none()
                && state.last_outcome == Some(UpdateOutcome::Ok)
                && state.assessment == Some(UpdateAssessment::Healthy)
                && state.assessed_release.as_deref() == Some(expected_release)
    )
}
