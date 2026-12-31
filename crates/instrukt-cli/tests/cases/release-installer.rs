#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test setup")]
use crate::common;
use common::TestEnv;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[path = "release-installer/judged-release.rs"]
mod judged_release;

fn script(file: &Path, text: &str) {
    std::fs::write(file, text).unwrap();
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
}
/// The supported targets, in the order the publishers write `SHA256SUMS`.
const TARGETS: [&str; 3] = [
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
];
/// The target the fixture's `uname` reports.
const HOST_TARGET: &str = "x86_64-unknown-linux-gnu";
struct Release {
    env: TestEnv,
    bin: PathBuf,
}
impl Release {
    fn new() -> Self {
        let mut env = TestEnv::new();
        env.set_env(
            "INSTRUKT_INSTALL_DIR",
            env.home().join(".local/bin").to_str().unwrap(),
        );
        // Publication uses sha256sum on both platforms; macOS ships shasum.
        script(
            &env.path("runtime-bin/sha256sum"),
            "#!/bin/sh\nexec shasum -a 256 \"$@\"\n",
        );
        let bin = env.path("bin");
        std::fs::create_dir_all(&bin).unwrap();
        script(
            &bin.join("uname"),
            "#!/bin/sh\ncase $1 in -s) echo Linux;; -m) echo x86_64;; esac\n",
        );
        // Serves assets/<release tag>/<file> from a download URL's last two
        // segments and marks each file it serves at served/<release tag>/<file>.
        script(
            &bin.join("curl"),
            &format!(
                "#!/bin/sh\nfor a in \"$@\"; do url=$a; done\ncase $url in *releases/latest) echo https://github.com/InstruktAI/instrukt/releases/tag/v0.1.0; exit;; esac\nfile=${{url#*/releases/download/}}\nmkdir -p '{root}/served/'\"${{file%/*}}\"\n: > '{root}/served/'\"$file\"\ncat '{root}/assets/'\"$file\"\n",
                root = env.path("").display()
            ),
        );
        std::fs::create_dir_all(env.path("assets")).unwrap();
        let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
        env.set_env("PATH", &path);
        Self { env, bin }
    }
    fn stable(&self, version: &str, reported: &str) {
        self.asset(&format!("v{version}"), &format!("v{version}"), reported);
    }
    /// Publishes the release `tag` as the publishers do: an archive labelled
    /// `label` for every supported target and a `SHA256SUMS` line for each,
    /// in their order. The fixture computer's archive holds a binary that
    /// reports `instrukt <reported>`; the others hold one that cannot run on
    /// it, as a binary built for another target cannot.
    fn asset(&self, tag: &str, label: &str, reported: &str) {
        use sha2::{Digest, Sha256};
        std::fs::create_dir_all(self.env.path(&format!("assets/{tag}"))).unwrap();
        let mut sums = String::new();
        for target in TARGETS {
            let name = format!("instrukt-{label}-{target}");
            let folder = self.env.path(&format!("payload/{name}"));
            std::fs::create_dir_all(&folder).unwrap();
            let binary = if target == HOST_TARGET {
                format!("#!/bin/sh\necho 'instrukt {reported}'\n")
            } else {
                "#!/bin/sh\nexit 126\n".to_owned()
            };
            script(&folder.join("instrukt"), &binary);
            std::fs::write(folder.join("README.md"), "release\n").unwrap();
            let archive = self.env.path(&format!("assets/{tag}/{name}.tar.gz"));
            assert!(
                std::process::Command::new("tar")
                    .args(["-czf"])
                    .arg(&archive)
                    .arg("-C")
                    .arg(folder.parent().unwrap())
                    .arg(&name)
                    .status()
                    .unwrap()
                    .success()
            );
            let digest = hex::encode(Sha256::digest(std::fs::read(archive).unwrap()));
            sums.push_str(&format!("{digest}  {name}.tar.gz\n"));
        }
        std::fs::write(self.env.path(&format!("assets/{tag}/SHA256SUMS")), sums).unwrap();
    }
    fn install(&self, args: &[&str]) -> std::process::Output {
        let selected = Path::new(
            self.env
                .injected("INSTRUKT_INSTALL_DIR")
                .expect("installer fixture requires its native install-directory variable"),
        );
        assert!(
            selected.starts_with(self.env.path("")),
            "installer fixture destination must stay inside its owned directory"
        );
        self.env
            .command(Path::new("/bin/sh"), self.env.home())
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh"))
            .args(args)
            .output()
            .unwrap()
    }
    fn installed(&self) -> PathBuf {
        self.env.home().join(".local/bin/instrukt")
    }
    fn installed_version(&self) -> String {
        let output = self
            .env
            .command(&self.installed(), self.env.home())
            .arg("--version")
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
    /// Where the fake marks `file` of the release `tag` once it has served it.
    fn served(&self, tag: &str, file: &str) -> PathBuf {
        self.env.path(&format!("served/{tag}/{file}"))
    }
    fn stdout(&self, output: &std::process::Output) -> String {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).replace(self.env.home().to_str().unwrap(), "[HOME]")
    }
}
// spec: project/instrukt/spec/feature/distribution/release-installer UC-RI1
#[test]
fn installs_verified_latest_binary_and_reports_version_path_and_skill() {
    let release = Release::new();
    release.stable("0.1.0", "0.1.0");
    let output = release.install(&[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(release.installed().is_file());
    insta::assert_snapshot!(
        String::from_utf8_lossy(&output.stdout)
            .replace(release.env.home().to_str().unwrap(), "[HOME]")
    );
}
// spec: project/instrukt/spec/feature/distribution/release-installer UC-RI2
#[test]
fn upgrades_pins_and_leaves_matching_binary_untouched() {
    let release = Release::new();
    release.stable("0.0.9", "0.0.9");
    assert!(release.install(&["--version", "0.0.9"]).status.success());
    let version = || {
        release
            .env
            .command(&release.installed(), release.env.home())
            .arg("--version")
            .output()
            .unwrap()
    };
    insta::assert_snapshot!(String::from_utf8_lossy(&version().stdout), @"instrukt 0.0.9");
    release.stable("0.1.0", "0.1.0");
    assert!(release.install(&[]).status.success());
    insta::assert_snapshot!(String::from_utf8_lossy(&version().stdout), @"instrukt 0.1.0");
    let before = std::fs::metadata(release.installed())
        .unwrap()
        .modified()
        .unwrap();
    assert!(release.install(&[]).status.success());
    assert_eq!(
        before,
        std::fs::metadata(release.installed())
            .unwrap()
            .modified()
            .unwrap()
    );
    release.stable("0.0.9", "0.0.9");
    assert!(release.install(&["--version", "0.0.9"]).status.success());
    insta::assert_snapshot!(String::from_utf8_lossy(&version().stdout), @"instrukt 0.0.9");
}
// spec: project/instrukt/spec/feature/distribution/release-installer UC-RI3
#[test]
fn checksum_and_binary_version_failures_preserve_old_install() {
    let release = Release::new();
    release.stable("0.1.0", "0.1.0");
    assert!(release.install(&[]).status.success());
    let old = std::fs::read(release.installed()).unwrap();
    release.stable("0.2.0", "0.2.0");
    std::fs::write(
        release.env.path("assets/v0.2.0/SHA256SUMS"),
        "bad  instrukt-v0.2.0-x86_64-unknown-linux-gnu.tar.gz\n",
    )
    .unwrap();
    assert!(!release.install(&["--version", "0.2.0"]).status.success());
    assert_eq!(old, std::fs::read(release.installed()).unwrap());
    release.stable("0.2.0", "9.9.9");
    assert!(!release.install(&["--version", "0.2.0"]).status.success());
    assert_eq!(old, std::fs::read(release.installed()).unwrap());
}
// spec: project/instrukt/spec/feature/distribution/release-installer UC-RI4
#[test]
fn unsupported_platform_refuses_before_download_or_write() {
    let release = Release::new();
    script(&release.bin.join("uname"), "#!/bin/sh\necho unsupported\n");
    script(
        &release.bin.join("curl"),
        &format!(
            "#!/bin/sh\ntouch '{}'\nexit 77\n",
            release.env.path("download-attempted").display()
        ),
    );
    let untouched = common::Snapshot::over(
        vec![],
        vec![release.env.home().into(), release.env.path("tmp")],
    );
    let output = release.install(&[]);
    assert!(!output.status.success());
    assert!(!release.env.path("download-attempted").exists());
    assert!(untouched.changed().is_empty());
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr));
    assert!(!release.installed().exists());
    assert_eq!(
        std::fs::read_dir(release.env.path("tmp")).unwrap().count(),
        0
    );
}
// spec: project/instrukt/spec/feature/distribution/release-installer UC-RI5
#[test]
fn edge_channel_installs_stays_idempotent_and_replaces_on_refresh() {
    let release = Release::new();
    release.asset(
        "edge",
        "v0.1.0-edge.aaaaaaaaaaaa",
        "0.1.0+edge.aaaaaaaaaaaa",
    );
    insta::assert_snapshot!(release.stdout(&release.install(&["--channel", "edge"])), @r#"
    instrukt 0.1.0+edge.aaaaaaaaaaaa installed at [HOME]/.local/bin/instrukt
    Add the directory to PATH: export PATH="[HOME]/.local/bin:$PATH"
    Next: instrukt -h
    "#);
    insta::assert_snapshot!(release.installed_version(), @"instrukt 0.1.0+edge.aaaaaaaaaaaa");
    let before = std::fs::metadata(release.installed())
        .unwrap()
        .modified()
        .unwrap();
    std::fs::remove_dir_all(release.env.path("served")).unwrap();
    insta::assert_snapshot!(
        "edge_channel_installs_stays_idempotent_and_replaces_on_refresh",
        release.stdout(&release.install(&["--channel", "edge"]))
    );
    assert_eq!(
        before,
        std::fs::metadata(release.installed())
            .unwrap()
            .modified()
            .unwrap()
    );
    // The re-run read the edge SHA256SUMS and downloaded no archive.
    assert!(release.served("edge", "SHA256SUMS").exists());
    assert!(
        !release
            .served(
                "edge",
                "instrukt-v0.1.0-edge.aaaaaaaaaaaa-x86_64-unknown-linux-gnu.tar.gz"
            )
            .exists()
    );
    release.asset(
        "edge",
        "v0.1.0-edge.bbbbbbbbbbbb",
        "0.1.0+edge.bbbbbbbbbbbb",
    );
    release.stdout(&release.install(&["--channel", "edge"]));
    insta::assert_snapshot!(release.installed_version(), @"instrukt 0.1.0+edge.bbbbbbbbbbbb");
}
// spec: project/instrukt/spec/feature/distribution/release-installer UC-RI6
#[test]
fn default_install_stays_on_stable_while_edge_is_published() {
    let release = Release::new();
    release.stable("0.1.0", "0.1.0");
    release.asset(
        "edge",
        "v0.2.0-edge.cccccccccccc",
        "0.2.0+edge.cccccccccccc",
    );
    insta::assert_snapshot!(release.stdout(&release.install(&[])));
    insta::assert_snapshot!(release.installed_version(), @"instrukt 0.1.0");
    // The default install fetched from the stable release and nothing from edge.
    assert!(release.served("v0.1.0", "SHA256SUMS").exists());
    assert!(!release.env.path("served/edge").exists());
}

// Smoke/wiring: validated Linux release assets reach gh in draft-then-publish order.
#[test]
fn standalone_publication_checks_the_tagged_asset_set_before_gh_and_publishes_a_draft_first() {
    let release = Release::new();
    let version = env!("CARGO_PKG_VERSION");
    let tag = format!("v{version}");
    let remote = release.env.bare_remote("origin");
    let repo = release.env.clone_repo(&remote, "checkout");
    repo.write(
        "Cargo.toml",
        &format!("[workspace.package]\nversion = \"{version}\"\n"),
    );
    let head = repo.commit("seed release checkout");
    repo.git(["push", "--quiet", "origin", "HEAD:refs/heads/main"]);

    let handoff = release.env.path("handoff");
    std::fs::create_dir_all(&handoff).unwrap();
    std::fs::write(
        handoff.join("github-release-body.md"),
        format!("# Release {tag}\n"),
    )
    .unwrap();
    std::fs::write(
        handoff.join("release-notes.md"),
        format!("# Release {tag}\n"),
    )
    .unwrap();
    let write_handoff_json = |h_tag: &str, h_commit: &str, dry_run: bool| {
        std::fs::write(
            handoff.join("release-handoff.json"),
            serde_json::json!({
                "version": h_tag.strip_prefix('v').unwrap_or(h_tag),
                "tag": h_tag,
                "commit": h_commit,
                "dry_run": dry_run,
                "notes_truncated_for_github_release": false,
            })
            .to_string(),
        )
        .unwrap();
    };
    write_handoff_json(&tag, &head, false);

    let calls = release.env.path("gh-calls");
    script(
        &release.bin.join("gh"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$GH_CALLS\"\nif [ \"${1:-}\" = api ]; then printf '[]\\n'; fi\n",
    );
    let script_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/publish-release.sh");
    let publish = |p_tag: &str, p_commit: &str| {
        release
            .env
            .command(Path::new("/bin/sh"), repo.path())
            .arg(&script_path)
            .env("RELEASE_TAG", p_tag)
            .env("RELEASE_COMMIT", p_commit)
            .env("RELEASE_HANDOFF_DIR", &handoff)
            .env("GITHUB_REPOSITORY", "fixture/project")
            .env("GH_CALLS", &calls)
            .output()
            .unwrap()
    };
    // Missing archives fail before touching gh.
    assert!(!publish(&tag, &head).status.success());
    assert!(!calls.exists());

    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        let pkg_name = format!("instrukt-{tag}-{target}");
        let folder = release.env.path(&format!("pub-payload/{pkg_name}"));
        std::fs::create_dir_all(&folder).unwrap();
        script(
            &folder.join("instrukt"),
            &format!("#!/bin/sh\necho 'instrukt {version}'\n"),
        );
        std::fs::write(folder.join("README.md"), "release\n").unwrap();
        assert!(
            std::process::Command::new("tar")
                .args(["-czf"])
                .arg(repo.path().join(format!("{pkg_name}.tar.gz")))
                .arg("-C")
                .arg(folder.parent().unwrap())
                .arg(&pkg_name)
                .status()
                .unwrap()
                .success()
        );
    }
    // Dry-run handoff and mismatched commit both fail before touching gh.
    write_handoff_json(&tag, &head, true);
    assert!(!publish(&tag, &head).status.success());
    assert!(!calls.exists());

    write_handoff_json(&tag, &"0".repeat(40), false);
    assert!(!publish(&tag, &"0".repeat(40)).status.success());
    assert!(!calls.exists());

    write_handoff_json(&tag, &head, false);
    let output = publish(&tag, &head);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(repo.path().join("SHA256SUMS").is_file());
    assert_eq!(
        release
            .env
            .git(&remote, ["rev-parse", &format!("refs/tags/{tag}")]),
        head
    );
    let rendered = std::fs::read_to_string(calls)
        .unwrap()
        .replace(
            script_path
                .parent()
                .unwrap()
                .canonicalize()
                .unwrap()
                .to_str()
                .unwrap(),
            "[SCRIPTS]",
        )
        .replace(handoff.to_str().unwrap(), "[HANDOFF]")
        .replace(version, "[VERSION]");
    insta::assert_snapshot!(rendered);
}

fn repo_script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts")
        .join(name)
}

fn arm64_gnu_elf(interp: Option<&str>, needed: &[&str]) -> String {
    let mut out = String::from(
        "Program Headers:\n  Type           Offset   VirtAddr           PhysAddr           FileSiz  MemSiz   Flg Align\n  PHDR           0x000040 0x0000000000000040 0x0000000000000040 0x0002d8 0x0002d8 R   0x8\n",
    );
    if let Some(path) = interp {
        out.push_str(
            "  INTERP         0x000318 0x0000000000000318 0x0000000000000318 0x00001b 0x00001b R   0x1\n",
        );
        out.push_str(&format!("      [Requesting program interpreter: {path}]\n"));
    }
    out.push_str(
        "  LOAD           0x000000 0x0000000000000000 0x0000000000000000 0x001000 0x001000 R E 0x10000\n\nDynamic section at offset 0x1000 contains 2 entries:\n  Tag        Type                         Name/Value\n",
    );
    for lib in needed {
        out.push_str(&format!(
            " 0x0000000000000001 (NEEDED)             Shared library: [{lib}]\n"
        ));
    }
    out
}

fn arm64_gnu_verinfo(names: &[&str]) -> String {
    let mut out = String::from(
        "Version symbols section '.gnu.version' contains 4 entries:\n Addr: 0x0000000000001200  Offset: 0x001200  Link: 5 (.dynsym)\n  000:   0 (*local*)       2 (GLIBC_2.17)\n\nVersion needs section '.gnu.version_r' contains 1 entries:\n Addr: 0x0000000000001400  Offset: 0x001400  Link: 6 (.dynstr)\n  000000: Version: 1  File: libc.so.6  Cnt: 1\n",
    );
    for (idx, name) in names.iter().enumerate() {
        let offset = (idx + 1) * 0x10;
        let version = idx + 2;
        out.push_str(&format!(
            "  0x{offset:04x}:   Name: {name}  Flags: none  Version: {version}\n"
        ));
    }
    out
}

fn run_package_release(
    archive_target: &str,
    build_target: &str,
    elf_output: &str,
    verinfo_output: &str,
) -> (TestEnv, std::process::Output) {
    run_package_release_as(
        "v0.1.0",
        archive_target,
        build_target,
        elf_output,
        verinfo_output,
    )
}

fn run_package_release_as(
    label: &str,
    archive_target: &str,
    build_target: &str,
    elf_output: &str,
    verinfo_output: &str,
) -> (TestEnv, std::process::Output) {
    let mut env = TestEnv::new();
    let bin = env.path("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let elf_file = env.path("readelf-elf.txt");
    let ver_file = env.path("readelf-ver.txt");
    std::fs::write(&elf_file, elf_output).unwrap();
    std::fs::write(&ver_file, verinfo_output).unwrap();
    script(
        &bin.join("readelf"),
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n  --program-headers) cat '{}' ;;\n  --version-info) cat '{}' ;;\n  *) exit 2 ;;\nesac\n",
            elf_file.display(),
            ver_file.display()
        ),
    );
    let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);

    let binary_dir = env.home().join(format!("target/{build_target}/release"));
    std::fs::create_dir_all(&binary_dir).unwrap();
    script(
        &binary_dir.join("instrukt"),
        "#!/bin/sh\necho 'instrukt 0.1.0'\n",
    );
    std::fs::write(env.home().join("README.md"), "release\n").unwrap();

    let output = env
        .command(Path::new("/bin/sh"), env.home())
        .arg(repo_script("package-release.sh"))
        .args([label, archive_target, build_target])
        .output()
        .unwrap();
    (env, output)
}

fn pinned_debian_12_local_tag() -> String {
    let env_text =
        std::fs::read_to_string(repo_script("release-linux-arm64-baseline.env")).unwrap();
    let image = env_text
        .lines()
        .find_map(|line| line.strip_prefix("DEBIAN_12_SLIM_IMAGE="))
        .expect("DEBIAN_12_SLIM_IMAGE must be defined in release-linux-arm64-baseline.env");
    let digest = image
        .split_once("@sha256:")
        .map(|(_, digest)| digest)
        .expect("DEBIAN_12_SLIM_IMAGE must pin a @sha256: digest");
    format!("instrukt-debian-12-slim:{digest}")
}

