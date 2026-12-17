//! Isolated build-script probes verifying `crates/instrukt-core/build.rs`
//! source identity formatting and release-authority checks against real Cargo
//! inputs without modifying any live installation.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use instrukt_core::{fsx, git};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Probe {
    _dir: tempfile::TempDir,
    binary: PathBuf,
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
        // Detach HEAD to model Task 5's clean detached materialization.
        git::run(&workspace, ["checkout", "-q", "--detach", &head_sha])?;

        let binary = dir.path().join("build-script-probe");
        let core_manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let build_rs = core_manifest.join("build.rs");
        let compiled = Command::new("rustc")
            .args(["--edition", "2024"])
            .arg(&build_rs)
            .arg("-o")
            .arg(&binary)
            .env("CARGO_MANIFEST_DIR", &manifest_dir)
            .env("CARGO_PKG_VERSION", "0.1.0")
            .output()?;
        assert!(
            compiled.status.success(),
            "compiling build.rs failed: {}",
            String::from_utf8_lossy(&compiled.stderr)
        );

        Ok(Self {
            _dir: dir,
            binary,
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
        let mut cmd = Command::new(&self.binary);
        for key in [
            "INSTRUKT_EDGE_SHA",
            "INSTRUKT_LOCAL_SHA",
            "INSTRUKT_RELEASE_BUILD",
            "INSTRUKT_LOCAL_SOURCE_ROOT",
            "CARGO_CFG_DEBUG_ASSERTIONS",
        ] {
            cmd.env_remove(key);
        }
        cmd.env("CARGO_MANIFEST_DIR", &self.manifest_dir)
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

fn emitted_version(output: &Output) -> Option<String> {
    stdout_lines(output).into_iter().find_map(|line| {
        line.strip_prefix("cargo::rustc-env=INSTRUKT_BUILD_VERSION=")
            .map(str::to_owned)
    })
}

fn has_release_cfg(output: &Output) -> bool {
    stdout_lines(output)
        .iter()
        .any(|line| line == "cargo::rustc-cfg=instrukt_release_build")
}

#[test]
fn stable_published_edge_and_development_local_identities_stay_independent_of_release_cfg()
-> TestResult {
    let probe = Probe::new()?;
    let sha = "a".repeat(40);

    // Unset and empty CI edge inputs both preserve stable formatting without release cfg.
    let stable_unset = probe.run("release", "0.1.0", &[])?;
    assert!(stable_unset.status.success());
    assert_eq!(emitted_version(&stable_unset).as_deref(), Some("0.1.0"));
    assert!(!has_release_cfg(&stable_unset));

    let stable_empty_edge = probe.run(
        "release",
        "0.1.0",
        &[("INSTRUKT_EDGE_SHA", OsString::from(""))],
    )?;
    assert!(stable_empty_edge.status.success());
    assert_eq!(
        emitted_version(&stable_empty_edge).as_deref(),
        Some("0.1.0")
    );
    assert!(!has_release_cfg(&stable_empty_edge));

    // CI published edge build with INSTRUKT_RELEASE_BUILD=1 on release profile emits both.
    let ci_edge = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_EDGE_SHA", OsString::from(&sha)),
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
        ],
    )?;
    assert!(ci_edge.status.success());
    assert_eq!(
        emitted_version(&ci_edge).as_deref(),
        Some("0.1.0+edge.aaaaaaaaaaaa")
    );
    assert!(has_release_cfg(&ci_edge));

    // Valid development-local output on release profile carries +local.<sha40> without release cfg.
    let dev_local = probe.run(
        "release",
        "0.1.0",
        &[("INSTRUKT_LOCAL_SHA", OsString::from(&sha))],
    )?;
    assert!(dev_local.status.success());
    let expected_local = format!("0.1.0+local.{sha}");
    assert_eq!(
        emitted_version(&dev_local).as_deref(),
        Some(expected_local.as_str())
    );
    assert!(!has_release_cfg(&dev_local));
    assert!(
        stdout_lines(&dev_local)
            .iter()
            .any(|line| line == "cargo::rerun-if-env-changed=INSTRUKT_LOCAL_SHA")
    );
    Ok(())
}

