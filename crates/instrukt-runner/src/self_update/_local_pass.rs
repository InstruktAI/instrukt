//! Combined `edge` self-update pass uniting published `edge` release evidence
//! with canonical `main` local build and post-build revalidation
//! (`project/instrukt/spec/domain/runner`).

use instrukt_core::config::{Admitted, ReleaseChannel};
use instrukt_core::interfaces::UpdateFailureStage;
use instrukt_core::process::Limit;

use super::_admit::{
    Ancestry, BuildIdentityVersion, EdgeAdmissionInput, EdgeSourceDecision, decide_edge_update,
    parse_build_identity,
};
use super::_ancestry::{
    RemoteAncestryError, compare_local_commits, confirm_main_ci, peel_tag_commit,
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
use super::_converge::{
    RevalidationContext, apply_verified_published_install, revalidate_and_install_local,
};
use super::_host::{
    DiskHeadroomError, HostToolchain, HostToolsOutcome, SOURCE_FETCH_ESTIMATE_BYTES,
    available_bytes_for, check_volume_headroom, probe_host_tools, verify_pinned_toolchain_pin,
};
use super::_install::{InstallDestination, TargetSnapshot};
use super::_poll;
use super::_signing::check_signing_preflight;
use super::_state::{
    FailedLocalBuild, InstallFailureSource, LocalFailureCause, PreflightCheck,
    RecordedFailureStage, SelfUpdateState, Sha1Commit, UpdateOutcome, redact_error,
};
use super::{
    EdgeObservation, ObservedEdgeRelease, PassContext, PassOptions, PollAction,
    clear_superseded_hold, notify_failure, observe_edge_release, persist_state,
    record_install_failure, record_poll_failure, record_state, settle_failure_after_poll,
    settle_published_edge_only,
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
        CheckoutEligibility::HooksBlocked(reason) => match probe_host_tools(env, admitted) {
            HostToolsOutcome::NoRustToolchain => {
                // Missing Rust toolchain keeps published-only operation cleanly even
                // when a matching checkout has ineligible hook sections.
                state.failed_local_build = None;
                None
            }
            HostToolsOutcome::Ready(_) | HostToolsOutcome::BlockedPrerequisite(_) => {
                local_blocked_reason = Some(redact_error(&reason));
                None
            }
        },
        CheckoutEligibility::Unreadable(reason) => {
            local_blocked_reason = Some(redact_error(&reason));
            None
        }
        CheckoutEligibility::Eligible => match probe_host_tools(env, admitted) {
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
    let mut observed_tip: Option<Sha1Commit> = None;
    let mut tip_suppressed = false;
    let mut preflight_recovered = false;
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
                let staging_parent_res = resolve_staging_parent(home, env, destination, admitted);
                let avail_disk_res = match &staging_parent_res {
                    Ok(parent) => available_bytes_for(parent),
                    Err(err) => Err(err.clone()),
                };
                let avail_disk = match &avail_disk_res {
                    Ok(bytes) => Some(*bytes),
                    Err(err) => {
                        tracing::warn!(
                            event = "self_update_local_disk_probe_failed",
                            stage = "tip_suppression",
                            reason = %redact_error(err),
                        );
                        None
                    }
                };
                if let Some(LocalFailureCause::Preflight { check }) = state
                    .failed_local_build
                    .as_ref()
                    .filter(|failed| failed.commit == tip)
                    .map(|failed| &failed.cause)
                {
                    let recheck_result: Result<(), String> = match check {
                        PreflightCheck::PinnedToolchain { file, content } => {
                            verify_pinned_toolchain_pin(tc, env, *file, content.as_str())
                                .map(|_| ())
                        }
                        PreflightCheck::VolumeHeadroom => avail_disk_res
                            .as_ref()
                            .map(|_| ())
                            .map_err(Clone::clone)
                            .and_then(|()| available_bytes_for(destination.path()).map(|_| ())),
                        PreflightCheck::CodeSigning => {
                            if cfg!(target_os = "macos") && destination.is_live() {
                                check_signing_preflight(home).map_err(|err| err.to_string())
                            } else {
                                Ok(())
                            }
                        }
                    };
                    match recheck_result {
                        Ok(()) => {
                            state.failed_local_build = None;
                            preflight_recovered = true;
                        }
                        Err(reason) => {
                            tip_suppressed = true;
                            local_blocked_reason = Some(redact_error(&reason));
                        }
                    }
                } else {
                    tip_suppressed = state
                        .failed_local_build
                        .as_ref()
                        .is_some_and(|failed| failed.blocks_same_tip(&tip, avail_disk));
                }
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
                record_local_obstruction(cx, state, &reason, active_release);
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
            local_blocked_reason.as_deref(),
        );
    }

    let Some(tc) = toolchain else {
        return false;
    };
    let Some(tip) = observed_tip else {
        return false;
    };

    // Check before the expensive fetch. A pending run is not a failed build,
    // and must not keep an eligible published release from being installed.
    let (green, deadline) = match confirm_main_ci(&api_base, &tip, now, opts.gate, meter) {
        Ok((green, deadline)) => {
            if !green {
                tracing::info!(event = "self_update_waiting_for_ci", commit = %tip);
            }
            (green, deadline)
        }
        Err(RemoteAncestryError::TemporaryUnavailable {
            reason,
            next_poll_at,
        }) => {
            tracing::warn!(event = "self_update_ci_unavailable", reason = %redact_error(&reason));
            (false, next_poll_at)
        }
        Err(RemoteAncestryError::Defect {
            reason,
            next_poll_at,
        }) => {
            tracing::warn!(event = "self_update_ci_invalid", reason = %redact_error(&reason));
            local_blocked_reason = Some(
                "invalid Linux CI response for canonical main; check the GitHub Actions endpoint"
                    .into(),
            );
            (false, next_poll_at)
        }
    };
    state.next_poll_at = Some(state.next_poll_at.map_or(deadline, |at| at.max(deadline)));
    if !green {
        return settle_without_local_fetch(
            epx,
            state,
            &api_base,
            obs,
            local_blocked_reason.as_deref(),
        );
    }

    // Resolve private scratch parent outside home, install dir, and checkouts,
    // and check source-acquisition headroom before allocating private repo scratch.
    let staging_parent = match resolve_staging_parent(home, env, destination, admitted) {
        Ok(parent) => parent,
        Err(reason) => {
            let redacted = redact_error(&reason);
            return settle_without_local_fetch(epx, state, &api_base, obs, Some(&redacted));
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
            DiskHeadroomError::Unreadable(detail) => {
                state.failed_local_build = Some(FailedLocalBuild {
                    commit: tip.clone(),
                    cause: LocalFailureCause::Preflight {
                        check: PreflightCheck::VolumeHeadroom,
                    },
                });
                redact_error(&detail)
            }
        };
        return settle_without_local_fetch(epx, state, &api_base, obs, Some(&reason));
    }
    if let Err(detail) = available_bytes_for(destination.path()) {
        state.failed_local_build = Some(FailedLocalBuild {
            commit: tip.clone(),
            cause: LocalFailureCause::Preflight {
                check: PreflightCheck::VolumeHeadroom,
            },
        });
        let redacted = redact_error(&detail);
        return settle_without_local_fetch(epx, state, &api_base, obs, Some(&redacted));
    }

    if cfg!(target_os = "macos")
        && destination.is_live()
        && let Err(err) = check_signing_preflight(home)
    {
        let reason = redact_error(&format!("macOS binary signing preflight failed: {err}"));
        state.failed_local_build = Some(FailedLocalBuild {
            commit: tip.clone(),
            cause: LocalFailureCause::Preflight {
                check: PreflightCheck::CodeSigning,
            },
        });
        return settle_without_local_fetch(epx, state, &api_base, obs, Some(&reason));
    }

    let staging = match LocalStagingGuard::new(home, env, destination, admitted) {
        Ok(guard) => guard,
        Err(reason) => {
            let redacted = redact_error(&reason);
            return settle_without_local_fetch(epx, state, &api_base, obs, Some(&redacted));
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
            return settle_without_local_fetch(epx, state, &api_base, obs, None);
        }
        Err(GitRemoteError::Defect(reason)) => {
            let redacted = redact_error(&reason);
            return settle_without_local_fetch(epx, state, &api_base, obs, Some(&redacted));
        }
    };

    // A racing push cannot inherit the observed revision's successful run.
    if fetched_main != tip {
        return settle_without_local_fetch(epx, state, &api_base, obs, None);
    }

    let observed_edge: Option<ObservedEdgeRelease> = match obs {
        EdgeObservation::Observed(o) => Some(*o),
        _ => None,
    };

    // Resolve active and published commits in the fetched canonical graph.
    let active_sha40 = resolve_active_commit(&repo, &tc, &active_id);
    let published_sha40 = observed_edge.as_ref().and_then(|o| {
        let parsed = match parse_build_identity(&o.manifest.identity) {
            Ok(id) => id,
            Err(err) => {
                tracing::warn!(
                    event = "self_update_published_identity_invalid",
                    identity = %o.manifest.identity,
                    reason = %redact_error(&err.to_string()),
                );
                return None;
            }
        };
        match parsed {
            BuildIdentityVersion::PublishedEdge { sha12, .. } => {
                match resolve_unique_short_commit(repo.git_dir(), &tc.git, &tc.trusted_path, &sha12)
                {
                    Ok(found) => found,
                    Err(err) => {
                        log_local_git_error("resolve_published_short_commit", &err);
                        None
                    }
                }
            }
            _ => None,
        }
    });

    let published_on_main =
        published_sha40.as_ref().and_then(|pub_sha| {
            match compare_local_commits(
                repo.git_dir(),
                &tc.git,
                &tc.trusted_path,
                pub_sha,
                &fetched_main,
            ) {
                Ok(Ancestry::Equal | Ancestry::CandidateNewer) => Some(true),
                Ok(Ancestry::CandidateOlder | Ancestry::Unrelated) => Some(false),
                Ok(Ancestry::Unresolved) => None,
                Err(err) => {
                    log_local_git_error("compare_published_on_main", &err);
                    None
                }
            }
        });
    let published_vs_active = match (active_sha40.as_ref(), published_sha40.as_ref()) {
        (Some(act), Some(pub_sha)) => Some(compare_or_unresolved(
            &repo,
            &tc,
            act,
            pub_sha,
            "compare_published_vs_active",
        )),
        _ => None,
    };
    let tip_vs_active = active_sha40
        .as_ref()
        .map(|act| compare_or_unresolved(&repo, &tc, act, &fetched_main, "compare_tip_vs_active"));
    let tip_vs_published = published_sha40.as_ref().map(|pub_sha| {
        compare_or_unresolved(
            &repo,
            &tc,
            pub_sha,
            &fetched_main,
            "compare_tip_vs_published",
        )
    });
    let avail_disk = match available_bytes_for(staging.path()) {
        Ok(bytes) => Some(bytes),
        Err(err) => {
            tracing::warn!(
                event = "self_update_local_disk_probe_failed",
                stage = "combined_decision",
                reason = %redact_error(&err),
            );
            None
        }
    };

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
                    match compare_local_commits(
                        repo.git_dir(),
                        &tc.git,
                        &tc.trusted_path,
                        &failed.commit,
                        pub_sha,
                    ) {
                        Ok(Ancestry::Equal | Ancestry::CandidateNewer) => true,
                        Ok(_) => false,
                        Err(err) => {
                            log_local_git_error("compare_published_covers_failed_local", &err);
                            false
                        }
                    }
                })
            });
            state.etag = None;
            let target = obs.into_install_target(edge);
            settle_failure_after_poll(state, &PollAction::Install(Box::new(target.clone())), false);
            drop(staging);
            apply_verified_published_install(
                cx,
                state,
                destination,
                target,
                opts.mode,
                epx.target_snapshot,
                clear_failed_local,
            )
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
                    record_local_obstruction(&cx_now, state, &redacted, commit.as_str());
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

