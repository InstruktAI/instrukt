//! Isolated build-script probes verifying `crates/instrukt-core/build.rs`
//! source identity formatting and release-authority checks against real Cargo
//! inputs without modifying any live installation.

use std::ffi::OsString;
use std::io::Write as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use instrukt_core::{fsx, git};

#[path = "../build.rs"]
mod build_script;

const PROBE_ENV: &str = "INSTRUKT_BUILD_IDENTITY_PROBE";

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Child-process entrypoint for running `build.rs` in an isolated subprocess
/// with controlled Cargo/identity environment variables and zero `rustc` or
/// toolchain invocation at test time.
#[test]
fn build_script_probe_dispatch() {
    if std::env::var_os(PROBE_ENV).is_none() {
        return;
    }
    let code = match build_script::main() {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("Error: {err:?}");
            1
        }
    };
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code);
}

struct Probe {
    _dir: tempfile::TempDir,
    workspace: PathBuf,
    manifest_dir: PathBuf,
    head_sha: String,
}

impl Probe {
    fn new() -> TestResult<Self> {
        let dir = fsx::temp_dir(tempfile::Builder::new().prefix("build-identity-probe-"))?;
        let workspace = dir.path().join("repo");
        let manifest_dir = workspace.join("crates/instrukt-core");
        fsx::create_dir_all(&manifest_dir)?;

        // Minimal release-authored files required by build.rs after identity checks.
        write_file(
            &workspace,
            "docs/domain/company-base/index.yaml",
            "domain: company-base\n",
        )?;
        write_file(
            &workspace,
            "docs/domain/company-base/_publication/company.yaml",
            "schema_version: 1\n",
        )?;
        write_file(
            &workspace,
            "docs/_assets/company-home/company.md",
            "# Company\n",
        )?;
        write_file(
            &workspace,
            "docs/_assets/publication/knowledge-reading.md",
            "# Reading\n",
        )?;

        git::run(&workspace, ["init", "-q", "--initial-branch=main"])?;
        git::run(&workspace, ["config", "user.name", "Test Developer"])?;
        git::run(&workspace, ["config", "user.email", "dev@example.test"])?;
        git::run(&workspace, ["config", "commit.gpgsign", "false"])?;
        git::run(&workspace, ["add", "."])?;
        git::run(&workspace, ["commit", "-q", "-m", "seed"])?;
        let head_sha = git::run(&workspace, ["rev-parse", "HEAD"])?;
        git::run(&workspace, ["checkout", "-q", "--detach", &head_sha])?;

        Ok(Self {
            _dir: dir,
            workspace,
            manifest_dir,
            head_sha,
        })
    }

    fn run(
        &self,
        profile: &str,
        version: &str,
        extra_env: &[(&str, OsString)],
    ) -> TestResult<Output> {
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.args([
            "--exact",
            "build_script_probe_dispatch",
            "--nocapture",
            "--quiet",
        ]);
        for key in [
            "INSTRUKT_EDGE_SHA",
            "INSTRUKT_LOCAL_SHA",
            "INSTRUKT_SOURCE_SHA",
            "INSTRUKT_RELEASE_BUILD",
            "INSTRUKT_RELEASE_VERSION",
            "INSTRUKT_LOCAL_SOURCE_ROOT",
            "CARGO_CFG_DEBUG_ASSERTIONS",
        ] {
            cmd.env_remove(key);
        }
        cmd.env(PROBE_ENV, "1")
            .env("CARGO_MANIFEST_DIR", &self.manifest_dir)
            .env("CARGO_PKG_VERSION", version)
            .env("PROFILE", profile);
        for (key, value) in extra_env {
            cmd.env(key, value);
        }
        Ok(cmd.output()?)
    }
}

fn write_file(root: &Path, rel: &str, body: &str) -> TestResult {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fsx::create_dir_all(parent)?;
    }
    fsx::write(&path, body)?;
    Ok(())
}

