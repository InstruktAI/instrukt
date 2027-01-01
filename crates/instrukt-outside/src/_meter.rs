//! Host-made outside-call meter (`project/instrukt/design/architecture/outside-gate`,
//! Counting calls): counts every request sent to an outside service per hour,
//! service, scope, resource, caller, and charged-or-not, and records
//! service-reported allowance marks once remaining capacity falls within
//! [`ALLOWANCE_ALERT_DIVISOR`].
//!
//! Counting never holds a call: state is locked only for nanosecond in-memory
//! updates after a response or transport failure returns, never across I/O.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use http::HeaderMap;
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// Denominator for the remaining-allowance alert threshold (`remaining * N <= limit`).
const ALLOWANCE_ALERT_DIVISOR: u64 = 5;

/// What a call spent and which part of instrukt decided to make it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallKey {
    /// Outside service name the operator recognises (e.g. `github`, `slack`, `s3`, `llm`, `mcp`).
    pub service: String,
    /// Allowance scope (such as API origin, account, or bucket scope).
    pub scope: String,
    /// Stable caller identity (runner loop/pass name or CLI command path).
    pub caller: String,
}

impl CallKey {
    pub fn new(
        service: impl Into<String>,
        scope: impl Into<String>,
        caller: impl Into<String>,
    ) -> Self {
        Self {
            service: service.into(),
            scope: scope.into(),
            caller: caller.into(),
        }
    }
}

/// Service-documented rule deciding which answers are not charged against an
/// allowance (`sdlc/policy/outside-call-cost`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChargeRule {
    /// Every request (including 304 or transport failure after sending) counts as charged.
    AllCharged,
    /// Authorized GitHub REST/GraphQL: an authorized conditional `304 Not Modified`
    /// answer is uncharged; every other status or transport failure after sending is charged.
    GitHub,
    /// Unauthenticated GitHub REST: parses `x-ratelimit-*` allowance headers,
    /// while counting every status (including `304 Not Modified`) as charged per
    /// GitHub's conditional-request documentation.
    GitHubUnauthenticated,
    /// Cloudflare v4 API: every request is charged; parses IETF `ratelimit` /
    /// `ratelimit-policy` headers (`"policy";r=<remaining>;t=<reset_secs>` and
    /// `"policy";q=<quota>;w=<window_secs>`) when present.
    Cloudflare,
}

impl ChargeRule {
    /// Whether an HTTP response with `status` is charged under this rule.
    pub const fn is_charged(self, status: u16) -> bool {
        match self {
            Self::AllCharged | Self::GitHubUnauthenticated | Self::Cloudflare => true,
            Self::GitHub => status != 304,
        }
    }
}

/// One accumulated hourly count row ready to hand over to runner's store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallBucket {
    pub hour_utc: String,
    pub service: String,
    pub scope: String,
    pub resource: String,
    pub caller: String,
    pub charged: bool,
    pub count: u64,
}

/// One service-reported allowance window observed within the alert threshold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowanceMark {
    pub service: String,
    pub scope: String,
    pub resource: String,
    pub reset_at: String,
    pub limit_total: u64,
    pub remaining: u64,
    pub trigger_caller: String,
    pub marked_at: String,
}

/// One drained batch of counts and nearing-end allowance marks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MeterSnapshot {
    pub counts: Vec<CallBucket>,
    pub allowances: Vec<AllowanceMark>,
}