/// Records a local `Install` obstruction without overwriting an active
/// post-install `Converge` or `Assessment` failure in the single standing
/// failure slot (`project/instrukt/spec/feature/runner/self-update`).
pub(super) fn record_local_obstruction(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    redacted: &str,
    target_release: &str,
) {
    if state.last_outcome == Some(UpdateOutcome::Failed)
        && matches!(
            state.failure_stage,
            Some(RecordedFailureStage::Converge | RecordedFailureStage::Assessment)
        )
    {
        tracing::warn!(
            event = "self_update_local_obstruction_deferred_behind_post_install_failure",
            target = %target_release,
            reason = %redacted,
        );
        return;
    }
    record_install_failure(
        cx,
        state,
        InstallFailureSource::Local,
        redacted,
        target_release,
    );
}

/// Without a fetched local canonical Git graph, a published fallback retires
/// `failed_local_build` only when positive identity evidence shows the
/// published `edge` release matches `failed.commit` (otherwise the bookmark
/// survives an unobserved-tip or intermediate fallback).
pub(super) fn should_clear_failed_local_without_graph(
    failed: Option<&FailedLocalBuild>,
    target_release: &str,
) -> bool {
    failed.is_none_or(|failed| {
        parse_build_identity(target_release)
            .ok()
            .is_some_and(|id| match id {
                BuildIdentityVersion::PublishedEdge { sha12, .. } => {
                    failed.commit.as_str().starts_with(sha12.as_str())
                }
                _ => false,
            })
    })
}