fn stdout_lines(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

fn emitted_version(output: &Output) -> String {
    stdout_lines(output)
        .into_iter()
        .find_map(|line| {
            line.strip_prefix("cargo::rustc-env=INSTRUKT_BUILD_VERSION=")
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

fn emitted_source_commit(output: &Output) -> String {
    stdout_lines(output)
        .into_iter()
        .find_map(|line| {
            line.strip_prefix("cargo::rustc-env=INSTRUKT_SOURCE_COMMIT=")
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

fn has_release_cfg(output: &Output) -> bool {
    stdout_lines(output)
        .iter()
        .any(|line| line == "cargo::rustc-cfg=instrukt_release_build")
}

#[test]
fn stable_build_without_source_sha_stays_development_identity() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run("release", "0.1.0", &[])?;
    assert!(out.status.success());
    insta::assert_snapshot!(emitted_version(&out), @"0.1.0");
    assert!(!has_release_cfg(&out));
    Ok(())
}

#[test]
fn empty_edge_sha_preserves_stable_identity_without_release_cfg() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[("INSTRUKT_EDGE_SHA", OsString::from(""))],
    )?;
    assert!(out.status.success());
    insta::assert_snapshot!(emitted_version(&out), @"0.1.0");
    assert!(!has_release_cfg(&out));
    Ok(())
}

#[test]
fn ci_published_edge_build_emits_edge_identity_and_release_cfg() -> TestResult {
    let probe = Probe::new()?;
    let sha = "a".repeat(40);
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_EDGE_SHA", OsString::from(&sha)),
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
        ],
    )?;
    assert!(out.status.success());
    insta::assert_snapshot!(emitted_version(&out), @"0.1.0+edge.aaaaaaaaaaaa");
    assert!(has_release_cfg(&out));
    Ok(())
}

#[test]
fn development_local_build_emits_local_identity_without_release_cfg() -> TestResult {
    let probe = Probe::new()?;
    let sha = "a".repeat(40);
    let out = probe.run(
        "release",
        "0.1.0",
        &[("INSTRUKT_LOCAL_SHA", OsString::from(&sha))],
    )?;
    assert!(out.status.success());
    insta::assert_snapshot!(
        emitted_version(&out),
        @"0.1.0+local.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert!(!has_release_cfg(&out));
    assert!(
        stdout_lines(&out)
            .iter()
            .any(|line| line == "cargo::rerun-if-env-changed=INSTRUKT_LOCAL_SHA")
    );
    Ok(())
}

#[test]
fn rejects_short_local_sha() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[("INSTRUKT_LOCAL_SHA", OsString::from("abcdef123456"))],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn rejects_uppercase_local_sha() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[("INSTRUKT_LOCAL_SHA", OsString::from("A".repeat(40)))],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn rejects_non_utf8_local_sha() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[("INSTRUKT_LOCAL_SHA", OsString::from_vec(vec![0xff, 0xfe]))],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn rejects_mixed_edge_and_local_shas() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_EDGE_SHA", OsString::from("a".repeat(40))),
            ("INSTRUKT_LOCAL_SHA", OsString::from("b".repeat(40))),
        ],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn rejects_local_version_exceeding_sixty_four_characters() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "123456.789012.3456",
        &[("INSTRUKT_LOCAL_SHA", OsString::from("a".repeat(40)))],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn rejects_ci_release_intent_combined_with_local_sha_without_steering_to_local_door() -> TestResult
{
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_LOCAL_SHA", OsString::from("a".repeat(40))),
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
        ],
    )?;
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    insta::assert_snapshot!(
        stderr.trim(),
        @r#"Error: "INSTRUKT_RELEASE_BUILD=1 cannot be combined with INSTRUKT_LOCAL_SHA; local checkouts use development identity""#
    );
    Ok(())
}

