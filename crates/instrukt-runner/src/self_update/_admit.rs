//! Pure channel-gated release admission, SemVer compatibility-series evaluation,
//! and `SHA256SUMS` parsing (`project/instrukt/spec/feature/runner/self-update`).

use semver::Version;

/// Supported release target triples (`project/instrukt/spec/domain/distribution`).
pub const SUPPORTED_TARGETS: [&str; 3] = [
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
];

/// Typed admission, target-support, and `SHA256SUMS` parsing failures
/// (`sdlc/policy/rust/core`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdmissionError {
    #[error(
        "unsupported self-update target {os}/{arch}; supported targets: {}",
        SUPPORTED_TARGETS.join(", ")
    )]
    UnsupportedTarget {
        os: &'static str,
        arch: &'static str,
    },
    #[error("invalid active version `{value}`: {detail}")]
    InvalidActiveVersion { value: String, detail: String },
    #[error("invalid edge build identity `{value}`: {detail}")]
    InvalidEdgeIdentity { value: String, detail: String },
    #[error("malformed SHA256SUMS line: `{line}`")]
    MalformedChecksumsLine { line: String },
    #[error("unsafe filename in SHA256SUMS: `{name}`")]
    UnsafeChecksumFilename { name: String },
    #[error("invalid sha256 digest in SHA256SUMS for `{name}`")]
    InvalidChecksumDigest { name: String },
    #[error("missing release identity in SHA256SUMS entry `{name}`")]
    MissingReleaseIdentity { name: String },
    #[error("duplicate SHA256SUMS entries for target `{target}`")]
    DuplicateChecksumTarget { target: String },
    #[error("SHA256SUMS contains no archive entry for target `{target}`")]
    MissingChecksumTarget { target: String },
}

/// Returns the supported release target triple for the running host.
pub fn host_target_triple() -> Result<&'static str, AdmissionError> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        (os, arch) => Err(AdmissionError::UnsupportedTarget { os, arch }),
    }
}

/// One asset attached to a GitHub release.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub download_url: String,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
}

/// Subset of a GitHub release JSON record needed for channel admission.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct ReleaseRecord {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

/// Validated `stable` release selected by SemVer admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StableRelease {
    pub version: Version,
    pub tag: String,
    pub release_url: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

/// Outcome of evaluating published `stable` releases against the active binary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StableDecision {
    /// Highest strictly newer compatible `stable` release within the active
    /// compatibility series, if any.
    pub compatible: Option<StableRelease>,
    /// Highest strictly newer breaking `stable` release crossing the active
    /// compatibility series, if any.
    pub breaking: Option<StableRelease>,
}

/// Parsed single-target entry from `SHA256SUMS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedChecksum {
    pub sha256: String,
    pub archive_name: String,
    pub identity: String,
}

/// Current `edge` release manifest derived from `edge`'s `SHA256SUMS` asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeManifest {
    pub identity: String,
    pub archive_name: String,
    pub sha256: String,
    pub asset_updated_at: Option<String>,
}

/// Outcome of evaluating an `edge` manifest against the active binary and history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EdgeDecision {
    UpToDate,
    Update(EdgeManifest),
}

/// Parses the `<major>.<minor>.<patch>` SemVer core of an active build version
/// (accepting both `<ver>` and `<ver>+edge.<sha12>`).
pub fn parse_active_core(active: &str) -> Result<Version, AdmissionError> {
    let trimmed = active.trim().trim_start_matches('v');
    let parsed = Version::parse(trimmed).map_err(|err| AdmissionError::InvalidActiveVersion {
        value: active.to_owned(),
        detail: err.to_string(),
    })?;
    Ok(Version::new(parsed.major, parsed.minor, parsed.patch))
}

/// Parses a `stable` release tag `v<major>.<minor>.<patch>` (rejecting
/// prereleases and build metadata).
pub fn parse_stable_tag(tag: &str) -> Option<Version> {
    let stripped = tag.strip_prefix('v')?;
    let parsed = Version::parse(stripped).ok()?;
    (parsed.pre.is_empty() && parsed.build.is_empty()).then_some(parsed)
}

