//! Direct conditional GitHub Releases poller with minimum poll cadence,
//! rate-limit/backoff headers, HTTPS-or-loopback confinement, and optional
//! `instrukt-outside::Gate` integration.

use std::time::Duration;

use http::HeaderMap;
use instrukt_core::config::ReleaseChannel;
use instrukt_outside::http::{
    ClientConfig, build_client, read_bounded_body, redact_url, retry_after, send_metered,
};
use instrukt_outside::{
    Attempted, CallKey, CallMeter, ChargeRule, Extent, Gate, Key, Named, Reason, Settings, Tried,
    Unavailable,
};
use jiff::{SignedDuration, Timestamp};

use super::_admit::{ReleaseRecord, has_target_release_assets, parse_stable_tag};
use super::_state::SelfUpdateState;
use super::host_target_triple;

/// Canonical GitHub repository polled for official `instrukt` releases.
pub const RELEASE_REPOSITORY: &str = "InstruktAI/instrukt";

/// Minimum poll cadence persisted in `state/self-update.json`.
pub const MIN_POLL_CADENCE: SignedDuration = SignedDuration::from_secs(300);

/// Maximum JSON response body read from the GitHub Releases API.
const MAX_RELEASES_JSON_BYTES: usize = 2 * 1024 * 1024;

/// Maximum paginated `stable` release pages fetched in one poll pass.
const MAX_STABLE_PAGES: usize = 10;

/// Maximum `SHA256SUMS` manifest size accepted.
pub(crate) const MAX_CHECKSUMS_BYTES: usize = 64 * 1024;

/// HTTP client timeouts for release metadata polling.
const POLL_TIMEOUT: Duration = Duration::from_secs(30);

/// Result of one conditional release poll attempt.
#[derive(Debug, Clone)]
pub(crate) enum PollResult {
    /// Minimum cadence or server backoff window has not elapsed yet.
    NotDue,
    /// Conditional `If-None-Match` returned `304 Not Modified`.
    NotModified { next_poll_at: Timestamp },
    /// `stable` channel release list fetched cleanly.
    Stable {
        releases: Vec<ReleaseRecord>,
        etag: Option<String>,
        next_poll_at: Timestamp,
    },
    /// `edge` rolling release + `SHA256SUMS` manifest fetched cleanly.
    Edge {
        release: ReleaseRecord,
        checksums: String,
        checksums_updated_at: Option<String>,
        etag: Option<String>,
        next_poll_at: Timestamp,
    },
    /// Transient network, rate-limit, server, or `edge` refresh unavailability.
    TemporaryUnavailable {
        reason: String,
        next_poll_at: Timestamp,
    },
    /// Non-transient failure (configuration, disallowed URL, invalid response).
    Failed {
        reason: String,
        next_poll_at: Timestamp,
    },
}

/// Validates that `download_url` uses `https`, or permits loopback `http`
/// strictly when `api_url` itself targets loopback (for local test fakes).
pub(crate) fn check_download_url(download_url: &str, api_url: &str) -> Result<(), String> {
    let parsed = url::Url::parse(download_url)
        .map_err(|err| format!("invalid release download URL: {err}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("refusing release download URL with embedded credentials".into());
    }
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if is_loopback(&parsed) && is_loopback_str(api_url) => Ok(()),
        other => Err(format!(
            "refusing non-HTTPS release download URL scheme `{other}`"
        )),
    }
}

fn is_loopback_str(raw: &str) -> bool {
    url::Url::parse(raw).is_ok_and(|u| is_loopback(&u))
}

