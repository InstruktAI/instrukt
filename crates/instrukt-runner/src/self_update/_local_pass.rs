//! Combined `edge` self-update pass uniting published `edge` release evidence
//! with canonical `main` local build, test, and post-build revalidation
//! (`project/instrukt/spec/domain/runner`).

use instrukt_core::config::{Admitted, Configuration, ReleaseChannel};
use instrukt_core::ids::CommitSha;
use instrukt_core::interfaces::UpdateFailureStage;
use instrukt_core::process::Limit;

use super::_admit::{
    Ancestry, BuildIdentityVersion, EdgeAdmissionInput, EdgeSourceDecision, decide_edge_update,
    parse_build_identity,
};
use super::_ancestry::{
    compare_local_commits, peel_tag_commit, prove_published_against_local_remote,
    resolve_unique_short_commit,
};
use super::_build::{
    LOCAL_BUILD_LIMIT, LocalBuildOutcome, LocalBuildRequest, LocalStagingGuard,
    build_and_verify_local, resolve_staging_parent,
};
use super::_checkout::{
    CheckoutEligibility, GitRemoteError, PrivateCanonicalRepo, check_adopted_checkout,
    observe_canonical_main_tip,
};
use super::_host::{
    DiskHeadroomError, HostToolchain, HostToolsOutcome, SOURCE_FETCH_ESTIMATE_BYTES,
    available_bytes_for, check_volume_headroom, probe_host_tools,
};
use super::_install::{InstallDestination, TargetSnapshot, verify_and_install_staged_binary};
use super::_poll;
use super::_state::{FailedLocalBuild, LocalFailureCause, SelfUpdateState, redact_error};
use super::{
    EdgeObservation, ObservedEdgeRelease, PassContext, PassOptions, PollAction,
    apply_published_target, clear_superseded_hold, converge_and_assess_installed_binary,
    notify_failure, observe_edge_release, persist_state, record_install_failure,
    record_poll_failure, record_state, settle_failure_after_poll, settle_published_edge_only,
};

pub(super) struct EdgePassContext<'a> {
    pub cx: &'a PassContext<'a>,
    pub initial_state: &'a SelfUpdateState,
    pub destination: &'a InstallDestination,
    pub admitted: &'a Admitted,
    pub opts: &'a PassOptions<'a>,
    pub active_release: &'a str,
    pub target_snapshot: Option<&'a TargetSnapshot>,
}

