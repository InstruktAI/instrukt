//! Repository webhook connection proof and lost-delivery recovery
//! (`project/instrukt/spec/feature/runner/event-activation`, Connected projects
//! and lost-delivery recovery; `project/instrukt/spec/domain/runner`, Change
//! notices and the sweep).
//!
//! Connection proof is refreshed at service start, at each sweep, and on
//! `github.ping`, persisting only this project's matched hook metadata beside
//! its conditional ETag under [`WEBHOOK_HOOKS_KEY`] in `request_validators`.
//! Lost-delivery recovery runs only on the reacting computer inside the
//! long-lived runner service, checking GitHub's conditional webhook delivery
//! list every five minutes (or every round while draining a confirmed backlog)
//! and redelivering unresolved failures grouped by stable delivery `guid`.

use std::collections::BTreeMap;
use std::sync::Arc;

use instrukt_core::config::{Configuration, WebhookProtocol};
use instrukt_core::github;
use instrukt_core::ids::ProjectSlug;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::RunnerContext;
use crate::ci::{self, CiError, Fetched, Pacing};
use crate::state::RunnerState;
use crate::validators::{
    CachedValidator, RequestValidators, WEBHOOK_DELIVERIES_KEY, WEBHOOK_HOOKS_KEY,
};

/// The nine GitHub repository webhook events instrukt's change-notice reader
/// consumes (`project/instrukt/spec/feature/runner/event-activation`).
pub(crate) const REQUIRED_GITHUB_EVENTS: &[&str] = &[
    "check_run",
    "check_suite",
    "status",
    "pull_request",
    "pull_request_review",
    "pull_request_review_comment",
    "pull_request_review_thread",
    "issues",
    "issue_comment",
];

/// Steady-state interval between conditional delivery-list checks.
const RECOVERY_INTERVAL: SignedDuration = SignedDuration::from_mins(5);
/// Interval between rounds while verifying a probe or draining a backlog.
const ACTIVE_RECOVERY_INTERVAL: SignedDuration = SignedDuration::from_mins(1);
/// Maximum exponential backoff while probe redeliveries keep failing.
const MAX_PROBE_BACKOFF: SignedDuration = SignedDuration::from_mins(30);
/// GitHub's 3-day webhook delivery retention window.
const RECOVERY_HORIZON: SignedDuration = SignedDuration::from_hours(72);
/// Maximum delivery-list pages walked in a single check (10 x 100 = 1000).
const MAX_DELIVERY_PAGES: usize = 10;
/// Maximum `POST .../attempts` redeliveries sent in a single round.
const MAX_REDELIVERIES_PER_ROUND: usize = 50;
/// Grace window before treating an unanswered `202` redelivery as eligible again.
const IN_FLIGHT_GRACE: SignedDuration = SignedDuration::from_mins(2);
/// Outside-call meter caller identifier matching `Operation::Webhooks`.
const WEBHOOKS_CALLER: &str = "runner.webhooks";

/// Reduced metadata persisted under [`WEBHOOK_HOOKS_KEY`] in
/// `request_validators`. Never stores unrelated webhooks from the repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum StoredHookProof {
    Connected {
        hook_id: u64,
        url: String,
        events: Vec<String>,
    },
    MissingPermission,
    NoMatchingHook {
        expected_url: String,
    },
    Inactive {
        hook_id: u64,
        expected_url: String,
    },
    MissingEvents {
        hook_id: u64,
        expected_url: String,
        missing: Vec<String>,
    },
}

/// Whether a project is confirmed connected to GitHub by an active webhook on
/// this computer, shared by `ask_awaited` and `instrukt events status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConnectionStanding {
    Connected { hook_id: u64 },
    NotConnected { reason: String },
}

impl ConnectionStanding {
    pub(crate) fn is_connected(&self) -> bool {
        matches!(self, Self::Connected { .. })
    }
}

/// Expected inbound webhook URLs derived from a project's `webhooks:` map and
/// global `ingress.url`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExpectedWebhookUrls {
    NoDeclaredSource,
    MissingIngressUrl,
    Urls(Vec<String>),
}

/// Derives the expected GitHub webhook target URLs for `project` from its
/// `webhooks:` declarations and global `ingress.url`.
pub(crate) fn expected_github_webhook_urls(
    project: &ProjectSlug,
    config: &Configuration,
    ingress_url: Option<&str>,
) -> ExpectedWebhookUrls {
    let Ok(sources) = config.webhooks() else {
        return ExpectedWebhookUrls::NoDeclaredSource;
    };
    let domains: Vec<String> = sources
        .iter()
        .filter(|(_, source)| source.protocol().ok() == Some(WebhookProtocol::Github))
        .map(|(domain, _)| domain.clone())
        .collect();
    if domains.is_empty() {
        return ExpectedWebhookUrls::NoDeclaredSource;
    }
    let Some(base) = ingress_url
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(|url| url.trim_end_matches('/'))
    else {
        return ExpectedWebhookUrls::MissingIngressUrl;
    };
    let urls = domains
        .into_iter()
        .map(|domain| format!("{base}/hooks/inbound/project/{project}/{domain}"))
        .collect();
    ExpectedWebhookUrls::Urls(urls)
}

/// Reads the project's current webhook connection standing without making any
/// network call.
pub(crate) fn connection_standing(
    state: &RunnerState,
    project: &ProjectSlug,
    project_config: &Configuration,
    events_admitted: bool,
    ingress_url: Option<&str>,
) -> ConnectionStanding {
    if !events_admitted {
        return ConnectionStanding::NotConnected {
            reason: "events do not run on this computer".to_owned(),
        };
    }
    let expected = match expected_github_webhook_urls(project, project_config, ingress_url) {
        ExpectedWebhookUrls::NoDeclaredSource => {
            return ConnectionStanding::NotConnected {
                reason: "no GitHub webhook is configured for it".to_owned(),
            };
        }
        ExpectedWebhookUrls::MissingIngressUrl => {
            return ConnectionStanding::NotConnected {
                reason: "no `ingress.url` is configured in the global layer".to_owned(),
            };
        }
        ExpectedWebhookUrls::Urls(urls) => urls,
    };
    let cached = match RequestValidators::new(state.clone()).get(project, WEBHOOK_HOOKS_KEY) {
        Ok(entry) => entry,
        Err(error) => {
            tracing::warn!(
                event = "webhook_proof_unreadable",
                project = %project,
                error = %error
            );
            None
        }
    };
    let Some(entry) = cached else {
        return ConnectionStanding::NotConnected {
            reason: "no active GitHub webhook has been confirmed for it yet".to_owned(),
        };
    };
    let Ok(proof) = serde_json::from_str::<StoredHookProof>(&entry.body) else {
        return ConnectionStanding::NotConnected {
            reason: "no active GitHub webhook has been confirmed for it yet".to_owned(),
        };
    };
    match proof {
        StoredHookProof::Connected {
            hook_id,
            url,
            events,
        } => {
            if expected.iter().any(|want| urls_match(&url, want))
                && missing_required_events(&events).is_empty()
            {
                ConnectionStanding::Connected { hook_id }
            } else {
                ConnectionStanding::NotConnected {
                    reason:
                        "no active GitHub webhook has been confirmed for its current address yet"
                            .to_owned(),
                }
            }
        }
        StoredHookProof::MissingPermission => ConnectionStanding::NotConnected {
            reason:
                "the project GitHub App lacks the repository Webhooks (read and write) permission"
                    .to_owned(),
        },
        StoredHookProof::NoMatchingHook { expected_url } => ConnectionStanding::NotConnected {
            reason: format!("no repository webhook at GitHub points to {expected_url}"),
        },
        StoredHookProof::Inactive { expected_url, .. } => ConnectionStanding::NotConnected {
            reason: format!("the repository webhook for {expected_url} is inactive on GitHub"),
        },
        StoredHookProof::MissingEvents { missing, .. } => ConnectionStanding::NotConnected {
            reason: format!(
                "the repository webhook on GitHub is missing events: {}",
                missing.join(", ")
            ),
        },
    }
}

