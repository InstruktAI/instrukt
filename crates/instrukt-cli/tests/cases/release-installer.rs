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
    format!(
        "deadbeef  instrukt-v0.1.0-edge.{}-x86_64-unknown-linux-gnu.tar.gz\n",
        &sha[..12]
    )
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
fn ci_changes_maps_workflow_flavor_docs_to_todos_without_binary() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify("docs/domain/sdlc/workflow/flavor.yaml\n", &[]));
    assert_eq!(
        (
            kv["docs"].as_str(),
            kv["binary"].as_str(),
            kv["rust_packages"].as_str()
        ),
        ("true", "false", "instrukt-cli instrukt-todos")
    );
}

#[test]
fn ci_changes_maps_assistance_doc_to_company_without_binary() {
    let f = CiFixture::new();
    let kv = parse_kv(&f.classify("docs/domain/company/procedure/assistance.md\n", &[]));
    assert_eq!(
        (
            kv["docs"].as_str(),
            kv["binary"].as_str(),
            kv["rust_packages"].as_str()
        ),
        ("true", "false", "instrukt-cli instrukt-company")
    );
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
    let kv = parse_kv(&f.classify("crates/instrukt-core/src/state_db/schema-v45.sql\n", &[]));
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
    let out = f.stdout_of(
        "ci-evidence.sh",
        &["--pr-eligible"],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_HEAD_REF", "chore/docs-cleanup"),
            ("PR_BASE_REPO", "fixture/project"),
            ("PR_HEAD_REPO", "fixture/project"),
            ("PR_BASE_REF", "main"),
            ("BASE_SHA", &base),
            ("HEAD_SHA", &head),
        ],
        None,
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
    let out = f.stdout_of(
        "ci-evidence.sh",
        &["--pr-eligible"],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_HEAD_REF", "my-todo/work"),
            ("PR_BASE_REPO", "fixture/project"),
            ("PR_HEAD_REPO", "fixture/project"),
            ("PR_BASE_REF", "main"),
            ("BASE_SHA", &base),
            ("HEAD_SHA", &head),
        ],
        None,
    );
    insta::assert_snapshot!(out, @r"
    eligible=false
    reason=non-canonical-scope
    ");
}

#[test]
fn ci_pr_fork_head_repository_is_ineligible_for_push_reuse() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    let out = f.stdout_of(
        "ci-evidence.sh",
        &["--pr-eligible"],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_HEAD_REF", "feat/x"),
            ("PR_BASE_REPO", "fixture/project"),
            ("PR_HEAD_REPO", "other/fork"),
            ("PR_BASE_REF", "main"),
            ("BASE_SHA", &base),
            ("HEAD_SHA", &head),
        ],
        None,
    );
    insta::assert_snapshot!(out, @r"
    eligible=false
    reason=repository-mismatch
    ");
}