fn settle_without_local_fetch(
    epx: &EdgePassContext<'_>,
    state: &mut SelfUpdateState,
    api_base: &str,
    obs: EdgeObservation,
    local_blocked_reason: Option<&str>,
) -> bool {
    let cx = epx.cx;
    let action = settle_published_edge_only(cx, state, epx.active_release, api_base, obs);
    match action {
        PollAction::Install(target) => {
            let clear_failed_local = should_clear_failed_local_without_graph(
                state.failed_local_build.as_ref(),
                &target.expected_release,
            );
            settle_failure_after_poll(state, &PollAction::Install(target.clone()), false);
            apply_verified_published_install(
                cx,
                state,
                epx.destination,
                *target,
                epx.opts.mode,
                epx.target_snapshot,
                clear_failed_local,
            )
        }
        PollAction::UpToDate => {
            if let Some(reason) = local_blocked_reason {
                record_local_obstruction(cx, state, reason, epx.active_release);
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
                record_local_obstruction(cx, state, reason, epx.active_release);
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

pub(super) fn log_local_git_error(context: &'static str, err: &str) {
    tracing::warn!(
        event = "self_update_local_git_error",
        context,
        reason = %redact_error(err),
    );
}

fn compare_or_unresolved(
    repo: &PrivateCanonicalRepo,
    tc: &HostToolchain,
    baseline: &Sha1Commit,
    candidate: &Sha1Commit,
    context: &'static str,
) -> Ancestry {
    match compare_local_commits(
        repo.git_dir(),
        &tc.git,
        &tc.trusted_path,
        baseline,
        candidate,
    ) {
        Ok(ancestry) => ancestry,
        Err(err) => {
            log_local_git_error(context, &err);
            Ancestry::Unresolved
        }
    }
}

fn resolve_active_commit(
    repo: &PrivateCanonicalRepo,
    tc: &HostToolchain,
    active_id: &BuildIdentityVersion,
) -> Option<Sha1Commit> {
    match active_id {
        BuildIdentityVersion::LocalEdge { sha40, .. } => Some(sha40.clone()),
        BuildIdentityVersion::PublishedEdge { sha12, .. } => {
            match resolve_unique_short_commit(repo.git_dir(), &tc.git, &tc.trusted_path, sha12) {
                Ok(found) => found,
                Err(err) => {
                    log_local_git_error("resolve_active_short_commit", &err);
                    None
                }
            }
        }
        BuildIdentityVersion::Stable(ver) => {
            match peel_tag_commit(
                repo.git_dir(),
                &tc.git,
                &tc.trusted_path,
                &format!("v{ver}"),
            ) {
                Ok(found) => found,
                Err(err) => {
                    log_local_git_error("peel_active_stable_tag", &err);
                    None
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_fallback_without_graph_preserves_uncovered_failed_local_bookmark() {
        let failed = FailedLocalBuild {
            commit: Sha1Commit::parse(&"c".repeat(40)).unwrap(),
            cause: LocalFailureCause::Build,
        };
        let intermediate = format!("0.1.0+edge.{}", "b".repeat(12));
        assert!(
            !should_clear_failed_local_without_graph(Some(&failed), &intermediate),
            "intermediate published fallback behind failed tip must preserve failed_local_build when tip/ancestry is unknown"
        );
    }

    #[test]
    fn published_fallback_without_graph_retires_bookmark_when_published_matches_failed_commit() {
        let failed = FailedLocalBuild {
            commit: Sha1Commit::parse(&"c".repeat(40)).unwrap(),
            cause: LocalFailureCause::Build,
        };
        let matching = format!("0.1.0+edge.{}", "c".repeat(12));
        assert!(should_clear_failed_local_without_graph(
            Some(&failed),
            &matching
        ));
    }
}