/// Subset of GitHub's `GET /repos/{owner}/{repo}/hooks` item shape needed for
/// connection proof.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RepoHook {
    pub(crate) id: u64,
    #[serde(default)]
    pub(crate) active: bool,
    #[serde(default)]
    pub(crate) events: Vec<String>,
    #[serde(default)]
    pub(crate) config: RepoHookConfig,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct RepoHookConfig {
    #[serde(default)]
    pub(crate) url: Option<String>,
}

/// Classifies a repository's webhook list against `expected_urls`, keeping
/// only our matched hook's minimal metadata.
pub(crate) fn classify_hooks(hooks: &[RepoHook], expected_urls: &[String]) -> StoredHookProof {
    let matching: Vec<(&RepoHook, &str)> = hooks
        .iter()
        .filter_map(|hook| {
            let url = hook.config.url.as_deref()?;
            expected_urls
                .iter()
                .any(|want| urls_match(url, want))
                .then_some((hook, url))
        })
        .collect();

    if let Some((hook, url)) = matching
        .iter()
        .find(|(hook, _)| hook.active && missing_required_events(&hook.events).is_empty())
    {
        return StoredHookProof::Connected {
            hook_id: hook.id,
            url: (*url).to_owned(),
            events: hook.events.clone(),
        };
    }
    if let Some((hook, url)) = matching.iter().find(|(hook, _)| hook.active) {
        return StoredHookProof::MissingEvents {
            hook_id: hook.id,
            expected_url: (*url).to_owned(),
            missing: missing_required_events(&hook.events),
        };
    }
    if let Some((hook, url)) = matching.first() {
        return StoredHookProof::Inactive {
            hook_id: hook.id,
            expected_url: (*url).to_owned(),
        };
    }
    StoredHookProof::NoMatchingHook {
        expected_url: expected_urls.first().cloned().unwrap_or_default(),
    }
}

fn missing_required_events(events: &[String]) -> Vec<String> {
    if events.iter().any(|event| event == "*") {
        return Vec::new();
    }
    REQUIRED_GITHUB_EVENTS
        .iter()
        .filter(|required| {
            !events
                .iter()
                .any(|event| event.eq_ignore_ascii_case(required))
        })
        .map(|required| (*required).to_owned())
        .collect()
}

fn urls_match(actual: &str, expected: &str) -> bool {
    let normalize = |raw: &str| -> Option<(String, String, String)> {
        let uri: http::Uri = raw.trim().parse().ok()?;
        let scheme = uri.scheme_str()?.to_ascii_lowercase();
        let authority = uri.authority()?.as_str().to_ascii_lowercase();
        let path = uri
            .path_and_query()
            .map_or("", http::uri::PathAndQuery::as_str)
            .trim_end_matches('/')
            .to_owned();
        Some((scheme, authority, path))
    };
    match (normalize(actual), normalize(expected)) {
        (Some(a), Some(b)) => a == b,
        _ => actual.trim().trim_end_matches('/') == expected.trim().trim_end_matches('/'),
    }
}

/// Subset of GitHub's `GET /repos/{owner}/{repo}/hooks/{hook_id}/deliveries`
/// item shape needed for lost-delivery recovery.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct DeliverySummary {
    pub(crate) id: u64,
    pub(crate) guid: String,
    #[serde(default)]
    pub(crate) delivered_at: Option<String>,
    #[serde(default)]
    pub(crate) redelivery: bool,
    #[serde(default)]
    pub(crate) status_code: Option<u16>,
}

impl DeliverySummary {
    fn succeeded(&self) -> bool {
        self.status_code
            .is_some_and(|code| (200..=299).contains(&code))
    }

    fn permanently_oversized(&self) -> bool {
        self.status_code == Some(413)
    }

    fn delivered_at_ts(&self) -> Option<Timestamp> {
        self.delivered_at.as_deref()?.parse().ok()
    }
}

/// Active single-delivery probe sent while ingress health is unconfirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProbeState {
    pub(crate) guid: String,
    pub(crate) sent_id: u64,
    pub(crate) sent_at: Timestamp,
    pub(crate) backoff: SignedDuration,
}

/// Ephemeral in-process recovery state per project inside `instrukt run`.
#[derive(Debug, Default)]
pub(crate) struct DeliveryRecoveryState {
    /// Earliest timestamp for the next delivery-list check.
    pub(crate) next_check_at: Option<Timestamp>,
    /// Highest delivery ID from the last scan that had zero unresolved failures.
    pub(crate) clean_watermark: Option<u64>,
    /// Active single-delivery probe awaiting confirmation.
    pub(crate) probe: Option<ProbeState>,
    /// Current exponential backoff duration carried across consecutive failed probes.
    pub(crate) probe_backoff: Option<SignedDuration>,
    /// Recently redelivered `guid -> (failed_id_redelivered, sent_at)`.
    pub(crate) in_flight: BTreeMap<String, (u64, Timestamp)>,
    /// True while a backlog or probe requires minute-cadence follow-up.
    pub(crate) active_recovery: bool,
    /// Last parsed delivery scan corresponding to the stored conditional ETag.
    /// `None` until this process has fetched a fresh delivery list, ensuring a
    /// restart never skips pending failures behind a stale `304`, and retained
    /// while failures remain so a `304` on a quiet repository still drives
    /// probe retries and backoff.
    pub(crate) cached_deliveries: Option<Vec<DeliverySummary>>,
}

impl DeliveryRecoveryState {
    pub(crate) fn is_empty(&self) -> bool {
        self.next_check_at.is_none()
            && self.clean_watermark.is_none()
            && self.probe.is_none()
            && self.probe_backoff.is_none()
            && self.in_flight.is_empty()
            && !self.active_recovery
            && self.cached_deliveries.is_none()
    }

    fn reset(&mut self) {
        self.next_check_at = None;
        self.clean_watermark = None;
        self.probe = None;
        self.probe_backoff = None;
        self.in_flight.clear();
        self.active_recovery = false;
        self.cached_deliveries = None;
    }
}

/// One round's pure recovery decision over a newest-first delivery scan.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct RecoveryPlan {
    /// Failed delivery IDs to POST to `.../attempts`, ordered oldest-first.
    pub(crate) redeliver: Vec<(String, u64)>,
}

struct GuidGroup<'a> {
    guid: &'a str,
    succeeded: bool,
    latest_failure: Option<&'a DeliverySummary>,
    earliest_at: Option<Timestamp>,
    earliest_id: u64,
    failure_count: usize,
}

