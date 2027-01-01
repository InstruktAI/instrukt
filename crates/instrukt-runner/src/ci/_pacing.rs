//! What GitHub's answers ask of the reads after them, held on the host's
//! outside gate (`event-activation`, Awaited reads).

use instrukt_core::ids::ProjectSlug;
use jiff::{SignedDuration, Timestamp};

/// Host-owned outside-gate key for one project's GitHub observation source
/// pacing (`X-Poll-Interval`, `Retry-After`, and App-issuance rate limits).
pub(crate) fn source_gate_key(project: &ProjectSlug) -> instrukt_outside::Key {
    instrukt_outside::Key::new("github-source", [project.as_str()])
}

/// Host-owned outside-gate key the awaited reads of one repository owner's
/// projects wait on (`event-activation`, Awaited reads). An App's allowance
/// is the owner's installation's, so what GitHub says of it to one project
/// holds for the others.
pub(crate) fn awaited_gate_key(repository: &str) -> instrukt_outside::Key {
    let owner = repository.split('/').next().unwrap_or(repository);
    instrukt_outside::Key::new("github-awaited", [owner.to_ascii_lowercase()])
}

/// Leaves the project's GitHub source alone until `until`, and with it every
/// awaited read of the repository's owner.
pub(crate) fn defer_source(
    gate: &instrukt_outside::Gate,
    project: &ProjectSlug,
    repository: &str,
    until: Timestamp,
) {
    for key in [source_gate_key(project), awaited_gate_key(repository)] {
        gate.pace_until(&key, instrukt_outside::Reason::RateLimited, until);
    }
}

/// What GitHub's answers of one read ask of the reads after it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Pacing {
    /// How long to leave the source alone.
    leave_secs: Option<i64>,
    /// When the allowance is whole again, while little of it remains.
    low_until: Option<Timestamp>,
}

impl Pacing {
    pub(super) fn leave(&mut self, secs: i64) {
        self.leave_secs = Some(self.leave_secs.map_or(secs, |known| known.max(secs)));
    }

    pub(super) fn heed(&mut self, headers: &http::HeaderMap, now: Timestamp) {
        let poll_secs = headers
            .get("X-Poll-Interval")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<i64>().ok());
        let retry_secs = instrukt_outside::http::retry_after(headers, now).map(|n| match n {
            instrukt_outside::Named::After { delay, .. } => {
                i64::try_from(delay.as_secs()).unwrap_or(i64::MAX)
            }
            instrukt_outside::Named::At(at) => (at.as_second() - now.as_second()).max(0),
        });
        for secs in poll_secs.into_iter().chain(retry_secs) {
            self.leave(secs);
        }
        self.low_until = self
            .low_until
            .max(instrukt_outside::github_allowance_low_until(headers));
    }

    /// Holds what was asked, from `now`: every read of the project's source
    /// for as long as GitHub asked, and the awaited reads of the owner's
    /// projects also while little of the allowance remains.
    pub(crate) fn hold(
        self,
        gate: &instrukt_outside::Gate,
        project: &ProjectSlug,
        repository: &str,
        now: Timestamp,
    ) {
        if let Some(secs) = self.leave_secs
            && let Ok(until) = now.checked_add(SignedDuration::from_secs(secs))
        {
            defer_source(gate, project, repository, until);
        }
        if let Some(until) = self.low_until {
            gate.pace_until(
                &awaited_gate_key(repository),
                instrukt_outside::Reason::RateLimited,
                until,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nearly_spent_allowance_holds_back_only_what_is_awaited() {
        let now: Timestamp = "2030-01-01T00:00:00Z".parse().unwrap();
        let reset: Timestamp = "2030-01-01T00:40:00Z".parse().unwrap();
        let gate = instrukt_outside::Gate::new(
            std::sync::Arc::new(move || now),
            std::sync::Arc::new(std::time::Instant::now),
            instrukt_outside::Report::to(|_| {}),
        );
        let project = ProjectSlug::parse("demo").unwrap();
        let answered = |remaining: &str| {
            let mut headers = http::HeaderMap::new();
            for (name, value) in [
                ("x-ratelimit-limit", "5000"),
                ("x-ratelimit-remaining", remaining),
                ("x-ratelimit-reset", &reset.as_second().to_string()),
            ] {
                headers.insert(
                    http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                    value.parse().unwrap(),
                );
            }
            let mut pacing = Pacing::default();
            pacing.heed(&headers, now);
            pacing.hold(&gate, &project, "acme/demo", now);
        };

        answered("1001");
        assert!(gate.waiting(&awaited_gate_key("acme/demo")).is_none());

        answered("1000");
        assert!(gate.waiting(&source_gate_key(&project)).is_none());
        // Another project of the same owner spends the same allowance.
        let other = gate.waiting(&awaited_gate_key("Acme/other")).unwrap();
        assert_eq!(other.at(), reset);
        assert!(gate.waiting(&awaited_gate_key("zenith/demo")).is_none());
    }
}
