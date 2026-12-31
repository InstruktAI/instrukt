//! Pure channel-gated release admission, SemVer compatibility-series evaluation,
//! and `SHA256SUMS` parsing (`project/instrukt/spec/feature/runner/self-update`).

use semver::Version;

use super::_state::{FailedLocalBuild, Sha1Commit};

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
    pub state: Option<String>,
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

/// Source-distinguished compiled identity of an active or candidate binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildIdentityVersion {
    /// Strict SemVer release `<major>.<minor>.<patch>` without prerelease or build metadata.
    Stable(Version),
    /// Published rolling edge release `<major>.<minor>.<patch>+edge.<sha12>`.
    PublishedEdge { core: Version, sha12: String },
    /// Host-built canonical main build `<major>.<minor>.<patch>+local.<sha40>`.
    LocalEdge { core: Version, sha40: Sha1Commit },
}

impl BuildIdentityVersion {
    pub fn core(&self) -> &Version {
        match self {
            Self::Stable(v)
            | Self::PublishedEdge { core: v, .. }
            | Self::LocalEdge { core: v, .. } => v,
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::LocalEdge { .. })
    }
}

/// Relationship of a `candidate` commit relative to a `baseline` commit along
/// canonical `main` history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ancestry {
    /// `candidate == baseline`.
    Equal,
    /// `baseline` is a strict ancestor of `candidate` (`baseline < candidate`).
    CandidateNewer,
    /// `candidate` is a strict ancestor of `baseline` (`candidate < baseline`).
    CandidateOlder,
    /// Neither commit is an ancestor of the other (diverged / unrelated).
    Unrelated,
    /// Ancestry could not be established (missing object, tag mismatch, or error).
    Unresolved,
}

/// Combined `edge` source decision produced from release evidence, canonical
/// `main` tip, ancestry evidence, and any persisted failed-local bookmark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EdgeSourceDecision {
    /// No installation should start on this pass. `withhold_etag` is `true`
    /// when release evidence could not be settled (e.g. unresolved comparison).
    UpToDate { withhold_etag: bool },
    /// Install the published `edge` release (rejoin, normal update, or fallback).
    InstallPublished(EdgeManifest),
    /// Build, test, and install `commit` from canonical `main`. `withhold_etag`
    /// is `true` when an eligible published release was deferred in favor of
    /// this newer local tip.
    BuildLocal {
        commit: Sha1Commit,
        withhold_etag: bool,
    },
}

/// Inputs to the pure combined `edge` decision (`decide_edge_update`).
#[derive(Debug, Clone)]
pub struct EdgeAdmissionInput<'a> {
    pub active_raw: &'a str,
    pub active: &'a BuildIdentityVersion,
    pub published: Option<&'a EdgeManifest>,
    /// Positive membership of `published` on canonical `main` (required when
    /// comparing `published` against a local build).
    pub published_on_main: Option<bool>,
    /// `published` relative to `active` (`CandidateNewer` means `active < published`).
    pub published_vs_active: Option<Ancestry>,
    /// Observed canonical `main` tip when the host is locally eligible.
    pub observed_tip: Option<&'a Sha1Commit>,
    /// `observed_tip` relative to `active` (`CandidateNewer` means `active < tip`).
    pub tip_vs_active: Option<Ancestry>,
    /// `observed_tip` relative to `published` (`CandidateNewer` means `published < tip`).
    /// `None` when no published manifest is being compared (e.g. 304 on settled
    /// published release already matched or superseded by active).
    pub tip_vs_published: Option<Ancestry>,
    /// Whether local preflight is currently blocked (missing prerequisite, etc.).
    pub local_blocked: bool,
    /// Persisted failed-local bookmark, if any.
    pub failed_local: Option<&'a FailedLocalBuild>,
    /// Available bytes on the scratch volume for disk-retry threshold checks.
    pub available_disk_bytes: Option<u64>,
    pub applied_history: &'a [String],
    pub last_applied_asset_updated_at: Option<&'a str>,
}