fn run_verify_arm64_archive(
    archive_name: &str,
    create_archive: bool,
    release_label: &str,
    edge_sha: Option<&str>,
) -> (TestEnv, PathBuf, std::process::Output) {
    let mut env = TestEnv::new();
    let bin = env.path("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = env.path("docker-calls");
    script(
        &bin.join("docker"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$DOCKER_CALLS\"\n",
    );
    let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
    env.set_env("PATH", &path);

    let archive = env.home().join(archive_name);
    if create_archive {
        std::fs::write(&archive, "archive").unwrap();
    }

    let mut command = env.command(Path::new("/bin/sh"), env.home());
    command
        .arg(repo_script("verify-linux-arm64-gnu-archive.sh"))
        .arg(&archive)
        .arg(release_label)
        .env("DOCKER_CALLS", &calls);
    if let Some(sha) = edge_sha {
        command.arg(sha);
    }
    let output = command.output().unwrap();
    (env, calls, output)
}

fn scrub_docker_calls(env: &TestEnv, calls: &Path) -> String {
    let scripts_dir = repo_script("verify-linux-arm64-gnu-archive.sh")
        .parent()
        .unwrap()
        .canonicalize()
        .unwrap();
    let home_canonical = env.home().canonicalize().unwrap();
    std::fs::read_to_string(calls)
        .unwrap()
        .replace(home_canonical.to_str().unwrap(), "[HOME]")
        .replace(env.home().to_str().unwrap(), "[HOME]")
        .replace(scripts_dir.to_str().unwrap(), "[SCRIPTS]")
        .replace(
            &pinned_debian_12_local_tag(),
            "[PINNED_DEBIAN_12_LOCAL_TAG]",
        )
}

#[test]
fn package_release_accepts_debian_12_arm64_gnu_within_symbol_floor() {
    let elf = arm64_gnu_elf(
        Some("/lib/ld-linux-aarch64.so.1"),
        &["libc.so.6", "libgcc_s.so.1"],
    );
    let ver = arm64_gnu_verinfo(&["GLIBC_2.17", "GLIBC_2.36", "GCC_12.0.0"]);
    let (env, output) = run_package_release(
        "aarch64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        &elf,
        &ver,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        env.home()
            .join("instrukt-v0.1.0-aarch64-unknown-linux-gnu.tar.gz")
            .is_file()
    );
}

#[test]
fn package_release_rejects_arm64_gnu_glibc_above_debian_12_floor() {
    let elf = arm64_gnu_elf(Some("/lib/ld-linux-aarch64.so.1"), &["libc.so.6"]);
    let ver = arm64_gnu_verinfo(&["GLIBC_2.17", "GLIBC_2.37"]);
    let (env, output) = run_package_release(
        "aarch64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        &elf,
        &ver,
    );
    assert!(!output.status.success());
    assert!(
        !env.home()
            .join("instrukt-v0.1.0-aarch64-unknown-linux-gnu.tar.gz")
            .exists()
    );
}

#[test]
fn package_release_rejects_arm64_gnu_glibc_private_symbol() {
    let elf = arm64_gnu_elf(Some("/lib/ld-linux-aarch64.so.1"), &["libc.so.6"]);
    let ver = arm64_gnu_verinfo(&["GLIBC_2.17", "GLIBC_PRIVATE"]);
    let (env, output) = run_package_release(
        "aarch64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        &elf,
        &ver,
    );
    assert!(!output.status.success());
    assert!(
        !env.home()
            .join("instrukt-v0.1.0-aarch64-unknown-linux-gnu.tar.gz")
            .exists()
    );
}

#[test]
fn package_release_rejects_arm64_gnu_gcc_above_debian_12_floor() {
    let elf = arm64_gnu_elf(
        Some("/lib/ld-linux-aarch64.so.1"),
        &["libc.so.6", "libgcc_s.so.1"],
    );
    let ver = arm64_gnu_verinfo(&["GLIBC_2.17", "GCC_13.0.0"]);
    let (env, output) = run_package_release(
        "aarch64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        &elf,
        &ver,
    );
    assert!(!output.status.success());
    assert!(
        !env.home()
            .join("instrukt-v0.1.0-aarch64-unknown-linux-gnu.tar.gz")
            .exists()
    );
}

#[test]
fn package_release_rejects_arm64_gnu_unexpected_shared_library() {
    let elf = arm64_gnu_elf(
        Some("/lib/ld-linux-aarch64.so.1"),
        &["libc.so.6", "libssl.so.3"],
    );
    let ver = arm64_gnu_verinfo(&["GLIBC_2.17"]);
    let (env, output) = run_package_release(
        "aarch64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        &elf,
        &ver,
    );
    assert!(!output.status.success());
    assert!(
        !env.home()
            .join("instrukt-v0.1.0-aarch64-unknown-linux-gnu.tar.gz")
            .exists()
    );
}

#[test]
fn package_release_rejects_arm64_gnu_without_gnu_interpreter() {
    let elf = arm64_gnu_elf(None, &["libc.so.6"]);
    let ver = arm64_gnu_verinfo(&["GLIBC_2.17"]);
    let (env, output) = run_package_release(
        "aarch64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        &elf,
        &ver,
    );
    assert!(!output.status.success());
    assert!(
        !env.home()
            .join("instrukt-v0.1.0-aarch64-unknown-linux-gnu.tar.gz")
            .exists()
    );
}

#[test]
fn package_release_accepts_static_x86_64_musl_binary() {
    let elf = arm64_gnu_elf(None, &[]);
    let (env, output) = run_package_release(
        "x86_64-unknown-linux-gnu",
        "x86_64-unknown-linux-musl",
        &elf,
        "",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        env.home()
            .join("instrukt-v0.1.0-x86_64-unknown-linux-gnu.tar.gz")
            .is_file()
    );
}

#[test]
fn package_release_rejects_macos_binary_without_the_edge_identity_of_its_label() {
    let target = "aarch64-apple-darwin";
    let (_env, stable) = run_package_release(target, target, "", "");
    assert!(stable.status.success());

    let label = "v0.1.0-edge.0123456789ab";
    let (env, edge) = run_package_release_as(label, target, target, "", "");
    assert!(!edge.status.success());
    assert!(
        !env.home()
            .join(format!("instrukt-{label}-{target}.tar.gz"))
            .exists()
    );
    insta::assert_snapshot!(String::from_utf8_lossy(&edge.stderr), @"release binary reports 'instrukt 0.1.0', expected 'instrukt 0.1.0+edge.0123456789ab'");
}

#[test]
fn package_release_rejects_dynamic_x86_64_musl_binary() {
    let elf = arm64_gnu_elf(None, &["libc.so.6"]);
    let (env, output) = run_package_release(
        "x86_64-unknown-linux-gnu",
        "x86_64-unknown-linux-musl",
        &elf,
        "",
    );
    assert!(!output.status.success());
    assert!(
        !env.home()
            .join("instrukt-v0.1.0-x86_64-unknown-linux-gnu.tar.gz")
            .exists()
    );
}

#[test]
fn verify_arm64_archive_rejects_missing_archive_before_docker() {
    let (env, calls, output) = run_verify_arm64_archive("missing.tar.gz", false, "v0.1.0", None);
    assert!(!output.status.success());
    assert!(!calls.exists());
    drop(env);
}

#[test]
fn verify_arm64_archive_rejects_invalid_stable_label_before_docker() {
    let (env, calls, output) = run_verify_arm64_archive(
        "instrukt-0.1.0-aarch64-unknown-linux-gnu.tar.gz",
        true,
        "0.1.0",
        None,
    );
    assert!(!output.status.success());
    assert!(!calls.exists());
    drop(env);
}

#[test]
fn verify_arm64_archive_rejects_mismatched_edge_identity_before_docker() {
    let (env, calls, output) = run_verify_arm64_archive(
        "instrukt-v0.1.0-edge.bbbbbbbbbbbb-aarch64-unknown-linux-gnu.tar.gz",
        true,
        "v0.1.0-edge.bbbbbbbbbbbb",
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
    );
    assert!(!output.status.success());
    assert!(!calls.exists());
    drop(env);
}

// Smoke/wiring: stable archive verification passes the pinned Debian 12 tag and version contract to docker.
#[test]
fn verify_arm64_archive_invokes_pinned_debian_12_for_stable_release() {
    let (env, calls, output) = run_verify_arm64_archive(
        "instrukt-v0.1.0-aarch64-unknown-linux-gnu.tar.gz",
        true,
        "v0.1.0",
        Some(""),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    insta::assert_snapshot!(scrub_docker_calls(&env, &calls));
}

// Smoke/wiring: edge archive verification passes the pinned Debian 12 tag and edge version contract to docker.
#[test]
fn verify_arm64_archive_invokes_pinned_debian_12_for_edge_release() {
    let (env, calls, output) = run_verify_arm64_archive(
        "instrukt-v0.1.0-edge.aaaaaaaaaaaa-aarch64-unknown-linux-gnu.tar.gz",
        true,
        "v0.1.0-edge.aaaaaaaaaaaa",
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    insta::assert_snapshot!(scrub_docker_calls(&env, &calls));
}

struct EdgeFixture {
    env: TestEnv,
    remote: PathBuf,
    repo: common::Repo,
    api_dir: PathBuf,
    gh_ledger: PathBuf,
    git_obs_log: PathBuf,
    summary_file: PathBuf,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct EdgeLedger {
    actions_pages: usize,
    actions_exact: usize,
    actions_jobs: usize,
    release_list_pages: usize,
    release_asset_reads: usize,
    release_manifest_downloads: usize,
    git_observations: usize,
}

fn ci_main_run(
    id: u64,
    attempt: u64,
    sha: &str,
    status: &str,
    conclusion: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "run_attempt": attempt,
        "event": "push",
        "head_branch": "main",
        "head_sha": sha,
        "status": status,
        "conclusion": conclusion,
        "repository": { "full_name": "fixture/project" },
        "head_repository": { "full_name": "fixture/project" }
    })
}

fn format_http_json(body: &serde_json::Value, rate_limit_remaining: Option<u64>) -> String {
    match rate_limit_remaining {
        Some(rem) => format!("HTTP/2 200\r\nX-RateLimit-Remaining: {rem}\r\n\r\n{body}"),
        None => format!("HTTP/2 200\r\nX-RateLimit-Remaining: 500\r\n\r\n{body}"),
    }
}

impl EdgeFixture {
    fn new() -> Self {
        let mut env = TestEnv::new();
        let bin = env.path("bin");
        let api_dir = env.path("edge-gh-api");
        let gh_ledger = env.path("edge-gh-ledger");
        let git_obs_log = env.path("edge-git-obs-log");
        let summary_file = env.path("edge-step-summary.md");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&api_dir).unwrap();
        let cut = if Path::new("/usr/bin/cut").exists() {
            "/usr/bin/cut"
        } else {
            "/bin/cut"
        };
        std::os::unix::fs::symlink(cut, bin.join("cut")).unwrap();
        let real_git = Path::new("/usr/bin/git");
        let git_bin = if real_git.exists() {
            real_git.to_str().unwrap().to_owned()
        } else {
            String::from_utf8(
                std::process::Command::new("which")
                    .arg("git")
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
            .trim()
            .to_owned()
        };
        script(
            &bin.join("git"),
            &format!(
                concat!(
                    "#!/bin/sh\nset -eu\n",
                    "if [ -n \"${{EDGE_GIT_OBS_LOG:-}}\" ]; then\n",
                    "  case \"${{1:-}}\" in\n",
                    "    fetch|ls-remote) printf '%s\\n' \"$1\" >> \"$EDGE_GIT_OBS_LOG\" ;;\n",
                    "  esac\n",
                    "fi\n",
                    "exec '{git_bin}' \"$@\"\n",
                ),
                git_bin = git_bin
            ),
        );
        script(
            &bin.join("gh"),
            concat!(
                "#!/bin/sh\nset -eu\n",
                "log() { [ -z \"${EDGE_GH_LEDGER:-}\" ] || printf '%s\\n' \"$*\" >> \"$EDGE_GH_LEDGER\"; }\n",
                "case \"${1:-} ${2:-}\" in\n",
                "  'api --include')\n",
                "    endpoint=$5\n",
                "    case \"$endpoint\" in\n",
                "      */actions/workflows/ci.yml/runs*head_sha=*)\n",
                "        sha=${endpoint#*head_sha=}; sha=${sha%%&*}\n",
                "        log actions-exact \"$sha\"\n",
                "        [ \"${GH_FAIL_EXACT:-0}\" != 1 ] || exit 1\n",
                "        if [ -f \"$EDGE_GH_API_DIR/ci-exact-${sha}.resp\" ]; then\n",
                "          cat \"$EDGE_GH_API_DIR/ci-exact-${sha}.resp\"\n",
                "        elif [ -f \"$EDGE_GH_API_DIR/ci-exact-default.resp\" ]; then\n",
                "          cat \"$EDGE_GH_API_DIR/ci-exact-default.resp\"\n",
                "        else\n",
                "          exit 1\n",
                "        fi ;;\n",
                "      */actions/workflows/ci.yml/runs*\\&page=*)\n",
                "        page=${endpoint#*\\&page=}; page=${page%%&*}\n",
                "        log actions-page \"$page\"\n",
                "        [ \"${GH_FAIL_CI_RUNS:-0}\" != 1 ] || exit 1\n",
                "        [ -f \"$EDGE_GH_API_DIR/ci-page-${page}.resp\" ] || exit 1\n",
                "        cat \"$EDGE_GH_API_DIR/ci-page-${page}.resp\" ;;\n",
                "      */actions/runs/*/attempts/*/jobs*)\n",
                "        log actions-jobs \"$endpoint\"\n",
                "        exit 96 ;;\n",
                "      *) exit 97 ;;\n",
                "    esac ;;\n",
                "  'api '*)\n",
                "    endpoint=$2\n",
                "    case \"$endpoint\" in\n",
                "      repos/*/releases?per_page=100\\&page=*)\n",
                "        page=${endpoint#*\\&page=}; page=${page%%&*}\n",
                "        log release-list \"$page\"\n",
                "        [ \"${GH_FAIL_RELEASES:-0}\" != 1 ] || exit 1\n",
                "        if [ -f \"$EDGE_GH_API_DIR/releases-page-${page}.json\" ]; then\n",
                "          cat \"$EDGE_GH_API_DIR/releases-page-${page}.json\"\n",
                "        elif [ \"$page\" = 1 ] && [ \"${GH_RELEASE_STATE:-}\" = published ]; then\n",
                "          printf '[{\"tag_name\":\"edge\",\"draft\":false}]\\n'\n",
                "        elif [ \"$page\" = 1 ] && [ \"${GH_RELEASE_STATE:-}\" = draft ]; then\n",
                "          printf '[{\"tag_name\":\"edge\",\"draft\":true}]\\n'\n",
                "        else\n",
                "          printf '[]\\n'\n",
                "        fi ;;\n",
                "      *) exit 97 ;;\n",
                "    esac ;;\n",
                "  'release view')\n",
                "    log release-assets\n",
                "    if [ -n \"${GH_RELEASE_ASSETS+x}\" ]; then\n",
                "      printf '%s' \"$GH_RELEASE_ASSETS\"\n",
                "    else\n",
                "      printf 'SHA256SUMS\\n'\n",
                "    fi ;;\n",
                "  'release download')\n",
                "    log release-manifest\n",
                "    out=''; while [ \"$#\" -gt 0 ]; do\n",
                "      if [ \"$1\" = --output ]; then out=$2; shift 2; else shift; fi\n",
                "    done\n",
                "    printf '%s' \"${GH_SHA256SUMS:-}\" > \"$out\" ;;\n",
                "  *) exit 98 ;;\n",
                "esac\n",
            ),
        );
        let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
        env.set_env("PATH", &path);
        let remote = env.bare_remote("origin");
        let repo = env.clone_repo(&remote, "checkout");
        repo.write("Cargo.toml", "[workspace.package]\nversion = \"0.1.0\"\n");
        Self {
            env,
            remote,
            repo,
            api_dir,
            gh_ledger,
            git_obs_log,
            summary_file,
        }
    }

    fn commit_main(&self, name: &str) -> String {
        self.repo.write(name, name);
        let sha = self.repo.commit(name);
        self.repo
            .git(["push", "--quiet", "origin", "HEAD:refs/heads/main"]);
        sha
    }

    fn commit_main_with_version(&self, name: &str, version: &str) -> String {
        self.repo.write(
            "Cargo.toml",
            &format!("[workspace.package]\nversion = \"{version}\"\n"),
        );
        self.repo.write(name, name);
        let sha = self.repo.commit(name);
        self.repo
            .git(["push", "--quiet", "origin", "HEAD:refs/heads/main"]);
        sha
    }

    fn tag_edge(&self, sha: &str) {
        self.env
            .git(&self.remote, ["update-ref", "refs/tags/edge", sha]);
    }

    fn set_ci_page(
        &self,
        page: usize,
        total_count: usize,
        runs: Vec<serde_json::Value>,
        rate_limit_remaining: Option<u64>,
    ) {
        let body = serde_json::json!({
            "total_count": total_count,
            "workflow_runs": runs,
        });
        std::fs::write(
            self.api_dir.join(format!("ci-page-{page}.resp")),
            format_http_json(&body, rate_limit_remaining),
        )
        .unwrap();
    }

    fn set_ci_exact(
        &self,
        sha: &str,
        total_count: usize,
        runs: Vec<serde_json::Value>,
        rate_limit_remaining: Option<u64>,
    ) {
        let body = serde_json::json!({
            "total_count": total_count,
            "workflow_runs": runs,
        });
        std::fs::write(
            self.api_dir.join(format!("ci-exact-{sha}.resp")),
            format_http_json(&body, rate_limit_remaining),
        )
        .unwrap();
    }

    fn set_release_page(&self, page: usize, body: &serde_json::Value) {
        std::fs::write(
            self.api_dir.join(format!("releases-page-{page}.json")),
            body.to_string(),
        )
        .unwrap();
    }

    fn reset_logs(&self) {
        for path in [&self.gh_ledger, &self.git_obs_log, &self.summary_file] {
            if let Err(err) = std::fs::remove_file(path) {
                assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
            }
        }
    }

    fn ledger(&self) -> EdgeLedger {
        let gh_text = std::fs::read_to_string(&self.gh_ledger).unwrap_or_default();
        let git_text = std::fs::read_to_string(&self.git_obs_log).unwrap_or_default();
        EdgeLedger {
            actions_pages: gh_text
                .lines()
                .filter(|l| l.starts_with("actions-page "))
                .count(),
            actions_exact: gh_text
                .lines()
                .filter(|l| l.starts_with("actions-exact "))
                .count(),
            actions_jobs: gh_text
                .lines()
                .filter(|l| l.starts_with("actions-jobs "))
                .count(),
            release_list_pages: gh_text
                .lines()
                .filter(|l| l.starts_with("release-list "))
                .count(),
            release_asset_reads: gh_text.lines().filter(|l| *l == "release-assets").count(),
            release_manifest_downloads: gh_text
                .lines()
                .filter(|l| *l == "release-manifest")
                .count(),
            git_observations: git_text.lines().filter(|l| !l.is_empty()).count(),
        }
    }

    fn summary(&self) -> String {
        std::fs::read_to_string(&self.summary_file).unwrap_or_default()
    }

    fn run(
        &self,
        head_sha: Option<&str>,
        args: &[&str],
        extra: &[(&str, &str)],
    ) -> (std::process::Output, Option<String>) {
        let out = self.env.path("github-output");
        if let Err(err) = std::fs::remove_file(&out) {
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::NotFound,
                "failed to reset {}: {err}",
                out.display()
            );
        }
        let mut cmd = self.env.command(Path::new("/bin/sh"), self.repo.path());
        cmd.arg(repo_script("prepare-edge-release.sh"))
            .args(args)
            .envs([
                ("GITHUB_OUTPUT", out.to_str().unwrap()),
                ("GITHUB_REPOSITORY", "fixture/project"),
                ("GITHUB_STEP_SUMMARY", self.summary_file.to_str().unwrap()),
                ("GH_TOKEN", "stub"),
                ("EDGE_GH_API_DIR", self.api_dir.to_str().unwrap()),
                ("EDGE_GH_LEDGER", self.gh_ledger.to_str().unwrap()),
                ("EDGE_GIT_OBS_LOG", self.git_obs_log.to_str().unwrap()),
            ])
            .envs(extra.iter().copied());
        if let Some(sha) = head_sha {
            cmd.env("HEAD_SHA", sha);
        }
        let output = cmd.output().unwrap();
        let written = out.exists().then(|| std::fs::read_to_string(&out).unwrap());
        (output, written)
    }

    fn github_output(
        &self,
        head_sha: Option<&str>,
        args: &[&str],
        extra: &[(&str, &str)],
        shas: &[(&str, &str)],
    ) -> String {
        let (out, written) = self.run(head_sha, args, extra);
        assert!(
            out.status.success(),
            "stderr: {}\nstdout: {}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout),
        );
        let mut text = written.unwrap();
        for (full, label) in shas {
            text = text
                .replace(full, &format!("[SHA_{label}]"))
                .replace(&full[..12], &format!("[SHA_{label}12]"));
        }
        text
    }

    fn should_publish(
        &self,
        head_sha: Option<&str>,
        args: &[&str],
        extra: &[(&str, &str)],
    ) -> bool {
        let text = self.github_output(head_sha, args, extra, &[]);
        ["linux=", "macos="].iter().any(|platform| {
            text.lines()
                .find_map(|l| l.strip_prefix(platform))
                .unwrap()
                .parse()
                .unwrap()
        })
    }

    fn assert_fails(&self, head_sha: Option<&str>, args: &[&str], extra: &[(&str, &str)]) {
        let (out, written) = self.run(head_sha, args, extra);
        assert!(
            !out.status.success() && written.is_none(),
            "expected failure with no output, got status {:?} written={:?} stderr={}",
            out.status,
            written,
            String::from_utf8_lossy(&out.stderr),
        );
    }
}

#[test]
fn nightly_edge_select_and_confirm_publish_green_head_within_three_actions_reads() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.set_ci_page(
        1,
        1,
        vec![ci_main_run(10, 1, &a, "completed", Some("success"))],
        None,
    );
    f.set_ci_exact(
        &a,
        1,
        vec![ci_main_run(10, 1, &a, "completed", Some("success"))],
        None,
    );

    f.reset_logs();
    insta::assert_snapshot!(
        f.github_output(None, &["--select"], &[], &[(&a, "A")]),
        @r"
    linux=true
    macos=true
    head_sha=[SHA_A]
    tag_sha=
    release_label=v0.1.0-edge.[SHA_A12]
    release_version=0.1.0
    "
    );
    assert_eq!(
        f.ledger(),
        EdgeLedger {
            actions_pages: 1,
            actions_exact: 1,
            actions_jobs: 0,
            release_list_pages: 0,
            release_asset_reads: 0,
            release_manifest_downloads: 0,
            git_observations: 2,
        }
    );
    insta::assert_snapshot!(f.summary(), @r"
    ### CI Evidence Actions Budget (edge_prepare)
    - charged_requests: 2 (runs: 2, jobs: 0)
    - uncharged_requests: 0
    - allowance: ok
    - outcome: selected

    ### Edge Release Observations (edge_prepare)
    - git_observations: 2
    - release_list_pages: 0
    - release_asset_reads: 0
    - release_manifest_downloads: 0
    - outcome: no edge tag yet
    ");

    // Even if main advances while hosted macOS runs, confirm accepts exact selected SHA.
    let _b = f.commit_main("b");
    f.reset_logs();
    insta::assert_snapshot!(
        f.github_output(Some(&a), &[], &[], &[(&a, "A")]),
        @r"
    linux=true
    macos=true
    head_sha=[SHA_A]
    tag_sha=
    release_label=v0.1.0-edge.[SHA_A12]
    release_version=0.1.0
    "
    );
    assert_eq!(
        f.ledger(),
        EdgeLedger {
            actions_pages: 0,
            actions_exact: 1,
            actions_jobs: 0,
            release_list_pages: 0,
            release_asset_reads: 0,
            release_manifest_downloads: 0,
            git_observations: 2,
        }
    );
    insta::assert_snapshot!(f.summary(), @r"
    ### CI Evidence Actions Budget (edge_confirm)
    - charged_requests: 1 (runs: 1, jobs: 0)
    - uncharged_requests: 0
    - allowance: ok
    - outcome: confirmed

    ### Edge Release Observations (edge_confirm)
    - git_observations: 2
    - release_list_pages: 0
    - release_asset_reads: 0
    - release_manifest_downloads: 0
    - outcome: no edge tag yet
    ");
}

#[test]
fn nightly_edge_select_picks_green_predecessor_past_red_tip_and_derives_selected_version() {
    let f = EdgeFixture::new();
    let a = f.commit_main_with_version("a", "0.1.0");
    f.tag_edge(&a);
    let b = f.commit_main_with_version("b", "0.2.0");
    let c = f.commit_main_with_version("c", "0.3.0");
    // Tip c has a newer failed rerun masking an earlier green run; predecessor b is green.
    f.set_ci_page(
        1,
        4,
        vec![
            ci_main_run(30, 2, &c, "completed", Some("failure")),
            ci_main_run(30, 1, &c, "completed", Some("success")),
            ci_main_run(20, 1, &b, "completed", Some("success")),
            ci_main_run(10, 1, &a, "completed", Some("success")),
        ],
        None,
    );
    f.set_ci_exact(
        &b,
        1,
        vec![ci_main_run(20, 1, &b, "completed", Some("success"))],
        None,
    );

    f.reset_logs();
    insta::assert_snapshot!(
        f.github_output(None, &["--select"], &[], &[(&a, "A"), (&b, "B")]),
        @r"
    linux=true
    macos=true
    head_sha=[SHA_B]
    tag_sha=[SHA_A]
    release_label=v0.2.0-edge.[SHA_B12]
    release_version=0.2.0
    "
    );
    assert_eq!(
        f.ledger(),
        EdgeLedger {
            actions_pages: 1,
            actions_exact: 1,
            actions_jobs: 0,
            release_list_pages: 0,
            release_asset_reads: 0,
            release_manifest_downloads: 0,
            git_observations: 2,
        }
    );
}

#[test]
fn nightly_edge_select_excludes_off_main_runs_and_publishes_docs_only_advance() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.tag_edge(&a);
    f.repo.git(["checkout", "--quiet", "-b", "side"]);
    let side = f.repo.commit("side");
    f.repo.git(["checkout", "--quiet", "main"]);
    let d = f.commit_main("docs/project/nightly-note.md");

    f.set_ci_page(
        1,
        3,
        vec![
            ci_main_run(40, 1, &side, "completed", Some("success")),
            ci_main_run(35, 1, &d, "completed", Some("success")),
            ci_main_run(10, 1, &a, "completed", Some("success")),
        ],
        None,
    );
    f.set_ci_exact(
        &d,
        1,
        vec![ci_main_run(35, 1, &d, "completed", Some("success"))],
        None,
    );

    f.reset_logs();
    insta::assert_snapshot!(
        f.github_output(None, &["--select"], &[], &[(&a, "A"), (&d, "D")]),
        @r"
    linux=true
    macos=true
    head_sha=[SHA_D]
    tag_sha=[SHA_A]
    release_label=v0.1.0-edge.[SHA_D12]
    release_version=0.1.0
    "
    );
    assert_eq!(f.ledger().actions_pages, 1);
    assert_eq!(f.ledger().actions_exact, 1);
    assert_eq!(f.ledger().actions_jobs, 0);
}

#[test]
fn nightly_edge_select_skips_published_tip_with_zero_actions_reads_and_counts_release_pages() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.tag_edge(&a);
    let page1: Vec<_> = (0..100)
        .map(|i| serde_json::json!({ "tag_name": format!("v0.0.{i}"), "draft": false }))
        .collect();
    f.set_release_page(1, &serde_json::Value::Array(page1));
    f.set_release_page(
        2,
        &serde_json::json!([{ "tag_name": "edge", "draft": false }]),
    );
    let sums = edge_pub_sums(&a);

    f.reset_logs();
    insta::assert_snapshot!(
        f.github_output(
            None,
            &["--select"],
            &[("GH_SHA256SUMS", &sums)],
            &[(&a, "A")],
        ),
        @r"
    linux=false
    macos=false
    head_sha=[SHA_A]
    tag_sha=[SHA_A]
    release_label=v0.1.0-edge.[SHA_A12]
    release_version=0.1.0
    "
    );
    assert_eq!(
        f.ledger(),
        EdgeLedger {
            actions_pages: 0,
            actions_exact: 0,
            actions_jobs: 0,
            release_list_pages: 2,
            release_asset_reads: 1,
            release_manifest_downloads: 1,
            git_observations: 2,
        }
    );
    insta::assert_snapshot!(f.summary(), @r"
    ### Edge Release Observations (edge_prepare)
    - git_observations: 2
    - release_list_pages: 2
    - release_asset_reads: 1
    - release_manifest_downloads: 1
    - outcome: already current
    ");
}

#[test]
fn edge_release_state_counts_empty_release_listing_page() {
    let f = EdgeFixture::new();
    let _a = f.commit_main("a");
    f.set_release_page(1, &serde_json::json!([]));
    let counts_file = f.env.path("empty-release-counts");
    f.reset_logs();
    let state_out = f
        .env
        .command(Path::new("/bin/sh"), f.repo.path())
        .arg(repo_script("edge-release-state.sh"))
        .envs([
            ("GITHUB_REPOSITORY", "fixture/project"),
            ("GH_TOKEN", "stub"),
            ("EDGE_GH_API_DIR", f.api_dir.to_str().unwrap()),
            ("EDGE_GH_LEDGER", f.gh_ledger.to_str().unwrap()),
            ("EDGE_RELEASE_COUNTS_OUT", counts_file.to_str().unwrap()),
        ])
        .output()
        .unwrap();
    assert!(state_out.status.success());
    insta::assert_snapshot!(String::from_utf8_lossy(&state_out.stdout), @r"
    absent
    aarch64-apple-darwin -
    x86_64-unknown-linux-gnu -
    aarch64-unknown-linux-gnu -
    ");
    assert_eq!(f.ledger().release_list_pages, 1);
    insta::assert_snapshot!(std::fs::read_to_string(&counts_file).unwrap(), @r"
    release_list_pages=1
    release_asset_reads=0
    release_manifest_downloads=0
    ");
}

#[test]
fn nightly_edge_select_advances_past_non_first_parent_edge_tag() {
    let f = EdgeFixture::new();
    let _base = f.commit_main("base");
    // Branch off base to create the commit that becomes the merge's first parent.
    f.repo.git(["checkout", "--quiet", "-b", "other"]);
    f.repo.write("other.txt", "other\n");
    let first_parent = f.repo.commit("other");
    // Advance main to the commit that becomes the edge tag, then merge it in as parent 2.
    f.repo.git(["checkout", "--quiet", "main"]);
    let tagged = f.commit_main("tagged-on-main");
    f.tag_edge(&tagged);
    f.repo.git(["checkout", "--quiet", "other"]);
    f.repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "-m",
        "merge tagged main as second parent",
        &tagged,
    ]);
    let merged_main = f.repo.git(["rev-parse", "HEAD"]);
    f.repo.git([
        "push",
        "--quiet",
        "--force",
        "origin",
        "HEAD:refs/heads/main",
    ]);
    assert_ne!(first_parent, tagged);

    f.set_ci_page(
        1,
        2,
        vec![
            ci_main_run(50, 1, &merged_main, "completed", Some("success")),
            ci_main_run(40, 1, &tagged, "completed", Some("success")),
        ],
        None,
    );
    f.set_ci_exact(
        &merged_main,
        1,
        vec![ci_main_run(
            50,
            1,
            &merged_main,
            "completed",
            Some("success"),
        )],
        None,
    );

    f.reset_logs();
    insta::assert_snapshot!(
        f.github_output(
            None,
            &["--select"],
            &[],
            &[(&tagged, "TAG"), (&merged_main, "MERGED")],
        ),
        @r"
    linux=true
    macos=true
    head_sha=[SHA_MERGED]
    tag_sha=[SHA_TAG]
    release_label=v0.1.0-edge.[SHA_MERGED12]
    release_version=0.1.0
    "
    );
    assert_eq!(
        (
            f.ledger().actions_pages,
            f.ledger().actions_exact,
            f.ledger().actions_jobs
        ),
        (1, 1, 0)
    );
}

#[test]
fn nightly_edge_select_advances_past_deep_non_first_parent_edge_tag() {
    let f = EdgeFixture::new();
    let _base = f.commit_main("base");
    // Branch off base to create the commit that becomes the merge's first parent.
    f.repo.git(["checkout", "--quiet", "-b", "other"]);
    f.repo.write("other.txt", "other\n");
    let first_parent = f.repo.commit("other");
    // Advance main past the tagged commit before merging main as parent 2 so the
    // tag sits strictly behind the merge's second parent (not a direct parent).
    f.repo.git(["checkout", "--quiet", "main"]);
    let tagged = f.commit_main("tagged-on-main");
    f.tag_edge(&tagged);
    let post_tag_on_old_main = f.commit_main("post-tag-on-old-main");
    f.repo.git(["checkout", "--quiet", "other"]);
    f.repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "-m",
        "merge advanced main as second parent",
        &post_tag_on_old_main,
    ]);
    let merged_main = f.repo.git(["rev-parse", "HEAD"]);
    f.repo.git([
        "push",
        "--quiet",
        "--force",
        "origin",
        "HEAD:refs/heads/main",
    ]);
    assert_ne!(first_parent, tagged);

    f.set_ci_page(
        1,
        2,
        vec![
            ci_main_run(60, 1, &merged_main, "completed", Some("success")),
            ci_main_run(40, 1, &tagged, "completed", Some("success")),
        ],
        None,
    );
    f.set_ci_exact(
        &merged_main,
        1,
        vec![ci_main_run(
            60,
            1,
            &merged_main,
            "completed",
            Some("success"),
        )],
        None,
    );

    f.reset_logs();
    insta::assert_snapshot!(
        f.github_output(
            None,
            &["--select"],
            &[],
            &[(&tagged, "TAG"), (&merged_main, "MERGED")],
        ),
        @r"
    linux=true
    macos=true
    head_sha=[SHA_MERGED]
    tag_sha=[SHA_TAG]
    release_label=v0.1.0-edge.[SHA_MERGED12]
    release_version=0.1.0
    "
    );
    assert_eq!(
        (
            f.ledger().actions_pages,
            f.ledger().actions_exact,
            f.ledger().actions_jobs
        ),
        (1, 1, 0)
    );
}

