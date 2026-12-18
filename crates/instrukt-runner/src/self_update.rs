//! Channel-gated automatic binary self-update, service convergence, local
//! post-install health assessment, breaking-release hold + platform-event
//! handoff, and local-only `SelfUpdateStanding` query
//! (`project/instrukt/spec/feature/runner/self-update`).

pub(crate) mod _admit;
pub(crate) mod _ancestry;
pub(crate) mod _build;
pub(crate) mod _checkout;
mod _converge;
pub(crate) mod _host;
pub(crate) mod _install;
mod _local_pass;
pub(crate) mod _poll;
mod _route;
pub(crate) mod _standing;
pub(crate) mod _state;
#[cfg(test)]
mod _tests;

use std::sync::Arc;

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
pub use _converge::complete_pending_convergence;
pub use _poll::RELEASE_REPOSITORY;
pub(crate) use _route::{execute_deferred_pass, maintenance_pass, tick_route_pass};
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

enum NonPayloadPoll {
    NotDue,
    NotModified,
    TemporaryUnavailable(String),
    Failed(String),
}

fn record_non_payload_poll(
    state: &mut SelfUpdateState,
    channel: ReleaseChannel,
    api_url: &str,
    now: Timestamp,
    result: _poll::PollResult,
) -> Result<_poll::PollResult, NonPayloadPoll> {
    match result {
        _poll::PollResult::NotDue => Err(NonPayloadPoll::NotDue),
        _poll::PollResult::NotModified { next_poll_at } => {
            record_poll_scope(state, channel, api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            Err(NonPayloadPoll::NotModified)
        }
        _poll::PollResult::TemporaryUnavailable {
            reason,
            next_poll_at,
        } => {
            let redacted = _state::redact_error(&reason);
            record_poll_scope(state, channel, api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            tracing::warn!(
                event = "self_update_poll_unavailable",
                channel = channel.as_str(),
                reason = %redacted,
                next_poll_at = %next_poll_at,
            );
            Err(NonPayloadPoll::TemporaryUnavailable(redacted))
        }
        _poll::PollResult::Failed {
            reason,
            next_poll_at,
        } => {
            let redacted = _state::redact_error(&reason);
            record_poll_scope(state, channel, api_url);
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            record_poll_failure(state, &redacted, now);
            Err(NonPayloadPoll::Failed(redacted))
        }
        payload => Ok(payload),
    }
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
    let raw = _poll::poll_releases_with_etag_mode(
        ReleaseChannel::Edge,
        api_url,
        state,
        now,
        gate,
        meter,
        allow_etag,
    );
    let payload = match record_non_payload_poll(state, ReleaseChannel::Edge, api_url, now, raw) {
        Ok(payload) => payload,
        Err(NonPayloadPoll::NotDue) => return EdgeObservation::NotDue,
        Err(NonPayloadPoll::NotModified) => return EdgeObservation::NotModified,
        Err(NonPayloadPoll::TemporaryUnavailable(reason)) => {
            return EdgeObservation::TemporaryUnavailable(reason);
        }
        Err(NonPayloadPoll::Failed(reason)) => return EdgeObservation::Failed(reason),
    };
    match payload {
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
        _ => {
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

    let raw = _poll::poll_releases(channel, &api_url, state, now, gate, meter);
    let action = match record_non_payload_poll(state, channel, &api_url, now, raw) {
        Err(NonPayloadPoll::NotDue) => PollAction::NotDue,
        Err(NonPayloadPoll::NotModified) => PollAction::UpToDate,
        Err(NonPayloadPoll::TemporaryUnavailable(reason)) => {
            PollAction::TemporaryUnavailable(reason)
        }
        Err(NonPayloadPoll::Failed(reason)) => PollAction::Failed(reason),
        Ok(_poll::PollResult::Stable {
            releases,
            etag,
            next_poll_at,
        }) => {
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
        Ok(_) => {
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

/// Execution mode of one serialized self-update pass.
#[derive(Clone, Copy)]
pub(super) enum PassMode<'a> {
    /// Inline or deferred runner pass (`instrukt tick`, `instrukt run`, or
    /// `instrukt run --service`).
    Inline { from_service: bool },
    /// Finite maintenance worker (`instrukt tick --self-update`) that yields
    /// to any live `instrukt run` or `instrukt run --service` holder.
    MaintenanceWorker,
    /// Published-only fallback after a definite maintenance-worker launch
    /// refusal; preserves `reason` as an install preflight obstruction on
    /// no-change outcomes.
    LaunchRefusalFallback { reason: &'a str },
}

impl<'a> PassMode<'a> {
    pub(super) fn is_from_service(self) -> bool {
        matches!(self, Self::Inline { from_service: true })
    }

    pub(super) fn is_worker(self) -> bool {
        matches!(self, Self::MaintenanceWorker)
    }

    pub(super) fn launch_refusal_reason(self) -> Option<&'a str> {
        match self {
            Self::LaunchRefusalFallback { reason } => Some(reason),
            Self::Inline { .. } | Self::MaintenanceWorker => None,
        }
    }
}

pub(super) struct PassOptions<'a> {
    pub admitted: Option<&'a Admitted>,
    pub gate: Option<&'a instrukt_outside::Gate>,
    pub mode: PassMode<'a>,
    pub clock: &'a (dyn Fn() -> Timestamp + Sync),
}

pub(super) fn record_install_failure(
    cx: &PassContext<'_>,
    state: &mut SelfUpdateState,
    redacted: &str,
    target_release: &str,
) {
    state.last_attempt_at = Some(cx.now);
    state.last_outcome = Some(UpdateOutcome::Failed);
    state.failure_stage = Some(UpdateFailureStage::Install);
    state.last_error = Some(redacted.to_owned());
    tracing::warn!(
        event = "self_update_install_failed",
        target = %target_release,
        reason = %redacted,
    );
    notify_failure(cx, state, UpdateFailureStage::Install, target_release);
}

pub(super) fn persist_state(home: &Home, state: &SelfUpdateState, context: &'static str) -> bool {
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

pub(super) fn record_state(home: &Home, state: &SelfUpdateState, context: &'static str) {
    let _persisted = persist_state(home, state, context);
}

pub(super) fn acquire_self_update_lock(home: &Home, context: &'static str) -> Option<LockGuard> {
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

pub(super) fn execute_pass_on_destination(
    cx: &PassContext<'_>,
    destination: &_install::InstallDestination,
    opts: &PassOptions<'_>,
) -> bool {
    let PassOptions {
        admitted,
        gate,
        mode,
        clock: _clock,
    } = *opts;
    let PassContext {
        home, config, now, ..
    } = *cx;
    let Some(_lock) = acquire_self_update_lock(home, "execute_pass") else {
        return false;
    };
    _build::reap_abandoned_staging(home, cx.env);
    // A finite maintenance worker yields to any live `instrukt run` or
    // `instrukt run --service` holder; a simultaneous `tick` is not a takeover.
    if mode.is_worker() && crate::runner::live_run_or_service_active(home) {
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
    let target_snapshot = match _install::TargetSnapshot::capture(target_binary) {
        Ok(snap) => Some(snap),
        Err(reason) => {
            tracing::warn!(
                event = "self_update_target_snapshot_unreadable",
                reason = %_state::redact_error(&reason),
            );
            None
        }
    };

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
            if let Some(launch_reason) = mode.launch_refusal_reason() {
                let preflight_msg = _state::redact_error(&format!(
                    "local self-update worker launch refused: {launch_reason}"
                ));
                record_install_failure(cx, &mut state, &preflight_msg, &active_release);
                record_state(home, &state, "launch_refusal_preserved");
            } else {
                record_state(home, &state, "poll_settled");
            }
            false
        }
        PollAction::Failed(_) => {
            notify_failure(cx, &mut state, UpdateFailureStage::Poll, &active_release);
            record_state(home, &state, "poll_failed");
            false
        }
        PollAction::Install(target) => {
            let clear_failed_local = if mode.launch_refusal_reason().is_some() {
                _local_pass::should_clear_failed_local_without_graph(
                    state.failed_local_build.as_ref(),
                    &target.expected_release,
                )
            } else {
                true
            };
            _converge::apply_verified_published_install(
                cx,
                &mut state,
                destination,
                *target,
                mode,
                target_snapshot.as_ref(),
                clear_failed_local,
            )
        }
    }
}

pub(super) fn notify_failure(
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