/// Parses an active or candidate version while preserving whether it is a
/// strict `Stable` SemVer, a published `PublishedEdge` (`+edge.<sha12>`), or
/// a host-built `LocalEdge` (`+local.<sha40>`).
pub fn parse_build_identity(raw: &str) -> Result<BuildIdentityVersion, AdmissionError> {
    let trimmed = raw.trim();
    let parsed = Version::parse(trimmed).map_err(|err| AdmissionError::InvalidActiveVersion {
        value: raw.to_owned(),
        detail: err.to_string(),
    })?;
    if !parsed.pre.is_empty() {
        return Err(AdmissionError::InvalidActiveVersion {
            value: raw.to_owned(),
            detail: "must not contain prerelease suffix".into(),
        });
    }
    let core = Version::new(parsed.major, parsed.minor, parsed.patch);
    let build = parsed.build.as_str();
    if build.is_empty() {
        return Ok(BuildIdentityVersion::Stable(core));
    }
    if let Some(sha12) = build.strip_prefix("edge.") {
        if sha12.len() == 12
            && sha12
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Ok(BuildIdentityVersion::PublishedEdge {
                core,
                sha12: sha12.to_owned(),
            });
        }
        return Err(AdmissionError::InvalidActiveVersion {
            value: raw.to_owned(),
            detail: "must carry 12 lowercase hex chars after `+edge.`".into(),
        });
    }
    if let Some(sha40) = build.strip_prefix("local.") {
        if let Ok(parsed_sha) = Sha1Commit::parse(sha40) {
            return Ok(BuildIdentityVersion::LocalEdge {
                core,
                sha40: parsed_sha,
            });
        }
        return Err(AdmissionError::InvalidActiveVersion {
            value: raw.to_owned(),
            detail: "must carry 40 lowercase hex chars after `+local.`".into(),
        });
    }
    Err(AdmissionError::InvalidActiveVersion {
        value: raw.to_owned(),
        detail: format!("unrecognized build metadata `+{build}`"),
    })
}

