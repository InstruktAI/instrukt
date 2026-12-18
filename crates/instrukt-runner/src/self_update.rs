//! Channel-gated automatic binary self-update, service convergence, local
//! post-install health assessment, breaking-release hold + platform-event
//! handoff, and local-only `SelfUpdateStanding` query
//! (`project/instrukt/spec/feature/runner/self-update`).

pub(crate) mod _admit;
pub(crate) mod _ancestry;
pub(crate) mod _build;
pub(crate) mod _checkout;
pub(crate) mod _host;
pub(crate) mod _install;
mod _local_pass;
pub(crate) mod _poll;
pub(crate) mod _standing;
pub(crate) mod _state;
#[cfg(test)]
mod _tests;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use instrukt_core::config::{Admitted, Configuration, Env, ReleaseChannel};
use instrukt_core::fsx::LockGuard;
use instrukt_core::home::Home;
use instrukt_core::interfaces::{UpdateAssessment, UpdateFailureStage};
use instrukt_core::subscription::SubscriptionHome;
use jiff::Timestamp;

use crate::events::{EmissionContext, EventHomeOwner, ReleaseHeld};
use crate::state::RunnerState;
use crate::transport::EventScope;

pub use _admit::{
    AdmissionError, Ancestry, BuildIdentityVersion, EdgeAdmissionInput, EdgeDecision, EdgeManifest,
    EdgeSourceDecision, ParsedChecksum, ReleaseAsset, ReleaseRecord, SUPPORTED_TARGETS,
    StableDecision, StableRelease, decide_edge_update, evaluate_edge, evaluate_stable,
    has_reached_held, host_target_triple, parse_build_identity, parse_checksum_for_target,
};
pub use _poll::RELEASE_REPOSITORY;
pub use _standing::{Standing, events_status_json};
pub use _state::{
    ConvergenceStage, FailedLocalBuild, HeldRelease, LocalFailureCause,
    MAX_APPLIED_EDGE_IDENTITIES, PendingConvergence, STATE_SCHEMA_VERSION, SelfUpdateState,
    UpdateOutcome, read_state, write_state,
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

/// Parsed published `edge` release metadata and target manifest retained
/// between observation and combined settlement.
#[derive(Debug, Clone)]
pub(crate) struct ObservedEdgeRelease {
    pub manifest: EdgeManifest,
    pub release: ReleaseRecord,
    pub checksums: String,
    pub etag: Option<String>,
}

impl ObservedEdgeRelease {
    pub(crate) fn into_install_target(self, edge: EdgeManifest) -> InstallTarget {
        let archive_url = self
            .release
            .assets
            .iter()
            .find(|a| a.name == edge.archive_name)
            .map(|a| a.download_url.clone());
        let checksums_url = self
            .release
            .assets
            .iter()
            .find(|a| a.name == "SHA256SUMS")
            .map(|a| a.download_url.clone())
            .unwrap_or_default();
        InstallTarget {
            channel: ReleaseChannel::Edge,
            expected_release: edge.identity,
            tag: self.release.tag_name,
            checksums_url,
            preloaded_checksums: Some(self.checksums),
            archive_url,
            archive_name: Some(edge.archive_name),
            expected_sha256: Some(edge.sha256),
            asset_updated_at: edge.asset_updated_at,
            response_etag: self.etag,
            assets: self.release.assets,
        }
    }
}

/// Result of observing the published `edge` release without committing the
/// ETag validator or settling prior failures yet.
#[derive(Debug, Clone)]
pub(crate) enum EdgeObservation {
    NotDue,
    NotModified,
    Observed(Box<ObservedEdgeRelease>),
    TemporaryUnavailable(String),
    Failed(String),
}

/// Observes the published `edge` release without settling `state.etag` or
/// clearing prior failures, so callers can combine it with local canonical
/// `main` evidence before committing a single decision.
pub(crate) fn observe_edge_release(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    api_url: &str,
    gate: Option<&instrukt_outside::Gate>,
    allow_etag: bool,
) -> EdgeObservation {
    let PassContext { now, meter, .. } = *cx;
    match _poll::poll_releases_with_etag_mode(
        ReleaseChannel::Edge,
        api_url,
        state,
        now,
        gate,
        meter,
        allow_etag,
    ) {
        _poll::PollResult::NotDue => EdgeObservation::NotDue,
        _poll::PollResult::NotModified { next_poll_at } => {
            record_poll_scope(state, ReleaseChannel::Edge, api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            EdgeObservation::NotModified
        }
        _poll::PollResult::TemporaryUnavailable {
            reason,
            next_poll_at,
        } => {
            let redacted = _state::redact_error(&reason);
            record_poll_scope(state, ReleaseChannel::Edge, api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            tracing::warn!(
                event = "self_update_poll_unavailable",
                channel = ReleaseChannel::Edge.as_str(),
                reason = %redacted,
                next_poll_at = %next_poll_at,
            );
            EdgeObservation::TemporaryUnavailable(redacted)
        }
        _poll::PollResult::Failed {
            reason,
            next_poll_at,
        } => {
            let redacted = _state::redact_error(&reason);
            record_poll_scope(state, ReleaseChannel::Edge, api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            record_poll_failure(state, &redacted, now);
            EdgeObservation::Failed(redacted)
        }
        _poll::PollResult::Edge {
            release,
            checksums,
            checksums_updated_at,
            etag,
            next_poll_at,
        } => {
            record_poll_scope(state, ReleaseChannel::Edge, api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            let target = match host_target_triple() {
                Ok(target) => target,
                Err(error) => {
                    state.etag = None;
                    let redacted = _state::redact_error(&error.to_string());
                    record_poll_failure(state, &redacted, now);
                    return EdgeObservation::Failed(redacted);
                }
            };
            let parsed = match parse_checksum_for_target(&checksums, target) {
                Ok(parsed) => parsed,
                Err(error) => {
                    state.etag = None;
                    let redacted = _state::redact_error(&error.to_string());
                    record_poll_failure(state, &redacted, now);
                    return EdgeObservation::Failed(redacted);
                }
            };
            let manifest = EdgeManifest {
                identity: parsed.identity,
                archive_name: parsed.archive_name,
                sha256: parsed.sha256,
                asset_updated_at: checksums_updated_at,
            };
            EdgeObservation::Observed(Box::new(ObservedEdgeRelease {
                manifest,
                release,
                checksums,
                etag,
            }))
        }
        _poll::PollResult::Stable { .. } => {
            state.etag = None;
            let reason = "unexpected stable response while polling edge channel".to_owned();
            record_poll_failure(state, &reason, now);
            EdgeObservation::Failed(reason)
        }
    }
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
    if channel != ReleaseChannel::Edge {
        // Switching away from edge drops local-edge applicability.
        state.failed_local_build = None;
    }
    let api_url = match config.github_api_url() {
        Ok(url) => url.trim().trim_end_matches('/').to_owned(),
        Err(error) => {
            let reason = _state::redact_error(&error.to_string());
            record_poll_failure(state, &reason, now);
            return PollAction::Failed(reason);
        }
    };

    if channel == ReleaseChannel::Edge {
        let obs = observe_edge_release(cx, state, &api_url, gate, true);
        let action = settle_published_edge_only(cx, state, active_release, &api_url, obs);
        let local_obstruction_holds = state.failed_local_build.is_some();
        settle_failure_after_poll(state, &action, local_obstruction_holds);
        return action;
    }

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
        _poll::PollResult::Edge { .. } => {
            state.etag = None;
            let reason = "unexpected edge response while polling stable channel".to_owned();
            record_poll_failure(state, &reason, now);
            PollAction::Failed(reason)
        }
    };
    settle_failure_after_poll(state, &action, false);
    action
}

fn settle_published_edge_only(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    active_release: &str,
    api_url: &str,
    obs: EdgeObservation,
) -> PollAction {
    let observed = match obs {
        EdgeObservation::NotDue => return PollAction::NotDue,
        EdgeObservation::NotModified => return PollAction::UpToDate,
        EdgeObservation::TemporaryUnavailable(reason) => {
            return PollAction::TemporaryUnavailable(reason);
        }
        EdgeObservation::Failed(reason) => return PollAction::Failed(reason),
        EdgeObservation::Observed(observed) => *observed,
    };

    let active_id = match parse_build_identity(active_release) {
        Ok(id) => id,
        Err(error) => {
            state.etag = None;
            let redacted = _state::redact_error(&error.to_string());
            record_poll_failure(state, &redacted, cx.now);
            return PollAction::Failed(redacted);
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

    let pub_id = match parse_build_identity(&observed.manifest.identity) {
        Ok(id) => id,
        Err(error) => {
            state.etag = None;
            let redacted = _state::redact_error(&error.to_string());
            record_poll_failure(state, &redacted, cx.now);
            return PollAction::Failed(redacted);
        }
    };

    let (published_on_main, published_vs_active) = match (&active_id, &pub_id) {
        (
            BuildIdentityVersion::LocalEdge {
                core: active_core,
                sha40: active_sha40,
            },
            BuildIdentityVersion::PublishedEdge {
                core: pub_core,
                sha12: pub_sha12,
            },
        ) if pub_core >= active_core => {
            match _ancestry::prove_published_against_local_remote(
                api_url,
                active_sha40,
                pub_sha12,
                cx.now,
                cx.meter,
            ) {
                Ok(proof) => {
                    state.next_poll_at = Some(
                        state
                            .next_poll_at
                            .map_or(proof.next_poll_at, |cur| cur.max(proof.next_poll_at)),
                    );
                    (
                        Some(proof.published_on_main),
                        Some(proof.published_vs_active),
                    )
                }
                Err(_ancestry::RemoteAncestryError::TemporaryUnavailable {
                    reason,
                    next_poll_at,
                }) => {
                    state.etag = None;
                    state.next_poll_at = Some(
                        state
                            .next_poll_at
                            .map_or(next_poll_at, |cur| cur.max(next_poll_at)),
                    );
                    let redacted = _state::redact_error(&reason);
                    tracing::warn!(
                        event = "self_update_ancestry_unavailable",
                        reason = %redacted,
                        next_poll_at = %next_poll_at,
                    );
                    return PollAction::TemporaryUnavailable(redacted);
                }
                Err(_ancestry::RemoteAncestryError::Defect {
                    reason,
                    next_poll_at,
                }) => {
                    state.etag = None;
                    state.next_poll_at = Some(
                        state
                            .next_poll_at
                            .map_or(next_poll_at, |cur| cur.max(next_poll_at)),
                    );
                    let redacted = _state::redact_error(&reason);
                    record_poll_failure(state, &redacted, cx.now);
                    return PollAction::Failed(redacted);
                }
            }
        }
        _ => (None, None),
    };

    let input = EdgeAdmissionInput {
        active_raw: active_release,
        active: &active_id,
        published: Some(&observed.manifest),
        published_on_main,
        published_vs_active,
        observed_tip: None,
        tip_vs_active: None,
        tip_vs_published: None,
        local_blocked: false,
        failed_local: state.failed_local_build.as_ref(),
        available_disk_bytes: None,
        applied_history: &state.applied_edge_identities,
        last_applied_asset_updated_at: state.last_applied_asset_updated_at.as_deref(),
    };
    match decide_edge_update(&input) {
        Ok(EdgeSourceDecision::UpToDate { withhold_etag }) => {
            state.etag = if withhold_etag { None } else { observed.etag };
            PollAction::UpToDate
        }
        Ok(EdgeSourceDecision::InstallPublished(edge)) => {
            state.etag = None;
            PollAction::Install(Box::new(observed.into_install_target(edge)))
        }
        Ok(EdgeSourceDecision::BuildLocal { .. }) => {
            state.etag = None;
            PollAction::UpToDate
        }
        Err(error) => {
            state.etag = None;
            let redacted = _state::redact_error(&error.to_string());
            record_poll_failure(state, &redacted, cx.now);
            PollAction::Failed(redacted)
        }
    }
}

/// Ends a recorded failure only when the stage it names proceeds again,
/// leaving `notified_failure_episode` intact (`runner` domain, *A recorded
/// failure stands only while it holds*). When a local-build obstruction still
/// holds on `edge`, an unchanged published `UpToDate` must not clear the
/// recorded `Install` failure.
fn settle_failure_after_poll(
    state: &mut SelfUpdateState,
    action: &PollAction,
    local_obstruction_holds: bool,
) {
    if state.last_outcome != Some(UpdateOutcome::Failed) {
        return;
    }
    let clears = match action {
        PollAction::UpToDate => match state.failure_stage {
            Some(UpdateFailureStage::Poll) => true,
            Some(UpdateFailureStage::Install) => !local_obstruction_holds,
            _ => false,
        },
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

/// Minute wake window used to bound maintenance worker startup wait.
const MINUTE_WAKE_WINDOW: Duration = Duration::from_secs(60);

/// Time reserved for ordinary tick teardown after launching maintenance.
const WAKE_TEARDOWN_RESERVE: Duration = Duration::from_secs(5);

/// Maximum monotonic time a tick may wait for maintenance worker startup.
const MAX_LAUNCH_WAIT: Duration = Duration::from_secs(5);

pub(crate) fn maintenance_launch_budget(tick_started: Instant) -> Duration {
    MINUTE_WAKE_WINDOW
        .saturating_sub(WAKE_TEARDOWN_RESERVE)
        .saturating_sub(tick_started.elapsed())
        .min(MAX_LAUNCH_WAIT)
}

/// One-shot self-update pass invoked directly when no launcher or project
/// inventory is supplied.
pub fn tick_pass(cx: &PassContext<'_>) {
    let _restart = execute_pass(cx, None, false);
}

/// Single post-lock wake routing entry for `instrukt tick`:
/// - `stable` and hosts with no possible registered checkout stay inline on
///   published-only execution,
/// - `edge` hosts with registered projects hand the whole due pass to one
///   finite maintenance worker within the bounded startup budget,
/// - definite launch refusal falls back to published-only execution under
///   `self-update.lock` while preserving the preflight obstruction on no-change,
/// - uncertain launch submission reports the uncertainty without a second
///   launch, fallback race, or state write.
pub(crate) fn tick_route_pass(
    cx: &PassContext<'_>,
    admitted: &Admitted,
    tick_started: Instant,
    launcher: Option<&dyn Fn(Duration) -> crate::runner::LaunchOutcome>,
) {
    let destination = match _install::resolve_install_destination(cx.home, cx.env) {
        Ok(Some(dest)) => dest,
        Ok(None) => return,
        Err(reason) => {
            tracing::warn!(event = "self_update_target_refused", reason = %reason);
            return;
        }
    };

    let edge_with_projects = cx.config.release_channel().ok() == Some(ReleaseChannel::Edge)
        && _checkout::may_have_adopted_checkout(admitted);
    if !edge_with_projects {
        let _restart =
            execute_pass_on_destination(cx, None, None, false, false, &destination, &|| cx.now);
        return;
    }

    // Local-only nonblocking busy and due check to avoid launching a worker
    // when an active pass already holds the lock or nothing is due yet.
    // Performs zero network I/O, Git I/O, or state writes.
    let Some(peek_lock) = acquire_self_update_lock(cx.home, "tick_route_peek") else {
        return;
    };
    drop(peek_lock);
    if let Ok(Some(state)) = read_state(cx.home) {
        if state.pending_convergence.is_some() {
            return;
        }
        if let Ok(api_url) = cx.config.github_api_url() {
            let api_base = api_url.trim().trim_end_matches('/');
            if !_poll::poll_is_due(&state, ReleaseChannel::Edge, api_base, cx.now) {
                return;
            }
        }
    }

    let budget = maintenance_launch_budget(tick_started);
    let outcome = if budget.is_zero() {
        crate::runner::LaunchOutcome::Refused("no startup budget remaining in minute wake".into())
    } else if let Some(launch) = launcher {
        launch(budget)
    } else {
        crate::runner::LaunchOutcome::Refused("maintenance launcher unavailable".into())
    };

    match outcome {
        crate::runner::LaunchOutcome::Started(worker) => {
            tracing::info!(event = "self_update_maintenance_launched", ?worker);
        }
        crate::runner::LaunchOutcome::Uncertain(reason) => {
            let redacted = _state::redact_error(&reason);
            tracing::warn!(
                event = "self_update_maintenance_launch_uncertain",
                reason = %redacted,
            );
        }
        crate::runner::LaunchOutcome::Refused(reason) => {
            let redacted = _state::redact_error(&reason);
            tracing::warn!(
                event = "self_update_maintenance_launch_refused",
                reason = %redacted,
            );
            execute_published_fallback_after_launch_refusal(cx, &destination, &redacted);
        }
    }
}

/// Executes one finite self-update maintenance pass (`instrukt tick --self-update`)
/// without acquiring `state/runner.lock`, yielding to any live `instrukt run` or
/// `instrukt run --service` holder at entry and before replacement.
pub(crate) fn maintenance_pass(
    home: &Home,
    admitted: &Admitted,
    env: &Env,
    company: Option<&dyn crate::interfaces::CompanyPorts>,
    meter: Option<&instrukt_outside::CallMeter>,
    clock: &(dyn Fn() -> Timestamp + Sync),
) {
    let destination = match _install::resolve_install_destination(home, env) {
        Ok(Some(dest)) => dest,
        Ok(None) => return,
        Err(reason) => {
            tracing::warn!(event = "self_update_target_refused", reason = %reason);
            return;
        }
    };
    let cx = PassContext {
        home,
        config: admitted.global(),
        env,
        company,
        meter,
        now: clock(),
    };
    let _restart =
        execute_pass_on_destination(&cx, Some(admitted), None, false, true, &destination, clock);
}

/// Executes one off-loop self-update pass from `instrukt run` / `instrukt run --service`
/// with full home admission (`admitted`) and current clock. Never vetoed by the
/// live-holder takeover guard that applies only to maintenance workers.
pub(crate) fn execute_deferred_pass(
    cx: &PassContext<'_>,
    admitted: &Admitted,
    gate: Option<&instrukt_outside::Gate>,
    from_service: bool,
    clock: &(dyn Fn() -> Timestamp + Sync),
) -> bool {
    let destination = match _install::resolve_install_destination(cx.home, cx.env) {
        Ok(Some(dest)) => dest,
        Ok(None) => return false,
        Err(reason) => {
            tracing::warn!(event = "self_update_target_refused", reason = %reason);
            return false;
        }
    };
    execute_pass_on_destination(
        cx,
        Some(admitted),
        gate,
        from_service,
        false,
        &destination,
        clock,
    )
}

/// On definite launch refusal, rechecks nonblocking exclusion and due state and
/// runs the published-only pass while surfacing the launch refusal as an install
/// preflight obstruction whenever no healthy published replacement succeeds.
fn execute_published_fallback_after_launch_refusal(
    cx: &PassContext<'_>,
    destination: &_install::InstallDestination,
    launch_reason: &str,
) {
    let PassContext { home, now, .. } = *cx;
    let Some(_lock) = acquire_self_update_lock(home, "launch_refusal_fallback") else {
        return;
    };
    let mut state = match read_state(home) {
        Ok(Some(state)) => state,
        Ok(None) => SelfUpdateState::default(),
        Err(error) => {
            tracing::warn!(event = "self_update_state_unreadable", %error);
            return;
        }
    };
    if state.pending_convergence.is_some() {
        return;
    }
    let channel = cx.config.release_channel().unwrap_or(ReleaseChannel::Edge);
    let api_base = cx
        .config
        .github_api_url()
        .map(|url| url.trim().trim_end_matches('/').to_owned())
        .unwrap_or_default();
    if !_poll::poll_is_due(&state, channel, &api_base, now) {
        return;
    }
    let active_release = match destination.active_release_for_admission(channel) {
        Ok(active) => active,
        Err(reason) => {
            let redacted = _state::redact_error(&reason);
            record_install_failure(cx, &mut state, &redacted, instrukt_core::BUILD_VERSION);
            record_state(home, &state, "active_release_unreadable");
            return;
        }
    };
    let preflight_msg = _state::redact_error(&format!(
        "local self-update worker launch refused: {launch_reason}"
    ));
    let action = poll_channel(cx, &mut state, &active_release, None);
    match action {
        PollAction::NotDue => {}
        PollAction::UpToDate | PollAction::TemporaryUnavailable(_) => {
            // Preserve the launch refusal through a no-change answer.
            record_install_failure(cx, &mut state, &preflight_msg, &active_release);
            record_state(home, &state, "launch_refusal_preserved");
        }
        PollAction::Failed(_) => {
            notify_failure(cx, &mut state, UpdateFailureStage::Poll, &active_release);
            record_state(home, &state, "poll_failed");
        }
        PollAction::Install(target) => {
            let _restart = apply_published_target(
                cx,
                &mut state,
                destination,
                *target,
                &PublishedSwapOptions {
                    from_service: false,
                    worker_mode: false,
                    initial_snapshot: None,
                    clear_failed_local: false,
                },
            );
        }
    }
}

fn record_install_failure(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    redacted: &str,
    target_release: &str,
) {
    state.last_attempt_at = Some(cx.now);
    state.last_outcome = Some(UpdateOutcome::Failed);
    state.failure_stage = Some(UpdateFailureStage::Install);
    state.last_error = Some(redacted.to_owned());
    notify_failure(cx, state, UpdateFailureStage::Install, target_release);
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
        }
    }
    record_state(home, &state, "post_restart_assessment");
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
    let destination = match _install::resolve_install_destination(cx.home, cx.env) {
        Ok(Some(dest)) => dest,
        Ok(None) => return false,
        Err(reason) => {
            tracing::warn!(event = "self_update_target_refused", reason = %reason);
            return false;
        }
    };
    execute_pass_on_destination(cx, None, gate, from_service, false, &destination, &|| {
        cx.now
    })
}

struct PassOptions<'a> {
    admitted: Option<&'a Admitted>,
    gate: Option<&'a instrukt_outside::Gate>,
    from_service: bool,
    worker_mode: bool,
    revalidate_env: bool,
    clock: &'a (dyn Fn() -> Timestamp + Sync),
}

#[cfg(test)]
fn execute_pass_on_target(
    cx: &PassContext<'_>,
    gate: Option<&instrukt_outside::Gate>,
    from_service: bool,
    target_binary: &Path,
) -> bool {
    let destination = _install::InstallDestination::Isolated {
        path: target_binary.to_path_buf(),
    };
    execute_pass_on_destination_with(
        cx,
        &destination,
        &PassOptions {
            admitted: None,
            gate,
            from_service,
            worker_mode: false,
            revalidate_env: false,
            clock: &|| cx.now,
        },
    )
}

fn execute_pass_on_destination(
    cx: &PassContext<'_>,
    admitted: Option<&Admitted>,
    gate: Option<&instrukt_outside::Gate>,
    from_service: bool,
    worker_mode: bool,
    destination: &_install::InstallDestination,
    clock: &(dyn Fn() -> Timestamp + Sync),
) -> bool {
    execute_pass_on_destination_with(
        cx,
        destination,
        &PassOptions {
            admitted,
            gate,
            from_service,
            worker_mode,
            revalidate_env: true,
            clock,
        },
    )
}

fn execute_pass_on_destination_with(
    cx: &PassContext<'_>,
    destination: &_install::InstallDestination,
    opts: &PassOptions<'_>,
) -> bool {
    let PassOptions {
        admitted,
        gate,
        from_service,
        worker_mode,
        revalidate_env,
        clock: _clock,
    } = *opts;
    let PassContext {
        home,
        config,
        env,
        now,
        ..
    } = *cx;
    let Some(_lock) = acquire_self_update_lock(home, "execute_pass") else {
        return false;
    };
    _build::reap_abandoned_staging(home, env);
    // A finite maintenance worker yields to any live `instrukt run` or
    // `instrukt run --service` holder; a simultaneous `tick` is not a takeover.
    if worker_mode && crate::runner::live_run_or_service_active(home) {
        tracing::info!(event = "self_update_worker_yielded_to_run", stage = "entry");
        return false;
    }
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
    let target_binary = destination.path();
    let channel = match config.release_channel() {
        Ok(channel) => channel,
        Err(error) => {
            let reason = _state::redact_error(&error.to_string());
            record_poll_failure(&mut state, &reason, now);
            notify_failure(
                cx,
                &mut state,
                UpdateFailureStage::Poll,
                instrukt_core::BUILD_VERSION,
            );
            record_state(home, &state, "poll_failed");
            return false;
        }
    };
    let active_release = match destination.active_release_for_admission(channel) {
        Ok(active) => active,
        Err(reason) => {
            let redacted = _state::redact_error(&reason);
            record_install_failure(cx, &mut state, &redacted, instrukt_core::BUILD_VERSION);
            record_state(home, &state, "active_release_unreadable");
            return false;
        }
    };
    let target_snapshot = _install::TargetSnapshot::capture(target_binary).ok();

    if state.next_poll_at.is_none_or(|due| now >= due)
        && state.last_outcome == Some(UpdateOutcome::Failed)
        && matches!(
            state.failure_stage,
            Some(UpdateFailureStage::Converge | UpdateFailureStage::Assessment)
        )
        && _install::assess_installed_binary(target_binary, home, &active_release).is_ok()
    {
        end_recorded_failure(&mut state);
        state.assessment = Some(UpdateAssessment::Healthy);
        state.assessed_release = Some(active_release.clone());
        state.last_assessed_at = Some(now);
        tracing::info!(
            event = "self_update_reassessment_healthy",
            active = %active_release,
        );
    }

    if channel == ReleaseChannel::Edge
        && let Some(admitted) = admitted
    {
        let epx = _local_pass::EdgePassContext {
            cx,
            initial_state: &initial_state,
            destination,
            admitted,
            opts,
            active_release: &active_release,
            target_snapshot: target_snapshot.as_ref(),
        };
        return _local_pass::execute_combined_edge_pass(&epx, &mut state);
    }

    let action = poll_channel(cx, &mut state, &active_release, gate);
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
            notify_failure(cx, &mut state, UpdateFailureStage::Poll, &active_release);
            record_state(home, &state, "poll_failed");
            false
        }
        PollAction::Install(target) => {
            if worker_mode && crate::runner::live_run_or_service_active(home) {
                tracing::info!(
                    event = "self_update_worker_yielded_to_run",
                    stage = "pre_swap"
                );
                return false;
            }
            if revalidate_env && let Err(reason) = destination.revalidate(home, env) {
                let redacted = _state::redact_error(&reason);
                record_install_failure(cx, &mut state, &redacted, &target.expected_release);
                record_state(home, &state, "target_revalidation_failed");
                return false;
            }
            apply_published_target(
                cx,
                &mut state,
                destination,
                *target,
                &PublishedSwapOptions {
                    from_service,
                    worker_mode,
                    initial_snapshot: target_snapshot.as_ref(),
                    clear_failed_local: true,
                },
            )
        }
    }
}

pub(crate) struct PublishedSwapOptions<'a> {
    pub from_service: bool,
    pub worker_mode: bool,
    pub initial_snapshot: Option<&'a _install::TargetSnapshot>,
    pub clear_failed_local: bool,
}

fn apply_published_target(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    destination: &_install::InstallDestination,
    target: InstallTarget,
    swap: &PublishedSwapOptions<'_>,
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

    if let Some(expected_snap) = swap.initial_snapshot
        && let Ok(current_snap) = _install::TargetSnapshot::capture(target_binary)
        && &current_snap != expected_snap
    {
        tracing::warn!(
            event = "self_update_target_changed_underneath",
            target = %target.expected_release,
        );
        return false;
    }
    if swap.worker_mode && crate::runner::live_run_or_service_active(home) {
        tracing::info!(
            event = "self_update_worker_yielded_to_run",
            stage = "pre_replace"
        );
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
            state,
            UpdateFailureStage::Install,
            &target.expected_release,
        );
        record_state(home, state, "install_failed");
        tracing::warn!(
            event = "self_update_install_failed",
            target = %target.expected_release,
            reason = %redacted,
        );
        return false;
    }

    state.etag = target.response_etag;
    if swap.clear_failed_local {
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
        swap.from_service,
    )
}

/// Persists the post-swap convergence checkpoint, runs `instrukt install`
/// (returning `true` when the owned service should restart onto the newly
/// installed binary), and assesses the converged installation on non-service
/// passes.
fn converge_and_assess_installed_binary(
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
    record_state(home, state, "pending_converge");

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
                let redacted = _state::redact_error(&reason);
                state.last_outcome = Some(UpdateOutcome::Failed);
                state.failure_stage = Some(UpdateFailureStage::Converge);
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

    if let Err(reason) = _install::invoke_install(target_binary, home, false) {
        let redacted = _state::redact_error(&reason);
        state.last_outcome = Some(UpdateOutcome::Failed);
        state.failure_stage = Some(UpdateFailureStage::Converge);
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
        }
        Err(reason) => {
            let redacted = _state::redact_error(&reason);
            state.last_outcome = Some(UpdateOutcome::Failed);
            state.failure_stage = Some(UpdateFailureStage::Assessment);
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
        }
    }
    record_state(home, state, "install_settled");
    false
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