#[test]
fn rejects_malformed_non_utf8_mixed_overwidth_and_debug_release_inputs() -> TestResult {
    let probe = Probe::new()?;
    let sha_a = "a".repeat(40);
    let sha_b = "b".repeat(40);

    // Malformed local SHA (short, uppercase, non-hex) and non-Unicode.
    for bad in [
        OsString::from("abcdef123456"),
        OsString::from("A".repeat(40)),
        OsString::from("g".repeat(40)),
        OsString::from_vec(vec![0xff, 0xfe]),
    ] {
        let out = probe.run("release", "0.1.0", &[("INSTRUKT_LOCAL_SHA", bad)])?;
        assert!(
            !out.status.success(),
            "malformed INSTRUKT_LOCAL_SHA must fail"
        );
    }

    // Mixed nonempty EDGE and LOCAL SHAs.
    let mixed = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_EDGE_SHA", OsString::from(&sha_a)),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&sha_b)),
        ],
    )?;
    assert!(
        !mixed.status.success(),
        "mixed edge and local SHA must fail"
    );

    // Over-width compiled version (> 64 chars: 18 + 7 + 40 = 65).
    let overwidth = probe.run(
        "release",
        "123456.789012.3456",
        &[("INSTRUKT_LOCAL_SHA", OsString::from(&sha_a))],
    )?;
    assert!(
        !overwidth.status.success(),
        "version exceeding 64 printable ASCII characters must fail"
    );

    // Inconsistent pin: CI release intent with local SHA, or local release intent without local SHA.
    let ci_with_local = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_LOCAL_SHA", OsString::from(&sha_a)),
            ("INSTRUKT_RELEASE_BUILD", OsString::from("1")),
        ],
    )?;
    assert!(!ci_with_local.status.success());

    let local_without_sha = probe.run(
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
    assert!(!local_without_sha.status.success());

    // Refused debug release intent (both debug profile and release with debug_assertions).
    let debug_ci = probe.run(
        "debug",
        "0.1.0",
        &[("INSTRUKT_RELEASE_BUILD", OsString::from("1"))],
    )?;
    assert!(!debug_ci.status.success());

    let debug_assert_local = probe.run(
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
    assert!(!debug_assert_local.status.success());
    Ok(())
}

#[test]
fn local_release_intent_verifies_clean_detached_head_and_rejects_mismatched_or_dirty_source()
-> TestResult {
    let probe = Probe::new()?;
    let root_arg = probe.workspace.clone().into_os_string();

    // Clean detached HEAD matching INSTRUKT_LOCAL_SHA and INSTRUKT_LOCAL_SOURCE_ROOT succeeds.
    let valid = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&probe.head_sha)),
            ("INSTRUKT_LOCAL_SOURCE_ROOT", root_arg.clone()),
        ],
    )?;
    assert!(
        valid.status.success(),
        "valid local release build failed: {}",
        String::from_utf8_lossy(&valid.stderr)
    );
    assert!(has_release_cfg(&valid));
    assert_eq!(
        emitted_version(&valid).as_deref(),
        Some(format!("0.1.0+local.{}", probe.head_sha).as_str())
    );

    // Mismatched SHA fails.
    let wrong_sha = if probe.head_sha.starts_with('0') {
        "1".repeat(40)
    } else {
        "0".repeat(40)
    };
    let mismatch = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&wrong_sha)),
            ("INSTRUKT_LOCAL_SOURCE_ROOT", root_arg.clone()),
        ],
    )?;
    assert!(!mismatch.status.success(), "mismatched HEAD SHA must fail");

    // Mismatched source root fails.
    let other_root = probe._dir.path().join("other");
    fsx::create_dir_all(&other_root)?;
    let wrong_root = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&probe.head_sha)),
            ("INSTRUKT_LOCAL_SOURCE_ROOT", other_root.into_os_string()),
        ],
    )?;
    assert!(
        !wrong_root.status.success(),
        "mismatched source root must fail"
    );

    // Dirty tree (untracked file) fails.
    let dirty_file = probe.workspace.join("untracked.txt");
    fsx::write(&dirty_file, "dirty\n")?;
    let dirty = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&probe.head_sha)),
            ("INSTRUKT_LOCAL_SOURCE_ROOT", root_arg.clone()),
        ],
    )?;
    assert!(!dirty.status.success(), "dirty working tree must fail");
    fsx::remove_file(&dirty_file)?;

    // Named branch checkout fails (must be detached materialization).
    git::run(&probe.workspace, ["checkout", "-q", "main"])?;
    let on_branch = probe.run(
        "release",
        "0.1.0",
        &[
            ("INSTRUKT_RELEASE_BUILD", OsString::from("local")),
            ("INSTRUKT_LOCAL_SHA", OsString::from(&probe.head_sha)),
            ("INSTRUKT_LOCAL_SOURCE_ROOT", root_arg),
        ],
    )?;
    assert!(
        !on_branch.status.success(),
        "named branch checkout must fail local release intent"
    );
    Ok(())
}