impl MeterSnapshot {
    pub fn is_empty(&self) -> bool {
        self.counts.is_empty() && self.allowances.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct BucketKey {
    hour_utc: String,
    service: String,
    scope: String,
    resource: String,
    caller: String,
    charged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AllowanceKey {
    service: String,
    scope: String,
    resource: String,
    reset_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AllowanceValue {
    limit_total: u64,
    remaining: u64,
    trigger_caller: String,
    marked_at: String,
}

#[derive(Default)]
struct MeterState {
    counts: BTreeMap<BucketKey, u64>,
    allowances: BTreeMap<AllowanceKey, AllowanceValue>,
}

struct MeterInner {
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    state: Mutex<MeterState>,
}

/// Host-made, cloneable handle for counting outside-service calls in one process.
#[derive(Clone)]
pub struct CallMeter {
    inner: Arc<MeterInner>,
}

impl fmt::Debug for CallMeter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallMeter").finish_non_exhaustive()
    }
}

impl Default for CallMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl CallMeter {
    /// Creates a meter using the host wall clock (`Timestamp::now`).
    pub fn new() -> Self {
        Self::with_clock(Arc::new(Timestamp::now))
    }

    /// Creates a meter using a caller-supplied host clock (honoring `INSTRUKT_NOW`
    /// or deterministic test clocks).
    pub fn with_clock(clock: Arc<dyn Fn() -> Timestamp + Send + Sync>) -> Self {
        Self {
            inner: Arc::new(MeterInner {
                clock,
                state: Mutex::new(MeterState::default()),
            }),
        }
    }

    /// Current timestamp on this meter's host clock.
    pub fn now(&self) -> Timestamp {
        (self.inner.clock)()
    }

    /// Returns whether no counts or allowance marks are buffered.
    pub fn is_empty(&self) -> bool {
        let state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.counts.is_empty() && state.allowances.is_empty()
    }

    /// Records one completed HTTP response (from `reqwest` or raw `octocrab` `http::Response`).
    pub fn record_http_response(
        &self,
        key: &CallKey,
        rule: ChargeRule,
        status: u16,
        headers: &HeaderMap,
        now: Timestamp,
    ) {
        let charged = rule.is_charged(status);
        let (resource, allowance) = match rule {
            ChargeRule::GitHub | ChargeRule::GitHubUnauthenticated => {
                parse_github_allowance(headers, &key.caller, now)
            }
            ChargeRule::Cloudflare => parse_cloudflare_allowance(headers, &key.caller, now),
            ChargeRule::AllCharged => (String::new(), None),
        };
        let hour_utc = format_hour_utc(now);
        let bucket = BucketKey {
            hour_utc,
            service: key.service.clone(),
            scope: key.scope.clone(),
            resource: resource.clone(),
            caller: key.caller.clone(),
            charged,
        };
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let counter = state.counts.entry(bucket).or_insert(0);
        *counter = counter.saturating_add(1);
        if let Some((reset_at, value)) = allowance {
            let mark_key = AllowanceKey {
                service: key.service.clone(),
                scope: key.scope.clone(),
                resource,
                reset_at,
            };
            merge_allowance(&mut state.allowances, mark_key, value);
        }
    }

    /// Records a transport failure after sending (always charged, unnamed resource).
    pub fn record_transport_failure(&self, key: &CallKey, now: Timestamp) {
        self.record_call(key, "", true, now);
    }

    /// Records opening or renewing a long-lived connection (WebSocket / stream).
    pub fn record_connection_open(&self, key: &CallKey, now: Timestamp) {
        self.record_call(key, "", true, now);
    }

    /// Records one request directly (for SDK hooks such as Slack Web API or AWS S3).
    pub fn record_call(&self, key: &CallKey, resource: &str, charged: bool, now: Timestamp) {
        let bucket = BucketKey {
            hour_utc: format_hour_utc(now),
            service: key.service.clone(),
            scope: key.scope.clone(),
            resource: resource.to_owned(),
            caller: key.caller.clone(),
            charged,
        };
        let mut state = self
            .inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let counter = state.counts.entry(bucket).or_insert(0);
        *counter = counter.saturating_add(1);
    }

    /// Drains all buffered counts and allowance marks, resetting the in-process buffer.
    pub fn drain(&self) -> MeterSnapshot {
        let taken = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *state)
        };
        let counts = taken
            .counts
            .into_iter()
            .map(|(k, count)| CallBucket {
                hour_utc: k.hour_utc,
                service: k.service,
                scope: k.scope,
                resource: k.resource,
                caller: k.caller,
                charged: k.charged,
                count,
            })
            .collect();
        let allowances = taken
            .allowances
            .into_iter()
            .map(|(k, v)| AllowanceMark {
                service: k.service,
                scope: k.scope,
                resource: k.resource,
                reset_at: k.reset_at,
                limit_total: v.limit_total,
                remaining: v.remaining,
                trigger_caller: v.trigger_caller,
                marked_at: v.marked_at,
            })
            .collect();
        MeterSnapshot { counts, allowances }
    }
}

/// Formats `ts` as RFC 3339 UTC truncated to the hour (`YYYY-MM-DDTHH:00:00Z`).
pub fn format_hour_utc(ts: Timestamp) -> String {
    let dt = ts.to_zoned_datetime(TimeZone::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:00:00Z",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour()
    )
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    header_str(headers, name)?.parse::<u64>().ok()
}

