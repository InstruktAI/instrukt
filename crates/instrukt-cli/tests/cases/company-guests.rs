use crate::common;
use common::TestEnv;
use instrukt_core::state_db::rusqlite;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Output;

/// The address the fixture's host box holds, and T3's port on it.
const HOST_ADDRESS: &str = "192.0.2.10";

/// The hypervisor, as the scripts use Lima. A guest is a file holding its
/// status. A command inside a guest runs on this computer with the guest's own
/// home and tools, because a guest is another computer. Whoever starts a login
/// shell there gets a plain one, so this computer's profile stays out of it.
const LIMACTL: &str = r#"#!/bin/sh
cd '[ROOT]/guests' || exit 1
case "$*" in
    'list --quiet') ls ;;
    'list --format {{.Status}} '*) cat "$4" ;;
    'list --format {{.Name}} {{.Status}}') for name in *; do echo "$name $(cat "$name")"; done ;;
    'list --json '*) echo '{"config":{"vmType":"vz","plain":true,"networkOpts":{"hostLoopback":false},"mounts":[]}}' ;;
    'start --tty=false --name='*) name=${3#--name=}; echo Running >"$name" ;;
    'shell --workdir / '*)
        guest=$4
        shift 4
        [ "$2" != -ls ] || set -- bash -s
        exec env GUEST="$guest" HOME='[ROOT]/guest-home' INSTRUKT_HOME='[ROOT]/guest-instrukt' \
            PATH='[ROOT]/guest-bin:[ROOT]/system-tools' "$@" ;;
    *) echo "unexpected: limactl $*" >&2; exit 64 ;;
esac
"#;

/// A vendor's download. An installer puts its tool in the user's bin folder
/// and leaves it signed out, as installing afresh does.
const CURL: &str = r#"#!/bin/sh
for argument in "$@"; do
    case $argument in https://*) url=$argument ;; esac
    out=$argument
done
case $url in
    https://github.com/InstruktAI/instrukt/*) tool=instrukt ;;
    https://tailscale.com/*) tool=tailscale ;;
    https://t3.codes/*) tool=t3 ;;
    https://claude.ai/*) tool=claude ;;
    https://chatgpt.com/codex/*) tool=codex ;;
    *) echo key; exit ;;
esac
cat >"$out" <<INSTALL
mkdir -p "\$HOME/.local/bin" "\$HOME/.$tool"
: >"\$HOME/.$tool/sign-in"
if [ $tool = instrukt ]; then ln -sf '[INSTRUKT]' "\$HOME/.local/bin/instrukt"
else printf '#!/bin/sh\n' >"\$HOME/.local/bin/$tool"; chmod 755 "\$HOME/.local/bin/$tool"; fi
INSTALL
"#;

fn script(file: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(file, text)?;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755))
}

/// A host box on macOS with Lima.
struct HostBox {
    env: TestEnv,
}