#[test]
fn nightly_edge_select_finishes_draft_same_tag_refresh() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.tag_edge(&a);
    f.set_ci_page(
        1,
        1,
        vec![ci_main_run(10, 1, &a, "completed", Some("success"))],
        None,
    );
    f.set_ci_exact(
        &a,
        1,
        vec![ci_main_run(10, 1, &a, "completed", Some("success"))],
        None,
    );

    f.reset_logs();
    assert!(f.should_publish(None, &["--select"], &[("GH_RELEASE_STATE", "draft")]));
    assert_eq!(
        f.ledger(),
        EdgeLedger {
            actions_pages: 1,
            actions_exact: 1,
            actions_jobs: 0,
            release_list_pages: 1,
            release_asset_reads: 0,
            release_manifest_downloads: 0,
            git_observations: 2,
        }
    );
}

#[test]
fn nightly_edge_select_and_confirm_finish_stale_manifest_same_tag_refresh() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.tag_edge(&a);
    f.set_ci_page(
        1,
        1,
        vec![ci_main_run(10, 1, &a, "completed", Some("success"))],
        None,
    );
    f.set_ci_exact(
        &a,
        1,
        vec![ci_main_run(10, 1, &a, "completed", Some("success"))],
        None,
    );
    let stale_sums = edge_pub_sums(&"1".repeat(40));

    f.reset_logs();
    assert!(f.should_publish(
        None,
        &["--select"],
        &[
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &stale_sums),
        ],
    ));
    assert_eq!(
        (
            f.ledger().actions_pages,
            f.ledger().actions_exact,
            f.ledger().release_manifest_downloads
        ),
        (1, 1, 1)
    );

    f.reset_logs();
    assert!(f.should_publish(
        Some(&a),
        &[],
        &[
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &stale_sums),
        ],
    ));
    assert_eq!(
        f.ledger(),
        EdgeLedger {
            actions_pages: 0,
            actions_exact: 1,
            actions_jobs: 0,
            release_list_pages: 1,
            release_asset_reads: 1,
            release_manifest_downloads: 1,
            git_observations: 2,
        }
    );
}

#[test]
fn nightly_edge_select_and_confirm_page_second_runs_page_in_four_actions_reads() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.tag_edge(&a);
    let b = f.commit_main("b");
    let c = f.commit_main("c");

    let mut p1 = vec![ci_main_run(300, 1, &c, "completed", Some("failure"))];
    for i in 0..99 {
        let filler = format!("{:040x}", 1000 + i);
        p1.push(ci_main_run(
            299 - i as u64,
            1,
            &filler,
            "completed",
            Some("failure"),
        ));
    }
    let p2 = vec![
        ci_main_run(150, 1, &b, "completed", Some("success")),
        ci_main_run(100, 1, &a, "completed", Some("success")),
    ];
    f.set_ci_page(1, 102, p1, None);
    f.set_ci_page(2, 102, p2, None);
    f.set_ci_exact(
        &b,
        1,
        vec![ci_main_run(150, 1, &b, "completed", Some("success"))],
        None,
    );

    f.reset_logs();
    insta::assert_snapshot!(
        f.github_output(None, &["--select"], &[], &[(&a, "A"), (&b, "B")]),
        @r"
    linux=true
    macos=true
    head_sha=[SHA_B]
    tag_sha=[SHA_A]
    release_label=v0.1.0-edge.[SHA_B12]
    release_version=0.1.0
    "
    );
    let prep = f.ledger();
    assert_eq!(
        (prep.actions_pages, prep.actions_exact, prep.actions_jobs),
        (2, 1, 0)
    );

    f.reset_logs();
    assert!(f.should_publish(Some(&b), &[], &[]));
    let conf = f.ledger();
    assert_eq!(
        (conf.actions_pages, conf.actions_exact, conf.actions_jobs),
        (0, 1, 0)
    );
    assert_eq!(
        prep.actions_pages + prep.actions_exact + conf.actions_exact,
        4
    );
}

#[test]
fn nightly_edge_select_succeeds_when_total_historical_runs_exceed_thousand() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.tag_edge(&a);
    let b = f.commit_main("b");
    let c = f.commit_main("c");

    let mut p1_large = vec![
        ci_main_run(2000, 1, &c, "completed", Some("failure")),
        ci_main_run(1999, 1, &b, "completed", Some("success")),
    ];
    for i in 0..98 {
        let filler = format!("{:040x}", 2000 + i);
        p1_large.push(ci_main_run(
            1998 - i as u64,
            1,
            &filler,
            "completed",
            Some("success"),
        ));
    }
    f.set_ci_page(1, 1500, p1_large, None);
    f.set_ci_exact(
        &b,
        1,
        vec![ci_main_run(1999, 1, &b, "completed", Some("success"))],
        None,
    );
    f.reset_logs();
    assert!(f.should_publish(None, &["--select"], &[]));
    assert_eq!(
        (
            f.ledger().actions_pages,
            f.ledger().actions_exact,
            f.ledger().actions_jobs
        ),
        (1, 1, 0)
    );
}

#[test]
fn nightly_edge_select_reports_no_eligible_change_across_nights_in_p_reads() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    let b = f.commit_main("b");
    let mut p1 = vec![ci_main_run(200, 1, &b, "completed", Some("failure"))];
    for i in 0..99 {
        let filler = format!("{:040x}", 3000 + i);
        p1.push(ci_main_run(
            199 - i as u64,
            1,
            &filler,
            "completed",
            Some("failure"),
        ));
    }
    let p2 = vec![ci_main_run(50, 1, &a, "completed", Some("failure"))];
    f.set_ci_page(1, 101, p1, None);
    f.set_ci_page(2, 101, p2, None);

    f.reset_logs();
    let night1 = f.github_output(None, &["--select"], &[], &[]);
    insta::assert_snapshot!(
        night1,
        @r"
    linux=false
    macos=false
    head_sha=
    tag_sha=
    release_label=
    release_version=
    "
    );
    let expected_ledger = EdgeLedger {
        actions_pages: 2,
        actions_exact: 0,
        actions_jobs: 0,
        release_list_pages: 0,
        release_asset_reads: 0,
        release_manifest_downloads: 0,
        git_observations: 2,
    };
    assert_eq!(f.ledger(), expected_ledger);

    f.reset_logs();
    let night2 = f.github_output(None, &["--select"], &[], &[]);
    assert_eq!(night2, night1);
    assert_eq!(f.ledger(), expected_ledger);
}

#[test]
fn nightly_edge_select_fails_closed_on_low_rate_limit_allowance() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.set_ci_page(
        1,
        1,
        vec![ci_main_run(10, 1, &a, "completed", Some("success"))],
        Some(2),
    );
    f.reset_logs();
    f.assert_fails(None, &["--select"], &[]);
    assert_eq!((f.ledger().actions_pages, f.ledger().actions_exact), (1, 0));
    insta::assert_snapshot!(f.summary(), @r"
    ### CI Evidence Actions Budget (edge_prepare)
    - charged_requests: 1 (runs: 1, jobs: 0)
    - uncharged_requests: 0
    - allowance: low
    - outcome: low-allowance

    ### Edge Release Observations (edge_prepare)
    - git_observations: 2
    - release_list_pages: 0
    - release_asset_reads: 0
    - release_manifest_downloads: 0
    - outcome: evidence-error
    ");
}

#[test]
fn nightly_edge_select_fails_closed_on_incomplete_runs_page() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.set_ci_page(
        1,
        150,
        vec![ci_main_run(10, 1, &a, "completed", Some("failure"))],
        None,
    );
    f.reset_logs();
    f.assert_fails(None, &["--select"], &[]);
}

#[test]
fn nightly_edge_select_fails_closed_when_exact_proof_flips_to_failure() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.set_ci_page(
        1,
        1,
        vec![ci_main_run(10, 1, &a, "completed", Some("success"))],
        None,
    );
    f.set_ci_exact(
        &a,
        1,
        vec![ci_main_run(10, 2, &a, "completed", Some("failure"))],
        None,
    );
    f.reset_logs();
    f.assert_fails(None, &["--select"], &[]);
    assert_eq!((f.ledger().actions_pages, f.ledger().actions_exact), (1, 1));
}

#[test]
fn nightly_edge_select_fails_closed_on_truncated_ten_page_window() {
    let f = EdgeFixture::new();
    let _a = f.commit_main("a");
    for page in 1..=10 {
        let runs: Vec<_> = (0..100)
            .map(|i| {
                let filler = format!("{:040x}", page * 1000 + i);
                ci_main_run(
                    5000 - (page * 100 + i) as u64,
                    1,
                    &filler,
                    "completed",
                    Some("success"),
                )
            })
            .collect();
        f.set_ci_page(page, 1500, runs, None);
    }
    f.reset_logs();
    f.assert_fails(None, &["--select"], &[]);
    assert_eq!(
        (f.ledger().actions_pages, f.ledger().actions_exact),
        (10, 0)
    );
}