fn header_i64(headers: &HeaderMap, name: &str) -> Option<i64> {
    header_str(headers, name)?.parse::<i64>().ok()
}

/// The limit, the remaining count and the reset moment of the allowance a
/// GitHub answer counted against, when what remains meets
/// [`ALLOWANCE_ALERT_DIVISOR`].
fn github_allowance_near_end(headers: &HeaderMap) -> Option<(u64, u64, Timestamp)> {
    let limit_total = header_u64(headers, "x-ratelimit-limit")?;
    let remaining = header_u64(headers, "x-ratelimit-remaining")?;
    let reset = Timestamp::from_second(header_i64(headers, "x-ratelimit-reset")?).ok()?;
    (limit_total > 0 && remaining.saturating_mul(ALLOWANCE_ALERT_DIVISOR) <= limit_total)
        .then_some((limit_total, remaining, reset))
}

/// The moment the allowance a GitHub answer counted against is whole again,
/// when that answer says a fifth or less of it remains: until then a caller
/// whose calls can wait leaves the rest to those that cannot.
pub fn github_allowance_low_until(headers: &HeaderMap) -> Option<Timestamp> {
    github_allowance_near_end(headers).map(|(_, _, reset)| reset)
}

/// Extracts GitHub's `x-ratelimit-*` headers and marks the allowance window
/// when remaining capacity meets [`ALLOWANCE_ALERT_DIVISOR`].
fn parse_github_allowance(
    headers: &HeaderMap,
    caller: &str,
    now: Timestamp,
) -> (String, Option<(String, AllowanceValue)>) {
    let resource = header_str(headers, "x-ratelimit-resource")
        .unwrap_or("")
        .to_owned();
    let Some((limit_total, remaining, reset_ts)) = github_allowance_near_end(headers) else {
        return (resource, None);
    };
    let mark = AllowanceValue {
        limit_total,
        remaining,
        trigger_caller: caller.to_owned(),
        marked_at: now.to_string(),
    };
    (resource, Some((reset_ts.to_string(), mark)))
}

/// Extracts Cloudflare's IETF `ratelimit` / `ratelimit-policy` headers
/// (`"default";r=<remaining>;t=<seconds>` and `"default";q=<limit>;w=<seconds>`)
/// and marks the allowance window when remaining capacity meets
/// [`ALLOWANCE_ALERT_DIVISOR`].
fn parse_cloudflare_allowance(
    headers: &HeaderMap,
    caller: &str,
    now: Timestamp,
) -> (String, Option<(String, AllowanceValue)>) {
    let Some(rl) = header_str(headers, "ratelimit") else {
        return (String::new(), None);
    };
    let Some(policy) = header_str(headers, "ratelimit-policy") else {
        return (String::new(), None);
    };
    let (resource, remaining, reset_delta) = parse_ietf_ratelimit(rl);
    let (_, limit_total, _) = parse_ietf_ratelimit(policy);
    let (Some(limit_total), Some(remaining), Some(reset_delta)) =
        (limit_total, remaining, reset_delta)
    else {
        return (resource, None);
    };
    let Ok(delta) = i64::try_from(reset_delta) else {
        return (resource, None);
    };
    let Some(reset_secs) = now.as_second().checked_add(delta) else {
        return (resource, None);
    };
    let Ok(reset_ts) = Timestamp::from_second(reset_secs) else {
        return (resource, None);
    };
    if limit_total == 0 || remaining.saturating_mul(ALLOWANCE_ALERT_DIVISOR) > limit_total {
        return (resource, None);
    }
    let mark = AllowanceValue {
        limit_total,
        remaining,
        trigger_caller: caller.to_owned(),
        marked_at: now.to_string(),
    };
    (resource, Some((reset_ts.to_string(), mark)))
}

/// Parses `"policy";r=120;t=45` or `"policy";q=1200;w=300` into `(policy, r_or_q, t_or_w)`.
fn parse_ietf_ratelimit(raw: &str) -> (String, Option<u64>, Option<u64>) {
    let first_item = raw.split(',').next().unwrap_or(raw).trim();
    let mut parts = first_item.split(';');
    let resource = parts
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches('"')
        .to_owned();
    let mut count = None;
    let mut seconds = None;
    for param in parts {
        let Some((k, v)) = param.trim().split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim().parse::<u64>().ok();
        match key {
            "r" | "q" => count = val,
            "t" | "w" => seconds = val,
            _ => {}
        }
    }
    (resource, count, seconds)
}