fn is_loopback(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Computes `next_poll_at` from `now`, `MIN_POLL_CADENCE`, and GitHub's
/// `Retry-After`, `x-ratelimit-reset` (when remaining == 0), and
/// `X-Poll-Interval` headers.
pub(crate) fn compute_next_poll_at(headers: &HeaderMap, now: Timestamp) -> Timestamp {
    let mut next = now + MIN_POLL_CADENCE;
    if let Some(named) = retry_after(headers, now) {
        let after = named_timestamp(named);
        if after > next {
            next = after;
        }
    }
    let remaining_zero = headers
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        == Some(0);
    if remaining_zero
        && let Some(reset_secs) = headers
            .get("x-ratelimit-reset")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<i64>().ok())
        && let Ok(reset_at) = Timestamp::from_second(reset_secs)
        && reset_at > next
    {
        next = reset_at;
    }
    if let Some(interval_secs) = headers
        .get("x-poll-interval")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|&s| s > 0)
    {
        let interval_at = now + SignedDuration::from_secs(interval_secs);
        if interval_at > next {
            next = interval_at;
        }
    }
    next
}

/// Returns whether a poll is due right now (bypassing `next_poll_at` whenever
/// `channel` or `api_url` changed since the last persisted ETag scope).
pub(crate) fn poll_is_due(
    state: &SelfUpdateState,
    channel: ReleaseChannel,
    api_url: &str,
    now: Timestamp,
) -> bool {
    let scope_matches =
        state.etag_channel == Some(channel) && state.etag_api_url.as_deref() == Some(api_url);
    if !scope_matches {
        return true;
    }
    state.next_poll_at.is_none_or(|due| now >= due)
}

/// Polls GitHub Releases directly for `channel` at `api_url`, honoring any
/// scoped ETag persisted in `state`.
pub(crate) fn poll_releases(
    channel: ReleaseChannel,
    api_url: &str,
    state: &SelfUpdateState,
    now: Timestamp,
    gate: Option<&Gate>,
    meter: Option<&CallMeter>,
) -> PollResult {
    poll_releases_with_etag_mode(channel, api_url, state, now, gate, meter, true)
}

/// Polls GitHub Releases for `channel` at `api_url`, optionally withholding
/// `If-None-Match` once when fresh local evidence needs the current manifest.
pub(crate) fn poll_releases_with_etag_mode(
    channel: ReleaseChannel,
    api_url: &str,
    state: &SelfUpdateState,
    now: Timestamp,
    gate: Option<&Gate>,
    meter: Option<&CallMeter>,
    allow_etag: bool,
) -> PollResult {
    if !poll_is_due(state, channel, api_url, now) {
        return PollResult::NotDue;
    }
    let api_base = api_url.trim().trim_end_matches('/');
    if let Err(reason) = check_download_url(api_base, api_base) {
        return PollResult::Failed {
            reason,
            next_poll_at: now + MIN_POLL_CADENCE,
        };
    }
    let etag = (allow_etag
        && state.etag_channel == Some(channel)
        && state.etag_api_url.as_deref() == Some(api_base))
    .then(|| state.etag.clone())
    .flatten();

    let execute = || fetch_once(channel, api_base, etag.as_deref(), now, meter);

    let Some(gate) = gate else {
        return execute();
    };
    let key = Key::new("github-releases", ["self-update"]).item(channel.as_str());
    let settings = Settings::default();
    match gate.attempt(&key, &settings, || match execute() {
        PollResult::TemporaryUnavailable {
            reason,
            next_poll_at,
        } => {
            let unavailable = Unavailable {
                reason: Reason::Unavailable { status: None },
                extent: Extent::Scope,
                named: (next_poll_at > now).then_some(Named::At(next_poll_at)),
            };
            Tried::Unavailable(unavailable, (reason, next_poll_at))
        }
        other => Tried::Done(other),
    }) {
        Attempted::Done(result) => result,
        Attempted::Wait { wait, error } => {
            let (reason, next_poll_at) = error.unwrap_or_else(|| {
                let remaining = wait.until().saturating_duration_since(gate.monotonic());
                let wait_at = i64::try_from(remaining.as_secs())
                    .ok()
                    .and_then(|s| now.checked_add(SignedDuration::from_secs(s)).ok())
                    .unwrap_or(now + MIN_POLL_CADENCE);
                (
                    format!("outside gate waiting: {}", wait.reason()),
                    wait_at.max(now + MIN_POLL_CADENCE),
                )
            });
            PollResult::TemporaryUnavailable {
                reason,
                next_poll_at,
            }
        }
        Attempted::Defect((reason, next_poll_at)) => PollResult::Failed {
            reason,
            next_poll_at,
        },
    }
}