#[test]
fn nightly_edge_select_fails_closed_on_actions_api_error() {
    let f = EdgeFixture::new();
    let _a = f.commit_main("a");
    f.assert_fails(None, &["--select"], &[("GH_FAIL_CI_RUNS", "1")]);
}

#[test]
fn nightly_edge_select_fails_closed_when_origin_fetch_fails() {
    let f = EdgeFixture::new();
    let _a = f.commit_main("a");
    std::fs::remove_dir_all(&f.remote).unwrap();
    f.assert_fails(None, &["--select"], &[]);
}

#[test]
fn nightly_edge_confirm_skips_when_latest_rerun_failed() {
    let f = EdgeFixture::new();
    let b = f.commit_main("b");
    f.set_ci_exact(
        &b,
        2,
        vec![
            ci_main_run(20, 2, &b, "completed", Some("failure")),
            ci_main_run(20, 1, &b, "completed", Some("success")),
        ],
        None,
    );
    assert!(!f.should_publish(Some(&b), &[], &[]));
}

#[test]
fn nightly_edge_confirm_skips_when_ci_run_is_in_progress() {
    let f = EdgeFixture::new();
    let b = f.commit_main("b");
    f.set_ci_exact(
        &b,
        1,
        vec![ci_main_run(21, 1, &b, "in_progress", None)],
        None,
    );
    assert!(!f.should_publish(Some(&b), &[], &[]));
}

#[test]
fn nightly_edge_confirm_skips_when_ci_has_no_run() {
    let f = EdgeFixture::new();
    let b = f.commit_main("b");
    f.set_ci_exact(&b, 0, vec![], None);
    assert!(!f.should_publish(Some(&b), &[], &[]));
}

#[test]
fn nightly_edge_confirm_skips_commit_not_on_origin_main() {
    let f = EdgeFixture::new();
    let _a = f.commit_main("a");
    f.repo.git(["checkout", "--quiet", "-b", "side"]);
    let side = f.repo.commit("side");
    f.repo.git(["checkout", "--quiet", "main"]);
    f.set_ci_exact(
        &side,
        1,
        vec![ci_main_run(22, 1, &side, "completed", Some("success"))],
        None,
    );
    assert!(!f.should_publish(Some(&side), &[], &[]));
}

#[test]
fn nightly_edge_confirm_skips_commit_behind_edge_tag() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    let b = f.commit_main("b");
    f.tag_edge(&b);
    f.set_ci_exact(
        &a,
        1,
        vec![ci_main_run(10, 1, &a, "completed", Some("success"))],
        None,
    );
    insta::assert_snapshot!(
        f.github_output(Some(&a), &[], &[], &[(&a, "A"), (&b, "B")]),
        @r"
    linux=false
    macos=false
    head_sha=[SHA_A]
    tag_sha=[SHA_B]
    release_label=v0.1.0-edge.[SHA_A12]
    release_version=0.1.0
    "
    );
}

#[test]
fn nightly_edge_confirm_skips_already_published_edge_tag() {
    let f = EdgeFixture::new();
    let b = f.commit_main("b");
    f.tag_edge(&b);
    f.set_ci_exact(
        &b,
        1,
        vec![ci_main_run(20, 1, &b, "completed", Some("success"))],
        None,
    );
    let sums = edge_pub_sums(&b);
    assert!(!f.should_publish(
        Some(&b),
        &[],
        &[("GH_RELEASE_STATE", "published"), ("GH_SHA256SUMS", &sums)],
    ));
}

#[test]
fn nightly_edge_confirm_fails_closed_on_exact_api_error() {
    let f = EdgeFixture::new();
    let b = f.commit_main("b");
    f.assert_fails(Some(&b), &[], &[("GH_FAIL_EXACT", "1")]);
}

#[test]
fn prepare_edge_release_stages_trusted_confirmation_scripts() {
    let f = EdgeFixture::new();
    let dest = f.env.path("staged-edge-scripts");
    let out = f
        .env
        .command(Path::new("/bin/sh"), f.repo.path())
        .arg(repo_script("prepare-edge-release.sh"))
        .args(["--stage-scripts", dest.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for name in [
        "prepare-edge-release.sh",
        "edge-release-state.sh",
        "release-targets.sh",
        "workspace-version.sh",
        "ci-evidence.sh",
        "ci-evidence.py",
    ] {
        assert!(dest.join(name).is_file(), "missing staged script {name}");
    }
}

#[test]
fn prepare_edge_release_fails_on_invalid_arguments() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.assert_fails(Some(&a), &["--unknown"], &[]);
}

#[test]
fn prepare_edge_release_fails_on_extra_select_argument() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.assert_fails(Some(&a), &["--select", "extra"], &[]);
}

#[test]
fn prepare_edge_release_fails_on_invalid_head_sha() {
    let f = EdgeFixture::new();
    let _a = f.commit_main("a");
    f.assert_fails(Some("not-a-sha"), &[], &[]);
}

#[test]
fn nightly_edge_select_and_confirm_move_only_macos_when_linux_is_already_at_the_commit() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    let b = f.commit_main("b");
    f.tag_edge(&b);
    f.set_ci_page(
        1,
        2,
        vec![
            ci_main_run(20, 1, &b, "completed", Some("success")),
            ci_main_run(10, 1, &a, "completed", Some("success")),
        ],
        None,
    );
    f.set_ci_exact(
        &b,
        1,
        vec![ci_main_run(20, 1, &b, "completed", Some("success"))],
        None,
    );
    let sums = edge_split_sums(&a, &b);
    let live = [("GH_RELEASE_STATE", "published"), ("GH_SHA256SUMS", &*sums)];

    let selected = f.github_output(None, &["--select"], &live, &[(&b, "B")]);
    insta::assert_snapshot!(selected, @r"
    linux=false
    macos=true
    head_sha=[SHA_B]
    tag_sha=[SHA_B]
    release_label=v0.1.0-edge.[SHA_B12]
    release_version=0.1.0
    ");
    assert_eq!(
        f.github_output(Some(&b), &[], &live, &[(&b, "B")]),
        selected
    );
}

#[test]
fn nightly_edge_select_moves_nothing_when_the_tagged_commit_is_no_longer_green() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    let b = f.commit_main("b");
    f.tag_edge(&b);
    f.set_ci_page(
        1,
        1,
        vec![ci_main_run(20, 2, &b, "completed", Some("failure"))],
        None,
    );
    insta::assert_snapshot!(
        f.github_output(
            None,
            &["--select"],
            &[
                ("GH_RELEASE_STATE", "published"),
                ("GH_SHA256SUMS", &edge_split_sums(&a, &b)),
            ],
            &[(&b, "B")],
        ),
        @r"
    linux=false
    macos=false
    head_sha=
    tag_sha=[SHA_B]
    release_label=
    release_version=
    "
    );
}

#[test]
fn nightly_edge_select_fails_closed_on_a_manifest_naming_one_target_twice() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.tag_edge(&a);
    let sums = edge_pub_sums(&a).repeat(2);
    f.assert_fails(
        None,
        &["--select"],
        &[("GH_RELEASE_STATE", "published"), ("GH_SHA256SUMS", &sums)],
    );
}

/// The real edge publisher against a real `origin` and a release that keeps its
/// assets as files, so each publication starts from what the last one left.
struct EdgePublisher {
    edge: EdgeFixture,
    assets: PathBuf,
}

impl EdgePublisher {
    fn new() -> Self {
        let edge = EdgeFixture::new();
        let assets = edge.env.path("edge-release");
        std::fs::create_dir_all(&assets).unwrap();
        script(
            &edge.env.path("bin").join("gh"),
            concat!(
                "#!/bin/sh\nset -eu\n",
                "state=$EDGE_RELEASE_DIR.state\n",
                "case \"$1 $2\" in\n",
                "  'api '*)\n",
                "    if [ ! -f \"$state\" ]; then echo '[]'\n",
                "    else printf '[{\"tag_name\":\"edge\",\"draft\":%s}]\\n' \"$(cat \"$state\")\"; fi ;;\n",
                "  'release view')\n",
                "    for file in \"$EDGE_RELEASE_DIR\"/*; do\n",
                "      [ ! -f \"$file\" ] || printf '%s\\n' \"${file##*/}\"\n",
                "    done ;;\n",
                "  'release create') echo true > \"$state\" ;;\n",
                "  'release edit') case \"$*\" in *--draft=false*) echo false > \"$state\" ;; esac ;;\n",
                "  'release delete-asset') rm \"$EDGE_RELEASE_DIR/$4\" ;;\n",
                "  'release download')\n",
                "    while [ \"$#\" -gt 0 ]; do\n",
                "      case $1 in --pattern) name=$2 ;; --output) out=$2 ;; esac\n",
                "      shift\n",
                "    done\n",
                "    cat \"$EDGE_RELEASE_DIR/$name\" > \"$out\" ;;\n",
                "  'release upload')\n",
                "    shift 3\n",
                "    for file in \"$@\"; do\n",
                "      case $file in --*) break ;; esac\n",
                "      name=${file##*/}\n",
                // `gh release upload --clobber` deletes the old asset first.
                "      rm -f \"$EDGE_RELEASE_DIR/$name\"\n",
                "      [ \"$name\" != \"${GH_FAIL_UPLOAD:-}\" ] || exit 1\n",
                "      cp \"$file\" \"$EDGE_RELEASE_DIR/$name\"\n",
                "    done ;;\n",
                "  *) exit 98 ;;\n",
                "esac\n",
            ),
        );
        Self { edge, assets }
    }

    /// Commits `name` on main and leaves the archives of `targets` built from it.
    fn build(&self, name: &str, targets: &[&str]) -> String {
        let sha = self.edge.commit_main(name);
        self.archive(&sha, targets, &format!("0.1.0+edge.{}", &sha[..12]));
        sha
    }

    fn archive(&self, sha: &str, targets: &[&str], identity: &str) {
        for target in targets {
            let name = format!("instrukt-v0.1.0-edge.{}-{target}", &sha[..12]);
            let stage = self.edge.env.path("stage");
            std::fs::create_dir_all(stage.join(&name)).unwrap();
            script(
                &stage.join(&name).join("instrukt"),
                &format!("#!/bin/sh\necho 'instrukt {identity}'\n"),
            );
            let packed = std::process::Command::new("tar")
                .arg("-czf")
                .arg(self.edge.repo.path().join(format!("{name}.tar.gz")))
                .arg("-C")
                .arg(&stage)
                .arg(&name)
                .status()
                .unwrap();
            assert!(packed.success());
        }
    }

    fn publish(
        &self,
        sha: &str,
        tag: &str,
        targets: &str,
        extra: &[(&str, &str)],
    ) -> std::process::Output {
        self.edge
            .env
            .command(Path::new("/bin/sh"), self.edge.repo.path())
            .arg(repo_script("publish-edge-release.sh"))
            .envs([
                ("HEAD_SHA", sha),
                ("TAG_SHA", tag),
                ("TARGETS", targets),
                ("RELEASE_LABEL", &*format!("v0.1.0-edge.{}", &sha[..12])),
                ("GITHUB_REPOSITORY", "fixture/project"),
                ("GH_TOKEN", "stub"),
                ("EDGE_RELEASE_DIR", self.assets.to_str().unwrap()),
            ])
            .envs(extra.iter().copied())
            .output()
            .unwrap()
    }