fn merge_allowance(
    map: &mut BTreeMap<AllowanceKey, AllowanceValue>,
    key: AllowanceKey,
    incoming: AllowanceValue,
) {
    match map.get_mut(&key) {
        Some(existing) => {
            if incoming.remaining < existing.remaining {
                existing.remaining = incoming.remaining;
                existing.limit_total = incoming.limit_total;
                existing.trigger_caller = incoming.trigger_caller;
                existing.marked_at = incoming.marked_at;
            }
        }
        None => {
            map.insert(key, incoming);
        }
    }
}

#[cfg(test)]
mod tests {
    use http::{HeaderMap, HeaderValue};

    use super::*;

    fn ts(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn gh_headers(limit: u64, remaining: u64, reset: i64, resource: &str) -> HeaderMap {
        let mut map = HeaderMap::new();
        map.insert(
            "x-ratelimit-limit",
            HeaderValue::from_str(&limit.to_string()).unwrap(),
        );
        map.insert(
            "x-ratelimit-remaining",
            HeaderValue::from_str(&remaining.to_string()).unwrap(),
        );
        map.insert(
            "x-ratelimit-reset",
            HeaderValue::from_str(&reset.to_string()).unwrap(),
        );
        if !resource.is_empty() {
            map.insert(
                "x-ratelimit-resource",
                HeaderValue::from_str(resource).unwrap(),
            );
        }
        map
    }

    #[test]
    fn github_304_is_uncharged_while_200_403_500_and_transport_failures_are_charged() {
        let meter = CallMeter::new();
        let key = CallKey::new("github", "https://api.github.com", "runner.ci");
        let now = ts("2026-12-08T14:37:12Z");
        let core = gh_headers(5000, 4900, 1_796_744_400, "core");

        meter.record_http_response(&key, ChargeRule::GitHub, 304, &core, now);
        meter.record_http_response(&key, ChargeRule::GitHub, 200, &core, now);
        meter.record_http_response(&key, ChargeRule::GitHub, 403, &core, now);
        meter.record_http_response(&key, ChargeRule::GitHub, 500, &core, now);
        meter.record_transport_failure(&key, now);

        let snap = meter.drain();
        assert!(snap.allowances.is_empty());
        assert_eq!(
            snap.counts,
            vec![
                CallBucket {
                    hour_utc: "2026-12-08T14:00:00Z".into(),
                    service: "github".into(),
                    scope: "https://api.github.com".into(),
                    resource: String::new(),
                    caller: "runner.ci".into(),
                    charged: true,
                    count: 1,
                },
                CallBucket {
                    hour_utc: "2026-12-08T14:00:00Z".into(),
                    service: "github".into(),
                    scope: "https://api.github.com".into(),
                    resource: "core".into(),
                    caller: "runner.ci".into(),
                    charged: false,
                    count: 1,
                },
                CallBucket {
                    hour_utc: "2026-12-08T14:00:00Z".into(),
                    service: "github".into(),
                    scope: "https://api.github.com".into(),
                    resource: "core".into(),
                    caller: "runner.ci".into(),
                    charged: true,
                    count: 3,
                },
            ]
        );
        assert!(meter.drain().is_empty());
    }

    #[test]
    fn unauthenticated_github_304_counts_as_charged_and_parses_allowance() {
        let meter = CallMeter::new();
        let key = CallKey::new("github", "https://api.github.com", "runner.self_update");
        let now = ts("2026-12-08T14:05:00Z");
        let headers = gh_headers(60, 10, 1_796_744_400, "core");

        meter.record_http_response(&key, ChargeRule::GitHubUnauthenticated, 304, &headers, now);

        let snap = meter.drain();
        assert_eq!(snap.counts.len(), 1);
        assert!(snap.counts[0].charged);
        assert_eq!(snap.counts[0].resource, "core");
        assert_eq!(snap.allowances.len(), 1);
        assert_eq!(snap.allowances[0].remaining, 10);
    }

    #[test]
    fn all_charged_rule_charges_304_responses_and_ignores_allowance_headers() {
        let meter = CallMeter::new();
        let key = CallKey::new("llm", "https://llm.example", "is-safe");
        let now = ts("2026-12-08T14:05:00Z");
        let headers = gh_headers(100, 5, 1_796_744_400, "core");

        meter.record_http_response(&key, ChargeRule::AllCharged, 304, &headers, now);

        let snap = meter.drain();
        assert!(snap.allowances.is_empty());
        assert_eq!(snap.counts.len(), 1);
        assert!(snap.counts[0].charged);
        assert_eq!(snap.counts[0].resource, "");
        assert_eq!(snap.counts[0].count, 1);
    }

    #[test]
    fn github_allowance_marks_at_exact_twenty_percent_threshold_and_tracks_minimum_remaining() {
        let meter = CallMeter::new();
        let key_a = CallKey::new("github", "https://api.github.com", "runner.ci");
        let key_b = CallKey::new("github", "https://api.github.com", "runner.reflection");
        let now = ts("2026-12-08T14:20:00Z");
        let reset = 1_796_744_400;

        // 1001/5000 = 20.02% -> NOT nearing end.
        let above = gh_headers(5000, 1001, reset, "core");
        meter.record_http_response(&key_a, ChargeRule::GitHub, 200, &above, now);
        assert!(meter.drain().allowances.is_empty());

        // 1000/5000 = exact 20.00% -> MUST mark nearing end.
        let at_threshold = gh_headers(5000, 1000, reset, "core");
        meter.record_http_response(&key_a, ChargeRule::GitHub, 200, &at_threshold, now);

        // Lower remaining in the same window replaces remaining + trigger_caller.
        let lower = gh_headers(5000, 850, reset, "core");
        let later = ts("2026-12-08T14:21:00Z");
        meter.record_http_response(&key_b, ChargeRule::GitHub, 200, &lower, later);

        let snap = meter.drain();
        assert_eq!(snap.allowances.len(), 1);
        let mark = &snap.allowances[0];
        assert_eq!(mark.service, "github");
        assert_eq!(mark.scope, "https://api.github.com");
        assert_eq!(mark.resource, "core");
        assert_eq!(
            mark.reset_at,
            Timestamp::from_second(reset).unwrap().to_string()
        );
        assert_eq!(mark.limit_total, 5000);
        assert_eq!(mark.remaining, 850);
        assert_eq!(mark.trigger_caller, "runner.reflection");
        assert_eq!(mark.marked_at, later.to_string());
    }

    #[test]
    fn connection_open_records_one_charged_call_and_drain_resets_buffer() {
        let meter = CallMeter::new();
        let key = CallKey::new("slack", "acme/default", "company.connector.slack");
        let now = ts("2026-12-08T14:59:59Z");

        assert!(meter.is_empty());
        meter.record_connection_open(&key, now);
        assert!(!meter.is_empty());

        let snap = meter.drain();
        assert!(meter.is_empty());
        assert_eq!(snap.counts.len(), 1);
        assert_eq!(snap.counts[0].hour_utc, "2026-12-08T14:00:00Z");
        assert!(snap.counts[0].charged);
        assert_eq!(snap.counts[0].count, 1);
    }

    #[test]
    fn cloudflare_allowance_parses_ietf_ratelimit_headers_within_threshold() {
        let meter = CallMeter::new();
        let key = CallKey::new(
            "cloudflare",
            "https://api.cloudflare.com",
            "ingress.provision",
        );
        let t1 = ts("2026-12-20T14:00:00.123456789Z");
        let t2 = ts("2026-12-20T14:00:00.987654321Z");
        let t3 = ts("2026-12-20T14:00:01.250000000Z");

        for (now, rem, reset_delta) in [(t1, 200, 120), (t2, 199, 120), (t3, 198, 119)] {
            let mut headers = HeaderMap::new();
            headers.insert(
                "ratelimit-policy",
                HeaderValue::from_static("\"default\";q=1200;w=300"),
            );
            headers.insert(
                "ratelimit",
                HeaderValue::from_str(&format!("\"default\";r={rem};t={reset_delta}")).unwrap(),
            );
            meter.record_http_response(&key, ChargeRule::Cloudflare, 200, &headers, now);
        }

        let snap = meter.drain();
        assert_eq!(snap.counts.len(), 1);
        assert_eq!(snap.counts[0].resource, "default");
        assert_eq!(snap.counts[0].count, 3);
        assert!(snap.counts[0].charged);
        assert_eq!(snap.allowances.len(), 1);
        assert_eq!(snap.allowances[0].limit_total, 1200);
        assert_eq!(snap.allowances[0].remaining, 198);
        assert_eq!(snap.allowances[0].reset_at, "2026-12-20T14:02:00Z");
    }
}