#[test]
fn ci_pr_non_main_base_ref_is_ineligible_for_push_reuse() {
    let f = CiFixture::new();
    let (base, head) = f.setup_pr_branch("feat/x");
    let out = f.stdout_of(
        "ci-evidence.sh",
        &["--pr-eligible"],
        &[
            ("GITHUB_EVENT_NAME", "pull_request"),
            ("GITHUB_HEAD_REF", "feat/x"),
            ("PR_BASE_REPO", "fixture/project"),
            ("PR_HEAD_REPO", "fixture/project"),
            ("PR_BASE_REF", "develop"),
            ("BASE_SHA", &base),
            ("HEAD_SHA", &head),
        ],
        None,
    );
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
    let out = f.stdout_of(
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
    );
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

    let proof = parse_kv(&f.stdout_of(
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
            &push_kv["rust"],
            "skipped",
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
    let out = f.stdout_of(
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
    );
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
    let out = f.stdout_of(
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
    );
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
    let out = f.stdout_of(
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
    );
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
    let proof = parse_kv(&f.stdout_of(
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
    let out = f.stdout_of(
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
    );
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
    let out = f.stdout_of(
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
    );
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
    let out = f.stdout_of(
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
    );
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
    let out = f.stdout_of(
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
    );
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
    let out = f.stdout_of(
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
    );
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
    let out = f.stdout_of(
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
    );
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
    let out = f.stdout_of(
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
    );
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
    let out = f.stdout_of(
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
    );
    assert_eq!(f.api_counts(), (1, 0));
    insta::assert_snapshot!(out, @r"
    reused=false
    reason=runs-api-error
    ");
}

#[test]
fn ci_packages_scopes_linux_and_macos_invocations_to_selected_crates() {
    let f = CiFixture::new();
    let head = f.edge.commit_main("README.md");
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
    f.stdout_of(
        "ci-macos.sh",
        &[],
        &[
            sel_env[0],
            sel_env[1],
            sel_env[2],
            sel_env[3],
            ("CI_MACOS_EDGE_VERIFIED_SHA", &head),
        ],
        None,
    );
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @r"
    clippy -p instrukt-cli -p instrukt-connector-slack --all-targets --locked -- -D warnings
    test -p instrukt-connector-slack --locked --doc
    nextest archive -p instrukt-cli -p instrukt-connector-slack --locked --archive-file out.tar.zst
    clippy -p instrukt-cli -p instrukt-connector-slack --all-targets --locked -- -D warnings
    nextest run -p instrukt-cli -p instrukt-connector-slack --locked --profile ci
    test -p instrukt-connector-slack --locked --doc
    ");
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
    insta::assert_snapshot!(std::fs::read_to_string(&f.cargo_calls).unwrap(), @"clippy -p instrukt-cli --all-targets --locked -- -D warnings");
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
    clippy --workspace --all-targets --locked -- -D warnings
    test --workspace --locked --doc
    ");
}

#[test]
fn ci_macos_staged_candidate_verification_ignores_selected_packages_without_ci_packages() {
    let f = CiFixture::new();
    let head = f.edge.commit_main("README.md");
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
            ("CI_RUST_MODE", "selected"),
            ("CI_RUST_PACKAGES", "instrukt-cli"),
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
}

#[test]
fn ci_verify_jobs_rejects_absent_partition_record() {
    let f = CiFixture::new();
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
}

#[test]
fn ci_verify_jobs_rejects_failed_changes_job_with_stale_false_outputs() {
    let f = CiFixture::new();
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
fn ci_resolve_edge_discards_partial_outputs_when_selector_failed() {
    let f = CiFixture::new();
    let out = f.stdout_of(
        "ci-changes.sh",
        &["--resolve-edge"],
        &[
            ("SELECT_OUTCOME", "failure"),
            ("SELECT_COMPLETE", "true"),
            ("SELECT_MACOS", "false"),
            ("SELECT_BUILD", "false"),
            ("SELECT_RUST_MODE", "none"),
            ("SELECT_RUST_LIB_MODE", "none"),
        ],
        None,
    );
    insta::assert_snapshot!(out, @r"
    run_macos=true
    run_build=true
    rust_mode=workspace
    rust_lib_mode=workspace
    rust_packages=
    rust_lib_packages=
    ");
}

#[test]
fn edge_selection_skips_macos_and_build_for_docs_only_advance_with_zero_api_calls() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let d = f.edge.commit_main("docs/project/guide.md");
    let sums = edge_pub_sums(&a);
    let out = f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &d),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    );
    assert_eq!(f.api_counts(), (0, 0));
    insta::assert_snapshot!(out, @r"
    run_macos=false
    run_build=false
    rust_mode=none
    rust_lib_mode=none
    rust_packages=
    rust_lib_packages=
    reason=classified
    selection_complete=true
    ");
}

#[test]
fn edge_selection_narrows_macos_after_verified_test_only_ancestor() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let t = f
        .edge
        .commit_main("crates/instrukt-cli/tests/cases/release-installer.rs");
    let d = f.edge.commit_main("docs/project/guide2.md");
    let sums = edge_pub_sums(&a);
    f.set_resp("runs.resp", &serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 201, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" } }]
    }).to_string());
    f.set_resp("jobs-201-1.resp", &serde_json::json!({
        "total_count": 1,
        "jobs": [{ "run_id": 201, "run_attempt": 1, "name": format!("macos / clippy, test, doctests (macos-latest) [{t}]"), "status": "completed", "conclusion": "success" }]
    }).to_string());
    let out = f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &d),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    );
    assert_eq!(f.api_counts(), (1, 1));
    insta::assert_snapshot!(out, @r"
    run_macos=false
    run_build=false
    rust_mode=none
    rust_lib_mode=none
    rust_packages=
    rust_lib_packages=
    reason=narrowed-from-verified-macos
    selection_complete=true
    ");
}

#[test]
fn edge_selection_skips_macos_when_exact_head_is_already_verified() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let b = f
        .edge
        .commit_main("crates/instrukt-connector-slack/src/app-manifest.yaml");
    let sums = edge_pub_sums(&a);
    f.set_resp("runs.resp", &serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 205, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" } }]
    }).to_string());
    f.set_resp("jobs-205-1.resp", &serde_json::json!({
        "total_count": 1,
        "jobs": [{ "run_id": 205, "run_attempt": 1, "name": format!("macos / clippy, test, doctests (macos-latest) [{b}]"), "status": "completed", "conclusion": "success" }]
    }).to_string());
    let out = f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &b),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    );
    assert_eq!(f.api_counts(), (1, 1));
    insta::assert_snapshot!(out, @r"
    run_macos=false
    run_build=true
    rust_mode=none
    rust_lib_mode=none
    rust_packages=
    rust_lib_packages=
    reason=macos-verified-at-head
    selection_complete=true
    ");
}