impl HostBox {
    fn new() -> std::io::Result<Self> {
        let mut env = TestEnv::new();
        let host = env.path("bin");
        let guest = env.path("guest-bin");
        for folder in [&host, &guest, &env.path("guests"), &env.path("guest-home")] {
            std::fs::create_dir_all(folder)?;
        }
        for tool in ["jq", "perl", "date", "ls", "tee"] {
            let link = env.path(&format!("system-tools/{tool}"));
            std::os::unix::fs::symlink(common::tool_executable(tool), link)?;
        }
        let root = env.path("").display().to_string();
        let write = |bin: &Path, name: &str, text: &str| {
            let text = text
                .replace("[ROOT]", root.trim_end_matches('/'))
                .replace("[INSTRUKT]", env!("CARGO_BIN_EXE_instrukt"));
            script(&bin.join(name), &text)
        };
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_instrukt"), host.join("instrukt"))?;
        write(&host, "uname", "#!/bin/sh\necho Darwin\n")?;
        write(&host, "hostname", "#!/bin/sh\necho host-box\n")?;
        write(&host, "limactl", LIMACTL)?;
        let interfaces = format!("#!/bin/sh\necho 'inet {HOST_ADDRESS} netmask 0xffffff00'\n");
        write(&host, "ifconfig", &interfaces)?;
        // Something on the host box answers on every port asked for.
        write(&host, "nc", "#!/bin/sh\n")?;
        // Every disk has room.
        for computer in [&host, &guest] {
            write(
                computer,
                "df",
                "#!/bin/sh\necho header\necho disk 0 0 99999999\n",
            )?;
        }
        write(&guest, "curl", CURL)?;
        // What reaches the guest's operating system stops here.
        write(
            &guest,
            "sudo",
            "#!/bin/sh\n[ \"$1\" != tee ] && [ \"$1\" != install ] || cat >/dev/null\n",
        )?;
        write(&guest, "id", "#!/bin/sh\necho company\n")?;
        write(&guest, "apt-get", "#!/bin/sh\n")?;
        write(
            &guest,
            "apt-config",
            "#!/bin/sh\necho 'APT::Periodic::Unattended-Upgrade \"1\";'\n",
        )?;
        write(&guest, "dpkg-query", "#!/bin/sh\necho installed\n")?;
        write(&guest, "cloudflared", "#!/bin/sh\n")?;
        write(&guest, "systemctl", "#!/bin/sh\necho running\n")?;
        write(
            &guest,
            "findmnt",
            "#!/bin/sh\necho 'ext4 /dev/vda1 /'\necho 'proc proc /proc'\n",
        )?;
        // Every guest holds the same address on its own network and on its
        // containers' bridge. The one named `sibling` has joined another.
        write(
            &guest,
            "ip",
            "#!/bin/sh\ncase \"$*\" in 'route get 192.168.5.15' | 'route get 172.17.0.1') echo local ;; esac\n[ \"$1\" = -o ] || exit 0\necho '2: eth0 inet 192.168.5.15/24 scope global'\necho '3: docker0 inet 172.17.0.1/16 scope global'\n[ \"$GUEST\" != sibling ] || echo '4: overlay0 inet 198.51.100.7/32 scope global'\n",
        )?;
        // The guest's network: `timeout 5 bash -c CONNECT ADDRESS PORT`. The
        // internet answers, and whatever the test opened.
        write(
            &guest,
            "timeout",
            "#!/bin/sh\ncase $4 in *github.com/443*) exit 0 ;; esac\n[ -e '[ROOT]/reachable' ] && grep -q \"$(cat '[ROOT]/reachable')\" <<TRIED\n$4\nTRIED\n",
        )?;
        env.set_env(
            "PATH",
            &format!("{}:{}", host.display(), env.path("system-tools").display()),
        );
        env.set_env(
            "INSTRUKT_FLEET_STATE",
            &env.path("fleet-state").display().to_string(),
        );
        env.set_env(
            "INSTRUKT_FLEET_MANIFEST",
            &env.path("fleet.json").display().to_string(),
        );
        Ok(Self { env })
    }

    fn run(&self, name: &str, args: &[&str]) -> std::io::Result<Output> {
        let hosting = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hosting");
        self.env
            .command(&common::tool_executable("bash"), self.env.home())
            .arg(hosting.join(name))
            .args(args)
            .output()
    }

    fn provision(&self) -> std::io::Result<Output> {
        self.run(
            "provision-guest.sh",
            &["acme", "--profile", "assistant", "--channel", "edge"],
        )
    }

    /// `instrukt` on the guest, as the company's agents run it there.
    fn guest_instrukt(&self, args: &[&str]) -> String {
        let output = self
            .env
            .instrukt(&self.env.path("guest-home"))
            .env("INSTRUKT_HOME", self.env.path("guest-instrukt"))
            .args(args)
            .assert()
            .success();
        common::stdout(&output)
    }

