#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test setup")]
use crate::common;
use common::TestEnv;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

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

// Smoke/wiring: validated release assets reach gh in draft-then-publish order.
#[test]
fn standalone_publication_checks_the_tagged_asset_set_before_gh_and_publishes_a_draft_first() {
    let release = Release::new();
    let version = env!("CARGO_PKG_VERSION");
    let tag = format!("v{version}");
    std::fs::write(
        release.env.home().join("Cargo.toml"),
        format!("[workspace.package]\nversion = \"{version}\"\n"),
    )
    .unwrap();
    std::fs::create_dir_all(release.env.home().join("skills/instrukt")).unwrap();
    std::fs::write(
        release.env.home().join("skills/instrukt/SKILL.md"),
        format!("metadata:\n  version: {version}\n"),
    )
    .unwrap();
    let calls = release.env.path("gh-calls");
    script(
        &release.bin.join("gh"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$GH_CALLS\"\n",
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/publish-release.sh");
    let publish = |tag: &str| {
        release
            .env
            .command(Path::new("/bin/sh"), release.env.home())
            .arg(&script)
            .env("GITHUB_REF_NAME", tag)
            .env("GITHUB_REPOSITORY", "fixture/project")
            .env("GH_CALLS", &calls)
            .output()
            .unwrap()
    };
    assert!(!publish(&tag).status.success());
    assert!(!calls.exists());
    for target in [
        "aarch64-apple-darwin",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
    ] {
        std::fs::write(
            release
                .env
                .home()
                .join(format!("instrukt-{tag}-{target}.tar.gz")),
            target,
        )
        .unwrap();
    }
    assert!(!publish("v99.0.0").status.success());
    assert!(!calls.exists());
    let output = publish(&tag);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(release.env.home().join("SHA256SUMS").is_file());
    let calls = std::fs::read_to_string(calls).unwrap().replace(
        script
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap(),
        "[SCRIPTS]",
    );
    insta::assert_snapshot!(calls);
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
        .args(["v0.1.0", archive_target, build_target])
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
}

impl EdgeFixture {
    fn new() -> Self {
        let mut env = TestEnv::new();
        let bin = env.path("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let cut = if Path::new("/usr/bin/cut").exists() {
            "/usr/bin/cut"
        } else {
            "/bin/cut"
        };
        std::os::unix::fs::symlink(cut, bin.join("cut")).unwrap();
        script(
            &bin.join("gh"),
            concat!(
                "#!/bin/sh\nset -eu\n",
                "for a in \"$@\"; do [ \"$a\" != macos.yml ] || exit 99; done\n",
                "case \"${1:-} ${2:-}\" in\n",
                "  'run list') [ \"${GH_FAIL_RUN_LIST:-0}\" != 1 ] || exit 1; ",
                "if [ -n \"${GH_CI_RUN:-}\" ]; then printf '%s\\n' \"$GH_CI_RUN\"; fi ;;\n",
                "  'api '*) if [ -n \"${GH_RELEASE_STATE:-}\" ]; then printf '%s\\n' \"$GH_RELEASE_STATE\"; fi ;;\n",
                "  'release view') printf 'SHA256SUMS\\n' ;;\n",
                "  'release download') out=''; while [ \"$#\" -gt 0 ]; do ",
                "if [ \"$1\" = --output ]; then out=$2; shift 2; else shift; fi; done; ",
                "printf '%s' \"${GH_SHA256SUMS:-}\" > \"$out\" ;;\n",
                "  *) exit 98 ;;\nesac\n",
            ),
        );
        let path = format!("{}:{}", bin.display(), env.injected("PATH").unwrap());
        env.set_env("PATH", &path);
        let remote = env.bare_remote("origin");
        let repo = env.clone_repo(&remote, "checkout");
        repo.write("Cargo.toml", "[workspace.package]\nversion = \"0.1.0\"\n");
        Self { env, remote, repo }
    }

    fn commit_main(&self, name: &str) -> String {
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

    fn run(
        &self,
        sha: &str,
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
        let output = self
            .env
            .command(Path::new("/bin/sh"), self.repo.path())
            .arg(repo_script("prepare-edge-release.sh"))
            .args(args)
            .envs([
                ("HEAD_SHA", sha),
                ("GITHUB_OUTPUT", out.to_str().unwrap()),
                ("GITHUB_REPOSITORY", "fixture/project"),
                ("GH_TOKEN", "stub"),
                ("GH_CI_RUN", "completed success"),
            ])
            .envs(extra.iter().copied())
            .output()
            .unwrap();
        let written = out.exists().then(|| std::fs::read_to_string(&out).unwrap());
        (output, written)
    }

    fn github_output(
        &self,
        sha: &str,
        args: &[&str],
        extra: &[(&str, &str)],
        shas: &[(&str, &str)],
    ) -> String {
        let (out, written) = self.run(sha, args, extra);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut text = written.unwrap();
        for (full, label) in shas {
            text = text
                .replace(full, &format!("[SHA_{label}]"))
                .replace(&full[..12], &format!("[SHA_{label}12]"));
        }
        text
    }

    fn should_publish(&self, sha: &str, args: &[&str], extra: &[(&str, &str)]) -> bool {
        let text = self.github_output(sha, args, extra, &[]);
        text.lines()
            .find_map(|l| l.strip_prefix("should_publish="))
            .unwrap()
            .parse()
            .unwrap()
    }

    fn assert_fails(&self, sha: &str, args: &[&str], extra: &[(&str, &str)]) {
        let (out, written) = self.run(sha, args, extra);
        assert!(!out.status.success() && written.is_none());
    }
}

#[test]
fn prepare_edge_release_publishes_green_main_head_without_macos_run() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    insta::assert_snapshot!(
        f.github_output(&a, &["--require-head"], &[], &[(&a, "A")]),
        @r"
    should_publish=true
    head_sha=[SHA_A]
    tag_sha=
    release_label=v0.1.0-edge.[SHA_A12]
    "
    );
    f.tag_edge(&a);
    let b = f.commit_main("b");
    insta::assert_snapshot!(
        f.github_output(&b, &["--require-head"], &[], &[(&a, "A"), (&b, "B")]),
        @r"
    should_publish=true
    head_sha=[SHA_B]
    tag_sha=[SHA_A]
    release_label=v0.1.0-edge.[SHA_B12]
    "
    );
}

#[test]
fn prepare_edge_release_skips_superseded_head_with_require_head() {
    let f = EdgeFixture::new();
    let (a, b) = (f.commit_main("a"), f.commit_main("b"));
    assert!(!f.should_publish(&a, &["--require-head"], &[]));
    assert!(f.should_publish(&b, &["--require-head"], &[]));
}

#[test]
fn prepare_edge_release_builds_superseded_main_commit_without_require_head() {
    let f = EdgeFixture::new();
    let (a, b) = (f.commit_main("a"), f.commit_main("b"));
    insta::assert_snapshot!(
        f.github_output(&a, &[], &[], &[(&a, "A"), (&b, "B")]),
        @r"
    should_publish=true
    head_sha=[SHA_A]
    tag_sha=
    release_label=v0.1.0-edge.[SHA_A12]
    "
    );
}

#[test]
fn prepare_edge_release_skips_commit_not_on_origin_main() {
    let f = EdgeFixture::new();
    let _a = f.commit_main("a");
    f.repo.git(["checkout", "--quiet", "-b", "side"]);
    let side = f.repo.commit("side");
    f.repo.git(["checkout", "--quiet", "main"]);
    assert!(!f.should_publish(&side, &["--require-head"], &[]));
    assert!(!f.should_publish(&side, &[], &[]));
}

#[test]
fn prepare_edge_release_skips_when_ci_has_no_run() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    assert!(!f.should_publish(&a, &["--require-head"], &[("GH_CI_RUN", "")]));
}

#[test]
fn prepare_edge_release_skips_when_ci_is_in_progress() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    assert!(!f.should_publish(&a, &["--require-head"], &[("GH_CI_RUN", "in_progress ")]));
}