/// Executes one combined `edge` self-update pass under `state/self-update.lock`
/// when full home admission (`admitted`) is available.
pub(super) fn execute_combined_edge_pass(
    epx: &EdgePassContext<'_>,
    state: &mut SelfUpdateState,
) -> bool {
    let cx = epx.cx;
    let initial_state = epx.initial_state;
    let destination = epx.destination;
    let admitted = epx.admitted;
    let opts = epx.opts;
    let active_release = epx.active_release;
    let target_snapshot = epx.target_snapshot;
    let PassContext {
        home,
        config,
        env,
        now,
        meter,
        ..
    } = *cx;
    let api_base = match config.github_api_url() {
        Ok(url) => url.trim().trim_end_matches('/').to_owned(),
        Err(error) => {
            let reason = redact_error(&error.to_string());
            record_poll_failure(state, &reason, now);
            notify_failure(cx, state, UpdateFailureStage::Poll, active_release);
            record_state(home, state, "poll_failed");
            return false;
        }
    };

    if !_poll::poll_is_due(state, ReleaseChannel::Edge, &api_base, now) {
        if state != initial_state {
            record_state(home, state, "not_due");
        }
        return false;
    }

    clear_superseded_hold(state, active_release);
    let active_id = match parse_build_identity(active_release) {
        Ok(id) => id,
        Err(error) => {
            let reason = redact_error(&error.to_string());
            record_poll_failure(state, &reason, now);
            notify_failure(cx, state, UpdateFailureStage::Poll, active_release);
            record_state(home, state, "active_identity_invalid");
            return false;
        }
    };
    if let BuildIdentityVersion::LocalEdge { ref sha40, .. } = active_id
        && state
            .failed_local_build
            .as_ref()
            .is_some_and(|failed| failed.commit == *sha40)
    {
        state.failed_local_build = None;
    }

    let mut local_blocked_reason: Option<String> = None;
    let toolchain: Option<HostToolchain> = match check_adopted_checkout(home, admitted, &api_base) {
        CheckoutEligibility::NotEligible => {
            // Loss of adopted-checkout applicability clears failed local bookmark.
            state.failed_local_build = None;
            None
        }
        CheckoutEligibility::Unreadable(reason) => {
            local_blocked_reason = Some(redact_error(&reason));
            None
        }
        CheckoutEligibility::Eligible => match probe_host_tools(home, env, admitted) {
            HostToolsOutcome::NoRustToolchain => {
                // Missing Rust toolchain keeps published-only operation cleanly.
                state.failed_local_build = None;
                None
            }
            HostToolsOutcome::BlockedPrerequisite(reason) => {
                local_blocked_reason = Some(redact_error(&reason));
                None
            }
            HostToolsOutcome::Ready(tc) => Some(*tc),
        },
    };

    let limit = Limit::start(LOCAL_BUILD_LIMIT);
    let mut observed_tip: Option<CommitSha> = None;
    let mut tip_suppressed = false;
    let mut active_matches_tip = false;

    if let Some(ref tc) = toolchain {
        match observe_canonical_main_tip(
            &tc.git,
            &tc.trusted_path,
            opts.gate,
            meter,
            limit.remaining(),
        ) {
            Ok(tip) => {
                if state
                    .failed_local_build
                    .as_ref()
                    .is_some_and(|failed| failed.commit != tip)
                {
                    state.failed_local_build = None;
                }
                let avail_disk = resolve_staging_parent(home, env, destination, admitted)
                    .ok()
                    .and_then(|parent| available_bytes_for(&parent).ok());
                tip_suppressed = state
                    .failed_local_build
                    .as_ref()
                    .is_some_and(|failed| failed.blocks_same_tip(&tip, avail_disk));
                active_matches_tip = match &active_id {
                    BuildIdentityVersion::LocalEdge { sha40, .. } => sha40 == &tip,
                    BuildIdentityVersion::PublishedEdge { sha12, .. } => {
                        tip.as_str().starts_with(sha12.as_str())
                    }
                    BuildIdentityVersion::Stable(_) => false,
                };
                observed_tip = Some(tip);
            }
            Err(GitRemoteError::TemporaryUnavailable(reason)) => {
                tracing::warn!(
                    event = "self_update_git_tip_unavailable",
                    reason = %redact_error(&reason),
                );
            }
            Err(GitRemoteError::Defect(reason)) => {
                local_blocked_reason = Some(redact_error(&reason));
            }
        }
    }

    let tip_needs_evaluation = toolchain.is_some()
        && observed_tip.is_some()
        && !tip_suppressed
        && !active_matches_tip
        && local_blocked_reason.is_none();
    let preflight_recovered = state
        .failed_local_build
        .as_ref()
        .is_some_and(|failed| failed.cause == LocalFailureCause::Preflight)
        && local_blocked_reason.is_none();
    let allow_etag = !tip_needs_evaluation && !preflight_recovered;

    let obs = observe_edge_release(cx, state, &api_base, opts.gate, allow_etag);
    match obs {
        EdgeObservation::NotDue => {
            if state != initial_state {
                record_state(home, state, "not_due");
            }
            return false;
        }
        EdgeObservation::TemporaryUnavailable(_) => {
            if let Some(reason) = local_blocked_reason {
                record_install_failure(cx, state, &reason, active_release);
            }
            record_state(home, state, "poll_unavailable");
            return false;
        }
        EdgeObservation::Failed(_) => {
            notify_failure(cx, state, UpdateFailureStage::Poll, active_release);
            record_state(home, state, "poll_failed");
            return false;
        }
        EdgeObservation::NotModified | EdgeObservation::Observed(_) => {}
    }

    // Fast path: no local build evaluation needed (no checkout/Rust, blocked
    // preflight, already at tip, or suppressed failed tip).
    if !tip_needs_evaluation {
        return settle_without_local_fetch(
            epx,
            state,
            &api_base,
            obs,
            observed_tip.as_ref(),
            local_blocked_reason.as_deref(),
        );
    }

    let Some(tc) = toolchain else {
        return false;
    };
    let Some(tip) = observed_tip else {
        return false;
    };

    // Resolve private scratch parent outside home, install dir, and checkouts,
    // and check source-acquisition headroom before allocating private repo scratch.
    let staging_parent = match resolve_staging_parent(home, env, destination, admitted) {
        Ok(parent) => parent,
        Err(reason) => {
            let redacted = redact_error(&reason);
            return settle_without_local_fetch(
                epx,
                state,
                &api_base,
                obs,
                Some(&tip),
                Some(&redacted),
            );
        }
    };
    if let Err(err) = check_volume_headroom(&staging_parent, SOURCE_FETCH_ESTIMATE_BYTES) {
        let reason = match err {
            DiskHeadroomError::Insufficient { required_bytes, .. } => {
                state.failed_local_build = Some(FailedLocalBuild {
                    commit: tip.clone(),
                    cause: LocalFailureCause::Disk {
                        required_free_bytes: required_bytes,
                    },
                });
                "insufficient free disk space before local canonical source fetch".to_owned()
            }
            DiskHeadroomError::Unreadable(detail) => redact_error(&detail),
        };
        return settle_without_local_fetch(epx, state, &api_base, obs, Some(&tip), Some(&reason));
    }

    let staging = match LocalStagingGuard::new(home, env, destination, admitted) {
        Ok(guard) => guard,
        Err(reason) => {
            let redacted = redact_error(&reason);
            return settle_without_local_fetch(
                epx,
                state,
                &api_base,
                obs,
                Some(&tip),
                Some(&redacted),
            );
        }
    };

    let stable_tag = match &active_id {
        BuildIdentityVersion::Stable(ver) => Some(format!("v{ver}")),
        _ => None,
    };
    let (repo, fetched_main) = match PrivateCanonicalRepo::init_and_fetch_main(
        &tc.git,
        &tc.trusted_path,
        staging.path(),
        stable_tag.as_deref(),
        opts.gate,
        meter,
        limit,
    ) {
        Ok(pair) => pair,
        Err(GitRemoteError::TemporaryUnavailable(reason)) => {
            tracing::warn!(
                event = "self_update_git_fetch_unavailable",
                reason = %redact_error(&reason),
            );
            // Fall back to published decision without recording permanent local failure.
            return settle_without_local_fetch(epx, state, &api_base, obs, Some(&tip), None);
        }
        Err(GitRemoteError::Defect(reason)) => {
            let redacted = redact_error(&reason);
            return settle_without_local_fetch(
                epx,
                state,
                &api_base,
                obs,
                Some(&tip),
                Some(&redacted),
            );
        }
    };

    if state
        .failed_local_build
        .as_ref()
        .is_some_and(|failed| failed.commit != fetched_main)
    {
        state.failed_local_build = None;
    }

    let observed_edge: Option<ObservedEdgeRelease> = match obs {
        EdgeObservation::Observed(o) => Some(*o),
        _ => None,
    };

    // Resolve active and published commits in the fetched canonical graph.
    let active_sha40 = resolve_active_commit(&repo, &tc, &active_id);
    let published_sha40 = observed_edge
        .as_ref()
        .and_then(|o| parse_build_identity(&o.manifest.identity).ok())
        .and_then(|id| match id {
            BuildIdentityVersion::PublishedEdge { sha12, .. } => {
                resolve_unique_short_commit(repo.git_dir(), &tc.git, &tc.trusted_path, &sha12)
                    .ok()
                    .flatten()
            }
            _ => None,
        });

    let published_on_main = published_sha40.as_ref().map(|pub_sha| {
        matches!(
            compare_local_commits(
                repo.git_dir(),
                &tc.git,
                &tc.trusted_path,
                pub_sha,
                &fetched_main
            ),
            Ok(Ancestry::Equal | Ancestry::CandidateNewer)
        )
    });
    let published_vs_active = match (active_sha40.as_ref(), published_sha40.as_ref()) {
        (Some(act), Some(pub_sha)) => Some(
            compare_local_commits(repo.git_dir(), &tc.git, &tc.trusted_path, act, pub_sha)
                .unwrap_or(Ancestry::Unresolved),
        ),
        _ => None,
    };
    let tip_vs_active = active_sha40.as_ref().map(|act| {
        compare_local_commits(
            repo.git_dir(),
            &tc.git,
            &tc.trusted_path,
            act,
            &fetched_main,
        )
        .unwrap_or(Ancestry::Unresolved)
    });
    let tip_vs_published = published_sha40.as_ref().map(|pub_sha| {
        compare_local_commits(
            repo.git_dir(),
            &tc.git,
            &tc.trusted_path,
            pub_sha,
            &fetched_main,
        )
        .unwrap_or(Ancestry::Unresolved)
    });
    let avail_disk = available_bytes_for(staging.path()).ok();

    let input = EdgeAdmissionInput {
        active_raw: active_release,
        active: &active_id,
        published: observed_edge.as_ref().map(|o| &o.manifest),
        published_on_main,
        published_vs_active,
        observed_tip: Some(&fetched_main),
        tip_vs_active,
        tip_vs_published,
        local_blocked: false,
        failed_local: state.failed_local_build.as_ref(),
        available_disk_bytes: avail_disk,
        applied_history: &state.applied_edge_identities,
        last_applied_asset_updated_at: state.last_applied_asset_updated_at.as_deref(),
    };

    let decision = match decide_edge_update(&input) {
        Ok(decision) => decision,
        Err(error) => {
            state.etag = None;
            let redacted = redact_error(&error.to_string());
            record_poll_failure(state, &redacted, now);
            notify_failure(cx, state, UpdateFailureStage::Poll, active_release);
            record_state(home, state, "edge_decision_failed");
            return false;
        }
    };

    match decision {
        EdgeSourceDecision::UpToDate { withhold_etag } => {
            if let Some(obs) = observed_edge {
                state.etag = if withhold_etag { None } else { obs.etag };
            } else if withhold_etag {
                state.etag = None;
            }
            settle_failure_after_poll(
                state,
                &PollAction::UpToDate,
                state.failed_local_build.is_some(),
            );
            record_state(home, state, "combined_up_to_date");
            false
        }
        EdgeSourceDecision::InstallPublished(edge) => {
            let Some(obs) = observed_edge else {
                return false;
            };
            let clear_failed_local = state.failed_local_build.as_ref().is_none_or(|failed| {
                published_sha40.as_ref().is_some_and(|pub_sha| {
                    matches!(
                        compare_local_commits(
                            repo.git_dir(),
                            &tc.git,
                            &tc.trusted_path,
                            &failed.commit,
                            pub_sha,
                        ),
                        Ok(Ancestry::Equal | Ancestry::CandidateNewer)
                    )
                })
            });
            state.etag = None;
            let target = obs.into_install_target(edge);
            settle_failure_after_poll(state, &PollAction::Install(Box::new(target.clone())), false);
            drop(staging);
            execute_published_swap(epx, state, target, clear_failed_local)
        }
        EdgeSourceDecision::BuildLocal {
            commit,
            withhold_etag,
        } => {
            if withhold_etag {
                state.etag = None;
            }
            state.last_attempt_at = Some((opts.clock)());
            if !persist_state(home, state, "pre_local_build") {
                return false;
            }
            let req = LocalBuildRequest {
                commit: &commit,
                active_core: active_id.core(),
                toolchain: &tc,
                destination,
                env,
                meter,
                limit,
            };
            match build_and_verify_local(&repo, staging, &req) {
                LocalBuildOutcome::Failed { cause, reason } => {
                    let redacted = redact_error(&reason);
                    state.failed_local_build = Some(FailedLocalBuild {
                        commit: commit.clone(),
                        cause,
                    });
                    let cx_now = PassContext {
                        now: (opts.clock)(),
                        ..*cx
                    };
                    record_install_failure(&cx_now, state, &redacted, commit.as_str());
                    record_state(home, state, "local_build_failed");
                    false
                }
                LocalBuildOutcome::TemporaryUnavailable(reason) => {
                    tracing::warn!(
                        event = "self_update_local_build_unavailable",
                        reason = %redact_error(&reason),
                    );
                    record_state(home, state, "local_build_unavailable");
                    false
                }
                LocalBuildOutcome::Ready(staged) => {
                    let _ = target_snapshot;
                    let reval = RevalidationContext {
                        epx,
                        repo: &repo,
                        tc: &tc,
                        api_base: &api_base,
                        commit: &commit,
                        active_id: &active_id,
                        limit,
                    };
                    revalidate_and_install_local(&reval, state, *staged)
                }
            }
        }
    }
}

