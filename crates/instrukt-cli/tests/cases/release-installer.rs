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