#[test]
fn edge_selection_stops_edge_history_at_four_candidate_cap() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let t = f
        .edge
        .commit_main("crates/instrukt-cli/tests/cases/release-installer.rs");
    let sums = edge_pub_sums(&a);
    let runs: Vec<_> = (301..=306).map(|id| serde_json::json!({
        "id": id, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" }
    })).collect();
    f.set_resp(
        "runs.resp",
        &serde_json::json!({ "total_count": 6, "workflow_runs": runs }).to_string(),
    );
    for id in 301..=306 {
        f.set_resp(&format!("jobs-{id}-1.resp"), &serde_json::json!({ "total_count": 1, "jobs": [{ "run_id": id, "run_attempt": 1, "name": "prepare", "status": "completed", "conclusion": "success" }] }).to_string());
    }
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &t),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 4));
    assert_eq!(
        (
            kv["run_macos"].as_str(),
            kv["run_build"].as_str(),
            kv["rust_packages"].as_str()
        ),
        ("true", "false", "instrukt-cli")
    );
}

#[test]
fn edge_selection_stops_optional_reads_on_low_rate_limit_allowance() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let t = f
        .edge
        .commit_main("crates/instrukt-cli/tests/cases/release-installer.rs");
    let sums = edge_pub_sums(&a);
    f.set_resp("runs.resp", &format!("HTTP/2 200\r\nX-RateLimit-Remaining: 4\r\n\r\n{}", serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 401, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" } }]
    })));
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &t),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 0));
    assert_eq!(
        (kv["run_macos"].as_str(), kv["rust_packages"].as_str()),
        ("true", "instrukt-cli")
    );
    insta::assert_snapshot!(f.summary(), @r"
    ### CI Evidence Actions Budget (edge_history)
    - charged_requests: 1 (runs: 1, jobs: 0)
    - uncharged_requests: 0
    - allowance: low
    - outcome: low-allowance
    ");
}

#[test]
fn edge_selection_ignores_failed_macos_job_in_edge_history() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let t = f
        .edge
        .commit_main("crates/instrukt-cli/tests/cases/release-installer.rs");
    let d = f.edge.commit_main("docs/project/after-fail.md");
    let sums = edge_pub_sums(&a);
    f.set_resp("runs.resp", &serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 410, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" } }]
    }).to_string());
    f.set_resp("jobs-410-1.resp", &serde_json::json!({
        "total_count": 1,
        "jobs": [{ "run_id": 410, "run_attempt": 1, "name": format!("macos / clippy, test, doctests (macos-latest) [{t}]"), "status": "completed", "conclusion": "failure" }]
    }).to_string());
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &d),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 1));
    assert_eq!(
        (
            kv["run_macos"].as_str(),
            kv["run_build"].as_str(),
            kv["rust_packages"].as_str()
        ),
        ("true", "false", "instrukt-cli")
    );
}

#[test]
fn edge_selection_ignores_foreign_repository_edge_run() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let t = f
        .edge
        .commit_main("crates/instrukt-cli/tests/cases/release-installer.rs");
    let d = f.edge.commit_main("docs/project/after-foreign.md");
    let sums = edge_pub_sums(&a);
    f.set_resp("runs.resp", &serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 411, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "other/fork" } }]
    }).to_string());
    f.set_resp("jobs-411-1.resp", &serde_json::json!({
        "total_count": 1,
        "jobs": [{ "run_id": 411, "run_attempt": 1, "name": format!("macos / clippy, test, doctests (macos-latest) [{t}]"), "status": "completed", "conclusion": "success" }]
    }).to_string());
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &d),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 0));
    assert_eq!(
        (kv["run_macos"].as_str(), kv["rust_packages"].as_str()),
        ("true", "instrukt-cli")
    );
}

