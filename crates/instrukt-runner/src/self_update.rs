//! Channel-gated automatic binary self-update, service convergence, local
//! post-install health assessment, breaking-release hold + platform-event
//! handoff, and local-only `SelfUpdateStanding` query
//! (`project/instrukt/spec/feature/runner/self-update`).

pub(crate) mod _admit;
pub(crate) mod _install;
pub(crate) mod _poll;
pub(crate) mod _standing;
pub(crate) mod _state;
#[cfg(test)]
mod _tests;

use std::path::Path;
use std::sync::Arc;

use instrukt_core::config::{Configuration, Env, ReleaseChannel};
use instrukt_core::fsx::LockGuard;
use instrukt_core::home::Home;
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage};
use instrukt_core::subscription::SubscriptionHome;
use jiff::Timestamp;

use crate::events::{EmissionContext, EventHomeOwner, ReleaseHeld};
use crate::state::RunnerState;
use crate::transport::EventScope;

pub use _admit::{
    AdmissionError, EdgeDecision, EdgeManifest, ParsedChecksum, ReleaseAsset, ReleaseRecord,
    SUPPORTED_TARGETS, StableDecision, StableRelease, evaluate_edge, evaluate_stable,
    has_reached_held, host_target_triple, parse_checksum_for_target,
};
pub use _poll::RELEASE_REPOSITORY;
pub use _standing::{Standing, events_status_json};
pub use _state::{
    ConvergenceStage, HeldRelease, MAX_APPLIED_EDGE_IDENTITIES, PendingConvergence,
    STATE_SCHEMA_VERSION, SelfUpdateState, UpdateOutcome, read_state, write_state,
};

/// Verified release target selected by channel admission for installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallTarget {
    pub channel: ReleaseChannel,
    pub expected_release: String,
    pub tag: String,
    pub checksums_url: String,
    pub preloaded_checksums: Option<String>,
    pub archive_url: Option<String>,
    pub archive_name: Option<String>,
    pub expected_sha256: Option<String>,
    pub asset_updated_at: Option<String>,
    pub response_etag: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

/// Action returned by [`poll_channel`] after updating `state` in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollAction {
    /// Poll was not due yet; state unchanged.
    NotDue,
    /// Active release is already current (or 304 Not Modified, or only a
    /// breaking release was held).
    UpToDate,
    /// A newer compatible release is ready for verified binary installation.
    Install(Box<InstallTarget>),
    /// Transient unavailability; retried on the next due poll without marking
    /// a permanent install failure.
    TemporaryUnavailable(String),
    /// Non-transient poll failure recorded in `state`.
    Failed(String),
}

/// Clears a persisted breaking-release hold once the active binary has reached
/// or exceeded `held_release.version`.
pub fn clear_superseded_hold(state: &mut SelfUpdateState, active_release: &str) {
    if let Some(held) = &state.held_release
        && has_reached_held(active_release, &held.version)
    {
        state.held_release = None;
        state.held_event_emitted_for = None;
        state.notified_held_release = None;
    }
}

/// Whether an active local platform standing procedure is published and enabled
/// on this computer to handle `instrukt.installation.release_held`.
pub fn has_active_platform_subscriber(home: &Home, config: &Configuration) -> bool {
    if !config.runner_runtime_configured().unwrap_or(false) {
        return false;
    }
    if config.receives_only(home) {
        return false;
    }
    let Ok(subs) = crate::consumers::subscriptions(home) else {
        return false;
    };
    subs.selected.iter().any(|(entry, patterns)| {
        entry.subscription_home == Some(SubscriptionHome::Platform)
            && patterns
                .iter()
                .any(|pattern| pattern.matches(ReleaseHeld::EVENT_TYPE))
    })
}

/// Context shared across a self-update poll/convergence pass, including
/// optional company connector ports for `runner.notify` delivery and the
/// meter counting its GitHub release calls.
#[derive(Clone, Copy)]
pub struct PassContext<'a> {
    pub home: &'a Home,
    pub config: &'a Configuration,
    pub env: &'a Env,
    pub company: Option<&'a dyn crate::interfaces::CompanyPorts>,
    pub meter: Option<&'a instrukt_outside::CallMeter>,
    pub now: Timestamp,
}