/// Settles published `edge` and local canonical `main` candidates in one pure
/// decision (`project/instrukt/spec/domain/runner`, Admission, monotonicity,
/// and idempotency):
/// 1. Proved published rejoin (including equality) against an active local build
///    always wins immediately, even if `main` has advanced further.
/// 2. An older published build never downgrades an active local build.
/// 3. An eligible published fallback wins when local work is absent, blocked,
///    suppressed by the failed-local bookmark, or not strictly ahead of both
///    active and published.
/// 4. Otherwise, an eligible canonical `main` tip strictly descending from both
///    active and current published is selected for local verification and build.
pub fn decide_edge_update(
    input: &EdgeAdmissionInput<'_>,
) -> Result<EdgeSourceDecision, AdmissionError> {
    let mut withhold_etag = false;
    let mut published_eligible: Option<EdgeManifest> = None;
    let mut published_rejoin = false;

    if let Some(manifest) = input.published {
        let cand_core = parse_edge_core(&manifest.identity)?;
        if cand_core >= *input.active.core() {
            if input.active.is_local() {
                match (input.published_on_main, input.published_vs_active) {
                    (Some(true), Some(Ancestry::Equal | Ancestry::CandidateNewer)) => {
                        published_rejoin = true;
                        published_eligible = Some(manifest.clone());
                    }
                    (Some(true), Some(Ancestry::CandidateOlder)) => {
                        // Active local build is strictly ahead of published edge: never downgrade.
                    }
                    _ => {
                        // Missing, diverged, or incomplete proof authorizes no replacement
                        // and must not commit the release validator as settled.
                        withhold_etag = true;
                    }
                }
            } else {
                match evaluate_edge(
                    input.active_raw,
                    manifest,
                    input.applied_history,
                    input.last_applied_asset_updated_at,
                )? {
                    EdgeDecision::Update(edge) => {
                        published_eligible = Some(edge);
                    }
                    EdgeDecision::UpToDate => {}
                }
            }
        }
    }

    // Rule 1: Proved rejoin onto published edge always takes priority.
    if published_rejoin && let Some(edge) = published_eligible {
        return Ok(EdgeSourceDecision::InstallPublished(edge));
    }

    // Check whether local canonical main is eligible, unblocked, unsuppressed,
    // and strictly ahead of both active and current published.
    let local_suppressed = input.observed_tip.is_some_and(|tip| {
        input
            .failed_local
            .is_some_and(|failed| failed.blocks_same_tip(tip, input.available_disk_bytes))
    });
    if !input.local_blocked
        && !local_suppressed
        && let Some(tip) = input.observed_tip
    {
        let ahead_of_active = input.tip_vs_active == Some(Ancestry::CandidateNewer);
        let ahead_of_published = match input.published {
            Some(_) => input.tip_vs_published == Some(Ancestry::CandidateNewer),
            None => input
                .tip_vs_published
                .is_none_or(|rel| rel == Ancestry::CandidateNewer),
        };
        if ahead_of_active && ahead_of_published {
            let deferring_published = published_eligible.is_some();
            return Ok(EdgeSourceDecision::BuildLocal {
                commit: tip.clone(),
                withhold_etag: withhold_etag || deferring_published,
            });
        }
        if matches!(input.tip_vs_active, Some(Ancestry::Unresolved))
            || matches!(input.tip_vs_published, Some(Ancestry::Unresolved))
        {
            withhold_etag = true;
        }
    }

    // Rule 2: Published update or fallback after local failure/block.
    if let Some(edge) = published_eligible {
        return Ok(EdgeSourceDecision::InstallPublished(edge));
    }

    Ok(EdgeSourceDecision::UpToDate { withhold_etag })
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

/// Whether a release asset is ready for download (`state` absent on older/fake
/// servers or explicitly `"uploaded"`; excludes incomplete `"starter"` assets).
fn asset_is_ready(asset: &ReleaseAsset) -> bool {
    asset
        .state
        .as_deref()
        .is_none_or(|state| state == "uploaded")
}

/// Whether `release` publishes both `SHA256SUMS` and a ready archive for `target`.
pub fn has_target_release_assets(release: &ReleaseRecord, target: &str) -> bool {
    let expected_archive = format!("instrukt-{}-{target}.tar.gz", release.tag_name);
    let has_sums = release
        .assets
        .iter()
        .any(|asset| asset.name == "SHA256SUMS" && asset_is_ready(asset));
    let has_archive = release
        .assets
        .iter()
        .any(|asset| asset.name == expected_archive && asset_is_ready(asset));
    has_sums && has_archive
}

/// Evaluates published `stable` releases carrying `target` against `active` by
/// true SemVer order.
pub fn evaluate_stable(
    active: &str,
    releases: &[ReleaseRecord],
    target: &str,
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
        if !has_target_release_assets(release, target) {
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

    fn stable_release_for(tag: &str, targets: &[&str]) -> ReleaseRecord {
        let mut assets = vec![ReleaseAsset {
            name: "SHA256SUMS".to_owned(),
            download_url: format!(
                "https://github.com/InstruktAI/instrukt/releases/download/{tag}/SHA256SUMS"
            ),
            state: Some("uploaded".to_owned()),
            updated_at: None,
            size: None,
        }];
        for target in targets {
            let name = format!("instrukt-{tag}-{target}.tar.gz");
            assets.push(ReleaseAsset {
                download_url: format!(
                    "https://github.com/InstruktAI/instrukt/releases/download/{tag}/{name}"
                ),
                name,
                state: Some("uploaded".to_owned()),
                updated_at: None,
                size: None,
            });
        }
        ReleaseRecord {
            tag_name: tag.to_owned(),
            draft: false,
            prerelease: false,
            html_url: Some(format!(
                "https://github.com/InstruktAI/instrukt/releases/tag/{tag}"
            )),
            assets,
        }
    }

    fn stable_release(tag: &str) -> ReleaseRecord {
        stable_release_for(tag, &SUPPORTED_TARGETS)
    }

    #[test]
    fn stable_admission_handles_0x_patch_and_breaking_minor_and_1x_minor_and_breaking_major() {
        let target = "aarch64-apple-darwin";
        // 0.4.1 -> 0.4.2 compatible patch
        let d = evaluate_stable(
            "0.4.1",
            &[stable_release("v0.4.2"), stable_release("v0.4.1")],
            target,
        )
        .unwrap();
        assert_eq!(d.compatible.unwrap().version, Version::new(0, 4, 2));
        assert!(d.breaking.is_none());

        // 0.4.2 -> 0.5.0 breaking hold
        let d = evaluate_stable("0.4.2", &[stable_release("v0.5.0")], target).unwrap();
        assert!(d.compatible.is_none());
        assert_eq!(d.breaking.unwrap().version, Version::new(0, 5, 0));

        // 1.2.0 -> 1.3.0 compatible 1.x minor
        let d = evaluate_stable("1.2.0", &[stable_release("v1.3.0")], target).unwrap();
        assert_eq!(d.compatible.unwrap().version, Version::new(1, 3, 0));
        assert!(d.breaking.is_none());

        // 1.3.0 -> 2.0.0 breaking major hold
        let d = evaluate_stable("1.3.0", &[stable_release("v2.0.0")], target).unwrap();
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
            target,
        )
        .unwrap();
        assert_eq!(d.compatible.unwrap().version, Version::new(0, 4, 2));
        assert_eq!(d.breaking.unwrap().version, Version::new(0, 6, 0));
    }

    #[test]
    fn stable_admission_skips_releases_lacking_host_target_or_with_starter_assets() {
        let mac = "aarch64-apple-darwin";
        let linux_only = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"];

        // Newer compatible v0.4.3 and breaking v0.6.0 have Linux only; macOS
        // selects compatible v0.4.2 and holds breaking v0.5.0 without touching v0.4.3/v0.6.0.
        let mut starter_mac = stable_release_for("v0.4.4", &linux_only);
        starter_mac.assets.push(ReleaseAsset {
            name: "instrukt-v0.4.4-aarch64-apple-darwin.tar.gz".to_owned(),
            download_url: "https://github.com/InstruktAI/instrukt/releases/download/v0.4.4/instrukt-v0.4.4-aarch64-apple-darwin.tar.gz".to_owned(),
            state: Some("starter".to_owned()),
            updated_at: None,
            size: Some(0),
        });
        let releases = [
            stable_release_for("v0.6.0", &linux_only),
            stable_release("v0.5.0"),
            starter_mac,
            stable_release_for("v0.4.3", &linux_only),
            stable_release("v0.4.2"),
        ];
        let mac_decision = evaluate_stable("0.4.1", &releases, mac).unwrap();
        assert_eq!(
            mac_decision.compatible.unwrap().version,
            Version::new(0, 4, 2)
        );
        assert_eq!(
            mac_decision.breaking.unwrap().version,
            Version::new(0, 5, 0)
        );

        // Linux sees v0.4.4 as compatible and v0.6.0 as breaking immediately.
        let linux_decision =
            evaluate_stable("0.4.1", &releases, "x86_64-unknown-linux-gnu").unwrap();
        assert_eq!(
            linux_decision.compatible.unwrap().version,
            Version::new(0, 4, 4)
        );
        assert_eq!(
            linux_decision.breaking.unwrap().version,
            Version::new(0, 6, 0)
        );
    }

    #[test]
    fn stable_admission_never_downgrades_from_edge_or_newer_version() {
        let target = "aarch64-apple-darwin";
        let d = evaluate_stable(
            "0.4.0+edge.aaaaaaaaaaaa",
            &[stable_release("v0.4.0"), stable_release("v0.3.9")],
            target,
        )
        .unwrap();
        assert!(d.compatible.is_none());
        assert!(d.breaking.is_none());

        // Switching edge -> stable still admits a strictly newer compatible stable release
        let d = evaluate_stable(
            "0.4.0+edge.aaaaaaaaaaaa",
            &[stable_release("v0.4.1")],
            target,
        )
        .unwrap();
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

    fn edge_manifest(sha: &Sha1Commit, updated_at: &str) -> EdgeManifest {
        EdgeManifest {
            identity: format!("0.1.0+edge.{}", &sha.as_str()[..12]),
            archive_name: format!("instrukt-{}.tar.gz", &sha.as_str()[..12]),
            sha256: "0".repeat(64),
            asset_updated_at: Some(updated_at.into()),
        }
    }

    #[test]
    fn parse_build_identity_accepts_stable_semver() {
        assert_eq!(
            parse_build_identity("0.4.1").unwrap(),
            BuildIdentityVersion::Stable(Version::new(0, 4, 1))
        );
    }

    #[test]
    fn parse_build_identity_accepts_published_edge() {
        assert_eq!(
            parse_build_identity("0.4.1+edge.abcdef012345").unwrap(),
            BuildIdentityVersion::PublishedEdge {
                core: Version::new(0, 4, 1),
                sha12: "abcdef012345".into(),
            }
        );
    }

    #[test]
    fn parse_build_identity_accepts_local_edge_commit_sha() {
        let sha40 = Sha1Commit::parse(&"a".repeat(40)).unwrap();
        assert_eq!(
            parse_build_identity(&format!("0.4.1+local.{sha40}")).unwrap(),
            BuildIdentityVersion::LocalEdge {
                core: Version::new(0, 4, 1),
                sha40,
            }
        );
    }

    #[test]
    fn parse_build_identity_rejects_short_local_sha() {
        assert!(parse_build_identity("0.4.1+local.short").is_err());
    }

    #[test]
    fn parse_build_identity_rejects_uppercase_edge_sha() {
        assert!(parse_build_identity("0.4.1+edge.ABCDEF012345").is_err());
    }

    #[test]
    fn parse_build_identity_rejects_prerelease_version() {
        assert!(parse_build_identity("0.4.1-rc.1").is_err());
    }

    #[test]
    fn parse_build_identity_rejects_unknown_build_metadata() {
        assert!(parse_build_identity("0.4.1+unknown.abc").is_err());
    }

    #[test]
    fn combined_edge_decision_ignores_older_published_without_downgrading_active_local() {
        let sha_a = Sha1Commit::parse(&"1".repeat(40)).unwrap();
        let sha_b = Sha1Commit::parse(&"2".repeat(40)).unwrap();
        let local_b_str = format!("0.1.0+local.{sha_b}");
        let local_b = parse_build_identity(&local_b_str).unwrap();
        let edge_a = edge_manifest(&sha_a, "2030-01-10T00:00:00Z");

        let decision = decide_edge_update(&EdgeAdmissionInput {
            active_raw: &local_b_str,
            active: &local_b,
            published: Some(&edge_a),
            published_on_main: Some(true),
            published_vs_active: Some(Ancestry::CandidateOlder),
            observed_tip: None,
            tip_vs_active: None,
            tip_vs_published: None,
            local_blocked: false,
            failed_local: None,
            available_disk_bytes: None,
            applied_history: &[],
            last_applied_asset_updated_at: None,
        })
        .unwrap();
        assert_eq!(
            decision,
            EdgeSourceDecision::UpToDate {
                withhold_etag: false
            }
        );
    }

    #[test]
    fn combined_edge_decision_rejoins_at_equality_over_newer_main_tip() {
        let sha_b = Sha1Commit::parse(&"2".repeat(40)).unwrap();
        let sha_c = Sha1Commit::parse(&"3".repeat(40)).unwrap();
        let local_b_str = format!("0.1.0+local.{sha_b}");
        let local_b = parse_build_identity(&local_b_str).unwrap();
        let edge_b = edge_manifest(&sha_b, "2030-01-11T00:00:00Z");

        let decision = decide_edge_update(&EdgeAdmissionInput {
            active_raw: &local_b_str,
            active: &local_b,
            published: Some(&edge_b),
            published_on_main: Some(true),
            published_vs_active: Some(Ancestry::Equal),
            observed_tip: Some(&sha_c),
            tip_vs_active: Some(Ancestry::CandidateNewer),
            tip_vs_published: Some(Ancestry::CandidateNewer),
            local_blocked: false,
            failed_local: None,
            available_disk_bytes: None,
            applied_history: &[],
            last_applied_asset_updated_at: None,
        })
        .unwrap();
        assert_eq!(decision, EdgeSourceDecision::InstallPublished(edge_b));
    }

    #[test]
    fn combined_edge_decision_rejoins_when_published_supersedes_active_local() {
        let sha_b = Sha1Commit::parse(&"2".repeat(40)).unwrap();
        let sha_c = Sha1Commit::parse(&"3".repeat(40)).unwrap();
        let sha_d = Sha1Commit::parse(&"4".repeat(40)).unwrap();
        let local_b_str = format!("0.1.0+local.{sha_b}");
        let local_b = parse_build_identity(&local_b_str).unwrap();
        let edge_c = edge_manifest(&sha_c, "2030-01-12T00:00:00Z");

        let decision = decide_edge_update(&EdgeAdmissionInput {
            active_raw: &local_b_str,
            active: &local_b,
            published: Some(&edge_c),
            published_on_main: Some(true),
            published_vs_active: Some(Ancestry::CandidateNewer),
            observed_tip: Some(&sha_d),
            tip_vs_active: Some(Ancestry::CandidateNewer),
            tip_vs_published: Some(Ancestry::CandidateNewer),
            local_blocked: false,
            failed_local: None,
            available_disk_bytes: None,
            applied_history: &[],
            last_applied_asset_updated_at: None,
        })
        .unwrap();
        assert_eq!(decision, EdgeSourceDecision::InstallPublished(edge_c));
    }

    #[test]
    fn combined_edge_decision_withholds_etag_when_local_proof_is_unresolved() {
        let sha_b = Sha1Commit::parse(&"2".repeat(40)).unwrap();
        let local_b_str = format!("0.1.0+local.{sha_b}");
        let local_b = parse_build_identity(&local_b_str).unwrap();
        let edge_b = edge_manifest(&sha_b, "2030-01-11T00:00:00Z");

        let decision = decide_edge_update(&EdgeAdmissionInput {
            active_raw: &local_b_str,
            active: &local_b,
            published: Some(&edge_b),
            published_on_main: Some(false),
            published_vs_active: Some(Ancestry::Unresolved),
            observed_tip: None,
            tip_vs_active: None,
            tip_vs_published: None,
            local_blocked: false,
            failed_local: None,
            available_disk_bytes: None,
            applied_history: &[],
            last_applied_asset_updated_at: None,
        })
        .unwrap();
        assert_eq!(
            decision,
            EdgeSourceDecision::UpToDate {
                withhold_etag: true
            }
        );
    }

    #[test]
    fn combined_edge_decision_falls_back_to_published_when_tip_failed_to_build() {
        use super::super::_state::{FailedLocalBuild, LocalFailureCause};

        let sha_a = Sha1Commit::parse(&"1".repeat(40)).unwrap();
        let sha_b = Sha1Commit::parse(&"2".repeat(40)).unwrap();
        let sha_c = Sha1Commit::parse(&"3".repeat(40)).unwrap();
        let edge_a = edge_manifest(&sha_a, "2030-01-10T00:00:00Z");
        let edge_b = edge_manifest(&sha_b, "2030-01-11T00:00:00Z");
        let active_a_str = edge_a.identity.clone();
        let active_a = parse_build_identity(&active_a_str).unwrap();
        let failed_c = FailedLocalBuild {
            commit: sha_c.clone(),
            cause: LocalFailureCause::Build,
        };

        let decision = decide_edge_update(&EdgeAdmissionInput {
            active_raw: &active_a_str,
            active: &active_a,
            published: Some(&edge_b),
            published_on_main: Some(true),
            published_vs_active: Some(Ancestry::CandidateNewer),
            observed_tip: Some(&sha_c),
            tip_vs_active: Some(Ancestry::CandidateNewer),
            tip_vs_published: Some(Ancestry::CandidateNewer),
            local_blocked: false,
            failed_local: Some(&failed_c),
            available_disk_bytes: None,
            applied_history: &[],
            last_applied_asset_updated_at: None,
        })
        .unwrap();
        assert_eq!(decision, EdgeSourceDecision::InstallPublished(edge_b));
    }

    #[test]
    fn combined_edge_decision_suppresses_disk_failed_tip_below_threshold() {
        use super::super::_state::{FailedLocalBuild, LocalFailureCause};

        let sha_a = Sha1Commit::parse(&"1".repeat(40)).unwrap();
        let sha_c = Sha1Commit::parse(&"3".repeat(40)).unwrap();
        let edge_a = edge_manifest(&sha_a, "2030-01-10T00:00:00Z");
        let active_a_str = edge_a.identity.clone();
        let active_a = parse_build_identity(&active_a_str).unwrap();
        let disk_c = FailedLocalBuild {
            commit: sha_c.clone(),
            cause: LocalFailureCause::Disk {
                required_free_bytes: std::num::NonZeroU64::new(30_000).unwrap(),
            },
        };

        let suppressed = decide_edge_update(&EdgeAdmissionInput {
            active_raw: &active_a_str,
            active: &active_a,
            published: Some(&edge_a),
            published_on_main: Some(true),
            published_vs_active: Some(Ancestry::Equal),
            observed_tip: Some(&sha_c),
            tip_vs_active: Some(Ancestry::CandidateNewer),
            tip_vs_published: Some(Ancestry::CandidateNewer),
            local_blocked: false,
            failed_local: Some(&disk_c),
            available_disk_bytes: Some(29_999),
            applied_history: &[],
            last_applied_asset_updated_at: None,
        })
        .unwrap();
        assert_eq!(
            suppressed,
            EdgeSourceDecision::UpToDate {
                withhold_etag: false
            }
        );
    }

    #[test]
    fn combined_edge_decision_retries_disk_failed_tip_once_headroom_meets_threshold() {
        use super::super::_state::{FailedLocalBuild, LocalFailureCause};

        let sha_a = Sha1Commit::parse(&"1".repeat(40)).unwrap();
        let sha_c = Sha1Commit::parse(&"3".repeat(40)).unwrap();
        let edge_a = edge_manifest(&sha_a, "2030-01-10T00:00:00Z");
        let active_a_str = edge_a.identity.clone();
        let active_a = parse_build_identity(&active_a_str).unwrap();
        let disk_c = FailedLocalBuild {
            commit: sha_c.clone(),
            cause: LocalFailureCause::Disk {
                required_free_bytes: std::num::NonZeroU64::new(30_000).unwrap(),
            },
        };

        let recovered = decide_edge_update(&EdgeAdmissionInput {
            active_raw: &active_a_str,
            active: &active_a,
            published: Some(&edge_a),
            published_on_main: Some(true),
            published_vs_active: Some(Ancestry::Equal),
            observed_tip: Some(&sha_c),
            tip_vs_active: Some(Ancestry::CandidateNewer),
            tip_vs_published: Some(Ancestry::CandidateNewer),
            local_blocked: false,
            failed_local: Some(&disk_c),
            available_disk_bytes: Some(30_000),
            applied_history: &[],
            last_applied_asset_updated_at: None,
        })
        .unwrap();
        assert_eq!(
            recovered,
            EdgeSourceDecision::BuildLocal {
                commit: sha_c,
                withhold_etag: false,
            }
        );
    }
}