#[test]
fn rejects_local_release_intent_without_local_sha() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            (
                "INSTRUKT_LOCAL_SOURCE_ROOT",
                probe.workspace.clone().into_os_string(),
            ),
        ],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn rejects_debug_profile_release_intent() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "debug",
        "0.1.0",
        &[("INSTRUKT_RELEASE_BUILD", OsString::from("1"))],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn rejects_release_profile_with_debug_assertions_for_local_release_intent() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&probe.head_sha)),
            (
                "INSTRUKT_LOCAL_SOURCE_ROOT",
                probe.workspace.clone().into_os_string(),
            ),
            ("CARGO_CFG_DEBUG_ASSERTIONS", OsString::from("")),
        ],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn local_release_intent_accepts_clean_detached_head_matching_source_root() -> TestResult {
    let probe = Probe::new()?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&probe.head_sha)),
            (
                "INSTRUKT_LOCAL_SOURCE_ROOT",
                probe.workspace.clone().into_os_string(),
            ),
        ],
    )?;
    assert!(
        out.status.success(),
        "valid local release build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(has_release_cfg(&out));
    let redacted = emitted_version(&out).replace(&probe.head_sha, "[HEAD_SHA]");
    insta::assert_snapshot!(redacted, @"0.1.0+local.[HEAD_SHA]");
    Ok(())
}

#[test]
fn local_release_intent_rejects_mismatched_head_sha() -> TestResult {
    let probe = Probe::new()?;
    let wrong_sha = if probe.head_sha.starts_with('0') {
        "1".repeat(40)
    } else {
        "0".repeat(40)
    };
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&wrong_sha)),
            (
                "INSTRUKT_LOCAL_SOURCE_ROOT",
                probe.workspace.clone().into_os_string(),
            ),
        ],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn local_release_intent_rejects_mismatched_source_root() -> TestResult {
    let probe = Probe::new()?;
    let other_root = probe._dir.path().join("other");
    fsx::create_dir_all(&other_root)?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&probe.head_sha)),
            ("INSTRUKT_LOCAL_SOURCE_ROOT", other_root.into_os_string()),
        ],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn local_release_intent_rejects_dirty_working_tree() -> TestResult {
    let probe = Probe::new()?;
    fsx::write(probe.workspace.join("untracked.txt"), "dirty\n")?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&probe.head_sha)),
            (
                "INSTRUKT_LOCAL_SOURCE_ROOT",
                probe.workspace.clone().into_os_string(),
            ),
        ],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn local_release_intent_rejects_named_branch_checkout() -> TestResult {
    let probe = Probe::new()?;
    git::run(&probe.workspace, ["checkout", "-q", "main"])?;
    let out = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&probe.head_sha)),
            (
                "INSTRUKT_LOCAL_SOURCE_ROOT",
                probe.workspace.clone().into_os_string(),
            ),
        ],
    )?;
    assert!(!out.status.success());
    Ok(())
}

#[test]
fn source_commit_follows_source_edge_and_local_shas_and_rejects_mismatch() -> TestResult {
    let probe = Probe::new()?;
    let sha_a = "a".repeat(40);
    let sha_b = "b".repeat(40);

    // Stable build with INSTRUKT_SOURCE_SHA emits the source commit without changing BUILD_VERSION.
    let stable = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_SOURCE_SHA", OsString::from(&sha_a)),
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
        ],
    )?;
    assert!(stable.status.success());
    assert_eq!(emitted_version(&stable), "0.1.0");
    assert_eq!(emitted_source_commit(&stable), sha_a);

    // Edge build emits the full 40-char edge SHA as INSTRUKT_SOURCE_COMMIT,
    // both alone and when paired with matching INSTRUKT_SOURCE_SHA from checkout HEAD.
    let edge = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_EDGE_SHA", OsString::from(&sha_a)),
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
        ],
    )?;
    assert!(edge.status.success());
    assert_eq!(emitted_source_commit(&edge), sha_a);

    let edge_with_source = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_EDGE_SHA", OsString::from(&sha_a)),
            ("INSTRUKT_SOURCE_SHA", OsString::from(&sha_a)),
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
        ],
    )?;
    assert!(edge_with_source.status.success());
    assert_eq!(emitted_source_commit(&edge_with_source), sha_a);

    // Mismatched INSTRUKT_SOURCE_SHA and INSTRUKT_EDGE_SHA is refused.
    let edge_mismatch = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_EDGE_SHA", OsString::from(&sha_a)),
            ("INSTRUKT_SOURCE_SHA", OsString::from(&sha_b)),
        ],
    )?;
    assert!(!edge_mismatch.status.success());

    // Mismatched INSTRUKT_SOURCE_SHA and INSTRUKT_LOCAL_SHA is refused.
    let local_mismatch = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_LOCAL_SHA", OsString::from(&sha_a)),
            ("INSTRUKT_SOURCE_SHA", OsString::from(&sha_b)),
        ],
    )?;
    assert!(!local_mismatch.status.success());

    // Plain development build without any SHA emits an empty INSTRUKT_SOURCE_COMMIT.
    let dev = probe.run("debug", "0.1.0", &[])?;
    assert!(dev.status.success());
    assert_eq!(emitted_source_commit(&dev), "");
    Ok(())
}