/// Pure lost-delivery recovery planner over newest-first `deliveries`.
pub(crate) fn plan_recovery(
    deliveries: &[DeliverySummary],
    state: &mut DeliveryRecoveryState,
    now: Timestamp,
) -> RecoveryPlan {
    let horizon_cutoff = now
        .checked_sub(RECOVERY_HORIZON)
        .unwrap_or(Timestamp::UNIX_EPOCH);

    let mut groups: BTreeMap<&str, GuidGroup<'_>> = BTreeMap::new();
    for item in deliveries {
        let entry = groups
            .entry(item.guid.as_str())
            .or_insert_with(|| GuidGroup {
                guid: item.guid.as_str(),
                succeeded: false,
                latest_failure: None,
                earliest_at: item.delivered_at_ts(),
                earliest_id: item.id,
                failure_count: 0,
            });
        entry.earliest_id = entry.earliest_id.min(item.id);
        if let Some(ts) = item.delivered_at_ts() {
            entry.earliest_at = Some(match entry.earliest_at {
                Some(existing) => existing.min(ts),
                None => ts,
            });
        }
        if item.succeeded() {
            entry.succeeded = true;
        } else {
            entry.failure_count += 1;
            let replace = entry
                .latest_failure
                .is_none_or(|current| item.id > current.id);
            if replace {
                entry.latest_failure = Some(item);
            }
        }
    }

    // Prune completed, superseded, or expired in-flight records.
    state.in_flight.retain(|guid, (sent_id, sent_at)| {
        let still_grace = now.duration_since(*sent_at) < IN_FLIGHT_GRACE;
        if !still_grace {
            return false;
        }
        match groups.get(guid.as_str()) {
            Some(group) if group.succeeded => false,
            Some(group) if group.latest_failure.is_some_and(|f| f.id > *sent_id) => false,
            _ => true,
        }
    });

    // Evaluate any outstanding probe before scheduling further redeliveries.
    let mut probe_succeeded = false;
    if let Some(probe) = state.probe.clone() {
        match groups.get(probe.guid.as_str()) {
            Some(group) if group.succeeded => {
                probe_succeeded = true;
                state.probe = None;
                state.probe_backoff = None;
            }
            Some(group) if group.latest_failure.is_some_and(|f| f.id > probe.sent_id) => {
                // Probe failed again: ingress is still down; back off exponentially.
                let doubled = SignedDuration::from_secs(
                    probe
                        .backoff
                        .as_secs()
                        .saturating_mul(2)
                        .min(MAX_PROBE_BACKOFF.as_secs()),
                );
                state.probe = None;
                state.probe_backoff = Some(doubled);
                state.active_recovery = false;
                state.next_check_at = now.checked_add(doubled).ok();
                return RecoveryPlan::default();
            }
            _ if now.duration_since(probe.sent_at) < IN_FLIGHT_GRACE => {
                // Waiting for GitHub to record the probe attempt.
                state.active_recovery = true;
                state.next_check_at = now.checked_add(ACTIVE_RECOVERY_INTERVAL).ok();
                return RecoveryPlan::default();
            }
            _ => {
                // Grace window elapsed without seeing a new attempt; clear probe and retry.
                state.probe_backoff = Some(probe.backoff);
                state.probe = None;
            }
        }
    }

    let mut unresolved: Vec<&GuidGroup<'_>> = groups
        .values()
        .filter(|group| {
            if group.succeeded {
                return false;
            }
            let Some(failure) = group.latest_failure else {
                return false;
            };
            if failure.permanently_oversized() {
                return false;
            }
            if group.earliest_at.is_some_and(|ts| ts < horizon_cutoff) {
                return false;
            }
            if state
                .in_flight
                .get(group.guid)
                .is_some_and(|(sent_id, _)| *sent_id == failure.id)
            {
                return false;
            }
            true
        })
        .collect();

    if unresolved.is_empty() {
        if state.in_flight.is_empty() {
            if let Some(max_id) = deliveries.iter().map(|d| d.id).max() {
                state.clean_watermark = Some(
                    state
                        .clean_watermark
                        .map_or(max_id, |prev| prev.max(max_id)),
                );
            }
            state.probe_backoff = None;
            state.active_recovery = false;
            state.next_check_at = now.checked_add(RECOVERY_INTERVAL).ok();
        } else {
            state.active_recovery = true;
            state.next_check_at = now.checked_add(ACTIVE_RECOVERY_INTERVAL).ok();
        }
        return RecoveryPlan::default();
    }

    let newest_succeeded = deliveries.first().is_some_and(DeliverySummary::succeeded);
    let confirmed_healthy = newest_succeeded || probe_succeeded;

    if !confirmed_healthy {
        // Send a single probe (fewest failures, then oldest) to confirm ingress
        // reachability before draining a failure backlog and to enforce
        // exponential backoff even when only one delivery failed.
        unresolved.sort_by(|a, b| {
            a.failure_count
                .cmp(&b.failure_count)
                .then_with(|| a.earliest_at.cmp(&b.earliest_at))
                .then_with(|| a.earliest_id.cmp(&b.earliest_id))
        });
        let chosen = unresolved[0];
        let Some(failure) = chosen.latest_failure else {
            return RecoveryPlan::default();
        };
        state.probe = Some(ProbeState {
            guid: chosen.guid.to_owned(),
            sent_id: failure.id,
            sent_at: now,
            backoff: state.probe_backoff.unwrap_or(RECOVERY_INTERVAL),
        });
        state
            .in_flight
            .insert(chosen.guid.to_owned(), (failure.id, now));
        state.active_recovery = true;
        state.next_check_at = now.checked_add(ACTIVE_RECOVERY_INTERVAL).ok();
        return RecoveryPlan {
            redeliver: vec![(chosen.guid.to_owned(), failure.id)],
        };
    }

    // Ingress is confirmed accepting: drain oldest-first.
    unresolved.sort_by(|a, b| {
        a.earliest_at
            .cmp(&b.earliest_at)
            .then_with(|| a.earliest_id.cmp(&b.earliest_id))
    });
    let remaining_after = unresolved.len().saturating_sub(MAX_REDELIVERIES_PER_ROUND);
    let mut redeliver = Vec::with_capacity(unresolved.len().min(MAX_REDELIVERIES_PER_ROUND));
    for group in unresolved.into_iter().take(MAX_REDELIVERIES_PER_ROUND) {
        if let Some(failure) = group.latest_failure {
            state
                .in_flight
                .insert(group.guid.to_owned(), (failure.id, now));
            redeliver.push((group.guid.to_owned(), failure.id));
        }
    }
    state.active_recovery = remaining_after > 0 || !state.in_flight.is_empty();
    let interval = if state.active_recovery {
        ACTIVE_RECOVERY_INTERVAL
    } else {
        RECOVERY_INTERVAL
    };
    state.next_check_at = now.checked_add(interval).ok();
    RecoveryPlan { redeliver }
}

/// Runtime inputs for one project's webhook connection proof and recovery step.
pub(super) struct WebhookStepContext<'a> {
    pub(super) cx: &'a RunnerContext<'a>,
    pub(super) state: &'a RunnerState,
    pub(super) gate: &'a instrukt_outside::Gate,
    pub(super) clock: &'a dyn Fn() -> Timestamp,
    pub(super) project: &'a ProjectSlug,
    pub(super) project_config: &'a Configuration,
    pub(super) api_url: &'a str,
    pub(super) repository: &'a str,
    pub(super) events_admitted: bool,
    pub(super) ingress_url: Option<&'a str>,
    pub(super) is_reacting_computer: bool,
    pub(super) service: bool,
    pub(super) sweep: bool,
    pub(super) ping_received: bool,
    pub(super) now: Timestamp,
}