    fn recorded_alerts(&self) -> rusqlite::Result<i64> {
        rusqlite::Connection::open(self.env.instrukt_home().join("state/instrukt.db"))?.query_row(
            "SELECT COUNT(*) FROM events WHERE name='instrukt.operator.attention_requested'",
            [],
            |row| row.get(0),
        )
    }

    fn check_fleet(&self) -> std::io::Result<String> {
        let output = self.run("fleet-smoke.sh", &[])?;
        assert!(
            output.status.success(),
            "{}{}",
            text(&output.stdout),
            text(&output.stderr)
        );
        Ok(text(&output.stdout))
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

// spec: project/instrukt/spec/feature/distribution/company-guests UC-CG1
#[test]
fn a_repeated_guest_setup_keeps_what_the_company_changed() {
    let host = HostBox::new().unwrap();
    std::fs::write(host.env.path("guests/sibling"), "Running\n").unwrap();

    let first = host.provision().unwrap();

    assert!(first.status.success(), "{}", text(&first.stderr));
    insta::assert_snapshot!(host.env.normalized_bytes(&first.stdout), @"
    install tailscale
    install instrukt
    [TMP]/guest-instrukt/instrukt.yaml: created
    install t3
    install claude
    install codex
    pass: no host folder is mounted
    pass: no host socket is exposed
    pass: 192.0.2.10:3773 does not answer
    pass: host.lima.internal:3773 does not answer
    skip: 172.17.0.1:22 is this guest's own address
    skip: 172.17.0.1:3773 is this guest's own address
    skip: 192.168.5.15:22 is this guest's own address
    skip: 192.168.5.15:3773 is this guest's own address
    pass: 198.51.100.7:22 does not answer
    pass: 198.51.100.7:3773 does not answer
    pass: systemd is running
    pass: no Docker daemon is installed
    isolation proven for this assistant guest
    ");
    for tool in ["instrukt", "t3", "claude", "codex"] {
        let installed = host.env.path(&format!("guest-home/.local/bin/{tool}"));
        assert!(installed.exists(), "{tool} is missing on the guest");
    }
    let settings = || -> serde_json::Value {
        serde_json::from_str(&host.guest_instrukt(&["config", "get", "--global", "--json"]))
            .unwrap()
    };
    assert_eq!(settings()["installation"]["guest"], true);

    let revision = host.guest_instrukt(&["config", "get", "--global", "--revision"]);
    host.guest_instrukt(&[
        "config",
        "patch",
        "--global",
        "--revision",
        revision.trim(),
        "--yaml",
        "channel: stable",
    ]);
    let kept = [
        ("guest-instrukt/instrukt.yaml", None),
        ("guest-instrukt/secrets.env", Some("COMPANY_TOKEN=kept\n")),
        ("guest-home/.claude/sign-in", Some("signed in\n")),
    ]
    .map(|(relative, contents)| {
        let file = host.env.path(relative);
        if let Some(contents) = contents {
            std::fs::write(&file, contents).unwrap();
        }
        let before = std::fs::read(&file).unwrap();
        (file, before)
    });

    let second = host.provision().unwrap();

    assert!(second.status.success(), "{}", text(&second.stderr));
    insta::assert_snapshot!(host.env.normalized_bytes(&second.stdout), @"
    pass: no host folder is mounted
    pass: no host socket is exposed
    pass: 192.0.2.10:3773 does not answer
    pass: host.lima.internal:3773 does not answer
    skip: 172.17.0.1:22 is this guest's own address
    skip: 172.17.0.1:3773 is this guest's own address
    skip: 192.168.5.15:22 is this guest's own address
    skip: 192.168.5.15:3773 is this guest's own address
    pass: 198.51.100.7:22 does not answer
    pass: 198.51.100.7:3773 does not answer
    pass: systemd is running
    pass: no Docker daemon is installed
    isolation proven for this assistant guest
    ");
    for (file, before) in kept {
        assert_eq!(std::fs::read(&file).unwrap(), before, "{}", file.display());
    }
}

// spec: project/instrukt/spec/feature/distribution/company-guests UC-CG2
#[test]
fn a_guest_that_reaches_its_host_is_refused_company_secrets() {
    let host = HostBox::new().unwrap();
    std::fs::write(host.env.path("reachable"), format!("{HOST_ADDRESS}/3773")).unwrap();

    let output = host.provision().unwrap();

    assert!(!output.status.success());
    insta::assert_snapshot!(
        host.env
            .normalized_text(&format!("{}{}", text(&output.stdout), text(&output.stderr))),
        @"
        install tailscale
        install instrukt
        [TMP]/guest-instrukt/instrukt.yaml: created
        install t3
        install claude
        install codex
        pass: no host folder is mounted
        pass: no host socket is exposed
        FAIL: 192.0.2.10:3773 answers from this guest
        pass: host.lima.internal:3773 does not answer
        pass: systemd is running
        pass: no Docker daemon is installed
        bootstrap-guest: isolation is not proven (1 failed); admit no company secret
        "
    );
}

// spec: project/instrukt/spec/feature/distribution/company-guests UC-CG3
#[test]
fn a_stopped_guest_alerts_the_operator_once_until_it_stops_again() {
    let host = HostBox::new().unwrap();
    std::fs::create_dir_all(host.env.instrukt_home()).unwrap();
    std::fs::write(
        host.env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let guest = |slug: &str, suspended: Option<&str>| {
        let mut entry = serde_json::json!({
            "slug": slug, "environmentId": format!("environment-{slug}"), "ring": "customer",
            "host": "host-box", "profile": "assistant", "backupKey": "vault item",
        });
        if let Some(reason) = suspended {
            entry["suspended"] = reason.into();
        }
        entry
    };
    let manifest = serde_json::json!({
        "guests": [guest("acme", None), guest("works", None), guest("paused", Some("billing"))],
    });
    std::fs::write(host.env.path("fleet.json"), manifest.to_string()).unwrap();
    let status = |slug: &str, status: &str| {
        std::fs::write(
            host.env.path(&format!("guests/{slug}")),
            format!("{status}\n"),
        )
        .unwrap();
    };
    status("works", "Running");
    status("paused", "Stopped");
    // The operator's links, and each running guest's own backup standing.
    script(
        &host.env.path("runtime-bin/t3"),
        "#!/bin/sh\necho '[{\"environmentId\":\"environment-acme\",\"status\":\"reachable\"},{\"environmentId\":\"environment-works\",\"status\":\"reachable\"}]'\n",
    ).unwrap();
    script(
        &host.env.path("guest-bin/instrukt"),
        "#!/bin/sh\necho '{\"backup\":{\"standing\":\"ok\",\"stale\":false}}'\n",
    )
    .unwrap();
    // Each reading of the clock is ten minutes after the one before.
    let clock = host.env.path("clock");
    std::fs::write(&clock, "1893920400\n").unwrap();
    script(
        &host.env.path("bin/date"),
        &format!(
            "#!/bin/sh\nread -r now <'{0}'\necho $((now + 600)) | tee '{0}'\n",
            clock.display()
        ),
    )
    .unwrap();

    status("acme", "Stopped");
    insta::assert_snapshot!(host.check_fleet().unwrap(), @"Fleet check: guest acme is not running");
    host.check_fleet().unwrap();
    assert_eq!(host.recorded_alerts().unwrap(), 1);

    status("acme", "Running");
    insta::assert_snapshot!(host.check_fleet().unwrap(), @"");
    assert_eq!(host.recorded_alerts().unwrap(), 1);

    status("acme", "Stopped");
    host.check_fleet().unwrap();
    assert_eq!(host.recorded_alerts().unwrap(), 2);
}