#[test]
fn release_version_override_injects_validated_semver_for_ci_and_local_builds() -> TestResult {
    let probe = Probe::new()?;
    let sha = &probe.head_sha;

    // CI stable release build with INSTRUKT_RELEASE_VERSION > CARGO_PKG_VERSION compiles decided version.
    let stable = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
            ("INSTRUKT_SOURCE_SHA", OsString::from(sha)),
            ("INSTRUKT_RELEASE_VERSION", OsString::from("0.2.0")),
        ],
    )?;
    assert!(
        stable.status.success(),
        "{}",
        String::from_utf8_lossy(&stable.stderr)
    );
    assert_eq!(emitted_version(&stable), "0.2.0");
    assert_eq!(emitted_source_commit(&stable), *sha);
    assert!(has_release_cfg(&stable));

    // CI edge build with INSTRUKT_RELEASE_VERSION composes <version>+edge.<sha12>.
    let edge = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
            ("INSTRUKT_EDGE_SHA", OsString::from(sha)),
            ("INSTRUKT_SOURCE_SHA", OsString::from(sha)),
            ("INSTRUKT_RELEASE_VERSION", OsString::from("0.2.0")),
        ],
    )?;
    assert!(
        edge.status.success(),
        "{}",
        String::from_utf8_lossy(&edge.stderr)
    );
    assert_eq!(emitted_version(&edge), format!("0.2.0+edge.{}", &sha[..12]));
    assert!(has_release_cfg(&edge));

    // Local build with INSTRUKT_RELEASE_VERSION composes <version>+local.<sha40>.
    let local = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(sha)),
            (
                "INSTRUKT_LOCAL_SOURCE_ROOT",
                probe.workspace.as_os_str().to_os_string(),
            ),
            ("INSTRUKT_RELEASE_VERSION", OsString::from("0.2.0")),
        ],
    )?;
    assert!(
        local.status.success(),
        "{}",
        String::from_utf8_lossy(&local.stderr)
    );
    assert_eq!(emitted_version(&local), format!("0.2.0+local.{sha}"));
    assert!(has_release_cfg(&local));

    // Refuses stable override without INSTRUKT_RELEASE_BUILD=1 or without INSTRUKT_SOURCE_SHA.
    let no_release_build = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_SOURCE_SHA", OsString::from(sha)),
            ("INSTRUKT_RELEASE_VERSION", OsString::from("0.2.0")),
        ],
    )?;
    assert!(!no_release_build.status.success());

    let no_source_sha = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
            ("INSTRUKT_RELEASE_VERSION", OsString::from("0.2.0")),
        ],
    )?;
    assert!(!no_source_sha.status.success());

    // Refuses malformed SemVer, leading zeros, prerelease, or downgrade below workspace version.
    for bad in ["v0.2.0", "0.02.0", "0.2.0-rc.1", "0.2.0+meta", "0.0.9"] {
        let out = probe.run(
            "release",
            "0.1.0",
            &[
                ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
                ("INSTRUKT_SOURCE_SHA", OsString::from(sha)),
                ("INSTRUKT_RELEASE_VERSION", OsString::from(bad)),
            ],
        )?;
        assert!(!out.status.success(), "expected {bad} to be rejected");
    }

    Ok(())
}