/// Refreshes webhook connection proof when due (`sweep || ping_received`),
/// runs lost-delivery recovery on the reacting computer when due, and returns
/// the project's resulting [`ConnectionStanding`].
pub(super) fn step(
    ctx: &WebhookStepContext<'_>,
    recovery: &mut DeliveryRecoveryState,
) -> ConnectionStanding {
    if !ctx.events_admitted {
        return ConnectionStanding::NotConnected {
            reason: "events do not run on this computer".to_owned(),
        };
    }
    let expected_urls =
        match expected_github_webhook_urls(ctx.project, ctx.project_config, ctx.ingress_url) {
            ExpectedWebhookUrls::NoDeclaredSource => {
                recovery.reset();
                return ConnectionStanding::NotConnected {
                    reason: "no GitHub webhook is configured for it".to_owned(),
                };
            }
            ExpectedWebhookUrls::MissingIngressUrl => {
                recovery.reset();
                return ConnectionStanding::NotConnected {
                    reason: "no `ingress.url` is configured in the global layer".to_owned(),
                };
            }
            ExpectedWebhookUrls::Urls(urls) => urls,
        };

    if ctx.sweep || ctx.ping_received {
        refresh_hook_proof(ctx, &expected_urls);
    }

    let standing = connection_standing(
        ctx.state,
        ctx.project,
        ctx.project_config,
        ctx.events_admitted,
        ctx.ingress_url,
    );

    if let ConnectionStanding::Connected { hook_id } = standing
        && ctx.service
        && ctx.is_reacting_computer
        && should_check_deliveries(recovery, ctx.now, ctx.sweep)
        && !recover_deliveries(ctx, hook_id, recovery)
    {
        return connection_standing(
            ctx.state,
            ctx.project,
            ctx.project_config,
            ctx.events_admitted,
            ctx.ingress_url,
        );
    }

    standing
}

fn should_check_deliveries(recovery: &DeliveryRecoveryState, now: Timestamp, sweep: bool) -> bool {
    if sweep {
        return true;
    }
    recovery.next_check_at.is_none_or(|due| now >= due)
}

fn issue_webhooks_credential(
    ctx: &WebhookStepContext<'_>,
) -> Result<Arc<github::Credential>, github::AppError> {
    let Some(credentials) = &ctx.cx.wiring.github_credentials else {
        return Err(github::AppError::Setup(
            "work credential capability unavailable".to_owned(),
        ));
    };
    credentials.credential(ctx.repository, github::Operation::Webhooks, (ctx.clock)())
}

fn persist_proof(
    state: &RunnerState,
    project: &ProjectSlug,
    etag: String,
    proof: &StoredHookProof,
) {
    let Ok(body) = serde_json::to_string(proof) else {
        return;
    };
    let validators = RequestValidators::new(state.clone());
    let entry = CachedValidator { etag, body };
    if let Err(error) = validators.save(
        project,
        &BTreeMap::from([(WEBHOOK_HOOKS_KEY.to_owned(), Some(entry))]),
    ) {
        tracing::warn!(
            event = "webhook_proof_save_failed",
            project = %project,
            error = %error
        );
    }
}

fn clear_webhook_validators(state: &RunnerState, project: &ProjectSlug) {
    let validators = RequestValidators::new(state.clone());
    if let Err(error) = validators.save(
        project,
        &BTreeMap::from([
            (WEBHOOK_HOOKS_KEY.to_owned(), None),
            (WEBHOOK_DELIVERIES_KEY.to_owned(), None),
        ]),
    ) {
        tracing::warn!(
            event = "webhook_proof_clear_failed",
            project = %project,
            error = %error
        );
    }
}

fn refresh_hook_proof(ctx: &WebhookStepContext<'_>, expected_urls: &[String]) {
    if ctx
        .gate
        .waiting(&ci::source_gate_key(ctx.project))
        .is_some()
    {
        return;
    }
    let credential = match issue_webhooks_credential(ctx) {
        Ok(credential) => credential,
        Err(github::AppError::Setup(_) | github::AppError::Refused { .. }) => {
            persist_proof(
                ctx.state,
                ctx.project,
                String::new(),
                &StoredHookProof::MissingPermission,
            );
            return;
        }
        Err(github::AppError::RateLimited { until }) => {
            if let Some(until) = until {
                ci::defer_source(ctx.gate, ctx.project, ctx.repository, until);
            }
            return;
        }
        Err(github::AppError::Unreachable) => return,
    };

    let validators = RequestValidators::new(ctx.state.clone());
    let cached = validators
        .get(ctx.project, WEBHOOK_HOOKS_KEY)
        .ok()
        .flatten()
        .filter(|entry| !entry.etag.is_empty());

    let first_url = format!(
        "{}/repos/{}/hooks?per_page=100",
        ctx.api_url.trim_end_matches('/'),
        ctx.repository
    );
    let mut pacing = Pacing::default();
    let (first_fetched, mut next_url) = match ci::conditional_get_paged(
        &first_url,
        credential.token(),
        cached.as_ref(),
        ctx.gate,
        &mut pacing,
        Some(ctx.cx.meter),
        WEBHOOKS_CALLER,
    ) {
        Ok(answer) => answer,
        Err(err) => {
            handle_webhook_http_error(ctx, &err, true);
            pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
            return;
        }
    };
    pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);

    let (page_one_etag, first_body) = match first_fetched {
        Fetched::Unchanged { .. } => return,
        Fetched::Fresh { etag, body } => (etag.unwrap_or_default(), body),
    };

    let mut hooks: Vec<RepoHook> = match serde_json::from_str(&first_body) {
        Ok(list) => list,
        Err(error) => {
            tracing::warn!(
                event = "webhook_hooks_parse_failed",
                project = %ctx.project,
                error = %error
            );
            return;
        }
    };

    let mut pages = 1usize;
    while let Some(url) = next_url.take() {
        if pages >= MAX_DELIVERY_PAGES {
            break;
        }
        pages += 1;
        let mut page_pacing = Pacing::default();
        let (fetched, next) = match ci::conditional_get_paged(
            &url,
            credential.token(),
            None,
            ctx.gate,
            &mut page_pacing,
            Some(ctx.cx.meter),
            WEBHOOKS_CALLER,
        ) {
            Ok(answer) => answer,
            Err(err) => {
                handle_webhook_http_error(ctx, &err, false);
                page_pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
                return;
            }
        };
        page_pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
        if let Fetched::Fresh { body, .. } = fetched {
            match serde_json::from_str::<Vec<RepoHook>>(&body) {
                Ok(mut extra) => hooks.append(&mut extra),
                Err(error) => {
                    tracing::warn!(
                        event = "webhook_hooks_parse_failed",
                        project = %ctx.project,
                        error = %error
                    );
                    return;
                }
            }
        }
        next_url = next;
    }

    let proof = classify_hooks(&hooks, expected_urls);
    persist_proof(ctx.state, ctx.project, page_one_etag, &proof);
}