#[test]
fn prepare_edge_release_skips_when_ci_failed() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    assert!(!f.should_publish(&a, &[], &[("GH_CI_RUN", "completed failure")]));
}

#[test]
fn prepare_edge_release_skips_already_published_edge_commit() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.tag_edge(&a);
    let sums = format!(
        "deadbeef  instrukt-v0.1.0-edge.{}-x86_64-unknown-linux-gnu.tar.gz\n",
        &a[..12]
    );
    let env = [("GH_RELEASE_STATE", "published"), ("GH_SHA256SUMS", &sums)];
    assert!(!f.should_publish(&a, &[], &env));
}

#[test]
fn prepare_edge_release_finishes_refresh_when_edge_release_is_draft() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.tag_edge(&a);
    assert!(f.should_publish(&a, &[], &[("GH_RELEASE_STATE", "draft")]));
}

#[test]
fn prepare_edge_release_skips_commit_behind_edge_tag() {
    let f = EdgeFixture::new();
    let (a, b) = (f.commit_main("a"), f.commit_main("b"));
    f.tag_edge(&b);
    insta::assert_snapshot!(
        f.github_output(&a, &[], &[], &[(&a, "A"), (&b, "B")]),
        @r"
    should_publish=false
    head_sha=[SHA_A]
    tag_sha=[SHA_B]
    release_label=v0.1.0-edge.[SHA_A12]
    "
    );
}

#[test]
fn prepare_edge_release_fails_on_invalid_arguments() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.assert_fails(&a, &["--unknown"], &[]);
    f.assert_fails(&a, &["--require-head", "extra"], &[]);
}

#[test]
fn prepare_edge_release_fails_on_invalid_head_sha() {
    let f = EdgeFixture::new();
    let _a = f.commit_main("a");
    f.assert_fails("not-a-sha", &[], &[]);
}

#[test]
fn prepare_edge_release_fails_when_gh_run_list_fails() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    f.assert_fails(&a, &[], &[("GH_FAIL_RUN_LIST", "1")]);
}