    fn publishes(&self, sha: &str, tag: &str, targets: &str) {
        let out = self.publish(sha, tag, targets, &[]);
        assert!(
            out.status.success(),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn tag(&self) -> String {
        self.edge
            .repo
            .git(["ls-remote", "--tags", "origin", "refs/tags/edge"])
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    /// The release's assets, and the archives its `SHA256SUMS` names. Asserts
    /// that every named archive is there with exactly the named digest.
    fn release(&self, shas: &[(&str, &str)]) -> String {
        let assets = std::fs::read_dir(&self.assets)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let sums = std::fs::read_to_string(self.assets.join("SHA256SUMS")).unwrap();
        let checked = std::process::Command::new("shasum")
            .args(["-a", "256", "-c", "SHA256SUMS"])
            .current_dir(&self.assets)
            .output()
            .unwrap();
        assert!(checked.status.success(), "{sums}");
        // Label before sorting: commit ids order the names differently each run.
        let list = |text: &str| {
            let mut text = text.to_owned();
            for (sha, label) in shas {
                text = text.replace(&sha[..12], label);
            }
            let mut names: Vec<_> = text.lines().filter_map(|l| l.split("  ").last()).collect();
            names.sort_unstable();
            names.join("\n")
        };
        format!("{}\n\nSHA256SUMS:\n{}", list(&assets), list(&sums))
    }
}

const EDGE_LINUX: [&str; 2] = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"];
const EDGE_ALL: [&str; 3] = [
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
];

#[test]
fn edge_macos_keeps_its_build_and_archives_while_linux_advances_until_macos_passes() {
    let p = EdgePublisher::new();
    let z = p.build("z", &EDGE_ALL);
    p.publishes(&z, "", "all");
    let a = p.build("a", &EDGE_ALL);
    p.publishes(&a, &z, "all");

    // Two nights on which only Linux passes.
    let b = p.build("b", &EDGE_LINUX);
    p.publishes(&b, &a, "linux");
    let c = p.build("c", &EDGE_LINUX);
    p.publishes(&c, &b, "linux");
    let shas = [(&*z, "Z"), (&*a, "A"), (&*b, "B"), (&*c, "C")];
    let linux_only = p.release(&shas);
    insta::assert_snapshot!(linux_only, @"
    SHA256SUMS
    install.sh
    instrukt-v0.1.0-edge.A-aarch64-apple-darwin.tar.gz
    instrukt-v0.1.0-edge.B-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.B-x86_64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.C-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.C-x86_64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.Z-aarch64-apple-darwin.tar.gz

    SHA256SUMS:
    instrukt-v0.1.0-edge.A-aarch64-apple-darwin.tar.gz
    instrukt-v0.1.0-edge.C-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.C-x86_64-unknown-linux-gnu.tar.gz
    ");
    assert_eq!(p.tag(), c);

    // The same commit rebuilt has other bytes; what is published stays.
    p.archive(&c, &EDGE_LINUX, "rebuilt");
    p.publishes(&c, &c, "linux");
    assert_eq!(p.release(&shas), linux_only);

    // macOS passes on the commit Linux is already at.
    p.archive(&c, &["aarch64-apple-darwin"], "macos");
    p.publishes(&c, &c, "all");
    insta::assert_snapshot!(p.release(&shas), @"
    SHA256SUMS
    install.sh
    instrukt-v0.1.0-edge.A-aarch64-apple-darwin.tar.gz
    instrukt-v0.1.0-edge.B-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.B-x86_64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.C-aarch64-apple-darwin.tar.gz
    instrukt-v0.1.0-edge.C-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.C-x86_64-unknown-linux-gnu.tar.gz

    SHA256SUMS:
    instrukt-v0.1.0-edge.C-aarch64-apple-darwin.tar.gz
    instrukt-v0.1.0-edge.C-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.C-x86_64-unknown-linux-gnu.tar.gz
    ");
}

#[test]
fn edge_first_release_waits_for_every_supported_target() {
    let p = EdgePublisher::new();
    let a = p.build("a", &EDGE_ALL);
    p.publishes(&a, "", "linux");
    assert_eq!(p.tag(), "");
    assert!(!p.assets.with_extension("state").exists());

    p.publishes(&a, "", "all");
    insta::assert_snapshot!(p.release(&[(&a, "A")]), @"
    SHA256SUMS
    install.sh
    instrukt-v0.1.0-edge.A-aarch64-apple-darwin.tar.gz
    instrukt-v0.1.0-edge.A-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.A-x86_64-unknown-linux-gnu.tar.gz

    SHA256SUMS:
    instrukt-v0.1.0-edge.A-aarch64-apple-darwin.tar.gz
    instrukt-v0.1.0-edge.A-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.A-x86_64-unknown-linux-gnu.tar.gz
    ");
}

#[test]
fn edge_linux_alone_repairs_an_interrupted_checksum_replacement() {
    let p = EdgePublisher::new();
    let a = p.build("a", &EDGE_ALL);
    p.publishes(&a, "", "all");
    let b = p.build("b", &EDGE_LINUX);
    let stopped = p.publish(&b, &a, "linux", &[("GH_FAIL_UPLOAD", "SHA256SUMS")]);
    assert!(!stopped.status.success());
    assert!(!p.assets.join("SHA256SUMS").exists());

    p.publishes(&b, &b, "linux");
    insta::assert_snapshot!(p.release(&[(&a, "A"), (&b, "B")]), @"
    SHA256SUMS
    install.sh
    instrukt-v0.1.0-edge.A-aarch64-apple-darwin.tar.gz
    instrukt-v0.1.0-edge.A-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.A-x86_64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.B-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.B-x86_64-unknown-linux-gnu.tar.gz

    SHA256SUMS:
    instrukt-v0.1.0-edge.A-aarch64-apple-darwin.tar.gz
    instrukt-v0.1.0-edge.B-aarch64-unknown-linux-gnu.tar.gz
    instrukt-v0.1.0-edge.B-x86_64-unknown-linux-gnu.tar.gz
    ");
}

#[test]
fn edge_publication_refuses_before_touching_the_release() {
    let p = EdgePublisher::new();
    let a = p.build("a", &EDGE_ALL);
    p.publishes(&a, "", "all");
    let shas = [(&*a, "A")];
    let before = p.release(&shas);

    let b = p.build("b", &["x86_64-unknown-linux-gnu"]);
    let missing = p.publish(&b, &a, "linux", &[]);
    assert!(!missing.status.success());
    p.archive(&b, &EDGE_LINUX, "0.1.0");
    let unidentified = p.publish(&b, &a, "linux", &[]);
    assert!(!unidentified.status.success());

    assert_eq!(p.release(&shas), before);
    assert_eq!(p.tag(), a);
}

struct CiFixture {
    edge: EdgeFixture,
    api_dir: PathBuf,
    api_log: PathBuf,
    cargo_calls: PathBuf,
    metadata_file: PathBuf,
    summary_file: PathBuf,
}

impl CiFixture {
    fn new() -> Self {
        let edge = EdgeFixture::new();
        let bin = edge.env.path("bin");
        let api_dir = edge.env.path("gh-api");
        let api_log = edge.env.path("gh-api-log");
        let cargo_calls = edge.env.path("cargo-calls");
        let metadata_file = edge.env.path("cargo-metadata.json");
        let summary_file = edge.env.path("step-summary.md");
        std::fs::create_dir_all(&api_dir).unwrap();
        let root = edge.repo.path().to_str().unwrap();
        std::fs::write(&metadata_file, Self::synthetic_metadata(root)).unwrap();

        script(
            &bin.join("cargo"),
            concat!(
                "#!/bin/sh\nset -eu\n",
                "if [ \"${1:-}\" = metadata ]; then\n",
                "  [ \"${SYNTH_CARGO_FAIL:-0}\" != 1 ] || exit 1\n",
                "  cat \"$SYNTH_CARGO_METADATA\"\n",
                "  exit 0\n",
                "fi\n",
                "printf '%s\\n' \"$*\" >> \"$CARGO_CALLS\"\n",
            ),
        );
        script(
            &bin.join("gh"),
            concat!(
                "#!/bin/sh\nset -eu\n",
                "case \"${1:-} ${2:-}\" in\n",
                "  'run list')\n",
                "    for a in \"$@\"; do [ \"$a\" != macos.yml ] || exit 99; done\n",
                "    [ \"${GH_FAIL_RUN_LIST:-0}\" != 1 ] || exit 1\n",
                "    if [ -n \"${GH_CI_RUN:-}\" ]; then printf '%s\\n' \"$GH_CI_RUN\"; fi ;;\n",
                "  'release view') printf 'SHA256SUMS\\n' ;;\n",
                "  'release download') out=''; while [ \"$#\" -gt 0 ]; do ",
                "if [ \"$1\" = --output ]; then out=$2; shift 2; else shift; fi; done; ",
                "printf '%s' \"${GH_SHA256SUMS:-}\" > \"$out\" ;;\n",
                "  'api --paginate') if [ -n \"${GH_RELEASE_STATE:-}\" ]; then printf '%s\\n' \"$GH_RELEASE_STATE\"; fi ;;\n",
                "  'api --include')\n",
                "    endpoint=$5\n",
                "    case \"$endpoint\" in\n",
                "      */actions/workflows/*/runs*)\n",
                "        printf 'runs %s\\n' \"$endpoint\" >> \"$GH_API_LOG\"\n",
                "        [ -f \"$GH_API_DIR/runs.resp\" ] || exit 1\n",
                "        cat \"$GH_API_DIR/runs.resp\" ;;\n",
                "      */actions/runs/*/attempts/*/jobs*)\n",
                "        printf 'jobs %s\\n' \"$endpoint\" >> \"$GH_API_LOG\"\n",
                "        tail=${endpoint#*/actions/runs/}\n",
                "        rid=${tail%%/attempts/*}\n",
                "        att=${tail#*/attempts/}; att=${att%%/jobs*}\n",
                "        [ -f \"$GH_API_DIR/jobs-${rid}-${att}.resp\" ] || exit 1\n",
                "        cat \"$GH_API_DIR/jobs-${rid}-${att}.resp\" ;;\n",
                "      *) exit 97 ;;\n",
                "    esac ;;\n",
                "  *) exit 98 ;;\n",
                "esac\n",
            ),
        );

        Self {
            edge,
            api_dir,
            api_log,
            cargo_calls,
            metadata_file,
            summary_file,
        }
    }

    fn synthetic_metadata(root: &str) -> String {
        let pkg = |name: &str, kinds: &[&str], bins: &[&str], deps: &[(&str, Option<&str>)]| {
            let targets: Vec<_> = kinds
                .iter()
                .map(|k| serde_json::json!({ "name": if *k == "bin" { bins[0] } else { name }, "kind": [*k] }))
                .collect();
            let mut dep_list: Vec<_> = deps
                .iter()
                .map(|(d, kind)| serde_json::json!({ "name": d, "kind": kind, "path": format!("{root}/crates/{d}"), "source": null }))
                .collect();
            if name == "instrukt-core" {
                dep_list.push(serde_json::json!({ "name": "instrukt-ai-logging", "kind": null, "path": null, "source": "registry+https://github.com/rust-lang/crates.io-index" }));
            }
            serde_json::json!({
                "id": format!("path+file://{root}/crates/{name}#0.1.0"),
                "name": name,
                "manifest_path": format!("{root}/crates/{name}/Cargo.toml"),
                "targets": targets,
                "dependencies": dep_list,
            })
        };
        let packages = vec![
            pkg("instrukt-outside", &["lib"], &[], &[]),
            pkg("instrukt-platform-docs", &["lib"], &[], &[]),
            pkg(
                "instrukt-connector",
                &["lib"],
                &[],
                &[("instrukt-outside", None)],
            ),
            pkg(
                "instrukt-core",
                &["lib"],
                &[],
                &[("instrukt-connector", None)],
            ),
            pkg(
                "instrukt-test-support",
                &["lib"],
                &[],
                &[("instrukt-core", None)],
            ),
            pkg(
                "instrukt-blueprint",
                &["lib"],
                &[],
                &[
                    ("instrukt-core", None),
                    ("instrukt-test-support", Some("dev")),
                ],
            ),
            pkg(
                "instrukt-runtime",
                &["lib"],
                &[],
                &[("instrukt-core", None)],
            ),
            pkg(
                "instrukt-runtime-t3",
                &["lib"],
                &[],
                &[
                    ("instrukt-core", None),
                    ("instrukt-outside", None),
                    ("instrukt-runtime", None),
                ],
            ),
            pkg(
                "instrukt-screening",
                &["lib"],
                &[],
                &[("instrukt-core", None), ("instrukt-outside", None)],
            ),
            pkg(
                "instrukt-connector-slack",
                &["lib"],
                &[],
                &[("instrukt-connector", None), ("instrukt-outside", None)],
            ),
            pkg(
                "instrukt-runner",
                &["lib"],
                &[],
                &[
                    ("instrukt-blueprint", None),
                    ("instrukt-core", None),
                    ("instrukt-outside", None),
                    ("instrukt-runtime", None),
                ],
            ),
            pkg(
                "instrukt-company",
                &["lib"],
                &[],
                &[
                    ("instrukt-connector", None),
                    ("instrukt-core", None),
                    ("instrukt-outside", None),
                    ("instrukt-runner", None),
                    ("instrukt-runtime", None),
                ],
            ),
            pkg(
                "instrukt-todos",
                &["lib"],
                &[],
                &[
                    ("instrukt-core", None),
                    ("instrukt-outside", None),
                    ("instrukt-runner", None),
                    ("instrukt-runtime", None),
                    ("instrukt-screening", None),
                    ("instrukt-test-support", Some("dev")),
                ],
            ),
            pkg(
                "instrukt-cli",
                &["bin", "test"],
                &["instrukt"],
                &[
                    ("instrukt-blueprint", None),
                    ("instrukt-company", None),
                    ("instrukt-connector", None),
                    ("instrukt-connector-slack", None),
                    ("instrukt-core", None),
                    ("instrukt-outside", None),
                    ("instrukt-platform-docs", None),
                    ("instrukt-runner", None),
                    ("instrukt-runtime", None),
                    ("instrukt-runtime-t3", None),
                    ("instrukt-screening", None),
                    ("instrukt-todos", None),
                    ("instrukt-test-support", Some("dev")),
                ],
            ),
        ];
        let members: Vec<_> = packages.iter().map(|p| p["id"].clone()).collect();
        serde_json::json!({ "workspace_root": root, "workspace_members": members, "packages": packages }).to_string()
    }

    fn set_resp(&self, name: &str, body: &str) {
        std::fs::write(self.api_dir.join(name), body).unwrap();
    }

    fn api_counts(&self) -> (usize, usize) {
        let text = std::fs::read_to_string(&self.api_log).unwrap_or_default();
        (
            text.lines().filter(|l| l.starts_with("runs ")).count(),
            text.lines().filter(|l| l.starts_with("jobs ")).count(),
        )
    }

    fn summary(&self) -> String {
        std::fs::read_to_string(&self.summary_file).unwrap()
    }

    fn run_script(
        &self,
        name: &str,
        args: &[&str],
        extra: &[(&str, &str)],
        stdin: Option<&str>,
    ) -> std::process::Output {
        use std::io::Write;
        use std::process::Stdio;
        let mut cmd = self
            .edge
            .env
            .command(Path::new("/bin/sh"), self.edge.repo.path());
        cmd.arg(repo_script(name))
            .args(args)
            .envs([
                ("GITHUB_REPOSITORY", "fixture/project"),
                ("GH_TOKEN", "secret-token-should-not-leak"),
                ("SYNTH_CARGO_METADATA", self.metadata_file.to_str().unwrap()),
                ("CARGO_CALLS", self.cargo_calls.to_str().unwrap()),
                ("GH_API_DIR", self.api_dir.to_str().unwrap()),
                ("GH_API_LOG", self.api_log.to_str().unwrap()),
                ("GITHUB_STEP_SUMMARY", self.summary_file.to_str().unwrap()),
            ])
            .envs(extra.iter().copied())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().unwrap();
        if let Some(data) = stdin {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(data.as_bytes())
                .unwrap();
        }
        child.wait_with_output().unwrap()
    }

    fn stdout_of(
        &self,
        name: &str,
        args: &[&str],
        extra: &[(&str, &str)],
        stdin: Option<&str>,
    ) -> String {
        let out = self.run_script(name, args, extra, stdin);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn classify(&self, paths: &str, extra: &[(&str, &str)]) -> String {
        self.stdout_of("ci-changes.sh", &["--classify"], extra, Some(paths))
    }

    fn setup_pr_branch(&self, branch: &str) -> (String, String) {
        let base = self.edge.commit_main("README.md");
        self.edge.repo.git(["checkout", "--quiet", "-b", branch]);
        self.edge.repo.write("docs/project/note.md", "doc change\n");
        let head = self.edge.repo.commit("docs change");
        self.edge
            .repo
            .git(["checkout", "--quiet", "--detach", &base]);
        self.edge
            .repo
            .git(["merge", "--quiet", "--no-ff", "-m", "PR merge", &head]);
        (base, head)
    }

    fn pr_eligible(
        &self,
        head_ref: &str,
        head_repo: &str,
        base_ref: &str,
        base: &str,
        head: &str,
    ) -> String {
        self.stdout_of(
            "ci-evidence.sh",
            &["--pr-eligible"],
            &[
                ("GITHUB_EVENT_NAME", "pull_request"),
                ("GITHUB_HEAD_REF", head_ref),
                ("PR_BASE_REPO", "fixture/project"),
                ("PR_HEAD_REPO", head_repo),
                ("PR_BASE_REF", base_ref),
                ("BASE_SHA", base),
                ("HEAD_SHA", head),
            ],
            None,
        )
    }

    fn push_proof(&self, git_ref: &str, base: &str, head: &str) -> String {
        self.stdout_of(
            "ci-evidence.sh",
            &["--push-proof"],
            &[
                ("GITHUB_EVENT_NAME", "push"),
                ("GITHUB_REF", git_ref),
                ("GITHUB_SHA", head),
                ("BEFORE_SHA", base),
                ("AFTER_SHA", head),
            ],
            None,
        )
    }
}

fn parse_kv(text: &str) -> std::collections::BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
        .collect()
}

fn pr_run_json(id: u64, head: &str, conclusion: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "run_attempt": 1,
        "event": "pull_request",
        "head_sha": head,
        "status": "completed",
        "conclusion": conclusion,
        "repository": { "full_name": "fixture/project" },
        "head_repository": { "full_name": "fixture/project" }
    })
}

fn pr_jobs_vec(
    run_id: u64,
    attempt: u64,
    before: &str,
    after: &str,
    proof_conclusion: &str,
) -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({
            "run_id": run_id,
            "run_attempt": attempt,
            "name": format!("changed inputs ({before}..{after})"),
            "status": "completed",
            "conclusion": "success",
            "steps": [{ "name": "Record push-reuse proof", "status": "completed", "conclusion": proof_conclusion }]
        }),
        serde_json::json!({ "run_id": run_id, "run_attempt": attempt, "name": "shellcheck", "status": "completed", "conclusion": "success" }),
        serde_json::json!({ "run_id": run_id, "run_attempt": attempt, "name": "fmt, clippy, test (ubuntu-latest)", "status": "completed", "conclusion": "success" }),
        serde_json::json!({ "run_id": run_id, "run_attempt": attempt, "name": "dependency audit", "status": "completed", "conclusion": "success" }),
        serde_json::json!({ "run_id": run_id, "run_attempt": attempt, "name": "pinned Graphify contract", "status": "completed", "conclusion": "success" }),
        serde_json::json!({ "run_id": run_id, "run_attempt": attempt, "name": "pinned T3 contract", "status": "completed", "conclusion": "success" }),
    ]
}

fn edge_pub_sums(sha: &str) -> String {
    edge_split_sums(sha, sha)
}

/// A live edge `SHA256SUMS` whose macOS and Linux targets name their own builds.
fn edge_split_sums(macos: &str, linux: &str) -> String {
    [
        ("aarch64-apple-darwin", macos),
        ("x86_64-unknown-linux-gnu", linux),
        ("aarch64-unknown-linux-gnu", linux),
    ]
    .map(|(target, sha)| {
        format!(
            "{}  instrukt-v0.1.0-edge.{}-{target}.tar.gz\n",
            "d".repeat(64),
            &sha[..12]
        )
    })
    .concat()
}

#[test]
fn ci_changes_selects_docs_validation_only_for_docs_and_root_config() {
    let f = CiFixture::new();
    insta::assert_snapshot!(f.classify("docs/project/policy/testing.md\ninstrukt.yaml\n", &[]), @r"
    shell=false
    rust=false
    docs=true
    deps=false
    graphify=false
    t3=false
    python=false
    validate=true
    lane=integration
    suite=false
    embedded_docs=false
    binary=false
    rust_mode=none
    rust_lib_mode=none
    rust_packages=
    rust_lib_packages=
    precommit_skip=cargo-fmt,cargo-clippy-and-unit-tests,shellcheck,ruff-check,mypy,ratchet
    reused=false
    pr_proof_eligible=false
    reason=classified
    status_note=skipped: no changed inputs reached (classified)
    selection_complete=true
    ");
}

#[test]
fn ci_changes_compiles_company_base_docs_into_core_dependents_and_binary() {
    let f = CiFixture::new();
    insta::assert_snapshot!(f.classify("docs/domain/company-base/index.yaml\n", &[]), @r"
    shell=false
    rust=true
    docs=true
    deps=false
    graphify=false
    t3=false
    python=false
    validate=true
    lane=integration
    suite=true
    embedded_docs=false
    binary=true
    rust_mode=selected
    rust_lib_mode=selected
    rust_packages=instrukt-blueprint instrukt-cli instrukt-company instrukt-core instrukt-runner instrukt-runtime instrukt-runtime-t3 instrukt-screening instrukt-test-support instrukt-todos
    rust_lib_packages=instrukt-blueprint instrukt-company instrukt-core instrukt-runner instrukt-runtime instrukt-runtime-t3 instrukt-screening instrukt-test-support instrukt-todos
    precommit_skip=shellcheck,ruff-check,mypy,ratchet
    reused=false
    pr_proof_eligible=false
    reason=classified
    status_note=skipped: no changed inputs reached (classified)
    selection_complete=true
    ");
}

#[test]
fn ci_changes_maps_workflow_flavor_docs_to_todos_and_platform_docs_with_binary() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify("docs/domain/sdlc/workflow/flavor.yaml\n", &[]));
    assert_eq!(
        (
            kv["docs"].as_str(),
            kv["binary"].as_str(),
            kv["rust_packages"].as_str()
        ),
        (
            "true",
            "true",
            "instrukt-cli instrukt-platform-docs instrukt-todos"
        )
    );
}

#[test]
fn ci_changes_maps_assistance_doc_to_company_and_platform_docs_with_binary() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify("docs/domain/company/procedure/assistance.md\n", &[]));
    assert_eq!(
        (
            kv["docs"].as_str(),
            kv["binary"].as_str(),
            kv["rust_packages"].as_str()
        ),
        (
            "true",
            "true",
            "instrukt-cli instrukt-company instrukt-platform-docs"
        )
    );
}

#[test]
fn ci_changes_selects_only_the_document_tests_for_embedded_platform_docs() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify(
        "docs/domain/company/principle/working-in-the-open.md\ndocs/_compressed/domain/company/principle/working-in-the-open.md\n",
        &[],
    ));
    assert_eq!(
        (
            kv["embedded_docs"].as_str(),
            kv["suite"].as_str(),
            kv["docs"].as_str(),
            kv["validate"].as_str(),
            kv["binary"].as_str()
        ),
        ("true", "false", "true", "true", "true")
    );
}

#[test]
fn ci_changes_runs_the_suite_when_embedded_docs_change_beside_another_rust_input() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify(
        "docs/system/policy/care.md\ncrates/instrukt-connector-slack/src/app-manifest.yaml\n",
        &[],
    ));
    assert_eq!(
        (
            kv["embedded_docs"].as_str(),
            kv["suite"].as_str(),
            kv["rust_packages"].as_str()
        ),
        (
            "false",
            "true",
            "instrukt-cli instrukt-connector-slack instrukt-platform-docs"
        )
    );
}

#[test]
fn ci_changes_selects_no_check_for_static_root_files() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify(
        "renovate.json\n.gitignore\nMakefile\nassets/logo.svg\nschemas/agents.schema.json\n",
        &[],
    ));
    assert_eq!(
        (
            kv["reason"].as_str(),
            kv["validate"].as_str(),
            kv["suite"].as_str(),
            kv["deps"].as_str(),
            kv["t3"].as_str(),
            kv["graphify"].as_str()
        ),
        ("classified", "false", "false", "false", "false", "false")
    );
}

/// The lane, suite, Rust and T3 selection of a pull request that changes the
/// lock file.
fn pull_request_lane(head_ref: &str, head_repo: &str) -> [String; 4] {
    let f = CiFixture::new();
    let base = f.edge.commit_main("README.md");
    f.edge.repo.write("Cargo.lock", "# changed\n");
    let head = f.edge.repo.commit("change the lock file");
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &[],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_HEAD_REF", head_ref),
            ("PR_HEAD_REPO", head_repo),
            ("BASE_SHA", &base),
            ("HEAD_SHA", &head),
        ],
        None,
    ));
    ["lane", "suite", "rust", "t3"].map(|key| kv[key].clone())
}

#[test]
fn ci_changes_defers_the_suite_on_a_todos_own_pull_request() {
    assert_eq!(
        pull_request_lane("my-todo/work", "fixture/project"),
        ["development", "false", "true", "false"]
    );
}

#[test]
fn ci_changes_runs_the_suite_on_an_integration_pull_request() {
    assert_eq!(
        pull_request_lane("chore/integrate-my-todo", "fixture/project"),
        ["integration", "true", "true", "true"]
    );
}

#[test]
fn ci_changes_runs_the_suite_on_a_forks_work_branch() {
    assert_eq!(
        pull_request_lane("my-todo/work", "other/fork"),
        ["integration", "true", "true", "true"]
    );
}

/// Whether the Rust check of a commit runs, for a merge of two branches that
/// each changed `src/a.rs` or `src/b.rs`; `edit` changes the staged merge.
fn merge_commit_runs_rust_check(staged: bool, edit: impl Fn(&common::Repo)) -> bool {
    let env = TestEnv::new();
    let repo = env.git_repo("merge");
    repo.write("src/a.rs", "fn a() {}\n")
        .write("src/b.rs", "fn b() {}\n");
    repo.commit("base");
    repo.git(["checkout", "--quiet", "-b", "side"]);
    repo.write("src/b.rs", "fn b2() {}\n");
    repo.commit("side");
    repo.git(["checkout", "--quiet", "main"]);
    repo.write("src/a.rs", "fn a2() {}\n");
    repo.commit("main");
    repo.git(["merge", "--quiet", "--no-ff", "--no-commit", "side"]);
    edit(&repo);
    repo.git(["add", "-A"]);
    let mut check = env.command(&common::tool_executable("python3"), repo.path());
    check.arg(repo_script("commit-check.py")).args([
        "--pattern",
        r"\.rs$",
        "--run",
        "git version",
        "--not-on-clean-merge",
        "--",
        "src/b.rs",
    ]);
    if staged {
        check.env("COMMIT_CHECKS_STAGED", "1");
    }
    let out = check.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    !out.stdout.is_empty()
}

#[test]
fn a_clean_merge_commit_leaves_out_the_rust_check() {
    assert!(!merge_commit_runs_rust_check(true, |repo| {
        repo.write("notes.md", "folded documentation\n");
    }));
}

#[test]
fn a_merge_commit_that_changes_rust_beyond_both_parents_runs_the_rust_check() {
    assert!(merge_commit_runs_rust_check(true, |repo| {
        repo.write("src/a.rs", "fn resolved() {}\n");
    }));
}

#[test]
fn a_check_of_every_file_during_a_clean_merge_runs_the_rust_check() {
    assert!(merge_commit_runs_rust_check(false, |_| {}));
}

#[test]
fn ci_changes_maps_install_script_to_bin_only_cli_without_binary() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify("scripts/install.sh\n", &[]));
    assert_eq!(
        (
            kv["shell"].as_str(),
            kv["rust"].as_str(),
            kv["binary"].as_str(),
            kv["rust_lib_mode"].as_str(),
            kv["rust_packages"].as_str()
        ),
        ("true", "true", "false", "none", "instrukt-cli")
    );
}

#[test]
fn ci_changes_runs_shell_and_ratchet_only_for_non_test_script() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify("scripts/enable-hooks.sh\n", &[]));
    assert_eq!(
        (
            kv["shell"].as_str(),
            kv["rust"].as_str(),
            kv["validate"].as_str(),
            kv["binary"].as_str()
        ),
        ("true", "false", "true", "false")
    );
}

#[test]
fn ci_changes_selects_slack_manifest_with_binary_and_without_contract_checks() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify(
        "crates/instrukt-connector-slack/src/app-manifest.yaml\n",
        &[],
    ));
    assert_eq!(
        (
            kv["binary"].as_str(),
            kv["graphify"].as_str(),
            kv["t3"].as_str(),
            kv["rust_packages"].as_str()
        ),
        (
            "true",
            "false",
            "false",
            "instrukt-cli instrukt-connector-slack"
        )
    );
}

/// Whether a change to `path`, a file of this repository, selects the pinned
/// T3 and Graphify contract checks. A file that moved fails the test, so the
/// selection cannot go on naming its old place.
fn pinned_contracts(path: &str) -> [bool; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(root.join(path).is_file(), "{path} is gone");
    let kv = parse_kv(&CiFixture::new().classify(&format!("{path}\n"), &[]));
    assert_eq!(kv["reason"], "classified");
    ["t3", "graphify"].map(|check| kv[check] == "true")
}

#[test]
fn ci_changes_checks_real_t3_when_its_adapter_changes() {
    assert_eq!(
        pinned_contracts("crates/instrukt-runtime-t3/t3.version"),
        [true, false]
    );
}

#[test]
fn ci_changes_checks_real_t3_when_the_stand_in_changes() {
    assert_eq!(
        pinned_contracts("crates/instrukt-cli/tests/common/t3_readiness/_retention.rs"),
        [true, false]
    );
}