/// Parses an `edge` build identity `<major>.<minor>.<patch>+edge.<12 lowercase hex>`
/// and returns its SemVer core.
pub fn parse_edge_core(identity: &str) -> Result<Version, AdmissionError> {
    let parsed =
        Version::parse(identity.trim()).map_err(|err| AdmissionError::InvalidEdgeIdentity {
            value: identity.to_owned(),
            detail: err.to_string(),
        })?;
    if !parsed.pre.is_empty() {
        return Err(AdmissionError::InvalidEdgeIdentity {
            value: identity.to_owned(),
            detail: "must not contain prerelease suffix".into(),
        });
    }
    let Some(sha) = parsed.build.as_str().strip_prefix("edge.") else {
        return Err(AdmissionError::InvalidEdgeIdentity {
            value: identity.to_owned(),
            detail: "missing `+edge.<sha12>` metadata".into(),
        });
    };
    if sha.len() != 12 || !sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(AdmissionError::InvalidEdgeIdentity {
            value: identity.to_owned(),
            detail: "must carry 12 lowercase hex chars after `+edge.`".into(),
        });
    }
    Ok(Version::new(parsed.major, parsed.minor, parsed.patch))
}

/// Whether strictly newer `candidate` stays within `active`'s compatibility
/// series (`0.x.*` patch while `< 1.0`, same major from `1.0` onward).
pub fn is_compatible_stable(active: &Version, candidate: &Version) -> bool {
    if candidate <= active {
        return false;
    }
    if active.major == 0 {
        candidate.major == 0 && candidate.minor == active.minor
    } else {
        candidate.major == active.major
    }
}

/// Whether the running `active` binary has reached or exceeded `held_version`
/// so a recorded breaking-release hold can clear automatically.
pub fn has_reached_held(active: &str, held_version: &str) -> bool {
    match (parse_active_core(active), parse_active_core(held_version)) {
        (Ok(active), Ok(held)) => active >= held,
        _ => false,
    }
}

/// Evaluates published `stable` releases against `active` by true SemVer order.
pub fn evaluate_stable(
    active: &str,
    releases: &[ReleaseRecord],
) -> Result<StableDecision, AdmissionError> {
    let active_core = parse_active_core(active)?;
    let mut decision = StableDecision::default();

    for release in releases {
        if release.draft || release.prerelease {
            continue;
        }
        let Some(version) = parse_stable_tag(&release.tag_name) else {
            continue;
        };
        if version <= active_core {
            continue;
        }
        let candidate = StableRelease {
            version: version.clone(),
            tag: release.tag_name.clone(),
            release_url: release.html_url.clone(),
            assets: release.assets.clone(),
        };
        let slot = if is_compatible_stable(&active_core, &version) {
            &mut decision.compatible
        } else {
            &mut decision.breaking
        };
        if slot.as_ref().is_none_or(|best| version > best.version) {
            *slot = Some(candidate);
        }
    }

    Ok(decision)
}

/// Evaluates an `edge` release manifest against `active`, `applied_history`,
/// and `last_asset_updated_at` without ever downgrading or replaying applied
/// builds.
pub fn evaluate_edge(
    active: &str,
    candidate: &EdgeManifest,
    applied_history: &[String],
    last_asset_updated_at: Option<&str>,
) -> Result<EdgeDecision, AdmissionError> {
    let active_core = parse_active_core(active)?;
    let cand_core = parse_edge_core(&candidate.identity)?;
    if cand_core < active_core {
        return Ok(EdgeDecision::UpToDate);
    }
    if candidate.identity == active.trim() {
        return Ok(EdgeDecision::UpToDate);
    }
    if applied_history
        .iter()
        .any(|seen| seen == &candidate.identity)
    {
        return Ok(EdgeDecision::UpToDate);
    }
    if cand_core == active_core
        && let (Some(cand_ts), Some(last_ts)) =
            (candidate.asset_updated_at.as_deref(), last_asset_updated_at)
        && is_older_timestamp(cand_ts, last_ts)
    {
        return Ok(EdgeDecision::UpToDate);
    }
    Ok(EdgeDecision::Update(candidate.clone()))
}

fn is_older_timestamp(candidate: &str, baseline: &str) -> bool {
    match (
        candidate.parse::<jiff::Timestamp>(),
        baseline.parse::<jiff::Timestamp>(),
    ) {
        (Ok(c), Ok(b)) => c < b,
        _ => candidate < baseline,
    }
}