fn settle_without_local_fetch(
    epx: &EdgePassContext<'_>,
    state: &mut SelfUpdateState,
    api_base: &str,
    obs: EdgeObservation,
    observed_tip: Option<&CommitSha>,
    local_blocked_reason: Option<&str>,
) -> bool {
    let cx = epx.cx;
    let action = settle_published_edge_only(cx, state, epx.active_release, api_base, obs);
    match action {
        PollAction::Install(target) => {
            // Preserve failed_local_build when an intermediate published fallback
            // sits behind the still-failing canonical main tip.
            let clear_failed_local =
                state
                    .failed_local_build
                    .as_ref()
                    .is_none_or(|failed| match observed_tip {
                        Some(tip) if *tip == failed.commit => {
                            parse_build_identity(&target.expected_release)
                                .ok()
                                .is_some_and(|id| match id {
                                    BuildIdentityVersion::PublishedEdge { sha12, .. } => {
                                        failed.commit.as_str().starts_with(sha12.as_str())
                                    }
                                    _ => false,
                                })
                        }
                        _ => true,
                    });
            settle_failure_after_poll(state, &PollAction::Install(target.clone()), false);
            execute_published_swap(epx, state, *target, clear_failed_local)
        }
        PollAction::UpToDate => {
            if let Some(reason) = local_blocked_reason {
                record_install_failure(cx, state, reason, epx.active_release);
            } else {
                settle_failure_after_poll(
                    state,
                    &PollAction::UpToDate,
                    state.failed_local_build.is_some(),
                );
            }
            record_state(cx.home, state, "edge_settled");
            false
        }
        PollAction::TemporaryUnavailable(_) => {
            if let Some(reason) = local_blocked_reason {
                record_install_failure(cx, state, reason, epx.active_release);
            }
            record_state(cx.home, state, "edge_unavailable");
            false
        }
        PollAction::Failed(_) => {
            notify_failure(cx, state, UpdateFailureStage::Poll, epx.active_release);
            record_state(cx.home, state, "edge_poll_failed");
            false
        }
        PollAction::NotDue => false,
    }
}