#[test]
fn ci_changes_checks_real_t3_when_the_links_a_sync_makes_change() {
    assert_eq!(
        pinned_contracts("crates/instrukt-core/src/publication/_agents.rs"),
        [true, false]
    );
}

#[test]
fn ci_changes_checks_real_t3_when_retained_history_changes() {
    assert_eq!(
        pinned_contracts("crates/instrukt-runner/src/history/_selection.rs"),
        [true, false]
    );
}

#[test]
fn ci_changes_checks_real_graphify_when_its_adapter_changes() {
    assert_eq!(
        pinned_contracts("crates/instrukt-blueprint/graphify.version"),
        [false, true]
    );
}

#[test]
fn ci_changes_checks_both_real_programs_when_starting_programs_changes() {
    assert_eq!(
        pinned_contracts("crates/instrukt-core/src/process.rs"),
        [true, true]
    );
}

#[test]
fn ci_changes_leaves_other_program_code_to_the_ordinary_tests() {
    assert_eq!(
        pinned_contracts("crates/instrukt-runner/src/runner.rs"),
        [false, false]
    );
}

#[test]
fn ci_changes_treats_runner_test_sql_as_non_binary() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify(
        "crates/instrukt-runner/src/history/history-store-v1.sql\n",
        &[],
    ));
    assert_eq!(
        (kv["binary"].as_str(), kv["rust_packages"].as_str()),
        (
            "false",
            "instrukt-cli instrukt-company instrukt-runner instrukt-todos"
        )
    );
}

#[test]
fn ci_changes_treats_core_schema_sql_as_binary() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify("crates/instrukt-core/src/state_db/schema-v62.sql\n", &[]));
    assert_eq!(
        (kv["binary"].as_str(), kv["rust"].as_str()),
        ("true", "true")
    );
}

#[test]
fn ci_changes_expands_dev_only_test_support_dependents_without_binary() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify("crates/instrukt-test-support/src/lib.rs\n", &[]));
    assert_eq!(
        (kv["binary"].as_str(), kv["rust_packages"].as_str()),
        (
            "false",
            "instrukt-blueprint instrukt-cli instrukt-company instrukt-runner instrukt-test-support instrukt-todos"
        )
    );
}

#[test]
fn ci_changes_unions_mixed_docs_test_only_and_binary_inputs() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify(
        "docs/project/note.md\ncrates/instrukt-test-support/src/lib.rs\ncrates/instrukt-connector-slack/src/app-manifest.yaml\n",
        &[],
    ));
    assert_eq!(
        (
            kv["docs"].as_str(),
            kv["rust"].as_str(),
            kv["binary"].as_str(),
            kv["rust_packages"].as_str()
        ),
        (
            "true",
            "true",
            "true",
            "instrukt-blueprint instrukt-cli instrukt-company instrukt-connector-slack instrukt-runner instrukt-test-support instrukt-todos"
        )
    );
}

#[test]
fn ci_changes_counts_both_sides_of_cross_crate_move_in_pr_diff() {
    let f = CiFixture::new();
    f.edge
        .repo
        .write("crates/instrukt-connector-slack/src/old.rs", "fn a() {}\n");
    f.edge
        .repo
        .write("crates/instrukt-screening/src/keep.rs", "fn b() {}\n");
    let before = f.edge.repo.commit("add slack and screening files");
    f.edge.repo.git([
        "mv",
        "crates/instrukt-connector-slack/src/old.rs",
        "crates/instrukt-screening/src/new.rs",
    ]);
    let after = f.edge.repo.commit("move across crates");
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &[],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("BASE_SHA", &before),
            ("HEAD_SHA", &after),
        ],
        None,
    ));
    assert_eq!(
        (kv["binary"].as_str(), kv["rust_packages"].as_str()),
        (
            "true",
            "instrukt-cli instrukt-connector-slack instrukt-screening instrukt-todos"
        )
    );
}

#[test]
fn ci_changes_selects_owning_crate_for_tracked_deletion_in_pr_diff() {
    let f = CiFixture::new();
    f.edge
        .repo
        .write("crates/instrukt-screening/src/old.rs", "fn a() {}\n");
    let before = f.edge.repo.commit("add screening file");
    f.edge
        .repo
        .git(["rm", "--quiet", "crates/instrukt-screening/src/old.rs"]);
    let after = f.edge.repo.commit("delete screening file");
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &[],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("BASE_SHA", &before),
            ("HEAD_SHA", &after),
        ],
        None,
    ));
    assert_eq!(
        (kv["binary"].as_str(), kv["rust_packages"].as_str()),
        ("true", "instrukt-cli instrukt-screening instrukt-todos")
    );
}

#[test]
fn ci_changes_falls_back_to_every_check_on_metadata_failure() {
    let f = CiFixture::new();
    insta::assert_snapshot!(f.classify("crates/instrukt-cli/src/main.rs\n", &[("SYNTH_CARGO_FAIL", "1")]), @r"
    shell=true
    rust=true
    docs=true
    deps=true
    graphify=true
    t3=true
    python=true
    validate=true
    lane=integration
    suite=true
    embedded_docs=false
    binary=true
    rust_mode=workspace
    rust_lib_mode=workspace
    rust_packages=
    rust_lib_packages=
    precommit_skip=
    reused=false
    pr_proof_eligible=false
    reason=metadata-error
    status_note=skipped: no changed inputs reached (metadata-error)
    selection_complete=true
    ");
}

#[test]
fn ci_changes_falls_back_to_every_check_on_unknown_crate_directory() {
    let f = CiFixture::new();
    insta::assert_snapshot!(f.classify("crates/unknown-crate/src/lib.rs\n", &[]), @r"
    shell=true
    rust=true
    docs=true
    deps=true
    graphify=true
    t3=true
    python=true
    validate=true
    lane=integration
    suite=true
    embedded_docs=false
    binary=true
    rust_mode=workspace
    rust_lib_mode=workspace
    rust_packages=
    rust_lib_packages=
    precommit_skip=
    reused=false
    pr_proof_eligible=false
    reason=unknown-crate
    status_note=skipped: no changed inputs reached (unknown-crate)
    selection_complete=true
    ");
}

#[test]
fn ci_changes_falls_back_to_every_check_on_unknown_script_path() {
    let f = CiFixture::new();
    insta::assert_snapshot!(f.classify("scripts/unowned-new.sh\n", &[]), @r"
    shell=true
    rust=true
    docs=true
    deps=true
    graphify=true
    t3=true
    python=true
    validate=true
    lane=integration
    suite=true
    embedded_docs=false
    binary=true
    rust_mode=workspace
    rust_lib_mode=workspace
    rust_packages=
    rust_lib_packages=
    precommit_skip=
    reused=false
    pr_proof_eligible=false
    reason=unknown-path
    status_note=skipped: no changed inputs reached (unknown-path)
    selection_complete=true
    ");
}

#[test]
fn ci_pr_integration_branch_with_identical_merge_tree_is_proof_eligible() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/integrate-example");
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &[],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_HEAD_REF", "feat/integrate-example"),
            ("PR_BASE_REPO", "fixture/project"),
            ("PR_HEAD_REPO", "fixture/project"),
            ("PR_BASE_REF", "main"),
            ("BASE_SHA", &base),
            ("HEAD_SHA", &head),
        ],
        None,
    ));
    assert_eq!(
        (
            kv["pr_proof_eligible"].as_str(),
            kv["docs"].as_str(),
            kv["rust"].as_str()
        ),
        ("true", "true", "false")
    );
}

#[test]
fn ci_pr_ordinary_canonical_branch_without_prefix_is_proof_eligible() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("chore/docs-cleanup");
    let out = f.pr_eligible(
        "chore/docs-cleanup",
        "fixture/project",
        "main",
        &base,
        &head,
    );
    insta::assert_snapshot!(out, @r"
    eligible=true
    reason=canonical-equivalent
    ");
}

#[test]
fn ci_pr_pre_fold_work_branch_is_ineligible_for_push_reuse() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("my-todo/work");
    let out = f.pr_eligible("my-todo/work", "fixture/project", "main", &base, &head);
    insta::assert_snapshot!(out, @r"
    eligible=false
    reason=non-canonical-scope
    ");
}

#[test]
fn ci_pr_fork_head_repository_is_ineligible_for_push_reuse() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    let out = f.pr_eligible("feat/x", "other/fork", "main", &base, &head);
    insta::assert_snapshot!(out, @r"
    eligible=false
    reason=repository-mismatch
    ");
}

#[test]
fn ci_pr_non_main_base_ref_is_ineligible_for_push_reuse() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    let out = f.pr_eligible("feat/x", "fixture/project", "develop", &base, &head);
    insta::assert_snapshot!(out, @r"
    eligible=false
    reason=non-main-base
    ");
}

#[test]
fn ci_pr_unequal_merge_tree_is_ineligible_for_push_reuse() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.edge.repo.git(["checkout", "--quiet", "main"]);
    f.edge.repo.write("other.md", "diverged\n");
    f.edge.repo.commit("advance main");
    f.edge.repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "-m",
        "merge onto moved main",
        &head,
    ]);
    let out = f.pr_eligible("feat/x", "fixture/project", "main", &base, &head);
    insta::assert_snapshot!(out, @r"
    eligible=false
    reason=merge-tree-mismatch
    ");
}

#[test]
fn ci_push_reuses_verified_pr_run_and_satisfies_aggregate_from_produced_outputs() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/integrate-example");
    f.set_resp(
        "runs.resp",
        &format!(
            "HTTP/2 200\r\nX-RateLimit-Remaining: 500\r\n\r\n{}",
            serde_json::json!({ "total_count": 1, "workflow_runs": [pr_run_json(77, &head, "success")] })
        ),
    );
    f.set_resp(
        "jobs-77-1.resp",
        &serde_json::json!({ "total_count": 6, "jobs": pr_jobs_vec(77, 1, &base, &head, "success") }).to_string(),
    );

    let proof = parse_kv(&f.push_proof("refs/heads/main", &base, &head));
    assert_eq!(f.api_counts(), (1, 1));
    assert_eq!(
        (proof["reused"].as_str(), proof["reason"].as_str()),
        ("true", "verified-pr-run")
    );
    insta::assert_snapshot!(f.summary(), @r"
    ### CI Evidence Actions Budget (push_proof)
    - charged_requests: 2 (runs: 1, jobs: 1)
    - uncharged_requests: 0
    - allowance: ok
    - outcome: verified-pr-run
    ");

    let push_out = f.stdout_of(
        "ci-changes.sh",
        &[],
        &[
            ("GITHUB_EVENT_NAME", "push"),
            ("PUSH_REUSED", &proof["reused"]),
            ("PUSH_PROOF_REASON", &proof["reason"]),
        ],
        None,
    );
    insta::assert_snapshot!(push_out, @r"
    shell=false
    rust=false
    docs=false
    deps=false
    graphify=false
    t3=false
    python=false
    validate=false
    lane=integration
    suite=false
    embedded_docs=false
    binary=false
    rust_mode=none
    rust_lib_mode=none
    rust_packages=
    rust_lib_packages=
    precommit_skip=cargo-fmt,cargo-clippy-and-unit-tests,shellcheck,ruff-check,mypy,ratchet
    reused=true
    pr_proof_eligible=false
    reason=verified-pr-run
    status_note=reused: verified by pull request (verified-pr-run)
    selection_complete=true
    ");
    let push_kv = parse_kv(&push_out);
    let mode_line = f.stdout_of(
        "ci-changes.sh",
        &["--report-ubuntu-mode"],
        &[
            ("CHANGES_RESULT", "success"),
            ("CHANGES_VALIDATE", &push_kv["validate"]),
            ("CHANGES_RUST", &push_kv["rust"]),
            ("CHANGES_REUSED", &push_kv["reused"]),
            ("CHANGES_REASON", &push_kv["reason"]),
        ],
        None,
    );
    insta::assert_snapshot!(mode_line, @"mode: reused (verified-pr-run)");
    let verify = f.run_script(
        "ci-verify-jobs.sh",
        &[
            "success",
            &push_kv["validate"],
            &push_kv["suite"],
            &push_kv["embedded_docs"],
            "skipped",
            "",
            "",
            "skipped",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        &[],
        None,
    );
    assert!(verify.status.success());
}

#[test]
fn ci_push_non_main_ref_makes_zero_api_calls_and_records_budget_summary() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    let out = f.push_proof("refs/tags/v0.1.0", &base, &head);
    assert_eq!(f.api_counts(), (0, 0));
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=non-main-push
    ");
    insta::assert_snapshot!(f.summary(), @r"
    ### CI Evidence Actions Budget (push_proof)
    - charged_requests: 0 (runs: 0, jobs: 0)
    - uncharged_requests: 0
    - allowance: ok
    - outcome: non-main-push
    ");
}

#[test]
fn ci_push_denies_reuse_when_latest_pr_run_failed_without_searching_older_green_run() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp(
        "runs.resp",
        &serde_json::json!({
            "total_count": 2,
            "workflow_runs": [pr_run_json(90, &head, "failure"), pr_run_json(89, &head, "success")]
        })
        .to_string(),
    );
    let out = f.push_proof("refs/heads/main", &base, &head);
    assert_eq!(f.api_counts(), (1, 0));
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=latest-pr-run-not-green
    ");
}

#[test]
fn ci_push_denies_reuse_on_low_rate_limit_allowance_before_jobs_request() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp(
        "runs.resp",
        &format!(
            "HTTP/2 200\r\nX-RateLimit-Remaining: 2\r\n\r\n{}",
            serde_json::json!({ "total_count": 1, "workflow_runs": [pr_run_json(91, &head, "success")] })
        ),
    );
    let out = f.push_proof("refs/heads/main", &base, &head);
    assert_eq!(f.api_counts(), (1, 0));
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=low-allowance
    ");
    insta::assert_snapshot!(f.summary(), @r"
    ### CI Evidence Actions Budget (push_proof)
    - charged_requests: 1 (runs: 1, jobs: 0)
    - uncharged_requests: 0
    - allowance: low
    - outcome: low-allowance
    ");
}

#[test]
fn ci_push_denies_reuse_when_proof_step_was_skipped_and_runs_full_linux() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp("runs.resp", &serde_json::json!({ "total_count": 1, "workflow_runs": [pr_run_json(92, &head, "success")] }).to_string());
    f.set_resp("jobs-92-1.resp", &serde_json::json!({ "total_count": 6, "jobs": pr_jobs_vec(92, 1, &base, &head, "skipped") }).to_string());
    let proof = parse_kv(&f.push_proof("refs/heads/main", &base, &head));
    assert_eq!(f.api_counts(), (1, 1));
    assert_eq!(
        (proof["reused"].as_str(), proof["reason"].as_str()),
        ("false", "proof-step-not-green")
    );
    insta::assert_snapshot!(
        f.stdout_of("ci-changes.sh", &[], &[("GITHUB_EVENT_NAME", "push"), ("PUSH_REUSED", &proof["reused"]), ("PUSH_PROOF_REASON", &proof["reason"])], None),
        @r"
    shell=true
    rust=true
    docs=true
    deps=true
    graphify=true
    t3=true
    python=true
    validate=true
    lane=integration
    suite=true
    embedded_docs=false
    binary=true
    rust_mode=workspace
    rust_lib_mode=workspace
    rust_packages=
    rust_lib_packages=
    precommit_skip=
    reused=false
    pr_proof_eligible=false
    reason=proof-step-not-green
    status_note=skipped: no changed inputs reached (proof-step-not-green)
    selection_complete=true
    "
    );
}

#[test]
fn ci_push_denies_reuse_when_required_job_is_missing() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp("runs.resp", &serde_json::json!({ "total_count": 1, "workflow_runs": [pr_run_json(93, &head, "success")] }).to_string());
    let mut jobs = pr_jobs_vec(93, 1, &base, &head, "success");
    jobs.pop();
    f.set_resp(
        "jobs-93-1.resp",
        &serde_json::json!({ "total_count": 5, "jobs": jobs }).to_string(),
    );
    let out = f.push_proof("refs/heads/main", &base, &head);
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=missing-or-duplicate-required-job
    ");
}

#[test]
fn ci_push_denies_reuse_when_required_job_did_not_succeed() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp("runs.resp", &serde_json::json!({ "total_count": 1, "workflow_runs": [pr_run_json(94, &head, "success")] }).to_string());
    let mut jobs = pr_jobs_vec(94, 1, &base, &head, "success");
    jobs[1]["conclusion"] = serde_json::json!("failure");
    f.set_resp(
        "jobs-94-1.resp",
        &serde_json::json!({ "total_count": 6, "jobs": jobs }).to_string(),
    );
    let out = f.push_proof("refs/heads/main", &base, &head);
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=required-job-not-green
    ");
}

#[test]
fn ci_push_denies_reuse_when_changes_job_binding_mismatches_push_range() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp("runs.resp", &serde_json::json!({ "total_count": 1, "workflow_runs": [pr_run_json(95, &head, "success")] }).to_string());
    let wrong_base = "1".repeat(40);
    f.set_resp("jobs-95-1.resp", &serde_json::json!({ "total_count": 6, "jobs": pr_jobs_vec(95, 1, &wrong_base, &head, "success") }).to_string());
    let out = f.push_proof("refs/heads/main", &base, &head);
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=changes-binding-mismatch
    ");
}

#[test]
fn ci_push_denies_reuse_when_jobs_page_is_incomplete() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp("runs.resp", &serde_json::json!({ "total_count": 1, "workflow_runs": [pr_run_json(96, &head, "success")] }).to_string());
    f.set_resp("jobs-96-1.resp", &serde_json::json!({ "total_count": 7, "jobs": pr_jobs_vec(96, 1, &base, &head, "success") }).to_string());
    let out = f.push_proof("refs/heads/main", &base, &head);
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=incomplete-jobs-page
    ");
}

#[test]
fn ci_push_denies_reuse_when_job_attempt_mismatches_run_attempt() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp("runs.resp", &serde_json::json!({ "total_count": 1, "workflow_runs": [pr_run_json(97, &head, "success")] }).to_string());
    let mut jobs = pr_jobs_vec(97, 1, &base, &head, "success");
    jobs[0]["run_attempt"] = serde_json::json!(2);
    f.set_resp(
        "jobs-97-1.resp",
        &serde_json::json!({ "total_count": 6, "jobs": jobs }).to_string(),
    );
    let out = f.push_proof("refs/heads/main", &base, &head);
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=job-attempt-mismatch
    ");
}

#[test]
fn ci_push_denies_reuse_when_runs_page_is_incomplete() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp(
        "runs.resp",
        &serde_json::json!({
            "total_count": 2,
            "workflow_runs": [pr_run_json(98, &head, "success")]
        })
        .to_string(),
    );
    f.set_resp(
        "jobs-98-1.resp",
        &serde_json::json!({
            "total_count": 6,
            "jobs": pr_jobs_vec(98, 1, &base, &head, "success")
        })
        .to_string(),
    );
    let out = f.push_proof("refs/heads/main", &base, &head);
    assert_eq!(f.api_counts(), (1, 0));
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=incomplete-runs-page
    ");
}

#[test]
fn ci_push_denies_reuse_when_job_run_id_mismatches_chosen_run() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    f.set_resp(
        "runs.resp",
        &serde_json::json!({
            "total_count": 1,
            "workflow_runs": [pr_run_json(99, &head, "success")]
        })
        .to_string(),
    );
    let mut jobs = pr_jobs_vec(99, 1, &base, &head, "success");
    jobs[0]["run_id"] = serde_json::json!(999);
    f.set_resp(
        "jobs-99-1.resp",
        &serde_json::json!({ "total_count": 6, "jobs": jobs }).to_string(),
    );
    let out = f.push_proof("refs/heads/main", &base, &head);
    assert_eq!(f.api_counts(), (1, 1));
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=job-run-mismatch
    ");
}

#[test]
fn ci_push_denies_reuse_when_gh_api_fails_and_counts_failed_attempt() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    let out = f.push_proof("refs/heads/main", &base, &head);
    assert_eq!(f.api_counts(), (1, 0));
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=runs-api-error
    ");
}

#[test]
fn ci_packages_scopes_linux_invocations_to_selected_crates() {
    let f = CiFixture::new();
    let sel_env = [
        ("CI_RUST_MODE", "selected"),
        ("CI_RUST_PACKAGES", "instrukt-cli instrukt-connector-slack"),
        ("CI_RUST_LIB_MODE", "selected"),
        ("CI_RUST_LIB_PACKAGES", "instrukt-connector-slack"),
    ];
    f.stdout_of("ci-ubuntu-build.sh", &[], &sel_env, None);
    f.stdout_of(
        "ci-packages.sh",
        &["nextest-archive", "out.tar.zst"],
        &sel_env,
        None,
    );
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @r"
    clippy -p instrukt-cli -p instrukt-connector-slack --features instrukt-cli/t3-contract,instrukt-cli/graphify-contract --all-targets --locked -- -D warnings
    test -p instrukt-connector-slack --locked --doc
    nextest archive -p instrukt-cli -p instrukt-connector-slack --locked --archive-file out.tar.zst
    ");
}