/// Checks GitHub's webhook delivery list and triggers redeliveries for failed
/// attempts. Returns `false` if the hook proof was invalidated (e.g. `404` or
/// `403`) so the caller immediately re-evaluates connection standing.
fn recover_deliveries(
    ctx: &WebhookStepContext<'_>,
    hook_id: u64,
    recovery: &mut DeliveryRecoveryState,
) -> bool {
    if ctx
        .gate
        .waiting(&ci::source_gate_key(ctx.project))
        .is_some()
        || ctx
            .gate
            .waiting(&ci::awaited_gate_key(ctx.repository))
            .is_some()
    {
        return true;
    }

    let credential = match issue_webhooks_credential(ctx) {
        Ok(credential) => credential,
        Err(github::AppError::Setup(_) | github::AppError::Refused { .. }) => {
            persist_proof(
                ctx.state,
                ctx.project,
                String::new(),
                &StoredHookProof::MissingPermission,
            );
            recovery.reset();
            return false;
        }
        Err(github::AppError::RateLimited { until }) => {
            if let Some(until) = until {
                ci::defer_source(ctx.gate, ctx.project, ctx.repository, until);
            }
            return true;
        }
        Err(github::AppError::Unreachable) => return true,
    };

    let validators = RequestValidators::new(ctx.state.clone());
    // Only send `If-None-Match` once this process holds the corresponding
    // delivery summaries in memory; otherwise a `304` after a restart or reset
    // would hide unresolved failures.
    let cached = recovery.cached_deliveries.as_ref().and_then(|_| {
        validators
            .get(ctx.project, WEBHOOK_DELIVERIES_KEY)
            .ok()
            .flatten()
            .filter(|entry| !entry.etag.is_empty())
    });

    let first_url = format!(
        "{}/repos/{}/hooks/{hook_id}/deliveries?per_page=100",
        ctx.api_url.trim_end_matches('/'),
        ctx.repository
    );
    let mut pacing = Pacing::default();
    let (first_fetched, mut next_url) = match ci::conditional_get_paged(
        &first_url,
        credential.token(),
        cached.as_ref(),
        ctx.gate,
        &mut pacing,
        Some(ctx.cx.meter),
        WEBHOOKS_CALLER,
    ) {
        Ok(answer) => answer,
        Err(CiError::Status { status: 404, .. }) => {
            clear_webhook_validators(ctx.state, ctx.project);
            recovery.reset();
            tracing::warn!(
                event = "webhook_hook_missing_on_recovery",
                project = %ctx.project,
                hook_id
            );
            pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
            return false;
        }
        Err(err) => {
            let invalidated = handle_webhook_http_error(ctx, &err, true);
            pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
            if invalidated {
                recovery.reset();
            }
            return !invalidated;
        }
    };
    pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);

    let all_deliveries = match first_fetched {
        Fetched::Unchanged { .. } => recovery.cached_deliveries.clone().unwrap_or_default(),
        Fetched::Fresh { etag, body } => {
            let first_page: Vec<DeliverySummary> = match serde_json::from_str(&body) {
                Ok(items) => items,
                Err(error) => {
                    tracing::warn!(
                        event = "webhook_deliveries_parse_failed",
                        project = %ctx.project,
                        hook_id,
                        error = %error
                    );
                    return true;
                }
            };

            let horizon_cutoff = ctx
                .now
                .checked_sub(RECOVERY_HORIZON)
                .unwrap_or(Timestamp::UNIX_EPOCH);
            let mut all_deliveries = first_page;
            let mut last_page_len = all_deliveries.len();
            let mut reached_watermark = recovery
                .clean_watermark
                .is_some_and(|mark| all_deliveries.iter().any(|d| d.id <= mark));
            let mut past_horizon = all_deliveries
                .last()
                .and_then(DeliverySummary::delivered_at_ts)
                .is_some_and(|ts| ts < horizon_cutoff);

            let mut pages = 1usize;
            let mut pagination_complete = true;
            while let Some(url) = next_url.take() {
                if !should_fetch_next_delivery_page(
                    pages,
                    last_page_len,
                    reached_watermark,
                    past_horizon,
                ) {
                    break;
                }
                pages += 1;
                let mut page_pacing = Pacing::default();
                let (fetched, next) = match ci::conditional_get_paged(
                    &url,
                    credential.token(),
                    None,
                    ctx.gate,
                    &mut page_pacing,
                    Some(ctx.cx.meter),
                    WEBHOOKS_CALLER,
                ) {
                    Ok(answer) => answer,
                    Err(err) => {
                        handle_webhook_http_error(ctx, &err, false);
                        page_pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
                        pagination_complete = false;
                        break;
                    }
                };
                page_pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
                if let Fetched::Fresh { body, .. } = fetched {
                    match serde_json::from_str::<Vec<DeliverySummary>>(&body) {
                        Ok(page) => {
                            last_page_len = page.len();
                            reached_watermark = recovery
                                .clean_watermark
                                .is_some_and(|mark| page.iter().any(|d| d.id <= mark));
                            past_horizon = page
                                .last()
                                .and_then(DeliverySummary::delivered_at_ts)
                                .is_some_and(|ts| ts < horizon_cutoff);
                            all_deliveries.extend(page);
                        }
                        Err(error) => {
                            tracing::warn!(
                                event = "webhook_deliveries_parse_failed",
                                project = %ctx.project,
                                hook_id,
                                error = %error
                            );
                            pagination_complete = false;
                            break;
                        }
                    }
                }
                next_url = next;
            }

            if !pagination_complete {
                let retry_interval = if recovery.active_recovery {
                    ACTIVE_RECOVERY_INTERVAL
                } else {
                    RECOVERY_INTERVAL
                };
                recovery.next_check_at = ctx.now.checked_add(retry_interval).ok();
                return true;
            }

            if let Some(etag) = etag {
                let entry = CachedValidator {
                    etag,
                    body: String::new(),
                };
                if let Err(error) = validators.save(
                    ctx.project,
                    &BTreeMap::from([(WEBHOOK_DELIVERIES_KEY.to_owned(), Some(entry))]),
                ) {
                    tracing::warn!(
                        event = "webhook_deliveries_etag_save_failed",
                        project = %ctx.project,
                        error = %error
                    );
                }
            }
            all_deliveries
        }
    };

    let plan = plan_recovery(&all_deliveries, recovery, ctx.now);
    let clean = plan.redeliver.is_empty()
        && recovery.probe.is_none()
        && recovery.in_flight.is_empty()
        && !recovery.active_recovery
        && recovery.probe_backoff.is_none();
    recovery.cached_deliveries = Some(if clean { Vec::new() } else { all_deliveries });

    if plan.redeliver.is_empty() {
        return true;
    }

    let mut sent = 0usize;
    let mut planned = plan.redeliver.into_iter();
    while let Some((guid, delivery_id)) = planned.next() {
        let attempt_url = format!(
            "{}/repos/{}/hooks/{hook_id}/deliveries/{delivery_id}/attempts",
            ctx.api_url.trim_end_matches('/'),
            ctx.repository
        );
        let mut post_pacing = Pacing::default();
        match ci::post_no_body(
            &attempt_url,
            credential.token(),
            ctx.gate,
            &mut post_pacing,
            Some(ctx.cx.meter),
            WEBHOOKS_CALLER,
        ) {
            Ok(_) => {
                sent += 1;
                post_pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
            }
            Err(CiError::Status { status: 404, .. }) => {
                post_pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
                clear_webhook_validators(ctx.state, ctx.project);
                recovery.reset();
                return false;
            }
            Err(err) => {
                // Roll back the failed and any remaining unsent entries so the
                // next due check retries them even if GitHub answers 304.
                rollback_unsent_redeliveries(recovery, &guid, planned, ctx.now);
                let invalidated = handle_webhook_http_error(ctx, &err, true);
                post_pacing.hold(ctx.gate, ctx.project, ctx.repository, ctx.now);
                if invalidated {
                    recovery.reset();
                    return false;
                }
                break;
            }
        }
    }

    if sent > 0 {
        tracing::info!(
            event = "webhook_deliveries_redelivered",
            project = %ctx.project,
            hook_id,
            count = sent
        );
    }
    true
}