#[test]
fn edge_selection_excludes_current_edge_run_from_history() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let t = f
        .edge
        .commit_main("crates/instrukt-cli/tests/cases/release-installer.rs");
    let d = f.edge.commit_main("docs/project/after-self.md");
    let sums = edge_pub_sums(&a);
    f.set_resp("runs.resp", &serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 412, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "success", "repository": { "full_name": "fixture/project" } }]
    }).to_string());
    f.set_resp("jobs-412-1.resp", &serde_json::json!({
        "total_count": 1,
        "jobs": [{ "run_id": 412, "run_attempt": 1, "name": format!("macos / clippy, test, doctests (macos-latest) [{t}]"), "status": "completed", "conclusion": "success" }]
    }).to_string());
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &d),
            ("TAG_SHA", &a),
            ("GITHUB_RUN_ID", "412"),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 0));
    assert_eq!(
        (kv["run_macos"].as_str(), kv["rust_packages"].as_str()),
        ("true", "instrukt-cli")
    );
}

#[test]
fn edge_selection_retains_packages_on_same_head_rerun_after_capacity_cancellation() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let b = f
        .edge
        .commit_main("crates/instrukt-connector-slack/src/app-manifest.yaml");
    let sums = edge_pub_sums(&a);
    f.set_resp("runs.resp", &serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 501, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "cancelled", "repository": { "full_name": "fixture/project" } }]
    }).to_string());
    assert!(f.edge.should_publish(&b, &["--require-head"], &[]));
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &b),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    ));
    assert_eq!(f.api_counts(), (1, 0));
    assert_eq!(
        (
            kv["run_macos"].as_str(),
            kv["run_build"].as_str(),
            kv["rust_packages"].as_str()
        ),
        ("true", "true", "instrukt-cli instrukt-connector-slack")
    );
}

#[test]
fn edge_selection_inherits_unpublished_packages_when_docs_commit_supersedes_cancelled_head() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    f.edge.tag_edge(&a);
    let _b = f
        .edge
        .commit_main("crates/instrukt-connector-slack/src/app-manifest.yaml");
    let c = f.edge.commit_main("docs/project/after-cancel.md");
    let sums = edge_pub_sums(&a);
    f.set_resp("runs.resp", &serde_json::json!({
        "total_count": 1,
        "workflow_runs": [{ "id": 502, "run_attempt": 1, "event": "workflow_run", "status": "completed", "conclusion": "cancelled", "repository": { "full_name": "fixture/project" } }]
    }).to_string());
    let kv = parse_kv(&f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &c),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    ));
    assert_eq!(
        (
            kv["run_macos"].as_str(),
            kv["run_build"].as_str(),
            kv["rust_packages"].as_str()
        ),
        ("true", "true", "instrukt-cli instrukt-connector-slack")
    );
}

#[test]
fn edge_selection_runs_full_workspace_when_edge_tag_is_absent() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("docs/project/only.md");
    let out = f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[("HEAD_SHA", &a), ("TAG_SHA", "")],
        None,
    );
    assert_eq!(f.api_counts(), (0, 0));
    insta::assert_snapshot!(out, @r"
    run_macos=true
    run_build=true
    rust_mode=workspace
    rust_lib_mode=workspace
    rust_packages=
    rust_lib_packages=
    reason=no-published-baseline
    selection_complete=true
    ");
}

#[test]
fn edge_selection_runs_full_workspace_on_same_tag_recovery_with_draft_release() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("docs/project/only.md");
    f.edge.tag_edge(&a);
    let out = f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &a),
            ("TAG_SHA", &a),
            ("GH_RELEASE_STATE", "draft"),
        ],
        None,
    );
    assert_eq!(f.api_counts(), (0, 0));
    insta::assert_snapshot!(out, @r"
    run_macos=true
    run_build=true
    rust_mode=workspace
    rust_lib_mode=workspace
    rust_packages=
    rust_lib_packages=
    reason=unfinished-publication
    selection_complete=true
    ");
}

#[test]
fn edge_selection_runs_full_workspace_when_tag_is_ahead_of_live_checksums() {
    let f = CiFixture::new();
    let a = f.edge.commit_main("README.md");
    let b = f.edge.commit_main("docs/project/only.md");
    f.edge.tag_edge(&b);
    let sums = edge_pub_sums(&a);
    let out = f.stdout_of(
        "ci-changes.sh",
        &["--edge"],
        &[
            ("HEAD_SHA", &b),
            ("TAG_SHA", &b),
            ("GH_RELEASE_STATE", "published"),
            ("GH_SHA256SUMS", &sums),
        ],
        None,
    );
    assert_eq!(f.api_counts(), (0, 0));
    insta::assert_snapshot!(out, @r"
    run_macos=true
    run_build=true
    rust_mode=workspace
    rust_lib_mode=workspace
    rust_packages=
    rust_lib_packages=
    reason=unfinished-publication
    selection_complete=true
    ");
}