#[test]
fn prepare_edge_release_fails_when_origin_fetch_fails() {
    let f = EdgeFixture::new();
    let a = f.commit_main("a");
    std::fs::remove_dir_all(&f.remote).unwrap();
    f.assert_fails(&a, &[], &[]);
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
        let meta = Self::synthetic_metadata(root);
        std::fs::write(&metadata_file, meta).unwrap();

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
                "  'run list') [ \"${GH_FAIL_RUN_LIST:-0}\" != 1 ] || exit 1; ",
                "if [ -n \"${GH_CI_RUN:-}\" ]; then printf '%s\\n' \"$GH_CI_RUN\"; fi ;;\n",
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
                .map(|k| {
                    let tname = if *k == "bin" { bins[0] } else { name };
                    serde_json::json!({ "name": tname, "kind": [*k] })
                })
                .collect();
            let mut dep_list: Vec<_> = deps
                .iter()
                .map(|(d, kind)| {
                    serde_json::json!({
                        "name": d,
                        "kind": kind,
                        "path": format!("{root}/crates/{d}"),
                        "source": serde_json::Value::Null,
                    })
                })
                .collect();
            if name == "instrukt-core" {
                dep_list.push(serde_json::json!({
                    "name": "instrukt-ai-logging",
                    "kind": serde_json::Value::Null,
                    "path": serde_json::Value::Null,
                    "source": "registry+https://github.com/rust-lang/crates.io-index",
                }));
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
        serde_json::json!({
            "workspace_root": root,
            "workspace_members": members,
            "packages": packages,
        })
        .to_string()
    }

    fn reset_logs(&self) {
        let _ = std::fs::remove_file(&self.api_log);
        let _ = std::fs::remove_file(&self.cargo_calls);
        let _ = std::fs::remove_file(&self.summary_file);
        for entry in std::fs::read_dir(&self.api_dir).unwrap() {
            let _ = std::fs::remove_file(entry.unwrap().path());
        }
    }

    fn set_resp(&self, name: &str, body: &str) {
        std::fs::write(self.api_dir.join(name), body).unwrap();
    }

    fn api_counts(&self) -> (usize, usize) {
        let text = std::fs::read_to_string(&self.api_log).unwrap_or_default();
        let runs = text.lines().filter(|l| l.starts_with("runs ")).count();
        let jobs = text.lines().filter(|l| l.starts_with("jobs ")).count();
        (runs, jobs)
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
}

fn parse_kv(output: &std::process::Output) -> std::collections::BTreeMap<String, String> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
        .collect()
}

fn pr_jobs_json(
    run_id: u64,
    attempt: u64,
    before: &str,
    after: &str,
    proof_conclusion: &str,
) -> String {
    serde_json::json!({
        "total_count": 6,
        "jobs": [
            {
                "run_id": run_id,
                "run_attempt": attempt,
                "name": format!("changed inputs ({before}..{after})"),
                "status": "completed",
                "conclusion": "success",
                "steps": [{ "name": "Record push-reuse proof", "status": "completed", "conclusion": proof_conclusion }]
            },
            { "run_id": run_id, "run_attempt": attempt, "name": "shellcheck", "status": "completed", "conclusion": "success" },
            { "run_id": run_id, "run_attempt": attempt, "name": "fmt, clippy, test (ubuntu-latest)", "status": "completed", "conclusion": "success" },
            { "run_id": run_id, "run_attempt": attempt, "name": "dependency audit", "status": "completed", "conclusion": "success" },
            { "run_id": run_id, "run_attempt": attempt, "name": "pinned Graphify contract", "status": "completed", "conclusion": "success" },
            { "run_id": run_id, "run_attempt": attempt, "name": "pinned T3 contract", "status": "completed", "conclusion": "success" }
        ]
    })
    .to_string()
}