/// Whether another delivery-list page should be fetched during a recovery scan.
///
/// Pagination continues until the page cap, a short final page, the last clean
/// watermark, or GitHub's 72-hour retention horizon — never stopping merely
/// because the newest page contains only successes, which happens mid-drain
/// once 100+ redeliveries succeed while older failures still sit on page 2+.
fn should_fetch_next_delivery_page(
    pages: usize,
    last_page_len: usize,
    reached_watermark: bool,
    past_horizon: bool,
) -> bool {
    pages < MAX_DELIVERY_PAGES && last_page_len >= 100 && !reached_watermark && !past_horizon
}

/// Removes the failed redelivery and any subsequent unattempted entries from
/// `in_flight` and clears an unsent active probe so the next due check retries
/// cleanly even on a `304 Not Modified` delivery-list answer.
fn rollback_unsent_redeliveries(
    recovery: &mut DeliveryRecoveryState,
    failed_guid: &str,
    remaining: impl IntoIterator<Item = (String, u64)>,
    now: Timestamp,
) {
    recovery.in_flight.remove(failed_guid);
    for (rem_guid, _) in remaining {
        recovery.in_flight.remove(&rem_guid);
    }
    if let Some(probe) = recovery.probe.take_if(|p| p.guid == failed_guid) {
        recovery.probe_backoff = Some(probe.backoff);
        recovery.active_recovery = false;
        recovery.next_check_at = now.checked_add(probe.backoff).ok();
    }
}

/// Reports a webhook HTTP failure against the credential cache and returns
/// `true` if the stored webhook proof was invalidated (`403` permission loss).
fn handle_webhook_http_error(
    ctx: &WebhookStepContext<'_>,
    err: &CiError,
    record_permission_loss: bool,
) -> bool {
    if let Some(credentials) = &ctx.cx.wiring.github_credentials {
        match err {
            CiError::Status { status, .. } => {
                credentials.observe_http_status(
                    ctx.repository,
                    github::Operation::Webhooks,
                    *status,
                    false,
                );
            }
            CiError::RateLimited { status, .. } => {
                credentials.observe_http_status(
                    ctx.repository,
                    github::Operation::Webhooks,
                    *status,
                    true,
                );
            }
            _ => {}
        }
    }
    tracing::warn!(
        event = "webhook_recovery_request_failed",
        project = %ctx.project,
        error = %err
    );
    if record_permission_loss && matches!(err, CiError::Status { status: 403, .. }) {
        persist_proof(
            ctx.state,
            ctx.project,
            String::new(),
            &StoredHookProof::MissingPermission,
        );
        return true;
    }
    false
}