fn resolve_active_commit(
    repo: &PrivateCanonicalRepo,
    tc: &HostToolchain,
    active_id: &BuildIdentityVersion,
) -> Option<CommitSha> {
    match active_id {
        BuildIdentityVersion::LocalEdge { sha40, .. } => Some(sha40.clone()),
        BuildIdentityVersion::PublishedEdge { sha12, .. } => {
            resolve_unique_short_commit(repo.git_dir(), &tc.git, &tc.trusted_path, sha12)
                .ok()
                .flatten()
        }
        BuildIdentityVersion::Stable(ver) => peel_tag_commit(
            repo.git_dir(),
            &tc.git,
            &tc.trusted_path,
            &format!("v{ver}"),
        )
        .ok()
        .flatten(),
    }
}

fn execute_published_swap(
    epx: &EdgePassContext<'_>,
    state: &mut SelfUpdateState,
    target: super::InstallTarget,
    clear_failed_local: bool,
) -> bool {
    let cx = epx.cx;
    if epx.opts.worker_mode && crate::runner::live_run_or_service_active(cx.home) {
        tracing::info!(
            event = "self_update_worker_yielded_to_run",
            stage = "pre_swap"
        );
        return false;
    }
    if epx.opts.revalidate_env
        && let Err(reason) = epx.destination.revalidate(cx.home, cx.env)
    {
        let redacted = redact_error(&reason);
        record_install_failure(cx, state, &redacted, &target.expected_release);
        record_state(cx.home, state, "target_revalidation_failed");
        return false;
    }
    apply_published_target(
        cx,
        state,
        epx.destination,
        target,
        &super::PublishedSwapOptions {
            from_service: epx.opts.from_service,
            worker_mode: epx.opts.worker_mode,
            initial_snapshot: epx.target_snapshot,
            clear_failed_local,
        },
    )
}