#[test]
fn ci_changes_classifies_real_diffs_external_readers_moves_deletions_and_fallbacks() {
    let f = CiFixture::new();
    let base = f.edge.commit_main("README.md");

    // Docs-only and root instrukt.yaml select validation without Rust or binary.
    let docs_kv = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("docs/project/policy/testing.md\ninstrukt.yaml\n"),
    ));
    assert_eq!(docs_kv["docs"], "true");
    assert_eq!(docs_kv["validate"], "true");
    assert_eq!(docs_kv["rust"], "false");
    assert_eq!(docs_kv["binary"], "false");

    // External readers: company-base compiles into core+binary; workflow/assistance/install.sh are test-only.
    let cb = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("docs/domain/company-base/index.yaml\n"),
    ));
    assert_eq!(
        (
            cb["docs"].as_str(),
            cb["rust"].as_str(),
            cb["binary"].as_str()
        ),
        ("true", "true", "true")
    );
    assert!(
        cb["rust_packages"].contains("instrukt-core")
            && cb["rust_packages"].contains("instrukt-cli")
    );

    let wf = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("docs/domain/sdlc/workflow/flavor.yaml\n"),
    ));
    assert_eq!(
        (
            wf["docs"].as_str(),
            wf["binary"].as_str(),
            wf["rust_packages"].as_str()
        ),
        ("true", "false", "instrukt-cli instrukt-todos")
    );

    let assist = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("docs/domain/company/procedure/assistance.md\n"),
    ));
    assert_eq!(
        (
            assist["docs"].as_str(),
            assist["binary"].as_str(),
            assist["rust_packages"].as_str()
        ),
        ("true", "false", "instrukt-cli instrukt-company")
    );

    let inst = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("scripts/install.sh\n"),
    ));
    assert_eq!(
        (
            inst["shell"].as_str(),
            inst["rust"].as_str(),
            inst["binary"].as_str(),
            inst["rust_lib_mode"].as_str(),
            inst["rust_packages"].as_str()
        ),
        ("true", "true", "false", "none", "instrukt-cli")
    );

    let hooks = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("scripts/enable-hooks.sh\n"),
    ));
    assert_eq!(
        (
            hooks["shell"].as_str(),
            hooks["rust"].as_str(),
            hooks["validate"].as_str(),
            hooks["binary"].as_str()
        ),
        ("true", "false", "true", "false")
    );

    // YAML, SQL, test-only, and dev-only support closures.
    let slack = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("crates/instrukt-connector-slack/src/app-manifest.yaml\n"),
    ));
    assert_eq!(
        (
            slack["binary"].as_str(),
            slack["graphify"].as_str(),
            slack["t3"].as_str(),
            slack["rust_packages"].as_str()
        ),
        (
            "true",
            "false",
            "false",
            "instrukt-cli instrukt-connector-slack"
        )
    );

    let hist_sql = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("crates/instrukt-runner/src/history/history-store-v1.sql\n"),
    ));
    assert_eq!(
        (
            hist_sql["binary"].as_str(),
            hist_sql["rust_packages"].as_str()
        ),
        (
            "false",
            "instrukt-cli instrukt-company instrukt-runner instrukt-todos"
        )
    );

    let schema_sql = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("crates/instrukt-core/src/state_db/schema-v45.sql\n"),
    ));
    assert_eq!(schema_sql["binary"], "true");

    let dev_dep = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--classify"],
        &[],
        Some("crates/instrukt-test-support/src/lib.rs\n"),
    ));
    assert_eq!(
        (
            dev_dep["binary"].as_str(),
            dev_dep["rust_packages"].as_str()
        ),
        (
            "false",
            "instrukt-blueprint instrukt-cli instrukt-company instrukt-runner instrukt-test-support instrukt-todos"
        )
    );

    // Real git PR diff with rename + deletion counts both sides without rename collapse.
    f.edge
        .repo
        .write("crates/instrukt-connector-slack/src/old.rs", "fn a() {}\n");
    f.edge
        .repo
        .write("crates/instrukt-screening/src/keep.rs", "fn b() {}\n");
    let before_mv = f.edge.repo.commit("add slack and screening files");
    f.edge.repo.git([
        "mv",
        "crates/instrukt-connector-slack/src/old.rs",
        "crates/instrukt-screening/src/new.rs",
    ]);
    let after_mv = f.edge.repo.commit("move across crates");
    let mv_kv = parse_kv(&f.run_script(
        "ci-changes.sh",
        &[],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("BASE_SHA", &before_mv),
            ("HEAD_SHA", &after_mv),
        ],
        None,
    ));
    assert_eq!(
        mv_kv["rust_packages"],
        "instrukt-cli instrukt-connector-slack instrukt-screening instrukt-todos"
    );
    assert_eq!(mv_kv["binary"], "true");

    // Tracked deletion selects the deleted file's owning crate and dependents.
    f.edge
        .repo
        .git(["rm", "--quiet", "crates/instrukt-screening/src/new.rs"]);
    let after_rm = f.edge.repo.commit("delete screening file");
    let rm_kv = parse_kv(&f.run_script(
        "ci-changes.sh",
        &[],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("BASE_SHA", &after_mv),
            ("HEAD_SHA", &after_rm),
        ],
        None,
    ));
    assert_eq!(
        rm_kv["rust_packages"],
        "instrukt-cli instrukt-screening instrukt-todos"
    );
    assert_eq!(rm_kv["binary"], "true");

    // Metadata failure, unknown crate, and unknown script fall back to everything + workspace + binary.
    for (extra, input, why) in [
        (
            &[("SYNTH_CARGO_FAIL", "1")][..],
            "crates/instrukt-cli/src/main.rs\n",
            "metadata-error",
        ),
        (
            &[][..],
            "crates/unknown-crate/src/lib.rs\n",
            "unknown-crate",
        ),
        (&[][..], "scripts/unowned-new.sh\n", "unknown-path"),
    ] {
        let fb = parse_kv(&f.run_script("ci-changes.sh", &["--classify"], extra, Some(input)));
        assert_eq!(
            (
                fb["rust_mode"].as_str(),
                fb["binary"].as_str(),
                fb["shell"].as_str(),
                fb["reason"].as_str()
            ),
            ("workspace", "true", "true", why)
        );
    }
    let _ = base;
}