fn named_timestamp(named: Named) -> Timestamp {
    match named {
        Named::At(at) => at,
        Named::After { delay, received_at } => {
            let secs = delay
                .as_secs()
                .saturating_add(u64::from(delay.subsec_nanos() > 0));
            i64::try_from(secs)
                .ok()
                .and_then(|s| received_at.checked_add(SignedDuration::from_secs(s)).ok())
                .unwrap_or(Timestamp::MAX)
        }
    }
}

pub(crate) fn build_releases_client() -> Result<reqwest::Client, String> {
    build_client(&ClientConfig {
        connect_timeout: Duration::from_secs(10),
        request_timeout: POLL_TIMEOUT,
        user_agent: format!("instrukt/{}", instrukt_core::BUILD_VERSION),
        follow_redirects: true,
    })
    .map_err(|err| format!("failed to build GitHub Releases HTTP client: {err}"))
}

fn parse_next_link_url(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get("link")?.to_str().ok()?;
    for part in raw.split(',') {
        let mut segments = part.split(';');
        let url_seg = segments.next()?.trim();
        let is_next = segments.any(|param| {
            let trimmed = param.trim();
            trimmed.eq_ignore_ascii_case("rel=\"next\"") || trimmed.eq_ignore_ascii_case("rel=next")
        });
        if is_next
            && let Some(inner) = url_seg.strip_prefix('<').and_then(|s| s.strip_suffix('>'))
            && !inner.is_empty()
        {
            return Some(inner.to_owned());
        }
    }
    None
}