/// Parses `SHA256SUMS` and extracts the single expected checksum entry for
/// `target` (`instrukt-v<ver>-<target>.tar.gz` for `stable`, or
/// `instrukt-v<ver>-edge.<sha12>-<target>.tar.gz` for `edge`). Maps
/// `-edge.<sha12>` archive names to their compiled `+edge.<sha12>` build
/// identity (`scripts/install.sh`). Refuses missing, malformed, or duplicate
/// entries for `target`.
pub fn parse_checksum_for_target(
    checksums_text: &str,
    target: &str,
) -> Result<ParsedChecksum, AdmissionError> {
    let suffix = format!("-{target}.tar.gz");
    let mut matched: Option<ParsedChecksum> = None;

    for raw_line in checksums_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(sum) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            return Err(AdmissionError::MalformedChecksumsLine {
                line: line.to_owned(),
            });
        };
        if parts.next().is_some() {
            return Err(AdmissionError::MalformedChecksumsLine {
                line: line.to_owned(),
            });
        }
        if name.contains('/') || name.contains('\\') || name.contains("..") {
            return Err(AdmissionError::UnsafeChecksumFilename {
                name: name.to_owned(),
            });
        }
        let Some(middle) = name
            .strip_prefix("instrukt-v")
            .and_then(|rest| rest.strip_suffix(&suffix))
        else {
            continue;
        };
        if sum.len() != 64 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(AdmissionError::InvalidChecksumDigest {
                name: name.to_owned(),
            });
        }
        if middle.is_empty() {
            return Err(AdmissionError::MissingReleaseIdentity {
                name: name.to_owned(),
            });
        }
        if matched.is_some() {
            return Err(AdmissionError::DuplicateChecksumTarget {
                target: target.to_owned(),
            });
        }
        let identity = if let Some((ver, sha)) = middle.rsplit_once("-edge.") {
            format!("{ver}+edge.{sha}")
        } else {
            middle.to_owned()
        };
        matched = Some(ParsedChecksum {
            sha256: sum.to_ascii_lowercase(),
            archive_name: name.to_owned(),
            identity,
        });
    }

    matched.ok_or_else(|| AdmissionError::MissingChecksumTarget {
        target: target.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stable_release(tag: &str) -> ReleaseRecord {
        ReleaseRecord {
            tag_name: tag.to_owned(),
            draft: false,
            prerelease: false,
            html_url: Some(format!(
                "https://github.com/InstruktAI/instrukt/releases/tag/{tag}"
            )),
            assets: Vec::new(),
        }
    }

    #[test]
    fn stable_admission_handles_0x_patch_and_breaking_minor_and_1x_minor_and_breaking_major() {
        // 0.4.1 -> 0.4.2 compatible patch
        let d = evaluate_stable(
            "0.4.1",
            &[stable_release("v0.4.2"), stable_release("v0.4.1")],
        )
        .unwrap();
        assert_eq!(d.compatible.unwrap().version, Version::new(0, 4, 2));
        assert!(d.breaking.is_none());

        // 0.4.2 -> 0.5.0 breaking hold
        let d = evaluate_stable("0.4.2", &[stable_release("v0.5.0")]).unwrap();
        assert!(d.compatible.is_none());
        assert_eq!(d.breaking.unwrap().version, Version::new(0, 5, 0));

        // 1.2.0 -> 1.3.0 compatible 1.x minor
        let d = evaluate_stable("1.2.0", &[stable_release("v1.3.0")]).unwrap();
        assert_eq!(d.compatible.unwrap().version, Version::new(1, 3, 0));
        assert!(d.breaking.is_none());

        // 1.3.0 -> 2.0.0 breaking major hold
        let d = evaluate_stable("1.3.0", &[stable_release("v2.0.0")]).unwrap();
        assert!(d.compatible.is_none());
        assert_eq!(d.breaking.unwrap().version, Version::new(2, 0, 0));

        // Simultaneous compatible backport + breaking release: both selected independently
        let d = evaluate_stable(
            "0.4.1",
            &[
                stable_release("v0.4.2"),
                stable_release("v0.5.0"),
                stable_release("v0.6.0"),
                ReleaseRecord {
                    draft: true,
                    ..stable_release("v0.4.9")
                },
                ReleaseRecord {
                    prerelease: true,
                    ..stable_release("v0.4.8")
                },
            ],
        )
        .unwrap();
        assert_eq!(d.compatible.unwrap().version, Version::new(0, 4, 2));
        assert_eq!(d.breaking.unwrap().version, Version::new(0, 6, 0));
    }

    #[test]
    fn stable_admission_never_downgrades_from_edge_or_newer_version() {
        let d = evaluate_stable(
            "0.4.0+edge.aaaaaaaaaaaa",
            &[stable_release("v0.4.0"), stable_release("v0.3.9")],
        )
        .unwrap();
        assert!(d.compatible.is_none());
        assert!(d.breaking.is_none());

        // Switching edge -> stable still admits a strictly newer compatible stable release
        let d = evaluate_stable("0.4.0+edge.aaaaaaaaaaaa", &[stable_release("v0.4.1")]).unwrap();
        assert_eq!(d.compatible.unwrap().version, Version::new(0, 4, 1));
    }

    #[test]
    fn edge_admission_updates_newer_rolling_builds_and_absorbs_replays_and_downgrades() {
        let b = EdgeManifest {
            identity: "0.4.0+edge.bbbbbbbbbbbb".into(),
            archive_name: "instrukt-0.4.0+edge.bbbbbbbbbbbb-aarch64-apple-darwin.tar.gz".into(),
            sha256: "a".repeat(64),
            asset_updated_at: Some("2030-01-02T00:00:00Z".into()),
        };
        assert_eq!(
            evaluate_edge(
                "0.4.0+edge.aaaaaaaaaaaa",
                &b,
                &[],
                Some("2030-01-01T00:00:00Z")
            )
            .unwrap(),
            EdgeDecision::Update(b.clone())
        );

        // Same active identity -> UpToDate
        assert_eq!(
            evaluate_edge("0.4.0+edge.bbbbbbbbbbbb", &b, &[], None).unwrap(),
            EdgeDecision::UpToDate
        );

        // Already in applied history -> UpToDate
        assert_eq!(
            evaluate_edge(
                "0.4.0+edge.cccccccccccc",
                &b,
                &["0.4.0+edge.bbbbbbbbbbbb".into()],
                None
            )
            .unwrap(),
            EdgeDecision::UpToDate
        );

        // Older asset timestamp on same core -> UpToDate
        let older_ts = EdgeManifest {
            identity: "0.4.0+edge.dddddddddddd".into(),
            asset_updated_at: Some("2030-01-01T00:00:00Z".into()),
            ..b.clone()
        };
        assert_eq!(
            evaluate_edge(
                "0.4.0+edge.cccccccccccc",
                &older_ts,
                &[],
                Some("2030-01-02T00:00:00Z")
            )
            .unwrap(),
            EdgeDecision::UpToDate
        );

        // Older SemVer core -> UpToDate (no downgrade)
        let older_core = EdgeManifest {
            identity: "0.3.9+edge.eeeeeeeeeeee".into(),
            ..b
        };
        assert_eq!(
            evaluate_edge("0.4.0", &older_core, &[], None).unwrap(),
            EdgeDecision::UpToDate
        );
    }

    #[test]
    fn checksum_parser_selects_exact_single_target_line_and_rejects_duplicates() {
        let sum_a = "0".repeat(64);
        let sum_b = "1".repeat(64);
        let text = format!(
            "{sum_a}  instrukt-v0.4.0-edge.bbbbbbbbbbbb-aarch64-apple-darwin.tar.gz\n\
             {sum_b}  instrukt-v0.4.0-edge.bbbbbbbbbbbb-x86_64-unknown-linux-gnu.tar.gz\n"
        );
        let parsed = parse_checksum_for_target(&text, "aarch64-apple-darwin").unwrap();
        assert_eq!(parsed.sha256, sum_a);
        assert_eq!(parsed.identity, "0.4.0+edge.bbbbbbbbbbbb");
        assert_eq!(
            parsed.archive_name,
            "instrukt-v0.4.0-edge.bbbbbbbbbbbb-aarch64-apple-darwin.tar.gz"
        );

        let stable_text = format!("{sum_a}  instrukt-v0.4.2-aarch64-apple-darwin.tar.gz\n");
        let stable_parsed =
            parse_checksum_for_target(&stable_text, "aarch64-apple-darwin").unwrap();
        assert_eq!(stable_parsed.identity, "0.4.2");

        let dup = format!(
            "{sum_a}  instrukt-v0.4.0-aarch64-apple-darwin.tar.gz\n\
             {sum_b}  instrukt-v0.4.1-aarch64-apple-darwin.tar.gz\n"
        );
        assert!(matches!(
            parse_checksum_for_target(&dup, "aarch64-apple-darwin"),
            Err(AdmissionError::DuplicateChecksumTarget { .. })
        ));
        assert!(matches!(
            parse_checksum_for_target(&text, "aarch64-unknown-linux-gnu"),
            Err(AdmissionError::MissingChecksumTarget { .. })
        ));
    }
}