#[test]
fn ci_build_runs_the_unit_tests_only_on_a_todos_own_pull_request() {
    let f = CiFixture::new();
    f.stdout_of(
        "ci-ubuntu-build.sh",
        &[],
        &[
            ("CI_LANE", "development"),
            ("CI_RUST_MODE", "selected"),
            ("CI_RUST_PACKAGES", "instrukt-cli instrukt-connector-slack"),
            ("CI_RUST_LIB_MODE", "selected"),
            ("CI_RUST_LIB_PACKAGES", "instrukt-connector-slack"),
        ],
        None,
    );
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @r"
    clippy -p instrukt-cli -p instrukt-connector-slack --features instrukt-cli/t3-contract,instrukt-cli/graphify-contract --all-targets --locked -- -D warnings
    test -p instrukt-connector-slack --locked --doc
    test -p instrukt-cli -p instrukt-connector-slack --locked --lib --bins
    ");
}

#[test]
fn ci_packages_refuses_embedded_document_tests_whose_file_is_gone() {
    let f = CiFixture::new();
    let out = f.run_script("ci-packages.sh", &["embedded-docs"], &[], None);
    assert!(!out.status.success());
    assert!(!f.cargo_calls.exists());
}

#[test]
fn ci_packages_skips_doctests_on_valid_bin_only_selection() {
    let f = CiFixture::new();
    let out = f.stdout_of(
        "ci-ubuntu-build.sh",
        &[],
        &[
            ("CI_RUST_MODE", "selected"),
            ("CI_RUST_PACKAGES", "instrukt-cli"),
            ("CI_RUST_LIB_MODE", "none"),
            ("CI_RUST_LIB_PACKAGES", ""),
        ],
        None,
    );
    insta::assert_snapshot!(out, @"no library targets in selected packages; skipping doctests");
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @"clippy -p instrukt-cli --features instrukt-cli/t3-contract,instrukt-cli/graphify-contract --all-targets --locked -- -D warnings");
}

#[test]
fn ci_packages_falls_back_to_workspace_on_invalid_package_selection() {
    let f = CiFixture::new();
    f.stdout_of(
        "ci-ubuntu-build.sh",
        &[],
        &[
            ("CI_RUST_MODE", "selected"),
            ("CI_RUST_PACKAGES", "nonexistent-pkg"),
            ("CI_RUST_LIB_MODE", "none"),
            ("CI_RUST_LIB_PACKAGES", ""),
        ],
        None,
    );
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @r"
    clippy --workspace --features instrukt-cli/t3-contract,instrukt-cli/graphify-contract --all-targets --locked -- -D warnings
    test --workspace --locked --doc
    ");
}

#[test]
fn ci_macos_runs_the_full_workspace_despite_selected_packages() {
    let f = CiFixture::new();
    f.stdout_of(
        "ci-macos.sh",
        &[],
        &[
            ("CI_RUST_MODE", "selected"),
            ("CI_RUST_PACKAGES", "instrukt-cli"),
        ],
        None,
    );
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @r"
    clippy --workspace --all-targets --locked -- -D warnings
    nextest run --workspace --locked --profile ci
    test --workspace --locked --doc
    ");
}

#[test]
fn ci_verify_jobs_rejects_absent_partition_record() {
    let f = CiFixture::new();
    assert!(
        !f.run_script(
            "ci-verify-jobs.sh",
            &[
                "success", "true", "true", "false", "success", "built", "", "success", "1/2", "",
            ],
            &[],
            None
        )
        .status
        .success()
    );
}

#[test]
fn ci_verify_jobs_rejects_failed_changes_job_with_stale_false_outputs() {
    let f = CiFixture::new();
    assert!(
        !f.run_script(
            "ci-verify-jobs.sh",
            &[
                "failure", "false", "false", "false", "skipped", "", "", "skipped", "1/1"
            ],
            &[],
            None
        )
        .status
        .success()
    );
}

#[test]
fn ci_verify_jobs_requires_the_embedded_document_tests_own_record() {
    let f = CiFixture::new();
    let verify = |record: &str| {
        f.run_script(
            "ci-verify-jobs.sh",
            &[
                "success", "true", "false", "true", "success", "built", record, "skipped", "",
            ],
            &[],
            None,
        )
        .status
        .success()
    };
    assert!(verify("passed"));
    assert!(!verify(""));
}

#[test]
fn retired_edge_selector_flags_fail_with_usage_error() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    assert_eq!(
        f.run_script("ci-changes.sh", &["--edge"], &[], None)
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        f.run_script("ci-changes.sh", &["--resolve-edge"], &[], None)
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        f.run_script("ci-evidence.sh", &["--edge-macos-base", &a, &a], &[], None)
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn ci_macos_with_edge_verified_sha_runs_full_workspace_and_rejects_head_mismatch() {
    let f = CiFixture::new();
    let head = f.edge.commit_main("README.md");
    f.stdout_of(
        "ci-macos.sh",
        &[],
        &[("CI_MACOS_EDGE_VERIFIED_SHA", &head)],
        None,
    );
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @r"
    clippy --workspace --all-targets --locked -- -D warnings
    nextest run --workspace --locked --profile ci
    test --workspace --locked --doc
    ");

    let wrong = "0".repeat(40);
    let mismatched = f.run_script(
        "ci-macos.sh",
        &[],
        &[("CI_MACOS_EDGE_VERIFIED_SHA", &wrong)],
        None,
    );
    assert!(!mismatched.status.success());
}

#[test]
fn ci_test_runners_inject_signing_hostile_global_git_config_and_clean_up() {
    let f = CiFixture::new();
    let bin = f.edge.env.path("bin");
    let probe_log = f.edge.env.path("probe-log");
    let probe_repo = f.edge.env.path("probe-repo");
    std::fs::create_dir_all(&probe_repo).unwrap();
    let archive = f.edge.env.path("nextest-archive.tar.zst");
    std::fs::write(&archive, "synthetic-archive").unwrap();
    let runner_temp = f.edge.env.path("runner-temp");
    std::fs::create_dir_all(&runner_temp).unwrap();

    let probe_body = concat!(
        "#!/bin/sh\nset -eu\n",
        "if [ \"${1:-}\" = metadata ]; then\n",
        "  cat \"$SYNTH_CARGO_METADATA\"\n",
        "  exit 0\n",
        "fi\n",
        "cfg=${GIT_CONFIG_GLOBAL:-}\n",
        "nosys=${GIT_CONFIG_NOSYSTEM:-}\n",
        "sys=${GIT_CONFIG_SYSTEM:-}\n",
        "if [ -n \"$cfg\" ] && [ -f \"$cfg\" ]; then\n",
        "  list=$(git config --global --list | tr '\\n' ',')\n",
        "  rm -rf \"$PROBE_REPO/.git\"\n",
        "  git -C \"$PROBE_REPO\" init -q --initial-branch=main\n",
        "  if git -C \"$PROBE_REPO\" -c user.name=Probe -c user.email=probe@example.invalid commit -q --allow-empty -m probe >/dev/null 2>&1; then\n",
        "    sign_commit=allowed\n",
        "  else\n",
        "    sign_commit=rejected\n",
        "  fi\n",
        "  if git -C \"$PROBE_REPO\" commit -q --allow-empty -m probe >/dev/null 2>&1; then\n",
        "    anon_commit=allowed\n",
        "  else\n",
        "    anon_commit=rejected\n",
        "  fi\n",
        "else\n",
        "  list=missing\n",
        "  sign_commit=skipped\n",
        "  anon_commit=skipped\n",
        "fi\n",
        "printf '%s|%s|%s|%s|%s|%s|%s|%s\\n' \"$1\" \"$HOME\" \"$nosys\" \"$sys\" \"$cfg\" \"$list\" \"$sign_commit\" \"$anon_commit\" >> \"$PROBE_LOG\"\n",
        "[ \"${PROBE_FAIL:-0}\" != 1 ] || exit 1\n",
    );
    script(&bin.join("cargo"), probe_body);
    script(&bin.join("cargo-nextest"), probe_body);

    let inherited_home = f.edge.env.injected("HOME").unwrap().to_owned();
    let original_global = f.edge.env.injected("GIT_CONFIG_GLOBAL").unwrap().to_owned();
    let base_env = [
        ("PROBE_LOG", probe_log.to_str().unwrap()),
        ("PROBE_REPO", probe_repo.to_str().unwrap()),
        ("RUNNER_TEMP", runner_temp.to_str().unwrap()),
        ("GIT_CONFIG_SYSTEM", "/etc/gitconfig"),
    ];

    // 1. Linux shard runner (pass + failure cleanup).
    let shard_out = f.stdout_of(
        "ci-ubuntu-shard.sh",
        &["0", "2", archive.to_str().unwrap()],
        &base_env,
        None,
    );
    assert_eq!(shard_out.trim(), "shard_1=1/2");
    let shard_fail = f.run_script(
        "ci-ubuntu-shard.sh",
        &["0", "2", archive.to_str().unwrap()],
        &[
            ("PROBE_LOG", probe_log.to_str().unwrap()),
            ("PROBE_REPO", probe_repo.to_str().unwrap()),
            ("RUNNER_TEMP", runner_temp.to_str().unwrap()),
            ("GIT_CONFIG_SYSTEM", "/etc/gitconfig"),
            ("PROBE_FAIL", "1"),
        ],
        None,
    );
    assert!(!shard_fail.status.success());

    // 2. Linux package adapter: clippy/archive keep caller config; doctest/nextest-run get hostile config.
    f.stdout_of("ci-packages.sh", &["clippy"], &base_env, None);
    f.stdout_of(
        "ci-packages.sh",
        &["nextest-archive", "out.tar.zst"],
        &base_env,
        None,
    );
    f.stdout_of("ci-packages.sh", &["doctest"], &base_env, None);
    f.stdout_of("ci-packages.sh", &["nextest-run"], &base_env, None);

    // 3. macOS runner (normal + failing filtered run).
    f.stdout_of("ci-macos.sh", &[], &base_env, None);
    let macos_fail = f.run_script(
        "ci-macos.sh",
        &[],
        &[
            ("CI_MACOS_TEST_FILTER", "test(foo)"),
            ("PROBE_LOG", probe_log.to_str().unwrap()),
            ("PROBE_REPO", probe_repo.to_str().unwrap()),
            ("RUNNER_TEMP", runner_temp.to_str().unwrap()),
            ("GIT_CONFIG_SYSTEM", "/etc/gitconfig"),
            ("PROBE_FAIL", "1"),
        ],
        None,
    );
    assert!(!macos_fail.status.success());

    let log = std::fs::read_to_string(&probe_log).unwrap();
    let rows: Vec<Vec<&str>> = log
        .lines()
        .map(|line| line.split('|').collect::<Vec<_>>())
        .collect();
    assert_eq!(rows.len(), 10, "unexpected probe rows:\n{log}");

    let expected_hostile = "commit.gpgsign=true,tag.gpgsign=true,gpg.program=/nonexistent/gpg,";
    for (idx, expect_hostile) in [
        (0, true),  // ci-ubuntu-shard pass
        (1, true),  // ci-ubuntu-shard fail
        (2, false), // ci-packages clippy
        (3, false), // ci-packages nextest-archive
        (4, true),  // ci-packages doctest
        (5, true),  // ci-packages nextest-run
        (6, false), // ci-macos clippy
        (7, true),  // ci-macos nextest
        (8, true),  // ci-macos doctest
        (9, true),  // ci-macos filtered fail
    ] {
        let row = &rows[idx];
        assert_eq!(row[1], inherited_home, "row {idx} altered HOME: {row:?}");
        if expect_hostile {
            assert_eq!(row[2], "1", "row {idx} missing GIT_CONFIG_NOSYSTEM=1");
            assert_eq!(row[3], "", "row {idx} leaked GIT_CONFIG_SYSTEM");
            assert_ne!(
                row[4], original_global,
                "row {idx} kept caller GIT_CONFIG_GLOBAL"
            );
            assert!(
                row[4].starts_with(runner_temp.to_str().unwrap()),
                "row {idx} config not in RUNNER_TEMP: {}",
                row[4]
            );
            assert!(
                !Path::new(row[4]).exists(),
                "row {idx} leaked temp hostile git config file: {}",
                row[4]
            );
            assert_eq!(row[5], expected_hostile, "row {idx} unexpected git config");
            assert_eq!(row[6], "rejected", "row {idx} allowed unsigned commit");
            assert_eq!(row[7], "rejected", "row {idx} allowed anonymous commit");
        } else {
            assert_eq!(
                row[4], original_global,
                "row {idx} overrode build git config"
            );
        }
    }
}

fn compile_version_executable(dir: &Path, name: &str, reported_version: &str) -> PathBuf {
    let src = dir.join(format!("{name}.c"));
    let out = dir.join(name);
    std::fs::write(
        &src,
        format!(
            "#include <stdio.h>\nint main(void) {{ puts(\"instrukt {reported_version}\"); return 0; }}\n"
        ),
    )
    .unwrap();
    let cc = common::tool_executable("cc");
    let status = std::process::Command::new(&cc)
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "cc failed compiling test candidate {name}"
    );
    std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755)).unwrap();
    out
}

fn install_signing_tool_doubles(
    tool_dir: &Path,
    state_file: &Path,
    default_keychain: &Path,
    fail_codesign_marker: &Path,
) -> instrukt_runner::self_update::SigningTools {
    std::fs::create_dir_all(tool_dir).unwrap();
    let python = common::tool_executable("python3");
    let security = tool_dir.join("security");
    let codesign = tool_dir.join("codesign");
    let openssl = tool_dir.join("openssl");

    let security_py = r#"#!__PY__
import hashlib, json, os, shlex, sys
from pathlib import Path
STATE = Path(__STATE__)
DEFAULT_KC = __DEFAULT_KC__

def load():
    if STATE.exists():
        return json.loads(STATE.read_text())
    return {"search_list": [DEFAULT_KC], "default": DEFAULT_KC, "keychains": {}, "unlocked": [], "events": []}

def save(data):
    STATE.write_text(json.dumps(data))

def run_cmd(args, from_stdin=False):
    data = load()
    if not args:
        return 1
    cmd = args[0]
    data["events"].append([cmd, from_stdin])
    if cmd == "list-keychains":
        if "-s" in args:
            idx = args.index("-s")
            data["search_list"] = args[idx+1:]
            save(data)
            return 0
        for entry in data["search_list"]:
            print(f'    "{entry}"')
        return 0
    if cmd == "default-keychain":
        print(f'    "{data["default"]}"')
        return 0
    if cmd == "create-keychain":
        assert from_stdin, "create-keychain password must come from stdin"
        pw = args[args.index("-p") + 1]
        kc = args[-1]
        Path(kc).write_text("keychain")
        data["keychains"][kc] = {"password": pw, "certs": [], "partitioned": False, "idle": None}
        save(data)
        return 0
    if cmd == "unlock-keychain":
        assert from_stdin, "unlock-keychain password must come from stdin"
        pw = args[args.index("-p") + 1]
        kc = args[-1]
        entry = data["keychains"].get(kc)
        if not entry or entry["password"] != pw:
            return 36
        if kc not in data["unlocked"]:
            data["unlocked"].append(kc)
        save(data)
        return 0
    if cmd == "lock-keychain":
        kc = args[-1]
        data["unlocked"] = [k for k in data["unlocked"] if k != kc]
        save(data)
        return 0
    if cmd == "set-keychain-settings":
        kc = args[-1]
        if kc not in data["keychains"]:
            return 1
        data["keychains"][kc]["idle"] = args[args.index("-lut") + 1]
        save(data)
        return 0
    if cmd == "import":
        assert from_stdin, "import passphrase must come from stdin"
        p12 = Path(args[1])
        kc = args[args.index("-k") + 1]
        pw = args[args.index("-P") + 1]
        meta = json.loads(p12.read_text())
        if meta["passphrase"] != pw:
            return 1
        data["keychains"][kc]["certs"].append({"name": meta["name"], "fp": meta["fp"]})
        save(data)
        return 0
    if cmd == "set-key-partition-list":
        assert from_stdin, "set-key-partition-list password must come from stdin"
        kc = args[-1]
        pw = args[args.index("-k") + 1]
        if data["keychains"][kc]["password"] != pw:
            return 1
        data["keychains"][kc]["partitioned"] = True
        save(data)
        return 0
    if cmd == "find-certificate":
        name = args[args.index("-c") + 1]
        pem = "-p" in args
        target_kcs = [args[-1]] if not args[-1].startswith("-") and args[-1] != name else data["search_list"]
        found = []
        for kc in target_kcs:
            for cert in data["keychains"].get(kc, {}).get("certs", []):
                if name.lower() in cert["name"].lower():
                    found.append((kc, cert))
        if pem:
            if not found:
                return 44
            print("-----BEGIN CERTIFICATE-----\nVALID\n-----END CERTIFICATE-----")
            return 0
        for kc, cert in found:
            print(f'SHA-256 hash: {"A" * 64}')
            print(f'SHA-1 hash: {cert["fp"]}')
            print(f'keychain: "{kc}"')
            print('attributes:')
            print(f'    "labl"<blob>="{cert["name"]}"')
        return 0
    if cmd == "find-identity":
        kc = args[-1]
        certs = data["keychains"].get(kc, {}).get("certs", [])
        print("Policy: Code Signing\n  Matching identities")
        for i, cert in enumerate(certs, 1):
            print(f'  {i}) {cert["fp"]} "{cert["name"]}" (CSSMERR_TP_NOT_TRUSTED)')
        print(f'     {len(certs)} identities found')
        return 0
    if cmd == "dump-keychain":
        kc = args[-1]
        entry = data["keychains"].get(kc, {})
        for cert in entry.get("certs", []):
            print(f'keychain: "{kc}"')
            print('version: 256')
            print('class: 0x00000010 ')
            print('attributes:')
            print(f'    0x00000001 <blob>="{cert["name"]}"')
            if entry.get("partitioned"):
                print('access: 1 entries')
                print('    entry 0:')
                print('        authorizations (2): decrypt sign')
                print("        don't-require-password")
                print('        applications (1):')
                print(f'            0: __CODESIGN__ (OK)')
        return 0
    return 1

if len(sys.argv) == 2 and sys.argv[1] == "-i":
    lines = [l for l in sys.stdin.read().splitlines() if l.strip()]
    assert len(lines) == 1, f"expected single security -i command, got {len(lines)}"
    sys.exit(run_cmd(shlex.split(lines[0]), from_stdin=True))
sys.exit(run_cmd(sys.argv[1:], from_stdin=False))
"#
    .replace("__PY__", &python.display().to_string())
    .replace("__STATE__", &format!("{:?}", state_file.to_str().unwrap()))
    .replace(
        "__DEFAULT_KC__",
        &format!("{:?}", default_keychain.to_str().unwrap()),
    )
    .replace("__CODESIGN__", &codesign.display().to_string());
    script(&security, &security_py);

    let openssl_py = r#"#!__PY__
import hashlib, json, sys
from pathlib import Path
args = sys.argv[1:]
if args[0] == "req":
    keyout = Path(args[args.index("-keyout") + 1])
    out = Path(args[args.index("-out") + 1])
    subj = args[args.index("-subj") + 1]
    keyout.write_text("PRIVATE-KEY")
    out.write_text(subj)
    sys.exit(0)
if args[0] == "pkcs12" and "-export" in args:
    name = args[args.index("-name") + 1]
    out = Path(args[args.index("-out") + 1])
    pass_file = Path(args[args.index("-passout") + 1].removeprefix("file:"))
    pw = pass_file.read_text().strip()
    fp = hashlib.sha1((name + pw).encode()).hexdigest().upper()
    out.write_text(json.dumps({"name": name, "fp": fp, "passphrase": pw}))
    sys.exit(0)
if args[0] == "pkcs12" and "-in" in args:
    p12 = json.loads(Path(args[args.index("-in") + 1]).read_text())
    pass_file = Path(args[args.index("-passin") + 1].removeprefix("file:"))
    sys.exit(0 if p12["passphrase"] == pass_file.read_text().strip() else 1)
if args[0] == "x509" and "-checkend" in args:
    sys.exit(0 if "VALID" in sys.stdin.read() else 1)
sys.exit(1)
"#
    .replace("__PY__", &python.display().to_string());
    script(&openssl, &openssl_py);

    let codesign_py = r#"#!__PY__
import hashlib, json, sys
from pathlib import Path
STATE = Path(__STATE__)
FAIL_MARKER = Path(__FAIL__)

def sig_key(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()

def load():
    return json.loads(STATE.read_text()) if STATE.exists() else {"sigs": {}, "keychains": {}, "unlocked": [], "search_list": []}

def save(data):
    STATE.write_text(json.dumps(data))

args = sys.argv[1:]
if "--sign" in args:
    if FAIL_MARKER.exists():
        sys.stderr.write("simulated codesign failure\n")
        sys.exit(1)
    kc = args[args.index("--keychain") + 1]
    ident = args[args.index("--identifier") + 1]
    fp = args[args.index("--sign") + 1]
    target = args[-1]
    data = load()
    assert kc in data.get("unlocked", []), "keychain must be unlocked during signing"
    assert kc in data.get("search_list", []), "keychain must be registered in user search list"
    certs = data["keychains"][kc]["certs"]
    match = [c for c in certs if c["fp"] == fp]
    assert len(match) == 1, "fingerprint must select one certificate"
    sigs = data.setdefault("sigs", {})
    digest = sig_key(target)
    sigs[digest] = {"fp": fp, "identifier": ident, "authority": match[0]["name"], "cdhash": digest[:40].upper()}
    save(data)
    sys.exit(0)
if "--verify" in args:
    target = args[-1]
    data = load()
    sys.exit(0 if sig_key(target) in data.get("sigs", {}) else 1)
if "-dvvv" in args:
    target = args[-1]
    sig = load().get("sigs", {}).get(sig_key(target))
    if not sig:
        sys.stderr.write("Signature=adhoc\nIdentifier=adhoc-bin\n")
        sys.exit(0)
    sys.stderr.write(f'Executable={target}\nIdentifier={sig["identifier"]}\nCDHash={sig["cdhash"]}\nAuthority={sig["authority"]}\n')
    sys.exit(0)
if "-r-" in args:
    target = args[-1]
    sig = load().get("sigs", {}).get(sig_key(target))
    if not sig:
        sys.exit(1)
    sys.stdout.write(f'designated => identifier "{sig["identifier"]}" and certificate leaf = H"{sig["fp"].lower()}"\n')
    sys.exit(0)
sys.exit(1)
"#
    .replace("__PY__", &python.display().to_string())
    .replace("__STATE__", &format!("{:?}", state_file.to_str().unwrap()))
    .replace(
        "__FAIL__",
        &format!("{:?}", fail_codesign_marker.to_str().unwrap()),
    );
    script(&codesign, &codesign_py);

    instrukt_runner::self_update::SigningTools {
        security,
        codesign,
        openssl,
    }
}

// spec: project/instrukt/spec/feature/distribution/release-installer UC-RI7
#[test]
fn macos_install_and_update_preserve_stable_code_identity_and_fail_closed() {
    use instrukt_core::home::Home;
    use instrukt_runner::self_update::{
        SIGNING_AUTHORITY_NAME, SIGNING_IDENTIFIER, SigningStageConfig, SigningStorePaths,
        StageInstallRequest, TargetSnapshot, stage_sign_verify_and_replace,
    };

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = Home::at_user_home(root.join("user-home"));
    let signing_paths = SigningStorePaths::from_home(&home);
    let default_kc = root.join("login.keychain-db");
    let state_file = root.join("signing-state.json");
    let fail_marker = root.join("fail-codesign");
    let tools =
        install_signing_tool_doubles(&root.join("tools"), &state_file, &default_kc, &fail_marker);

    let bin_dir = root.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let dest = bin_dir.join("instrukt");

    // First install: creates machine-local signing authority once and signs with ai.instrukt.cli.
    let cand1 = compile_version_executable(&root, "cand1", "0.1.0+edge.111111111111");
    let first = stage_sign_verify_and_replace(&StageInstallRequest {
        staged_binary: &cand1,
        target_path: &dest,
        expected_release: "0.1.0+edge.111111111111",
        expected_snapshot: Some(&TargetSnapshot::Absent),
        signing: Some(SigningStageConfig {
            paths: &signing_paths,
            tools: &tools,
            limit: None,
        }),
    })
    .unwrap()
    .expect("signing outcome expected");

    assert!(first.authority_created);
    assert_eq!(first.identifier, SIGNING_IDENTIFIER);
    assert_eq!(first.authority, SIGNING_AUTHORITY_NAME);
    assert!(first.summary_line().contains(&first.fingerprint));
    assert!(first.summary_line().contains("[created]"));
    assert_eq!(
        std::fs::metadata(&signing_paths.unlock_secret)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(signing_paths.backup_p12.is_file());
    assert!(signing_paths.backup_passphrase.is_file());

    // Keychain must be relocked after signing and appended to search list without changing default.
    let state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_file).unwrap()).unwrap();
    assert_eq!(state["unlocked"].as_array().unwrap().len(), 0);
    assert_eq!(
        state["search_list"].as_array().unwrap(),
        &vec![
            serde_json::Value::String(default_kc.display().to_string()),
            serde_json::Value::String(signing_paths.keychain.display().to_string()),
        ]
    );
    assert_eq!(
        state["default"].as_str().unwrap(),
        default_kc.to_str().unwrap()
    );

    // Second install of a different verified build reuses the exact same authority fingerprint.
    let snap1 = TargetSnapshot::capture(&dest).unwrap();
    let cand2 = compile_version_executable(&root, "cand2", "0.1.0+edge.222222222222");
    let second = stage_sign_verify_and_replace(&StageInstallRequest {
        staged_binary: &cand2,
        target_path: &dest,
        expected_release: "0.1.0+edge.222222222222",
        expected_snapshot: Some(&snap1),
        signing: Some(SigningStageConfig {
            paths: &signing_paths,
            tools: &tools,
            limit: None,
        }),
    })
    .unwrap()
    .expect("signing outcome expected");

    assert!(!second.authority_created);
    assert_eq!(second.fingerprint, first.fingerprint);
    assert_eq!(second.identifier, SIGNING_IDENTIFIER);
    assert!(second.summary_line().contains("[reused]"));
    let out2 = std::process::Command::new(&dest)
        .arg("--version")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out2.stdout).trim(),
        "instrukt 0.1.0+edge.222222222222"
    );

    // Third attempt fails during signing: previously installed binary #2 stays intact.
    std::fs::write(&fail_marker, b"fail").unwrap();
    let snap2 = TargetSnapshot::capture(&dest).unwrap();
    let cand3 = compile_version_executable(&root, "cand3", "0.1.0+edge.333333333333");
    let err = stage_sign_verify_and_replace(&StageInstallRequest {
        staged_binary: &cand3,
        target_path: &dest,
        expected_release: "0.1.0+edge.333333333333",
        expected_snapshot: Some(&snap2),
        signing: Some(SigningStageConfig {
            paths: &signing_paths,
            tools: &tools,
            limit: None,
        }),
    })
    .unwrap_err();
    assert!(err.contains("macOS binary signing failed"), "got: {err}");
    assert_eq!(TargetSnapshot::capture(&dest).unwrap(), snap2);
    let still_v2 = std::process::Command::new(&dest)
        .arg("--version")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&still_v2.stdout).trim(),
        "instrukt 0.1.0+edge.222222222222"
    );
}