/// Distinct event names present in a hook list (test/diagnostic helper).
#[cfg(test)]
fn all_required_events() -> Vec<String> {
    REQUIRED_GITHUB_EVENTS
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn delivery(id: u64, guid: &str, at: &str, code: u16, redelivery: bool) -> DeliverySummary {
        DeliverySummary {
            id,
            guid: guid.to_owned(),
            delivered_at: Some(at.to_owned()),
            redelivery,
            status_code: Some(code),
        }
    }

    #[test]
    fn classify_hooks_distinguishes_connected_missing_events_inactive_and_absent() {
        let expected = vec!["https://in.example/hooks/inbound/project/demo/github".to_owned()];

        // Unrelated hook (whose URL must never leak into StoredHookProof).
        let other = RepoHook {
            id: 1,
            active: true,
            events: vec!["*".into()],
            config: RepoHookConfig {
                url: Some("https://secret-partner.example/hook?token=supersecret".into()),
            },
        };
        assert_eq!(
            classify_hooks(std::slice::from_ref(&other), &expected),
            StoredHookProof::NoMatchingHook {
                expected_url: expected[0].clone()
            }
        );

        let inactive = RepoHook {
            id: 2,
            active: false,
            events: all_required_events(),
            config: RepoHookConfig {
                url: Some("https://IN.EXAMPLE/hooks/inbound/project/demo/github/".into()),
            },
        };
        assert_eq!(
            classify_hooks(&[other.clone(), inactive.clone()], &expected),
            StoredHookProof::Inactive {
                hook_id: 2,
                expected_url: "https://IN.EXAMPLE/hooks/inbound/project/demo/github/".into(),
            }
        );

        let partial = RepoHook {
            id: 3,
            active: true,
            events: vec!["check_run".into(), "pull_request".into()],
            config: RepoHookConfig {
                url: Some(expected[0].clone()),
            },
        };
        match classify_hooks(&[inactive, partial], &expected) {
            StoredHookProof::MissingEvents {
                hook_id, missing, ..
            } => {
                assert_eq!(hook_id, 3);
                assert!(missing.contains(&"issues".to_owned()));
                assert!(!missing.contains(&"check_run".to_owned()));
            }
            other => panic!("expected MissingEvents, got {other:?}"),
        }

        let complete = RepoHook {
            id: 4,
            active: true,
            events: all_required_events(),
            config: RepoHookConfig {
                url: Some(expected[0].clone()),
            },
        };
        assert_eq!(
            classify_hooks(&[other, complete], &expected),
            StoredHookProof::Connected {
                hook_id: 4,
                url: expected[0].clone(),
                events: all_required_events(),
            }
        );
    }

    #[test]
    fn wildcard_event_hook_satisfies_all_required_events() {
        let expected = vec!["https://in.example/hooks/inbound/project/demo/github".to_owned()];
        let hook = RepoHook {
            id: 9,
            active: true,
            events: vec!["*".into()],
            config: RepoHookConfig {
                url: Some(expected[0].clone()),
            },
        };
        assert!(matches!(
            classify_hooks(&[hook], &expected),
            StoredHookProof::Connected { hook_id: 9, .. }
        ));
    }

    #[test]
    fn plan_recovery_probes_first_then_drains_oldest_first_and_skips_succeeded_and_413() {
        let mut state = DeliveryRecoveryState::default();
        let t0 = ts("2030-01-10T12:00:00Z");

        // Three failed deliveries (newest first) + one 413 oversized + one already redelivered OK.
        let deliveries = vec![
            delivery(15, "g-oversized", "2030-01-10T11:55:00Z", 413, false),
            delivery(14, "g-fail-3", "2030-01-10T11:50:00Z", 502, false),
            delivery(13, "g-fail-2", "2030-01-10T11:40:00Z", 502, false),
            delivery(12, "g-ok", "2030-01-10T11:35:00Z", 202, true),
            delivery(11, "g-ok", "2030-01-10T11:30:00Z", 502, false),
            delivery(10, "g-fail-1", "2030-01-10T11:20:00Z", 0, false),
        ];

        // Newest delivery failed and multiple unresolved exist -> send 1 probe (oldest / fewest failures).
        let probe_plan = plan_recovery(&deliveries, &mut state, t0);
        assert_eq!(probe_plan.redeliver, vec![("g-fail-1".into(), 10)]);
        assert!(state.probe.is_some());
        assert!(state.active_recovery);

        // One minute later: probe succeeded (id 16 -> 202) -> drain remaining oldest-first!
        let mut after_probe = vec![delivery(16, "g-fail-1", "2030-01-10T12:00:30Z", 202, true)];
        after_probe.extend(deliveries);
        let t1 = ts("2030-01-10T12:01:00Z");
        let drain_plan = plan_recovery(&after_probe, &mut state, t1);
        assert_eq!(
            drain_plan.redeliver,
            vec![("g-fail-2".into(), 13), ("g-fail-3".into(), 14)]
        );
        assert!(state.probe.is_none());

        // Once those succeed, recovery settles clean and advances watermark.
        let mut all_ok = vec![
            delivery(18, "g-fail-3", "2030-01-10T12:01:30Z", 202, true),
            delivery(17, "g-fail-2", "2030-01-10T12:01:20Z", 202, true),
        ];
        all_ok.extend(after_probe);
        let t2 = ts("2030-01-10T12:02:00Z");
        let done_plan = plan_recovery(&all_ok, &mut state, t2);
        assert!(done_plan.redeliver.is_empty());
        assert_eq!(state.clean_watermark, Some(18));
        assert!(!state.active_recovery);
        assert_eq!(state.next_check_at, Some(ts("2030-01-10T12:07:00Z")));
    }

    #[test]
    fn failing_probe_backs_off_exponentially_and_rotates_guid() {
        let mut state = DeliveryRecoveryState::default();
        let t0 = ts("2030-01-10T12:00:00Z");
        let initial = vec![
            delivery(21, "g-b", "2030-01-10T11:55:00Z", 502, false),
            delivery(20, "g-a", "2030-01-10T11:50:00Z", 502, false),
        ];

        // First probe picks g-a (oldest).
        let p1 = plan_recovery(&initial, &mut state, t0);
        assert_eq!(p1.redeliver, vec![("g-a".into(), 20)]);

        // Probe fails (id 22 -> 502): backoff doubles from 5m to 10m.
        let mut after_fail = vec![delivery(22, "g-a", "2030-01-10T12:00:30Z", 502, true)];
        after_fail.extend(initial);
        let t1 = ts("2030-01-10T12:01:00Z");
        let p2 = plan_recovery(&after_fail, &mut state, t1);
        assert!(p2.redeliver.is_empty());
        assert_eq!(state.next_check_at, Some(ts("2030-01-10T12:11:00Z")));

        // Next check after backoff rotates to g-b (1 failure vs g-a's 2 failures).
        let t2 = ts("2030-01-10T12:11:00Z");
        let p3 = plan_recovery(&after_fail, &mut state, t2);
        assert_eq!(p3.redeliver, vec![("g-b".into(), 21)]);
    }

    #[test]
    fn single_failure_redelivers_immediately_and_respects_in_flight_grace() {
        let mut state = DeliveryRecoveryState::default();
        let t0 = ts("2030-01-10T12:00:00Z");
        let deliveries = vec![delivery(30, "g-one", "2030-01-10T11:59:00Z", 502, false)];

        let p1 = plan_recovery(&deliveries, &mut state, t0);
        assert_eq!(p1.redeliver, vec![("g-one".into(), 30)]);

        // 1 minute later (still inside 2m grace): no duplicate POST.
        let p2 = plan_recovery(&deliveries, &mut state, ts("2030-01-10T12:01:00Z"));
        assert!(p2.redeliver.is_empty());

        // 3 minutes later (past grace, still no new attempt): eligible again.
        let p3 = plan_recovery(&deliveries, &mut state, ts("2030-01-10T12:03:00Z"));
        assert_eq!(p3.redeliver, vec![("g-one".into(), 30)]);
    }

    #[test]
    fn single_failing_delivery_backs_off_exponentially_over_hour_outage() {
        let mut state = DeliveryRecoveryState::default();
        let start = ts("2030-01-10T12:00:00Z");
        let mut next_id = 40u64;
        let mut deliveries = vec![delivery(
            next_id,
            "g-single",
            "2030-01-10T11:59:00Z",
            502,
            false,
        )];
        let mut list_reads = 0usize;
        let mut redeliveries = 0usize;

        for minute in 0..60i64 {
            let now = start
                .checked_add(SignedDuration::from_mins(minute))
                .unwrap();
            if !should_check_deliveries(&state, now, false) {
                continue;
            }
            list_reads += 1;
            let plan = plan_recovery(&deliveries, &mut state, now);
            for (guid, _) in plan.redeliver {
                redeliveries += 1;
                next_id += 1;
                // Simulate the ingress still rejecting with 502 right after the POST.
                let failed_at = now
                    .checked_add(SignedDuration::from_secs(10))
                    .unwrap()
                    .to_string();
                deliveries.insert(0, delivery(next_id, &guid, &failed_at, 502, true));
            }
        }

        assert_eq!(redeliveries, 3, "expected 5m -> 10m -> 20m backoff probes");
        assert_eq!(list_reads, 6, "list reads must stay well below 12/hour");
        assert_eq!(state.probe_backoff, Some(SignedDuration::from_mins(30)));
        assert_eq!(state.next_check_at, Some(ts("2030-01-10T13:03:00Z")));
    }

    #[test]
    fn rollback_unsent_redeliveries_clears_probe_and_remaining_batch_for_retry() {
        let mut state = DeliveryRecoveryState::default();
        let t0 = ts("2030-01-10T12:00:00Z");
        let deliveries = vec![
            delivery(51, "g-b", "2030-01-10T11:55:00Z", 502, false),
            delivery(50, "g-a", "2030-01-10T11:50:00Z", 502, false),
        ];

        // Probe POST fails before reaching GitHub: rollback must clear probe
        // and in-flight while preserving the backoff interval so the next due
        // check retries cleanly on the unchanged delivery list.
        let probe = plan_recovery(&deliveries, &mut state, t0);
        assert_eq!(probe.redeliver, vec![("g-a".into(), 50)]);
        rollback_unsent_redeliveries(&mut state, "g-a", std::iter::empty(), t0);
        assert!(state.probe.is_none());
        assert!(state.in_flight.is_empty());
        assert_eq!(state.next_check_at, Some(ts("2030-01-10T12:05:00Z")));

        let retry = plan_recovery(&deliveries, &mut state, ts("2030-01-10T12:05:00Z"));
        assert_eq!(retry.redeliver, vec![("g-a".into(), 50)]);

        // Drain POST fails on the first item of a multi-item batch: both the
        // failed entry and remaining unattempted entries leave in_flight.
        let mut drain_state = DeliveryRecoveryState::default();
        let healthy = vec![
            delivery(52, "g-ok", "2030-01-10T11:56:00Z", 202, false),
            delivery(51, "g-b", "2030-01-10T11:55:00Z", 502, false),
            delivery(50, "g-a", "2030-01-10T11:50:00Z", 502, false),
        ];
        let drain = plan_recovery(&healthy, &mut drain_state, t0);
        assert_eq!(
            drain.redeliver,
            vec![("g-a".into(), 50), ("g-b".into(), 51)]
        );
        let mut iter = drain.redeliver.into_iter();
        let (first_guid, _) = iter.next().unwrap();
        rollback_unsent_redeliveries(&mut drain_state, &first_guid, iter, t0);
        assert!(drain_state.in_flight.is_empty());
        let retry_drain = plan_recovery(&healthy, &mut drain_state, ts("2030-01-10T12:01:00Z"));
        assert_eq!(
            retry_drain.redeliver,
            vec![("g-a".into(), 50), ("g-b".into(), 51)]
        );
    }

    #[test]
    fn recover_deliveries_drains_125_item_multi_page_backlog_past_successful_first_page() {
        use std::collections::BTreeSet;

        use instrukt_core::config::Env;
        use instrukt_core::home::Home;
        use instrukt_test_support::github::{FakeGitHub, WebhookDeliverySeed, WebhookSeed};
        use jiff::tz::TimeZone;

        use crate::interfaces::{GitHubCredentials, RunnerWiring};

        struct FakeCreds(String);
        impl GitHubCredentials for FakeCreds {
            fn credential(
                &self,
                _repository: &str,
                _operation: github::Operation,
                now: Timestamp,
            ) -> Result<Arc<github::Credential>, github::AppError> {
                let expires = now
                    .checked_add(SignedDuration::from_hours(1))
                    .unwrap_or(now);
                Ok(Arc::new(github::Credential::new(
                    self.0.clone(),
                    github::Bot {
                        id: 1,
                        node_id: "MDQ6VXNlcjE=".into(),
                        login: "instrukt[bot]".into(),
                    },
                    expires,
                )))
            }

            fn observe_http_status(
                &self,
                _repository: &str,
                _operation: github::Operation,
                _status: u16,
                _rate_limited: bool,
            ) {
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let project = ProjectSlug::parse("demo").unwrap();
        let project_config = Configuration::load_global(&home).unwrap();
        let env = Env::default();
        let tz = TimeZone::UTC;
        let gh = FakeGitHub::start(|error| panic!("fake github error: {error}")).unwrap();
        let api_url = gh.url();
        gh.add_repo("acme/demo").unwrap();
        let token = gh.issue_token(1).unwrap();
        let wiring = RunnerWiring {
            github_credentials: Some(Arc::new(FakeCreds(token))),
            ..RunnerWiring::default()
        };
        let reports = crate::review::ProposalReports::default();
        let meter = instrukt_outside::CallMeter::new();
        let cx = RunnerContext {
            home: &home,
            env: &env,
            tz: &tz,
            wiring: &wiring,
            reports: &reports,
            meter: &meter,
        };
        gh.seed_webhook(
            "acme/demo",
            WebhookSeed {
                id: 88,
                active: true,
                url: "https://in.example/hooks/inbound/project/demo/github".into(),
                events: REQUIRED_GITHUB_EVENTS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            },
        )
        .unwrap();

        let clock_cell = Arc::new(std::sync::Mutex::new(ts("2030-01-10T12:00:00Z")));
        let clock_for_gate = Arc::clone(&clock_cell);
        let gate_clock: Arc<dyn Fn() -> Timestamp + Send + Sync> =
            Arc::new(move || *clock_for_gate.lock().unwrap());
        let gate = instrukt_outside::Gate::new(
            gate_clock,
            Arc::new(std::time::Instant::now),
            instrukt_outside::Report::log(),
        );

        let mut recovery = DeliveryRecoveryState::default();
        let run_at = |now_str: &str, recovery: &mut DeliveryRecoveryState| {
            let now = ts(now_str);
            *clock_cell.lock().unwrap() = now;
            let clock_fn = || now;
            let ctx = WebhookStepContext {
                cx: &cx,
                state: &state,
                gate: &gate,
                clock: &clock_fn,
                project: &project,
                project_config: &project_config,
                api_url: &api_url,
                repository: "acme/demo",
                events_admitted: true,
                ingress_url: Some("https://in.example"),
                is_reacting_computer: true,
                service: true,
                sweep: false,
                ping_received: false,
                now,
            };
            assert!(recover_deliveries(&ctx, 88, recovery));
        };

        // Initial empty delivery history leaves `clean_watermark == None`.
        run_at("2030-01-10T12:00:00Z", &mut recovery);
        assert_eq!(recovery.clean_watermark, None);

        // Seed 125 distinct failed deliveries (1001..=1125), one already
        // recovered guid (998/999), and one newest permanent 413 control (1126).
        let mut seeded = Vec::with_capacity(128);
        seeded.push(WebhookDeliverySeed {
            id: 1126,
            guid: "oversized-413".into(),
            delivered_at: "2030-01-10T12:04:55Z".into(),
            redelivery: false,
            status_code: 413,
            event: "check_run".into(),
            replay: None,
        });
        for i in (1u64..=125).rev() {
            let secs = (i * 2) as i64;
            let at = ts("2030-01-10T12:00:10Z")
                .checked_add(SignedDuration::from_secs(secs))
                .unwrap()
                .to_string();
            seeded.push(WebhookDeliverySeed {
                id: 1000 + i,
                guid: format!("lost-guid-{i:03}"),
                delivered_at: at,
                redelivery: false,
                status_code: 502,
                event: "check_run".into(),
                replay: None,
            });
        }
        seeded.push(WebhookDeliverySeed {
            id: 999,
            guid: "already-ok".into(),
            delivered_at: "2030-01-10T12:00:05Z".into(),
            redelivery: true,
            status_code: 202,
            event: "check_run".into(),
            replay: None,
        });
        seeded.push(WebhookDeliverySeed {
            id: 998,
            guid: "already-ok".into(),
            delivered_at: "2030-01-10T12:00:02Z".into(),
            redelivery: false,
            status_code: 502,
            event: "check_run".into(),
            replay: None,
        });
        gh.set_webhook_deliveries("acme/demo", 88, seeded).unwrap();

        // Round 1 (12:05): probe 1 oldest delivery (1001).
        run_at("2030-01-10T12:05:00Z", &mut recovery);
        assert_eq!(
            gh.redelivered_webhook_ids("acme/demo", 88).unwrap().len(),
            1
        );

        // Round 2 (12:06): probe succeeded -> drain next 50 (total 51).
        run_at("2030-01-10T12:06:00Z", &mut recovery);
        assert_eq!(
            gh.redelivered_webhook_ids("acme/demo", 88).unwrap().len(),
            51
        );

        // Round 3 (12:07): drain next 50 (total 101). Page 1 is now 100% 202 successes!
        run_at("2030-01-10T12:07:00Z", &mut recovery);
        assert_eq!(
            gh.redelivered_webhook_ids("acme/demo", 88).unwrap().len(),
            101
        );

        // Round 4 (12:08): MUST still paginate past the all-success first page
        // and drain all remaining 24 failures (1102..=1125 -> total 125).
        run_at("2030-01-10T12:08:00Z", &mut recovery);
        let redelivered = gh.redelivered_webhook_ids("acme/demo", 88).unwrap();
        let expected: BTreeSet<u64> = (1001..=1125).collect();
        let actual: BTreeSet<u64> = redelivered.iter().copied().collect();
        assert_eq!(redelivered.len(), 125, "each failed guid retried once");
        assert_eq!(actual, expected, "every failed id 1001..=1125 recovered");

        // Round 5 (12:09): all 125 succeeded -> settles clean watermark.
        run_at("2030-01-10T12:09:00Z", &mut recovery);
        assert!(recovery.clean_watermark.is_some());
        assert!(!recovery.active_recovery);
        assert_eq!(
            gh.redelivered_webhook_ids("acme/demo", 88).unwrap().len(),
            125
        );

        // Round 6 (12:14): idle check returns 304 Not Modified with zero POSTs.
        let before_idle = gh.requests().unwrap().len();
        run_at("2030-01-10T12:14:00Z", &mut recovery);
        let idle_reqs: Vec<(String, u16)> = gh.requests().unwrap()[before_idle..]
            .iter()
            .map(|r| (r.path.clone(), r.status))
            .collect();
        assert_eq!(
            idle_reqs,
            vec![("/repos/acme/demo/hooks/88/deliveries".to_owned(), 304)]
        );
    }
}
