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
