//! Channel-gated automatic binary self-update, service convergence, local
//! post-install health assessment, breaking-release hold + platform-event
//! handoff, and local-only `SelfUpdateStanding` query
//! (`project/instrukt/spec/feature/runner/self-update`).

pub(crate) mod _admit;
pub(crate) mod _poll;
pub(crate) mod _state;

use instrukt_core::config::{Configuration, Env, Module, ReleaseChannel};
use instrukt_core::home::Home;
use instrukt_core::interfaces::UpdateFailureStage;
use instrukt_core::subscription::SubscriptionHome;
use jiff::Timestamp;

use crate::events::{EmissionContext, EventHomeOwner, ReleaseHeld};
use crate::state::RunnerState;
use crate::transport::EventScope;

pub use _admit::{
    EdgeDecision, EdgeManifest, ParsedChecksum, ReleaseAsset, ReleaseRecord, SUPPORTED_TARGETS,
    StableDecision, StableRelease, evaluate_edge, evaluate_stable, has_reached_held,
    host_target_triple, parse_checksum_for_target,
};
pub use _poll::RELEASE_REPOSITORY;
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
    Install(InstallTarget),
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
    if !config.module_enabled(Module::Events).unwrap_or(false) {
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

/// Polls GitHub Releases for `channel`, updates `state` with ETag/cadence and
/// any held breaking release (emitting `instrukt.installation.release_held` and
/// unattended `runner.notify` anomaly as required), and returns the next
/// [`PollAction`].
pub fn poll_channel(
    home: &Home,
    config: &Configuration,
    env: &Env,
    state: &mut SelfUpdateState,
    active_release: &str,
    now: Timestamp,
    gate: Option<&instrukt_outside::Gate>,
) -> PollAction {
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

    match _poll::poll_releases(channel, &api_url, state, now, gate) {
        _poll::PollResult::NotDue => PollAction::NotDue,
        _poll::PollResult::NotModified { next_poll_at } => {
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            PollAction::UpToDate
        }
        _poll::PollResult::TemporaryUnavailable {
            reason,
            next_poll_at,
        } => {
            let redacted = _state::redact_error(&reason);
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
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            state.etag = etag;
            state.etag_channel = Some(channel);
            state.etag_api_url = Some(api_url);
            match evaluate_stable(active_release, &releases) {
                Ok(decision) => {
                    if let Some(breaking) = &decision.breaking {
                        record_breaking_hold(
                            home,
                            config,
                            env,
                            state,
                            active_release,
                            breaking,
                            now,
                        );
                    }
                    if let Some(compatible) = decision.compatible {
                        let Some(sums_asset) =
                            compatible.assets.iter().find(|a| a.name == "SHA256SUMS")
                        else {
                            let reason = format!(
                                "stable release {} has no SHA256SUMS asset",
                                compatible.tag
                            );
                            record_poll_failure(state, &reason, now);
                            return PollAction::Failed(reason);
                        };
                        PollAction::Install(InstallTarget {
                            channel: ReleaseChannel::Stable,
                            expected_release: compatible.version.to_string(),
                            tag: compatible.tag,
                            checksums_url: sums_asset.download_url.clone(),
                            preloaded_checksums: None,
                            archive_url: None,
                            archive_name: None,
                            expected_sha256: None,
                            asset_updated_at: sums_asset.updated_at.clone(),
                            assets: compatible.assets,
                        })
                    } else {
                        PollAction::UpToDate
                    }
                }
                Err(error) => {
                    let redacted = _state::redact_error(&error);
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
            state.last_checked_at = Some(now);
            state.next_poll_at = Some(next_poll_at);
            state.etag = etag;
            state.etag_channel = Some(channel);
            state.etag_api_url = Some(api_url);
            let target = match host_target_triple() {
                Ok(target) => target,
                Err(error) => {
                    let redacted = _state::redact_error(&error);
                    record_poll_failure(state, &redacted, now);
                    return PollAction::Failed(redacted);
                }
            };
            let parsed = match parse_checksum_for_target(&checksums, target) {
                Ok(parsed) => parsed,
                Err(error) => {
                    let redacted = _state::redact_error(&error);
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
                Ok(EdgeDecision::UpToDate) => PollAction::UpToDate,
                Ok(EdgeDecision::Update(edge)) => {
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
                    PollAction::Install(InstallTarget {
                        channel: ReleaseChannel::Edge,
                        expected_release: edge.identity,
                        tag: release.tag_name,
                        checksums_url,
                        preloaded_checksums: Some(checksums),
                        archive_url,
                        archive_name: Some(edge.archive_name),
                        expected_sha256: Some(edge.sha256),
                        asset_updated_at: edge.asset_updated_at,
                        assets: release.assets,
                    })
                }
                Err(error) => {
                    let redacted = _state::redact_error(&error);
                    record_poll_failure(state, &redacted, now);
                    PollAction::Failed(redacted)
                }
            }
        }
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
    home: &Home,
    config: &Configuration,
    env: &Env,
    state: &mut SelfUpdateState,
    active_release: &str,
    breaking: &StableRelease,
    now: Timestamp,
) {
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
        crate::anomaly::notify(config, env, &reference, None);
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