/// Polls GitHub Releases for `channel`, updates `state` with ETag/cadence and
/// any held breaking release (emitting `instrukt.installation.release_held` and
/// unattended `runner.notify` anomaly as required), and returns the next
/// [`PollAction`].
pub fn poll_channel(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    active_release: &str,
    gate: Option<&instrukt_outside::Gate>,
) -> PollAction {
    let PassContext {
        config, now, meter, ..
    } = *cx;
    clear_superseded_hold(state, active_release);
    let channel = match config.release_channel() {
        Ok(channel) => channel,
        Err(error) => {
            let reason = _state::redact_error(&error.to_string());
            record_poll_failure(state, &reason, now);
            return PollAction::Failed(reason);
        }
    };
    let api_url = match config.github_api_url() {
        Ok(url) => url.trim().trim_end_matches('/').to_owned(),
        Err(error) => {
            let reason = _state::redact_error(&error.to_string());
            record_poll_failure(state, &reason, now);
            return PollAction::Failed(reason);
        }
    };

    let action = match _poll::poll_releases(channel, &api_url, state, now, gate, meter) {
        _poll::PollResult::NotDue => PollAction::NotDue,
        _poll::PollResult::NotModified { next_poll_at } => {
            record_poll_scope(state, channel, &api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            PollAction::UpToDate
        }
        _poll::PollResult::TemporaryUnavailable {
            reason,
            next_poll_at,
        } => {
            let redacted = _state::redact_error(&reason);
            record_poll_scope(state, channel, &api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            tracing::warn!(
                event = "self_update_poll_unavailable",
                channel = channel.as_str(),
                reason = %redacted,
                next_poll_at = %next_poll_at,
            );
            PollAction::TemporaryUnavailable(redacted)
        }
        _poll::PollResult::Failed {
            reason,
            next_poll_at,
        } => {
            let redacted = _state::redact_error(&reason);
            record_poll_scope(state, channel, &api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            record_poll_failure(state, &redacted, now);
            PollAction::Failed(redacted)
        }
        _poll::PollResult::Stable {
            releases,
            etag,
            next_poll_at,
        } => {
            record_poll_scope(state, channel, &api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            match evaluate_stable(active_release, &releases) {
                Ok(decision) => {
                    if let Some(breaking) = &decision.breaking {
                        record_breaking_hold(cx, state, active_release, breaking);
                    }
                    if let Some(compatible) = decision.compatible {
                        let Some(sums_asset) =
                            compatible.assets.iter().find(|a| a.name == "SHA256SUMS")
                        else {
                            let reason = format!(
                                "stable release {} has no SHA256SUMS asset",
                                compatible.tag
                            );
                            state.etag = None;
                            record_poll_failure(state, &reason, now);
                            return PollAction::Failed(reason);
                        };
                        // Defer committing the candidate's ETag until atomic
                        // binary installation succeeds so a pre-replacement
                        // failure retries on the next due poll instead of
                        // locking behind `304 Not Modified`.
                        state.etag = None;
                        PollAction::Install(Box::new(InstallTarget {
                            channel: ReleaseChannel::Stable,
                            expected_release: compatible.version.to_string(),
                            tag: compatible.tag,
                            checksums_url: sums_asset.download_url.clone(),
                            preloaded_checksums: None,
                            archive_url: None,
                            archive_name: None,
                            expected_sha256: None,
                            asset_updated_at: sums_asset.updated_at.clone(),
                            response_etag: etag,
                            assets: compatible.assets,
                        }))
                    } else {
                        state.etag = etag;
                        PollAction::UpToDate
                    }
                }
                Err(error) => {
                    state.etag = None;
                    let redacted = _state::redact_error(&error.to_string());
                    record_poll_failure(state, &redacted, now);
                    PollAction::Failed(redacted)
                }
            }
        }
        _poll::PollResult::Edge {
            release,
            checksums,
            checksums_updated_at,
            etag,
            next_poll_at,
        } => {
            record_poll_scope(state, channel, &api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            let target = match host_target_triple() {
                Ok(target) => target,
                Err(error) => {
                    state.etag = None;
                    let redacted = _state::redact_error(&error.to_string());
                    record_poll_failure(state, &redacted, now);
                    return PollAction::Failed(redacted);
                }
            };
            let parsed = match parse_checksum_for_target(&checksums, target) {
                Ok(parsed) => parsed,
                Err(error) => {
                    state.etag = None;
                    let redacted = _state::redact_error(&error.to_string());
                    record_poll_failure(state, &redacted, now);
                    return PollAction::Failed(redacted);
                }
            };
            let manifest = EdgeManifest {
                identity: parsed.identity.clone(),
                archive_name: parsed.archive_name.clone(),
                sha256: parsed.sha256.clone(),
                asset_updated_at: checksums_updated_at.clone(),
            };
            match evaluate_edge(
                active_release,
                &manifest,
                &state.applied_edge_identities,
                state.last_applied_asset_updated_at.as_deref(),
            ) {
                Ok(EdgeDecision::UpToDate) => {
                    state.etag = etag;
                    PollAction::UpToDate
                }
                Ok(EdgeDecision::Update(edge)) => {
                    state.etag = None;
                    let archive_url = release
                        .assets
                        .iter()
                        .find(|a| a.name == edge.archive_name)
                        .map(|a| a.download_url.clone());
                    let checksums_url = release
                        .assets
                        .iter()
                        .find(|a| a.name == "SHA256SUMS")
                        .map(|a| a.download_url.clone())
                        .unwrap_or_default();
                    PollAction::Install(Box::new(InstallTarget {
                        channel: ReleaseChannel::Edge,
                        expected_release: edge.identity,
                        tag: release.tag_name,
                        checksums_url,
                        preloaded_checksums: Some(checksums),
                        archive_url,
                        archive_name: Some(edge.archive_name),
                        expected_sha256: Some(edge.sha256),
                        asset_updated_at: edge.asset_updated_at,
                        response_etag: etag,
                        assets: release.assets,
                    }))
                }
                Err(error) => {
                    state.etag = None;
                    let redacted = _state::redact_error(&error.to_string());
                    record_poll_failure(state, &redacted, now);
                    PollAction::Failed(redacted)
                }
            }
        }
    };
    settle_failure_after_poll(state, &action);
    action
}

/// Ends a recorded failure only when the stage it names proceeds again,
/// leaving `notified_failure_episode` intact (`runner` domain, *A recorded
/// failure stands only while it holds*).
fn settle_failure_after_poll(state: &mut SelfUpdateState, action: &PollAction) {
    if state.last_outcome != Some(UpdateOutcome::Failed) {
        return;
    }
    let clears = match action {
        PollAction::UpToDate => matches!(
            state.failure_stage,
            Some(UpdateFailureStage::Poll | UpdateFailureStage::Install)
        ),
        PollAction::Install(_) => state.failure_stage == Some(UpdateFailureStage::Poll),
        PollAction::NotDue | PollAction::TemporaryUnavailable(_) | PollAction::Failed(_) => false,
    };
    if clears {
        end_recorded_failure(state);
    }
}

fn end_recorded_failure(state: &mut SelfUpdateState) {
    state.last_outcome = Some(UpdateOutcome::Ok);
    state.failure_stage = None;
    state.last_error = None;
}

fn record_poll_scope(state: &mut SelfUpdateState, channel: ReleaseChannel, api_url: &str) {
    if state.etag_channel != Some(channel) || state.etag_api_url.as_deref() != Some(api_url) {
        state.etag = None;
        state.etag_channel = Some(channel);
        state.etag_api_url = Some(api_url.to_owned());
    }
}

fn record_poll_failure(state: &mut SelfUpdateState, redacted: &str, now: Timestamp) {
    state.last_attempt_at = Some(now);
    state.last_outcome = Some(UpdateOutcome::Failed);
    state.failure_stage = Some(UpdateFailureStage::Poll);
    state.last_error = Some(redacted.to_owned());
}

/// Records a held breaking `stable` release, emits
/// `instrukt.installation.release_held` locally once per `(active, held)` pair
/// via `event_log::record` + `transport::announce`, and raises a deduplicated
/// `runner.notify` anomaly whenever no local standing procedure will activate.
pub fn record_breaking_hold(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    active_release: &str,
    breaking: &StableRelease,
) {
    let PassContext {
        home,
        config,
        env,
        company,
        now,
        ..
    } = *cx;
    let held_version = breaking.version.to_string();
    let hold_key = SelfUpdateState::hold_key(active_release, &held_version);
    let detected_at = state
        .held_release
        .as_ref()
        .filter(|existing| existing.version == held_version)
        .map(|existing| existing.detected_at)
        .unwrap_or(now);
    state.held_release = Some(HeldRelease {
        version: held_version.clone(),
        tag: breaking.tag.clone(),
        release_url: breaking.release_url.clone(),
        detected_at,
    });

    if state.held_event_emitted_for.as_deref() != Some(hold_key.as_str()) {
        match emit_release_held(home, active_release, breaking, now) {
            Ok(()) => {
                state.held_event_emitted_for = Some(hold_key.clone());
                tracing::info!(
                    event = "self_update_release_held",
                    active = %active_release,
                    held = %held_version,
                    tag = %breaking.tag,
                );
            }
            Err(error) => {
                tracing::warn!(
                    event = "self_update_release_held_emit_failed",
                    active = %active_release,
                    held = %held_version,
                    %error,
                );
            }
        }
    }

    if !has_active_platform_subscriber(home, config)
        && state.notified_held_release.as_deref() != Some(hold_key.as_str())
    {
        state.notified_held_release = Some(hold_key);
        let reference = format!(
            "self-update:held:{}:inspect-with-instrukt-status-and-upgrade-manually",
            breaking.tag
        );
        crate::anomaly::notify(home, config, env, company, &reference, None, now);
    }
}

fn emit_release_held(
    home: &Home,
    active_release: &str,
    breaking: &StableRelease,
    now: Timestamp,
) -> anyhow::Result<()> {
    let source = instrukt_core::machine::machine_id(home)?.to_string();
    let context = EmissionContext {
        source,
        time: now,
        project_owner: EventHomeOwner::None,
        caller_session: None,
    };
    let fact = ReleaseHeld {
        channel: ReleaseChannel::Stable.as_str().to_owned(),
        active_release: active_release.to_owned(),
        held_release: breaking.version.to_string(),
        held_tag: breaking.tag.clone(),
        repository: RELEASE_REPOSITORY.to_owned(),
        release_url: breaking.release_url.clone(),
    };
    let envelope = fact.envelope(&context)?;
    let runner_state = RunnerState::new(home);
    crate::event_log::record(&runner_state, &envelope, EventScope::Local, now)?;
    crate::transport::announce(home, now);
    Ok(())
}

/// Builds the long-lived `instrukt-outside::Gate` used by `instrukt run`'s
/// background self-update passes.
pub fn make_gate(clock: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Arc<instrukt_outside::Gate> {
    Arc::new(instrukt_outside::Gate::new(
        clock,
        Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    ))
}

/// One-shot self-update pass invoked from `runner::tick` after releasing
/// `state/runner.lock`.
pub fn tick_pass(cx: &PassContext<'_>) {
    // `tick` is one-shot (`from_service = false`), so it never requests a
    // service restart.
    let _restart = execute_pass(cx, None, false);
}

fn persist_state(home: &Home, state: &SelfUpdateState, context: &'static str) -> bool {
    match write_state(home, state) {
        Ok(()) => true,
        Err(error) => {
            tracing::error!(
                event = "self_update_state_write_failed",
                context,
                path = %error.path.display(),
                reason = %error.reason,
            );
            false
        }
    }
}

fn record_state(home: &Home, state: &SelfUpdateState, context: &'static str) {
    let _persisted = persist_state(home, state, context);
}

fn acquire_self_update_lock(home: &Home, context: &'static str) -> Option<LockGuard> {
    let lock_path = home.self_update_lock_file();
    match LockGuard::try_acquire(&lock_path) {
        Ok(Some(guard)) => Some(guard),
        Ok(None) => None,
        Err(error) => {
            tracing::error!(
                event = "self_update_lock_failed",
                context,
                path = %lock_path.display(),
                %error,
            );
            None
        }
    }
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
    let target_binary = match _install::resolve_install_target(home, env) {
        Ok(Some(path)) => path,
        Ok(None) => match std::env::current_exe().and_then(std::fs::canonicalize) {
            Ok(exe) => exe,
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
        let redacted = _state::redact_error(&reason);
        state.last_outcome = Some(UpdateOutcome::Failed);
        state.failure_stage = Some(UpdateFailureStage::Converge);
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
                let redacted = _state::redact_error(&reason);
                state.last_outcome = Some(UpdateOutcome::Failed);
                state.failure_stage = Some(UpdateFailureStage::Assessment);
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

/// Runs one serialized self-update poll, verified installation, convergence,
/// and assessment pass under `state/self-update.lock`. Returns `true` when
/// running inside `instrukt run --service` and the service should exit cleanly
/// so the service manager restarts onto the newly installed binary.
pub fn execute_pass(
    cx: &PassContext<'_>,
    gate: Option<&instrukt_outside::Gate>,
    from_service: bool,
) -> bool {
    let target_binary = match _install::resolve_install_target(cx.home, cx.env) {
        Ok(Some(path)) => path,
        Ok(None) => return false,
        Err(reason) => {
            tracing::warn!(event = "self_update_target_refused", reason = %reason);
            return false;
        }
    };
    execute_pass_on_target(cx, gate, from_service, &target_binary)
}

fn execute_pass_on_target(
    cx: &PassContext<'_>,
    gate: Option<&instrukt_outside::Gate>,
    from_service: bool,
    target_binary: &Path,
) -> bool {
    let PassContext {
        home,
        config,
        now,
        meter,
        ..
    } = *cx;
    let Some(_lock) = acquire_self_update_lock(home, "execute_pass") else {
        return false;
    };
    let mut state = match read_state(home) {
        Ok(Some(state)) => state,
        Ok(None) => SelfUpdateState::default(),
        Err(error) => {
            tracing::warn!(event = "self_update_state_unreadable", %error);
            return false;
        }
    };
    if state.pending_convergence.is_some() {
        return false;
    }

    let initial_state = state.clone();
    let active_release = instrukt_core::BUILD_VERSION;
    if state.next_poll_at.is_none_or(|due| now >= due)
        && state.last_outcome == Some(UpdateOutcome::Failed)
        && matches!(
            state.failure_stage,
            Some(UpdateFailureStage::Converge | UpdateFailureStage::Assessment)
        )
        && _install::assess_installed_binary(target_binary, home, active_release).is_ok()
    {
        end_recorded_failure(&mut state);
        state.assessment = Some(UpdateAssessment::Healthy);
        state.assessed_release = Some(active_release.to_owned());
        state.last_assessed_at = Some(now);
        tracing::info!(
            event = "self_update_reassessment_healthy",
            active = %active_release,
        );
    }
    let action = poll_channel(cx, &mut state, active_release, gate);
    match action {
        PollAction::NotDue => {
            if state != initial_state {
                record_state(home, &state, "not_due");
            }
            false
        }
        PollAction::UpToDate | PollAction::TemporaryUnavailable(_) => {
            record_state(home, &state, "poll_settled");
            false
        }
        PollAction::Failed(_) => {
            notify_failure(cx, &mut state, UpdateFailureStage::Poll, active_release);
            record_state(home, &state, "poll_failed");
            false
        }
        PollAction::Install(target) => {
            let api_url = config
                .github_api_url()
                .map(|url| url.trim().trim_end_matches('/').to_owned())
                .unwrap_or_default();
            state.last_attempt_at = Some(now);
            if !persist_state(home, &state, "pre_install") {
                return false;
            }

            if let Err(reason) =
                _install::download_and_install_binary(home, &api_url, target_binary, &target, meter)
            {
                let redacted = _state::redact_error(&reason);
                state.last_outcome = Some(UpdateOutcome::Failed);
                state.failure_stage = Some(UpdateFailureStage::Install);
                state.last_error = Some(redacted.clone());
                notify_failure(
                    cx,
                    &mut state,
                    UpdateFailureStage::Install,
                    &target.expected_release,
                );
                record_state(home, &state, "install_failed");
                tracing::warn!(
                    event = "self_update_install_failed",
                    target = %target.expected_release,
                    reason = %redacted,
                );
                return false;
            }

            state.etag = target.response_etag;
            if target.channel == ReleaseChannel::Edge {
                state.record_applied_edge(
                    target.expected_release.clone(),
                    target.asset_updated_at.clone(),
                );
            }
            state.pending_convergence = Some(PendingConvergence {
                target_release: target.expected_release.clone(),
                installed_at: now,
                stage: ConvergenceStage::Converge,
            });
            state.assessment = Some(UpdateAssessment::Pending);
            let pending_persisted = persist_state(home, &state, "pending_converge");

            if from_service {
                match _install::invoke_install(target_binary, home, true) {
                    Ok(()) => {
                        state.pending_convergence = Some(PendingConvergence {
                            target_release: target.expected_release.clone(),
                            installed_at: now,
                            stage: ConvergenceStage::Assess,
                        });
                        state.assessment = Some(UpdateAssessment::Pending);
                        if persist_state(home, &state, "pending_assess") {
                            tracing::info!(
                                event = "self_update_restart_requested",
                                target = %target.expected_release,
                            );
                            return true;
                        }
                        tracing::error!(
                            event = "self_update_restart_withheld",
                            target = %target.expected_release,
                            reason = "failed to persist pending_convergence checkpoint",
                        );
                        return false;
                    }
                    Err(reason) => {
                        let redacted = _state::redact_error(&reason);
                        state.last_outcome = Some(UpdateOutcome::Failed);
                        state.failure_stage = Some(UpdateFailureStage::Converge);
                        state.assessment = Some(UpdateAssessment::Unhealthy);
                        state.last_error = Some(redacted.clone());
                        state.pending_convergence = None;
                        notify_failure(
                            cx,
                            &mut state,
                            UpdateFailureStage::Converge,
                            &target.expected_release,
                        );
                        let persisted = persist_state(home, &state, "converge_failed");
                        tracing::error!(
                            event = "self_update_converge_failed",
                            target = %target.expected_release,
                            reason = %redacted,
                        );
                        return persisted;
                    }
                }
            }

            let before_inventory = crate::installation::_rotation::capture_baseline(home);
            if let Err(reason) = _install::invoke_install(target_binary, home, false) {
                let redacted = _state::redact_error(&reason);
                state.last_outcome = Some(UpdateOutcome::Failed);
                state.failure_stage = Some(UpdateFailureStage::Converge);
                state.assessment = Some(UpdateAssessment::Unhealthy);
                state.last_error = Some(redacted.clone());
                state.pending_convergence = None;
                notify_failure(
                    cx,
                    &mut state,
                    UpdateFailureStage::Converge,
                    &target.expected_release,
                );
                record_state(home, &state, "converge_failed");
                tracing::error!(
                    event = "self_update_converge_failed",
                    target = %target.expected_release,
                    reason = %redacted,
                );
                return false;
            }

            let rotation_plan =
                crate::installation::_rotation::identify_inline_successor(home, before_inventory);
            let assessed_healthy = match _install::assess_installed_binary(
                target_binary,
                home,
                &target.expected_release,
            ) {
                Ok(()) => {
                    state.last_outcome = Some(UpdateOutcome::Ok);
                    state.assessment = Some(UpdateAssessment::Healthy);
                    state.assessed_release = Some(target.expected_release.clone());
                    state.last_assessed_at = Some(now);
                    state.last_success_at = Some(now);
                    state.failure_stage = None;
                    state.last_error = None;
                    state.notified_failure_episode = None;
                    state.pending_convergence = None;
                    clear_superseded_hold(&mut state, &target.expected_release);
                    tracing::info!(
                        event = "self_update_applied",
                        target = %target.expected_release,
                    );
                    true
                }
                Err(reason) => {
                    let redacted = _state::redact_error(&reason);
                    state.last_outcome = Some(UpdateOutcome::Failed);
                    state.failure_stage = Some(UpdateFailureStage::Assessment);
                    state.assessment = Some(UpdateAssessment::Unhealthy);
                    state.assessed_release = Some(target.expected_release.clone());
                    state.last_assessed_at = Some(now);
                    state.last_error = Some(redacted.clone());
                    state.pending_convergence = None;
                    notify_failure(
                        cx,
                        &mut state,
                        UpdateFailureStage::Assessment,
                        &target.expected_release,
                    );
                    tracing::error!(
                        event = "self_update_assessment_failed",
                        target = %target.expected_release,
                        reason = %redacted,
                    );
                    false
                }
            };
            let persisted = persist_state(home, &state, "install_settled");
            if pending_persisted
                && assessed_healthy
                && persisted
                && let Some(plan) = rotation_plan
                && settled_healthy_for(home, &target.expected_release)
            {
                crate::installation::_rotation::retire_after_self_update(home, plan);
            }
            false
        }
    }
}

fn settled_healthy_for(home: &Home, expected_release: &str) -> bool {
    matches!(
        read_state(home),
        Ok(Some(state))
            if state.pending_convergence.is_none()
                && state.last_outcome == Some(UpdateOutcome::Ok)
                && state.assessment == Some(UpdateAssessment::Healthy)
                && state.assessed_release.as_deref() == Some(expected_release)
    )
}

fn notify_failure(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    stage: UpdateFailureStage,
    target_release: &str,
) {
    let episode = format!("{}:{target_release}", stage.as_str());
    if state.notified_failure_episode.as_deref() == Some(episode.as_str()) {
        return;
    }
    state.notified_failure_episode = Some(episode);
    let reference = format!("self-update:failed:{}:{target_release}", stage.as_str());
    crate::anomaly::notify(
        cx.home, cx.config, cx.env, cx.company, &reference, None, cx.now,
    );
}