fn fetch_once(
    channel: ReleaseChannel,
    api_base: &str,
    etag: Option<&str>,
    now: Timestamp,
    meter: Option<&CallMeter>,
) -> PollResult {
    let client = match build_releases_client() {
        Ok(client) => client,
        Err(reason) => {
            return PollResult::Failed {
                reason,
                next_poll_at: now + MIN_POLL_CADENCE,
            };
        }
    };
    let endpoint = match channel {
        ReleaseChannel::Stable => {
            format!("{api_base}/repos/{RELEASE_REPOSITORY}/releases?per_page=100")
        }
        ReleaseChannel::Edge => {
            format!("{api_base}/repos/{RELEASE_REPOSITORY}/releases/tags/edge")
        }
    };

    let res = instrukt_outside::runtime::block_on(async {
        let meta_key = CallKey::new(
            "github",
            redact_url(api_base).trim_end_matches('/').to_owned(),
            "runner.self_update",
        );

        if channel == ReleaseChannel::Stable {
            let host_target = host_target_triple().ok();
            let mut all_releases = Vec::new();
            let mut page_url = endpoint;
            let mut page_etag: Option<String> = None;
            let mut pages_fetched = 0usize;
            let mut next_poll_at = now + MIN_POLL_CADENCE;

            for page_idx in 0..MAX_STABLE_PAGES {
                if page_idx > 0
                    && let Err(reason) = check_download_url(&page_url, api_base)
                {
                    return PollResult::Failed {
                        reason,
                        next_poll_at,
                    };
                }
                let mut req = client
                    .get(&page_url)
                    .header("Accept", "application/vnd.github+json")
                    .header("X-GitHub-Api-Version", "2022-11-28");
                if page_idx == 0
                    && let Some(tag) = etag
                {
                    req = req.header("If-None-Match", tag);
                }
                let response = match match meter {
                    Some(meter) => {
                        send_metered(req, meter, &meta_key, ChargeRule::GitHubUnauthenticated).await
                    }
                    None => req.send().await,
                } {
                    Ok(resp) => resp,
                    Err(err) => {
                        return PollResult::TemporaryUnavailable {
                            reason: format!(
                                "GitHub Releases poll transport failure: {}",
                                err.without_url()
                            ),
                            next_poll_at,
                        };
                    }
                };
                let status = response.status();
                let headers = response.headers().clone();
                next_poll_at = next_poll_at.max(compute_next_poll_at(&headers, now));

                if page_idx == 0 && status == reqwest::StatusCode::NOT_MODIFIED {
                    return PollResult::NotModified { next_poll_at };
                }
                if status == reqwest::StatusCode::TOO_MANY_REQUESTS
                    || status == reqwest::StatusCode::FORBIDDEN
                    || status.is_server_error()
                {
                    return PollResult::TemporaryUnavailable {
                        reason: format!("GitHub Releases returned HTTP {}", status.as_u16()),
                        next_poll_at,
                    };
                }
                if !status.is_success() {
                    return PollResult::Failed {
                        reason: format!(
                            "GitHub Releases returned unexpected HTTP {}",
                            status.as_u16()
                        ),
                        next_poll_at,
                    };
                }
                if page_idx == 0 {
                    page_etag = headers
                        .get("etag")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                }

                let body = match read_bounded_body(response, MAX_RELEASES_JSON_BYTES).await {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        return PollResult::TemporaryUnavailable {
                            reason: format!("reading GitHub Releases body failed: {err}"),
                            next_poll_at,
                        };
                    }
                };
                let page_items = match serde_json::from_slice::<Vec<ReleaseRecord>>(&body) {
                    Ok(items) => items,
                    Err(err) => {
                        return PollResult::Failed {
                            reason: format!("malformed GitHub Releases JSON: {err}"),
                            next_poll_at,
                        };
                    }
                };
                let page_has_host_target = host_target.is_some_and(|target| {
                    page_items.iter().any(|rel| {
                        !rel.draft
                            && !rel.prerelease
                            && parse_stable_tag(&rel.tag_name).is_some()
                            && has_target_release_assets(rel, target)
                    })
                });
                all_releases.extend(page_items);
                pages_fetched += 1;

                // Stop as soon as a page carries a ready published stable
                // release for this host target, keeping single-page polls O(1)
                // with full ETag caching even when >100 historical releases exist.
                if page_has_host_target {
                    break;
                }

                let Some(next_url) = parse_next_link_url(&headers) else {
                    break;
                };
                let remaining_zero = headers
                    .get("x-ratelimit-remaining")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    == Some(0);
                if remaining_zero || page_idx + 1 >= MAX_STABLE_PAGES {
                    break;
                }
                page_url = next_url;
            }

            return PollResult::Stable {
                releases: all_releases,
                // Withhold page-1 ETag only when multiple pages were fetched
                // so later-page macOS backfills are never hidden behind 304,
                // while normal single-page polls keep 304 conditional caching.
                etag: if pages_fetched > 1 { None } else { page_etag },
                next_poll_at,
            };
        }

        let mut req = client
            .get(&endpoint)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(tag) = etag {
            req = req.header("If-None-Match", tag);
        }
        let response = match match meter {
            Some(meter) => {
                send_metered(req, meter, &meta_key, ChargeRule::GitHubUnauthenticated).await
            }
            None => req.send().await,
        } {
            Ok(resp) => resp,
            Err(err) => {
                return PollResult::TemporaryUnavailable {
                    reason: format!(
                        "GitHub Releases poll transport failure: {}",
                        err.without_url()
                    ),
                    next_poll_at: now + MIN_POLL_CADENCE,
                };
            }
        };
        let status = response.status();
        let headers = response.headers().clone();
        let next_poll_at = compute_next_poll_at(&headers, now);
        let response_etag = headers
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        if status == reqwest::StatusCode::NOT_MODIFIED {
            return PollResult::NotModified { next_poll_at };
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS
            || status == reqwest::StatusCode::FORBIDDEN
            || status.is_server_error()
        {
            return PollResult::TemporaryUnavailable {
                reason: format!("GitHub Releases returned HTTP {}", status.as_u16()),
                next_poll_at,
            };
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return PollResult::TemporaryUnavailable {
                reason: "rolling edge release temporarily absent (HTTP 404)".into(),
                next_poll_at,
            };
        }
        if !status.is_success() {
            return PollResult::Failed {
                reason: format!(
                    "GitHub Releases returned unexpected HTTP {}",
                    status.as_u16()
                ),
                next_poll_at,
            };
        }

        let body = match read_bounded_body(response, MAX_RELEASES_JSON_BYTES).await {
            Ok(bytes) => bytes,
            Err(err) => {
                return PollResult::TemporaryUnavailable {
                    reason: format!("reading GitHub Releases body failed: {err}"),
                    next_poll_at,
                };
            }
        };

        let release = match serde_json::from_slice::<ReleaseRecord>(&body) {
            Ok(release) => release,
            Err(err) => {
                return PollResult::Failed {
                    reason: format!("malformed edge release JSON: {err}"),
                    next_poll_at,
                };
            }
        };
        if release.draft || release.tag_name != "edge" {
            return PollResult::TemporaryUnavailable {
                reason: "edge release is draft or does not match tag `edge`".into(),
                next_poll_at,
            };
        }
        let Some(sums_asset) = release.assets.iter().find(|a| a.name == "SHA256SUMS") else {
            return PollResult::TemporaryUnavailable {
                reason: "edge release SHA256SUMS asset temporarily absent".into(),
                next_poll_at,
            };
        };
        if let Err(reason) = check_download_url(&sums_asset.download_url, api_base) {
            return PollResult::Failed {
                reason,
                next_poll_at,
            };
        }
        let sums_req = client.get(&sums_asset.download_url);
        let sums_key = CallKey::new(
            "github",
            redact_url(&sums_asset.download_url)
                .trim_end_matches('/')
                .to_owned(),
            "runner.self_update",
        );
        let sums_resp = match match meter {
            Some(meter) => send_metered(sums_req, meter, &sums_key, ChargeRule::AllCharged).await,
            None => sums_req.send().await,
        } {
            Ok(resp) => resp,
            Err(err) => {
                return PollResult::TemporaryUnavailable {
                    reason: format!("downloading edge SHA256SUMS failed: {}", err.without_url()),
                    next_poll_at,
                };
            }
        };
        let sums_status = sums_resp.status();
        if sums_status == reqwest::StatusCode::NOT_FOUND
            || sums_status == reqwest::StatusCode::TOO_MANY_REQUESTS
            || sums_status.is_server_error()
        {
            return PollResult::TemporaryUnavailable {
                reason: format!(
                    "edge SHA256SUMS temporarily unavailable (HTTP {})",
                    sums_status.as_u16()
                ),
                next_poll_at,
            };
        }
        if !sums_status.is_success() {
            return PollResult::Failed {
                reason: format!("edge SHA256SUMS returned HTTP {}", sums_status.as_u16()),
                next_poll_at,
            };
        }
        let sums_bytes = match read_bounded_body(sums_resp, MAX_CHECKSUMS_BYTES).await {
            Ok(bytes) => bytes,
            Err(err) => {
                return PollResult::TemporaryUnavailable {
                    reason: format!("reading edge SHA256SUMS failed: {err}"),
                    next_poll_at,
                };
            }
        };
        let checksums = match String::from_utf8(sums_bytes) {
            Ok(text) => text,
            Err(err) => {
                return PollResult::Failed {
                    reason: format!("edge SHA256SUMS is not UTF-8: {err}"),
                    next_poll_at,
                };
            }
        };
        PollResult::Edge {
            checksums_updated_at: sums_asset.updated_at.clone(),
            release,
            checksums,
            etag: response_etag,
            next_poll_at,
        }
    });

    match res {
        Ok(result) => result,
        Err(err) => PollResult::TemporaryUnavailable {
            reason: format!("async runtime unavailable for release poll: {err}"),
            next_poll_at: now + MIN_POLL_CADENCE,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_url_confinement_allows_https_and_loopback_when_api_is_loopback() {
        assert!(
            check_download_url(
                "https://github.com/InstruktAI/instrukt/releases/download/v0.2.0/a.tar.gz",
                "https://api.github.com"
            )
            .is_ok()
        );
        assert!(
            check_download_url("http://example.com/a.tar.gz", "https://api.github.com").is_err()
        );
        assert!(
            check_download_url("http://127.0.0.1:8080/a.tar.gz", "https://api.github.com").is_err()
        );
        assert!(
            check_download_url("http://127.0.0.1:8080/a.tar.gz", "http://127.0.0.1:8080").is_ok()
        );
        assert!(
            check_download_url(
                "https://user:pass@github.com/a.tar.gz",
                "https://api.github.com"
            )
            .is_err()
        );
    }

    #[test]
    fn compute_next_poll_at_honors_minimum_cadence_and_server_backoff_headers() {
        let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(compute_next_poll_at(&headers, now), now + MIN_POLL_CADENCE);

        headers.insert("x-poll-interval", "600".parse().unwrap());
        assert_eq!(
            compute_next_poll_at(&headers, now),
            now + SignedDuration::from_secs(600)
        );

        let reset = now + SignedDuration::from_secs(1200);
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        headers.insert(
            "x-ratelimit-reset",
            reset.as_second().to_string().parse().unwrap(),
        );
        assert_eq!(compute_next_poll_at(&headers, now), reset);
    }

    #[test]
    fn poll_is_due_bypasses_wait_when_channel_or_api_url_changes() {
        let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        let state = SelfUpdateState {
            etag_channel: Some(ReleaseChannel::Stable),
            etag_api_url: Some("https://api.github.com".into()),
            next_poll_at: Some(now + SignedDuration::from_secs(200)),
            ..Default::default()
        };
        assert!(!poll_is_due(
            &state,
            ReleaseChannel::Stable,
            "https://api.github.com",
            now
        ));
        assert!(poll_is_due(
            &state,
            ReleaseChannel::Edge,
            "https://api.github.com",
            now
        ));
        assert!(poll_is_due(
            &state,
            ReleaseChannel::Stable,
            "http://127.0.0.1:9999",
            now
        ));

        // Cooldown recorded after an initial 429/5xx (before any ETag exists)
        // remains enforced for the same scope across fresh tick processes.
        let rate_limited = SelfUpdateState {
            etag: None,
            etag_channel: Some(ReleaseChannel::Stable),
            etag_api_url: Some("https://api.github.com".into()),
            next_poll_at: Some(now + SignedDuration::from_secs(600)),
            ..Default::default()
        };
        assert!(!poll_is_due(
            &rate_limited,
            ReleaseChannel::Stable,
            "https://api.github.com",
            now + SignedDuration::from_secs(60),
        ));
        assert!(poll_is_due(
            &rate_limited,
            ReleaseChannel::Stable,
            "https://api.github.com",
            now + SignedDuration::from_secs(600),
        ));
        assert!(poll_is_due(
            &rate_limited,
            ReleaseChannel::Edge,
            "https://api.github.com",
            now + SignedDuration::from_secs(60),
        ));
    }

    #[test]
    fn parse_next_link_url_extracts_next_relation_only() {
        let mut headers = HeaderMap::new();
        assert_eq!(parse_next_link_url(&headers), None);

        headers.insert(
            "link",
            r#"<https://api.github.com/repos/InstruktAI/instrukt/releases?per_page=100&page=2>; rel="next", <https://api.github.com/repos/InstruktAI/instrukt/releases?per_page=100&page=4>; rel="last""#
                .parse()
                .unwrap(),
        );
        assert_eq!(
            parse_next_link_url(&headers).as_deref(),
            Some("https://api.github.com/repos/InstruktAI/instrukt/releases?per_page=100&page=2")
        );

        headers.insert(
            "link",
            r#"<https://api.github.com/repos/InstruktAI/instrukt/releases?per_page=100&page=1>; rel="prev""#
                .parse()
                .unwrap(),
        );
        assert_eq!(parse_next_link_url(&headers), None);
    }
}