#[test]
fn install_self_refuses_development_builds() {
    let env = TestEnv::new();
    let dest = env.path("out/instrukt");
    let out = env
        .run(
            env.home(),
            ["install-self", "--destination", dest.to_str().unwrap()],
        )
        .failure();
    let stderr = String::from_utf8_lossy(&out.get_output().stderr);
    assert!(
        stderr.contains("release-authority") || stderr.contains("development"),
        "unexpected stderr: {stderr}"
    );
    assert!(!dest.exists());
}

#[test]
fn install_sh_on_macos_delegates_to_install_self_and_preserves_previous_on_failure() {
    use sha2::{Digest as _, Sha256};

    let release = Release::new();
    // Override uname so install.sh takes the Darwin/arm64 path.
    script(
        &release.bin.join("uname"),
        "#!/bin/sh\ncase $1 in -s) echo Darwin;; -m) echo arm64;; esac\n",
    );

    let publish_darwin_stub = |tag: &str, reported: &str, fail_install_self: bool| {
        std::fs::create_dir_all(release.env.path(&format!("assets/{tag}"))).unwrap();
        let name = format!("instrukt-{tag}-aarch64-apple-darwin");
        let folder = release.env.path(&format!("payload/{name}"));
        std::fs::create_dir_all(&folder).unwrap();
        let install_body = if fail_install_self {
            "echo 'simulated signing failure' >&2; exit 1"
        } else {
            "cp \"$0\" \"$3\" && chmod 755 \"$3\" && echo 'Signed with authority `InstruktAI Local Code Signing` (AA) [created]; identifier `ai.instrukt.cli`.'"
        };
        let stub = format!(
            "#!/bin/sh\n\
             if [ \"${{1:-}}\" = \"--version\" ]; then echo 'instrukt {reported}'; exit 0; fi\n\
             if [ \"${{1:-}}\" = \"install-self\" ] && [ \"${{2:-}}\" = \"--destination\" ]; then\n\
               {install_body}\n\
               exit 0\n\
             fi\n\
             exit 1\n"
        );
        script(&folder.join("instrukt"), &stub);
        std::fs::write(folder.join("README.md"), "release\n").unwrap();
        let archive = release.env.path(&format!("assets/{tag}/{name}.tar.gz"));
        assert!(
            std::process::Command::new("tar")
                .args(["-czf"])
                .arg(&archive)
                .arg("-C")
                .arg(folder.parent().unwrap())
                .arg(&name)
                .status()
                .unwrap()
                .success()
        );
        let digest = hex::encode(Sha256::digest(std::fs::read(&archive).unwrap()));
        std::fs::write(
            release.env.path(&format!("assets/{tag}/SHA256SUMS")),
            format!("{digest}  {name}.tar.gz\n"),
        )
        .unwrap();
    };

    // 1. Fresh install on macOS delegates to `install-self --destination <abs>/instrukt`.
    publish_darwin_stub("v0.1.0", "0.1.0", false);
    let ok = release.install(&["--version", "0.1.0"]);
    assert!(
        ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let stdout = String::from_utf8_lossy(&ok.stdout);
    assert!(stdout.contains("Signed with authority"), "stdout: {stdout}");
    assert_eq!(release.installed_version().trim(), "instrukt 0.1.0");

    // 2. Failed install-self on macOS preserves the previously installed binary.
    publish_darwin_stub("v0.1.1", "0.1.1", true);
    let failed = release.install(&["--version", "0.1.1"]);
    assert!(!failed.status.success());
    assert_eq!(release.installed_version().trim(), "instrukt 0.1.0");
}

// spec: project/instrukt/spec/feature/distribution/release-installer UC-RI8
#[test]
fn stable_install_falls_back_to_newest_release_with_host_target_and_refuses_pinned_or_absent() {
    use sha2::{Digest as _, Sha256};

    let release = Release::new();
    script(
        &release.bin.join("uname"),
        "#!/bin/sh\ncase $1 in -s) echo Darwin;; -m) echo arm64;; esac\n",
    );

    let api_page = release.env.path("api-releases.json");
    let root = release.env.path("").display().to_string();
    script(
        &release.bin.join("curl"),
        &format!(
            concat!(
                "#!/bin/sh\n",
                "for a in \"$@\"; do url=$a; done\n",
                "case $url in\n",
                "  *releases/latest) echo https://github.com/InstruktAI/instrukt/releases/tag/v0.2.0; exit 0 ;;\n",
                "  *api.github.com/repos/InstruktAI/instrukt/releases*) cat '{api}'; exit 0 ;;\n",
                "esac\n",
                "file=${{url#*/releases/download/}}\n",
                "if [ ! -f '{root}/assets/'\"$file\" ]; then exit 22; fi\n",
                "mkdir -p '{root}/served/'\"${{file%/*}}\"\n",
                ": > '{root}/served/'\"$file\"\n",
                "cat '{root}/assets/'\"$file\"\n",
            ),
            api = api_page.display(),
            root = root,
        ),
    );

    // Seed v0.2.0 with Linux-only SHA256SUMS (no macOS build yet).
    std::fs::create_dir_all(release.env.path("assets/v0.2.0")).unwrap();
    std::fs::write(
        release.env.path("assets/v0.2.0/SHA256SUMS"),
        format!(
            "{}  instrukt-v0.2.0-x86_64-unknown-linux-gnu.tar.gz\n",
            "a".repeat(64)
        ),
    )
    .unwrap();

    // Seed v0.1.1 with uploaded macOS asset but SHA256SUMS missing the macOS line (interrupted join).
    std::fs::create_dir_all(release.env.path("assets/v0.1.1")).unwrap();
    std::fs::write(
        release.env.path("assets/v0.1.1/SHA256SUMS"),
        format!(
            "{}  instrukt-v0.1.1-x86_64-unknown-linux-gnu.tar.gz\n",
            "b".repeat(64)
        ),
    )
    .unwrap();

    // Seed v0.1.0 with a complete verified macOS archive and SHA256SUMS.
    std::fs::create_dir_all(release.env.path("assets/v0.1.0")).unwrap();
    let darwin_name = "instrukt-v0.1.0-aarch64-apple-darwin";
    let darwin_folder = release.env.path(&format!("payload/{darwin_name}"));
    std::fs::create_dir_all(&darwin_folder).unwrap();
    script(
        &darwin_folder.join("instrukt"),
        "#!/bin/sh\n\
         if [ \"${1:-}\" = \"--version\" ]; then echo 'instrukt 0.1.0'; exit 0; fi\n\
         if [ \"${1:-}\" = \"install-self\" ] && [ \"${2:-}\" = \"--destination\" ]; then\n\
           cp \"$0\" \"$3\" && chmod 755 \"$3\"\n\
           exit 0\n\
         fi\n\
         exit 1\n",
    );
    std::fs::write(darwin_folder.join("README.md"), "release\n").unwrap();
    let darwin_archive = release
        .env
        .path(&format!("assets/v0.1.0/{darwin_name}.tar.gz"));
    assert!(
        std::process::Command::new("tar")
            .args(["-czf"])
            .arg(&darwin_archive)
            .arg("-C")
            .arg(darwin_folder.parent().unwrap())
            .arg(darwin_name)
            .status()
            .unwrap()
            .success()
    );
    let darwin_digest = hex::encode(Sha256::digest(std::fs::read(&darwin_archive).unwrap()));
    std::fs::write(
        release.env.path("assets/v0.1.0/SHA256SUMS"),
        format!(
            "{darwin_digest}  {darwin_name}.tar.gz\n{}  instrukt-v0.1.0-x86_64-unknown-linux-gnu.tar.gz\n",
            "c".repeat(64)
        ),
    )
    .unwrap();

    // API returns:
    // - v0.2.0 (Linux-only, plus body containing spoofed tag_name/assets JSON text)
    // - v0.1.2 (macOS asset still in "starter" state)
    // - v0.1.1 (macOS asset uploaded, but SHA256SUMS lacks macOS line)
    // - v0.1.0 (complete macOS build, with "assets" placed BEFORE "tag_name" to prove key-order safety)
    std::fs::write(
        &api_page,
        serde_json::json!([
            {
                "tag_name": "v0.2.0",
                "draft": false,
                "prerelease": false,
                "body": "Notes mentioning \"tag_name\": \"v9.9.9\", \"assets\": [{\"name\": \"SHA256SUMS\", \"state\": \"uploaded\"}, {\"name\": \"instrukt-v9.9.9-aarch64-apple-darwin.tar.gz\", \"state\": \"uploaded\"}]",
                "assets": [
                    {"name": "SHA256SUMS", "state": "uploaded"},
                    {"name": "instrukt-v0.2.0-x86_64-unknown-linux-gnu.tar.gz", "state": "uploaded"}
                ]
            },
            {
                "tag_name": "v0.1.2",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {"name": "SHA256SUMS", "state": "uploaded"},
                    {"name": "instrukt-v0.1.2-aarch64-apple-darwin.tar.gz", "state": "starter"}
                ]
            },
            {
                "tag_name": "v0.1.1",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {"name": "SHA256SUMS", "state": "uploaded"},
                    {"name": "instrukt-v0.1.1-aarch64-apple-darwin.tar.gz", "state": "uploaded"}
                ]
            },
            {
                "assets": [
                    {"state": "uploaded", "name": "SHA256SUMS", "uploader": {"name": "bot"}},
                    {"state": "uploaded", "name": "instrukt-v0.1.0-aarch64-apple-darwin.tar.gz"}
                ],
                "draft": false,
                "prerelease": false,
                "tag_name": "v0.1.0"
            }
        ])
        .to_string(),
    )
    .unwrap();

    // 1. Unpinned stable install falls back cleanly to v0.1.0 and prints its @v0.1.0 skill command.
    let ok = release.install(&[]);
    assert!(
        ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let stdout = String::from_utf8_lossy(&ok.stdout);
    assert!(
        stdout.contains("npx skills add InstruktAI/instrukt@v0.1.0 --skill instrukt -g -y"),
        "expected @v0.1.0 skill command, got:\n{stdout}"
    );
    assert_eq!(release.installed_version().trim(), "instrukt 0.1.0");
    let installed_bytes = std::fs::read(release.installed()).unwrap();

    // 2. Pinned --version v0.2.0 refuses cleanly without falling back and preserves 0.1.0.
    let pinned_fail = release.install(&["--version", "v0.2.0"]);
    assert!(!pinned_fail.status.success());
    let pinned_err = String::from_utf8_lossy(&pinned_fail.stderr);
    assert!(
        pinned_err.contains("does not have a verified build for aarch64-apple-darwin"),
        "unexpected stderr: {pinned_err}"
    );
    assert_eq!(std::fs::read(release.installed()).unwrap(), installed_bytes);

    // 3. When no published stable release carries macOS at all, unpinned install refuses cleanly and preserves existing binary.
    std::fs::write(
        &api_page,
        serde_json::json!([
            {
                "tag_name": "v0.2.0",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {"name": "SHA256SUMS", "state": "uploaded"},
                    {"name": "instrukt-v0.2.0-x86_64-unknown-linux-gnu.tar.gz", "state": "uploaded"}
                ]
            }
        ])
        .to_string(),
    )
    .unwrap();
    let none_fail = release.install(&[]);
    assert!(!none_fail.status.success());
    let none_err = String::from_utf8_lossy(&none_fail.stderr);
    assert!(
        none_err
            .contains("no published stable release has a verified build for aarch64-apple-darwin"),
        "unexpected stderr: {none_err}"
    );
    assert_eq!(std::fs::read(release.installed()).unwrap(), installed_bytes);

    // 4. Malformed API JSON is refused fail-closed without disturbing the existing install.
    std::fs::write(
        &api_page,
        r#"[{"tag_name": "v7.7.7" stray "assets": [{"name": "SHA256SUMS"} {"name": "instrukt-v7.7.7-aarch64-apple-darwin.tar.gz"}]}] trailing"#,
    )
    .unwrap();
    let malformed = release.install(&[]);
    assert!(!malformed.status.success());
    let malformed_err = String::from_utf8_lossy(&malformed.stderr);
    assert!(
        malformed_err.contains("cannot parse stable releases for aarch64-apple-darwin"),
        "unexpected stderr: {malformed_err}"
    );
    assert_eq!(std::fs::read(release.installed()).unwrap(), installed_bytes);

    // 5. On macOS without jq and with a non-functional python3 xcode-select shim,
    //    install.sh uses built-in /usr/bin/osascript without ever invoking python3.
    if Path::new("/usr/bin/osascript").exists() {
        std::fs::write(
            &api_page,
            serde_json::json!([{
                "tag_name": "v0.1.0",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {"name": "SHA256SUMS", "state": "uploaded"},
                    {"name": "instrukt-v0.1.0-aarch64-apple-darwin.tar.gz", "state": "uploaded"}
                ]
            }])
            .to_string(),
        )
        .unwrap();
        let no_jq_bin = release.env.path("no-jq-bin");
        std::fs::create_dir_all(&no_jq_bin).unwrap();
        for tool in [
            "tar", "mktemp", "awk", "sort", "cp", "mv", "chmod", "mkdir", "rm", "shasum", "cat",
            "tail",
        ] {
            let dest = no_jq_bin.join(tool);
            if !dest.exists() {
                std::os::unix::fs::symlink(common::tool_executable(tool), &dest).unwrap();
            }
        }
        std::fs::copy(release.bin.join("uname"), no_jq_bin.join("uname")).unwrap();
        std::fs::copy(release.bin.join("curl"), no_jq_bin.join("curl")).unwrap();
        let py_marker = release.env.path("python3-shim-invoked");
        script(
            &no_jq_bin.join("python3"),
            &format!(
                "#!/bin/sh\n: > '{}'\necho 'xcode-select: note: No developer tools were found.' >&2\nexit 1\n",
                py_marker.display()
            ),
        );
        std::fs::remove_file(release.installed()).unwrap();
        let mac_out = release
            .env
            .command(Path::new("/bin/sh"), release.env.home())
            .env("PATH", &no_jq_bin)
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh"))
            .output()
            .unwrap();
        assert!(
            mac_out.status.success(),
            "stock macOS fallback without jq/CLT failed: {}",
            String::from_utf8_lossy(&mac_out.stderr)
        );
        assert!(
            !py_marker.exists(),
            "Darwin fallback must use /usr/bin/osascript without invoking python3 shim"
        );
        assert_eq!(release.installed_version().trim(), "instrukt 0.1.0");
    }
}