#[test]
fn ci_push_reuses_verified_same_repo_pr_for_any_canonical_branch_and_passes_aggregate() {
    let f = CiFixture::new();
    let base = f.edge.commit_main("README.md");

    // PR #66-shaped branch (feat/integrate-example) plus an ordinary non-prefix branch both qualify.
    f.edge
        .repo
        .git(["checkout", "--quiet", "-b", "feat/integrate-example"]);
    f.edge.repo.write("docs/project/note.md", "doc change\n");
    let head = f.edge.repo.commit("docs change");

    // Distinct merge commit with the exact same tree as head.
    f.edge.repo.git(["checkout", "--quiet", "--detach", &base]);
    f.edge.repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "-m",
        "PR merge checkout",
        &head,
    ]);
    for branch in ["feat/integrate-example", "chore/docs-cleanup"] {
        let pr = parse_kv(&f.run_script(
            "ci-changes.sh",
            &[],
            &[
                ("GITHUB_EVENT_NAME", "pull_request"),
                ("GITHUB_HEAD_REF", branch),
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
                pr["pr_proof_eligible"].as_str(),
                pr["docs"].as_str(),
                pr["rust"].as_str()
            ),
            ("true", "true", "false")
        );
    }

    // Matching fast-forward push consumes verified PR proof in 1 runs + 1 jobs call.
    f.reset_logs();
    f.set_resp(
        "runs.resp",
        &format!(
            "HTTP/2 200\r\nX-RateLimit-Remaining: 500\r\n\r\n{}",
            serde_json::json!({
                "total_count": 1,
                "workflow_runs": [{
                    "id": 77,
                    "run_attempt": 1,
                    "event": "pull_request",
                    "head_sha": head,
                    "status": "completed",
                    "conclusion": "success",
                    "repository": { "full_name": "fixture/project" },
                    "head_repository": { "full_name": "fixture/project" }
                }]
            })
        ),
    );
    f.set_resp(
        "jobs-77-1.resp",
        &pr_jobs_json(77, 1, &base, &head, "success"),
    );

    let proof = parse_kv(&f.run_script(
        "ci-evidence.sh",
        &["--push-proof"],
        &[
            ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_REF", "refs/heads/main"),
            ("GITHUB_SHA", &head),
            ("BEFORE_SHA", &base),
            ("AFTER_SHA", &head),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 1));
    assert_eq!(
        (proof["reused"].as_str(), proof["reason"].as_str()),
        ("true", "verified-pr-run")
    );
    let summary = std::fs::read_to_string(&f.summary_file).unwrap();
    assert!(!summary.contains("secret-token-should-not-leak") && !summary.contains("X-RateLimit"));
    insta::assert_snapshot!(summary, @r"
    ### CI Evidence Actions Budget (push_proof)
    - charged_requests: 2 (runs: 1, jobs: 1)
    - uncharged_requests: 0
    - allowance: ok
    - outcome: verified-pr-run
    ");

    let push_changes = parse_kv(&f.run_script(
        "ci-changes.sh",
        &[],
        &[
            ("GITHUB_EVENT_NAME", "push"),
            ("PUSH_REUSED", &proof["reused"]),
            ("PUSH_PROOF_REASON", &proof["reason"]),
        ],
        None,
    ));
    assert_eq!(
        (
            push_changes["reused"].as_str(),
            push_changes["validate"].as_str(),
            push_changes["rust"].as_str(),
            push_changes["shell"].as_str()
        ),
        ("true", "false", "false", "false")
    );

    // Aggregate check succeeds when changes reused proof and deselected validate + rust.
    let verify = f.run_script(
        "ci-verify-jobs.sh",
        &[
            "success", "false", "false", "skipped", "", "skipped", "", "", "", "", "", "", "", "",
        ],
        &[],
        None,
    );
    assert!(verify.status.success());
}

#[test]
fn ci_push_denies_reuse_on_equivalence_loss_and_enforces_budget_and_low_allowance() {
    let f = CiFixture::new();
    let base = f.edge.commit_main("README.md");
    f.edge
        .repo
        .git(["checkout", "--quiet", "-b", "my-todo/work"]);
    f.edge.repo.write("docs/project/note.md", "doc\n");
    let head = f.edge.repo.commit("doc");

    // Pre-fold <slug>/work, fork, wrong base ref, and unequal merge tree each fail eligibility.
    for (extra, why) in [
        (
            &[
                ("GITHUB_HEAD_REF", "my-todo/work"),
                ("PR_HEAD_REPO", "fixture/project"),
                ("PR_BASE_REF", "main"),
            ][..],
            "non-canonical-scope",
        ),
        (
            &[
                ("GITHUB_HEAD_REF", "feat/x"),
                ("PR_HEAD_REPO", "other/fork"),
                ("PR_BASE_REF", "main"),
            ][..],
            "repository-mismatch",
        ),
        (
            &[
                ("GITHUB_HEAD_REF", "feat/x"),
                ("PR_HEAD_REPO", "fixture/project"),
                ("PR_BASE_REF", "develop"),
            ][..],
            "non-main-base",
        ),
    ] {
        let mut envs = vec![
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("PR_BASE_REPO", "fixture/project"),
            ("BASE_SHA", base.as_str()),
            ("HEAD_SHA", head.as_str()),
        ];
        envs.extend_from_slice(extra);
        let res = parse_kv(&f.run_script("ci-evidence.sh", &["--pr-eligible"], &envs, None));
        assert_eq!(
            (res["eligible"].as_str(), res["reason"].as_str()),
            ("false", why)
        );
    }

    // Unequal merge tree: base advances with another file before merge.
    f.edge.repo.git(["checkout", "--quiet", "main"]);
    f.edge.repo.write("other.md", "diverged\n");
    let moved_main = f.edge.repo.commit("advance main");
    f.edge.repo.git([
        "merge",
        "--quiet",
        "--no-ff",
        "-m",
        "merge onto moved main",
        &head,
    ]);
    let unequal = parse_kv(&f.run_script(
        "ci-evidence.sh",
        &["--pr-eligible"],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_HEAD_REF", "feat/x"),
            ("PR_BASE_REPO", "fixture/project"),
            ("PR_HEAD_REPO", "fixture/project"),
            ("PR_BASE_REF", "main"),
            ("BASE_SHA", &base),
            ("HEAD_SHA", &head),
        ],
        None,
    ));
    assert_eq!(
        (unequal["eligible"].as_str(), unequal["reason"].as_str()),
        ("false", "merge-tree-mismatch")
    );
    let _ = moved_main;

    // Non-main push costs 0 requests and still writes budget summary.
    f.reset_logs();
    let tag_push = parse_kv(&f.run_script(
        "ci-evidence.sh",
        &["--push-proof"],
        &[
            ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_REF", "refs/tags/v0.1.0"),
            ("GITHUB_SHA", &head),
            ("BEFORE_SHA", &base),
            ("AFTER_SHA", &head),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (0, 0));
    assert_eq!(tag_push["reused"], "false");
    assert!(
        std::fs::read_to_string(&f.summary_file)
            .unwrap()
            .contains("charged_requests: 0")
    );

    // Newer failed run blocks searching backwards to an older green run (1 runs, 0 jobs).
    f.reset_logs();
    f.set_resp(
        "runs.resp",
        &serde_json::json!({
            "total_count": 2,
            "workflow_runs": [
                { "id": 90, "run_attempt": 1, "event": "pull_request", "head_sha": head, "status": "completed", "conclusion": "failure", "repository": { "full_name": "fixture/project" }, "head_repository": { "full_name": "fixture/project" } },
                { "id": 89, "run_attempt": 1, "event": "pull_request", "head_sha": head, "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" }, "head_repository": { "full_name": "fixture/project" } }
            ]
        })
        .to_string(),
    );
    let stale = parse_kv(&f.run_script(
        "ci-evidence.sh",
        &["--push-proof"],
        &[
            ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_REF", "refs/heads/main"),
            ("GITHUB_SHA", &head),
            ("BEFORE_SHA", &base),
            ("AFTER_SHA", &head),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 0));
    assert_eq!(
        (stale["reused"].as_str(), stale["reason"].as_str()),
        ("false", "latest-pr-run-not-green")
    );

    // Low allowance after runs call stops before jobs call and flags allowance: low.
    f.reset_logs();
    f.set_resp(
        "runs.resp",
        &format!(
            "HTTP/2 200\r\nX-RateLimit-Remaining: 2\r\n\r\n{}",
            serde_json::json!({
                "total_count": 1,
                "workflow_runs": [{ "id": 91, "run_attempt": 1, "event": "pull_request", "head_sha": head, "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" }, "head_repository": { "full_name": "fixture/project" } }]
            })
        ),
    );
    let low = parse_kv(&f.run_script(
        "ci-evidence.sh",
        &["--push-proof"],
        &[
            ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_REF", "refs/heads/main"),
            ("GITHUB_SHA", &head),
            ("BEFORE_SHA", &base),
            ("AFTER_SHA", &head),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 0));
    assert_eq!(
        (low["reused"].as_str(), low["reason"].as_str()),
        ("false", "low-allowance")
    );
    assert!(
        std::fs::read_to_string(&f.summary_file)
            .unwrap()
            .contains("allowance: low")
    );

    // Skipped proof step denies reuse (1 runs, 1 jobs) and push falls back to full Linux.
    f.reset_logs();
    f.set_resp(
        "runs.resp",
        &serde_json::json!({
            "total_count": 1,
            "workflow_runs": [{ "id": 92, "run_attempt": 1, "event": "pull_request", "head_sha": head, "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" }, "head_repository": { "full_name": "fixture/project" } }]
        })
        .to_string(),
    );
    f.set_resp(
        "jobs-92-1.resp",
        &pr_jobs_json(92, 1, &base, &head, "skipped"),
    );
    let no_proof = parse_kv(&f.run_script(
        "ci-evidence.sh",
        &["--push-proof"],
        &[
            ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_REF", "refs/heads/main"),
            ("GITHUB_SHA", &head),
            ("BEFORE_SHA", &base),
            ("AFTER_SHA", &head),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 1));
    assert_eq!(
        (no_proof["reused"].as_str(), no_proof["reason"].as_str()),
        ("false", "proof-step-not-green")
    );
    let full = parse_kv(&f.run_script(
        "ci-changes.sh",
        &[],
        &[
            ("GITHUB_EVENT_NAME", "push"),
            ("PUSH_REUSED", "false"),
            ("PUSH_PROOF_REASON", &no_proof["reason"]),
        ],
        None,
    ));
    assert_eq!(
        (
            full["rust_mode"].as_str(),
            full["shell"].as_str(),
            full["deps"].as_str()
        ),
        ("workspace", "true", "true")
    );
}

#[test]
fn ci_packages_scopes_both_platforms_handles_bin_only_and_keeps_trusted_dispatch_independent() {
    let f = CiFixture::new();
    let head = f.edge.commit_main("README.md");

    // Selected packages on Linux build + archive and macOS run.
    let sel_env = [
        ("CI_RUST_MODE", "selected"),
        ("CI_RUST_PACKAGES", "instrukt-cli instrukt-connector-slack"),
        ("CI_RUST_LIB_MODE", "selected"),
        ("CI_RUST_LIB_PACKAGES", "instrukt-connector-slack"),
    ];
    f.reset_logs();
    assert!(
        f.run_script("ci-ubuntu-build.sh", &[], &sel_env, None)
            .status
            .success()
    );
    assert!(
        f.run_script(
            "ci-packages.sh",
            &["nextest-archive", "out.tar.zst"],
            &sel_env,
            None
        )
        .status
        .success()
    );
    assert!(
        f.run_script(
            "ci-macos.sh",
            &[],
            &[
                sel_env[0],
                sel_env[1],
                sel_env[2],
                sel_env[3],
                ("CI_MACOS_EDGE_VERIFIED_SHA", &head)
            ],
            None
        )
        .status
        .success()
    );
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @r"
    clippy -p instrukt-cli -p instrukt-connector-slack --all-targets --locked -- -D warnings
    test -p instrukt-connector-slack --locked --doc
    nextest archive -p instrukt-cli -p instrukt-connector-slack --locked --archive-file out.tar.zst
    clippy -p instrukt-cli -p instrukt-connector-slack --all-targets --locked -- -D warnings
    nextest run -p instrukt-cli -p instrukt-connector-slack --locked --profile ci
    test -p instrukt-connector-slack --locked --doc
    ");

    // Bin-only selection skips doctests cleanly; invalid selection falls back to --workspace.
    f.reset_logs();
    let bin_env = [
        ("CI_RUST_MODE", "selected"),
        ("CI_RUST_PACKAGES", "instrukt-cli"),
        ("CI_RUST_LIB_MODE", "none"),
        ("CI_RUST_LIB_PACKAGES", ""),
    ];
    assert!(
        f.run_script("ci-ubuntu-build.sh", &[], &bin_env, None)
            .status
            .success()
    );
    assert!(
        f.run_script(
            "ci-ubuntu-build.sh",
            &[],
            &[
                ("CI_RUST_MODE", "selected"),
                ("CI_RUST_PACKAGES", "nonexistent-pkg"),
                ("CI_RUST_LIB_MODE", "none"),
                ("CI_RUST_LIB_PACKAGES", "")
            ],
            None
        )
        .status
        .success()
    );
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @r"
    clippy -p instrukt-cli --all-targets --locked -- -D warnings
    clippy --workspace --all-targets --locked -- -D warnings
    test --workspace --locked --doc
    ");

    // Trusted staged ci-macos.sh runs in a checkout without scripts/ci-packages.sh.
    f.reset_logs();
    let staged = f.edge.env.path("staged-dir/ci-macos-trusted.sh");
    std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
    std::fs::copy(repo_script("ci-macos.sh"), &staged).unwrap();
    let out = f
        .edge
        .env
        .command(Path::new("/bin/sh"), f.edge.repo.path())
        .arg(&staged)
        .envs([
            ("CI_MACOS_CANDIDATE_SHA", head.as_str()),
            ("CARGO_CALLS", f.cargo_calls.to_str().unwrap()),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @r"
    clippy --workspace --all-targets --locked -- -D warnings
    nextest run --workspace --locked --profile ci --status-level all --final-status-level all
    test --workspace --locked --doc
    ");

    // Aggregate rejects absent partition record and failed changes job with stale false outputs.
    assert!(
        !f.run_script(
            "ci-verify-jobs.sh",
            &[
                "success", "true", "true", "success", "built", "success", "1/2", ""
            ],
            &[],
            None
        )
        .status
        .success()
    );
    assert!(
        !f.run_script(
            "ci-verify-jobs.sh",
            &["failure", "false", "false", "skipped", "", "skipped", "1/1"],
            &[],
            None
        )
        .status
        .success()
    );
}

#[test]
fn edge_selection_separates_macos_and_build_across_history_budget_cancellation_and_supersession() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let sums_a = format!(
        "deadbeef  instrukt-v0.1.0-edge.{}-x86_64-unknown-linux-gnu.tar.gz\n",
        &a[..12]
    );
    let pub_a = [
        ("GH_RELEASE_STATE", "published"),
        ("GH_SHA256SUMS", sums_a.as_str()),
    ];

    // 1. Docs-only after published tag skips both macOS and build with 0 Actions calls.
    let d1 = f.edge.commit_main("docs/project/guide.md");
    f.reset_logs();
    let docs_edge = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--edge"],
        &[("HEAD_SHA", &d1), ("TAG_SHA", &a), pub_a[0], pub_a[1]],
        None,
    ));
    assert_eq!(f.api_counts(), (0, 0));
    assert_eq!(
        (
            docs_edge["run_macos"].as_str(),
            docs_edge["run_build"].as_str()
        ),
        ("false", "false")
    );

    // 2. Verified test-only fixture change (t) then docs (d2): history narrows macOS to skip!
    let t = f
        .edge
        .commit_main("crates/instrukt-cli/tests/cases/release-installer.rs");
    let d2 = f.edge.commit_main("docs/project/guide2.md");
    f.reset_logs();
    f.set_resp("runs.resp", &serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 201, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" } }]
    }).to_string());
    f.set_resp("jobs-201-1.resp", &serde_json::json!({
        "total_count": 1,
        "jobs": [{ "run_id": 201, "run_attempt": 1, "name": format!("macos / clippy, test, doctests (macos-latest) [{t}]"), "status": "completed", "conclusion": "success" }]
    }).to_string());
    let narrowed = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--edge"],
        &[("HEAD_SHA", &d2), ("TAG_SHA", &a), pub_a[0], pub_a[1]],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 1));
    assert_eq!(
        (
            narrowed["run_macos"].as_str(),
            narrowed["run_build"].as_str()
        ),
        ("false", "false")
    );

    // 3. History beyond 4-candidate cap charges 1 runs + 4 jobs = 5 and keeps published range.
    f.reset_logs();
    let runs_6: Vec<_> = (301..=306).map(|id| serde_json::json!({
        "id": id, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" }
    })).collect();
    f.set_resp(
        "runs.resp",
        &serde_json::json!({ "total_count": 6, "workflow_runs": runs_6 }).to_string(),
    );
    for id in 301..=306 {
        f.set_resp(&format!("jobs-{id}-1.resp"), &serde_json::json!({ "total_count": 1, "jobs": [{ "run_id": id, "run_attempt": 1, "name": "prepare", "status": "completed", "conclusion": "success" }] }).to_string());
    }
    let capped = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--edge"],
        &[("HEAD_SHA", &d2), ("TAG_SHA", &a), pub_a[0], pub_a[1]],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 4));
    assert_eq!(
        (
            capped["run_macos"].as_str(),
            capped["run_build"].as_str(),
            capped["rust_packages"].as_str()
        ),
        ("true", "false", "instrukt-cli")
    );

    // 4. Low allowance on edge history stops before jobs call and retains published range.
    f.reset_logs();
    f.set_resp("runs.resp", &format!("HTTP/2 200\r\nX-RateLimit-Remaining: 4\r\n\r\n{}", serde_json::json!({
        "total_count": 1, "workflow_runs": [{ "id": 401, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" } }]
    })));
    let low_edge = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--edge"],
        &[("HEAD_SHA", &d2), ("TAG_SHA", &a), pub_a[0], pub_a[1]],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 0));
    assert_eq!(
        (
            low_edge["run_macos"].as_str(),
            low_edge["rust_packages"].as_str()
        ),
        ("true", "instrukt-cli")
    );
    assert!(
        std::fs::read_to_string(&f.summary_file)
            .unwrap()
            .contains("allowance: low")
    );

    // 5. Capacity-cancelled macOS on code commit b: same-head rerun selects b's packages;
    //    after docs-only supersession c, b stops at prepare and c inherits b's packages + build.
    let b = f
        .edge
        .commit_main("crates/instrukt-connector-slack/src/app-manifest.yaml");
    f.reset_logs();
    f.set_resp("runs.resp", &serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 501, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "cancelled", "repository": { "full_name": "fixture/project" } }]
    }).to_string());
    assert!(f.edge.should_publish(&b, &["--require-head"], &[]));
    let rerun_b = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--edge"],
        &[("HEAD_SHA", &b), ("TAG_SHA", &a), pub_a[0], pub_a[1]],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 0));
    assert_eq!(
        (
            rerun_b["run_macos"].as_str(),
            rerun_b["run_build"].as_str(),
            rerun_b["rust_packages"].as_str()
        ),
        ("true", "true", "instrukt-cli instrukt-connector-slack")
    );

    let c = f.edge.commit_main("docs/project/after-cancel.md");
    assert!(!f.edge.should_publish(&b, &["--require-head"], &[]));
    assert!(f.edge.should_publish(&c, &["--require-head"], &[]));
    let inherited_c = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--edge"],
        &[("HEAD_SHA", &c), ("TAG_SHA", &a), pub_a[0], pub_a[1]],
        None,
    ));
    assert_eq!(
        (
            inherited_c["run_macos"].as_str(),
            inherited_c["run_build"].as_str(),
            inherited_c["rust_packages"].as_str()
        ),
        ("true", "true", "instrukt-cli instrukt-connector-slack")
    );

    // 6. Missing tag and tag ahead of live SHA256SUMS each force full workspace with 0 evidence calls.
    f.reset_logs();
    let no_tag = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--edge"],
        &[("HEAD_SHA", &c), ("TAG_SHA", "")],
        None,
    ));
    let mismatched = parse_kv(&f.run_script(
        "ci-changes.sh",
        &["--edge"],
        &[("HEAD_SHA", &c), ("TAG_SHA", &b), pub_a[0], pub_a[1]],
        None,
    ));
    assert_eq!(f.api_counts(), (0, 0));
    assert_eq!(
        (no_tag["rust_mode"].as_str(), no_tag["run_build"].as_str()),
        ("workspace", "true")
    );
    assert_eq!(
        (
            mismatched["rust_mode"].as_str(),
            mismatched["run_build"].as_str()
        ),
        ("workspace", "true")
    );
}