struct RevalidationContext<'a> {
    epx: &'a EdgePassContext<'a>,
    repo: &'a PrivateCanonicalRepo,
    tc: &'a HostToolchain,
    api_base: &'a str,
    commit: &'a CommitSha,
    active_id: &'a BuildIdentityVersion,
    limit: Limit,
}

fn revalidate_and_install_local(
    rv: &RevalidationContext<'_>,
    state: &mut SelfUpdateState,
    staged: super::_build::StagedLocalArtifact,
) -> bool {
    let cx = rv.epx.cx;
    let home = cx.home;
    let opts = rv.epx.opts;
    let target_binary = rv.epx.destination.path();

    // 1. Live-holder takeover guard for finite maintenance workers.
    if opts.worker_mode && crate::runner::live_run_or_service_active(home) {
        tracing::info!(
            event = "self_update_worker_yielded_to_run",
            stage = "post_build_revalidation"
        );
        return false;
    }

    // 2. Revalidate target path and confinement.
    if opts.revalidate_env
        && let Err(reason) = rv.epx.destination.revalidate(home, cx.env)
    {
        let redacted = redact_error(&reason);
        let cx_now = PassContext {
            now: (opts.clock)(),
            ..*cx
        };
        record_install_failure(&cx_now, state, &redacted, &staged.expected_identity);
        record_state(home, state, "local_target_revalidation_failed");
        return false;
    }

    // 3. Revalidate target binary did not change underneath us.
    if let Some(expected_snap) = rv.epx.target_snapshot
        && let Ok(current_snap) = TargetSnapshot::capture(target_binary)
        && &current_snap != expected_snap
    {
        tracing::warn!(
            event = "self_update_target_changed_underneath",
            target = %staged.expected_identity,
        );
        return false;
    }

    // 4. Revalidate global channel is still `edge`.
    match Configuration::load_global(home)
        .ok()
        .and_then(|cfg| cfg.release_channel().ok())
    {
        Some(ReleaseChannel::Edge) => {}
        _ => {
            tracing::info!(
                event = "self_update_local_discarded_channel_changed",
                target = %staged.expected_identity,
            );
            return false;
        }
    }

    // 5. Revalidate adopted checkout registration and hooks are still current.
    let checkout_still_valid = Admitted::load(home).ok().is_some_and(|loaded| {
        check_adopted_checkout(home, &loaded.generation, rv.api_base)
            == CheckoutEligibility::Eligible
    });
    if !checkout_still_valid {
        tracing::info!(
            event = "self_update_local_discarded_checkout_ineligible",
            target = %staged.expected_identity,
        );
        return false;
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
        Err(err) => {
            tracing::warn!(
                event = "self_update_local_discarded_recheck_failed",
                commit = %rv.commit,
                reason = ?err,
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
        let fresh_obs = observe_edge_release(&cx_after, state, rv.api_base, opts.gate, false);
        if let EdgeObservation::Observed(obs) = fresh_obs
            && let Some(caught_up) = published_caught_up_to_commit(rv, &cx_after, &obs)
        {
            tracing::info!(
                event = "self_update_local_superseded_by_published",
                local = %staged.expected_identity,
                published = %caught_up.expected_release,
            );
            drop(staged);
            let epx_after = EdgePassContext {
                cx: &cx_after,
                ..*rv.epx
            };
            return execute_published_swap(&epx_after, state, caught_up, true);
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
            DiskHeadroomError::Unreadable(detail) => (LocalFailureCause::Preflight, detail),
        };
        state.failed_local_build = Some(FailedLocalBuild {
            commit: rv.commit.clone(),
            cause,
        });
        record_install_failure(
            &cx_after,
            state,
            &redact_error(&reason),
            &staged.expected_identity,
        );
        record_state(home, state, "local_destination_headroom_failed");
        return false;
    }

    // 9. Final live-holder yield right before swap.
    if opts.worker_mode && crate::runner::live_run_or_service_active(home) {
        tracing::info!(
            event = "self_update_worker_yielded_to_run",
            stage = "pre_local_swap"
        );
        return false;
    }

    // 10. Hand verified regular executable to Task 1's atomic swap boundary.
    if let Err(reason) = verify_and_install_staged_binary(
        &staged.binary_path,
        target_binary,
        &staged.expected_identity,
    ) {
        let redacted = redact_error(&reason);
        record_install_failure(&cx_after, state, &redacted, &staged.expected_identity);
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
        opts.from_service,
    )
}

fn published_caught_up_to_commit(
    rv: &RevalidationContext<'_>,
    cx_after: &PassContext<'_>,
    obs: &ObservedEdgeRelease,
) -> Option<super::InstallTarget> {
    let pub_id = parse_build_identity(&obs.manifest.identity).ok()?;
    let BuildIdentityVersion::PublishedEdge { core, sha12 } = pub_id else {
        return None;
    };
    if core < *rv.active_id.core() {
        return None;
    }
    let local_sha =
        resolve_unique_short_commit(rv.repo.git_dir(), &rv.tc.git, &rv.tc.trusted_path, &sha12)
            .ok()
            .flatten();
    let caught_up = if let Some(pub_sha) = local_sha {
        matches!(
            compare_local_commits(
                rv.repo.git_dir(),
                &rv.tc.git,
                &rv.tc.trusted_path,
                rv.commit,
                &pub_sha,
            ),
            Ok(Ancestry::Equal | Ancestry::CandidateNewer)
        )
    } else {
        // Published commit may have arrived after our initial fetch; verify remotely.
        prove_published_against_local_remote(
            rv.api_base,
            rv.commit,
            &sha12,
            cx_after.now,
            cx_after.meter,
        )
        .ok()
        .is_some_and(|proof| {
            proof.published_on_main
                && matches!(
                    proof.published_vs_active,
                    Ancestry::Equal | Ancestry::CandidateNewer
                )
        })
    };
    caught_up.then(|| obs.clone().into_install_target(obs.manifest.clone()))
}
