use crate::common;
use age::secrecy::ExposeSecret as _;
use anyhow::{Context as _, Result, anyhow};
use common::TestEnv;
use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
use instrukt_core::fsx::LockGuard;
use instrukt_core::state_db::rusqlite::Connection;
use instrukt_test_support::s3::FakeS3;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

const SYSTEMCTL_STUB: &str = r#"#!/bin/sh
set -eu
state='[ROOT]/systemd-state'
mkdir -p "$state"
case "${1:-}" in
    daemon-reload) exit 0 ;;
    enable) shift; [ "${1:-}" != --now ] || shift; : >"$state/$1.active" ;;
    disable) shift; [ "${1:-}" != --now ] || shift; rm -f "$state/$1.active" ;;
    stop) rm -f "$state/$2.active" ;;
    is-active) shift; [ "${1:-}" != --quiet ] || shift; [ -f "$state/$1.active" ] ;;
    *) exit 0 ;;
esac
"#;

const SYSTEMD_CREDS_STUB: &str = r#"#!/usr/bin/env python3
import hashlib, json, os, sys
from pathlib import Path

host_key = Path(os.environ["TEST_HOST_CRED_KEY"]).read_text().strip()
args = sys.argv[1:]
verb, name, pos, i = args[0], "", [], 1
while i < len(args):
    a = args[i]
    if a.startswith("--name="): name = a.split("=", 1)[1]
    elif a.startswith("--with-key="): pass
    elif a == "--name": i += 1; name = args[i]
    else: pos.append(a)
    i += 1
tag = hashlib.sha256((host_key + ":" + name).encode()).hexdigest()
if verb == "encrypt":
    payload = json.dumps({"tag": tag, "name": name, "data": Path(pos[0]).read_bytes().hex()}).encode()
    Path(pos[1]).write_bytes(payload)
elif verb == "decrypt":
    doc = json.loads(Path(pos[0]).read_bytes())
    if doc["tag"] != tag or doc["name"] != name:
        sys.stderr.write("systemd-creds: host key mismatch\n")
        sys.exit(1)
    Path(pos[1]).write_bytes(bytes.fromhex(doc["data"]))
else:
    sys.exit(2)
"#;

const AGE_KEYGEN_FALLBACK: &str = r##"#!/usr/bin/env python3
import hashlib, secrets, sys
from pathlib import Path

args = [a for a in sys.argv[1:] if a != "-pq=false"]
if args and args[0] == "-y":
    for line in Path(args[1]).read_text().splitlines():
        if line.startswith("AGE-SECRET-KEY-1"):
            print("age1" + hashlib.sha256(line.strip().encode()).hexdigest()[:58])
            sys.exit(0)
    sys.exit(1)
out = args[1] if len(args) >= 2 and args[0] == "-o" else None
sec = "AGE-SECRET-KEY-1" + secrets.token_hex(32).upper()
pub = "age1" + hashlib.sha256(sec.encode()).hexdigest()[:58]
content = f"# public key: {pub}\n{sec}\n"
if out: Path(out).write_text(content)
else: sys.stdout.write(content)
"##;

const AGE_FALLBACK: &str = r#"#!/usr/bin/env python3
import hashlib, json, sys
from pathlib import Path

args, decrypt, recipients, identities, out, pos, i = sys.argv[1:], False, [], [], None, [], 0
while i < len(args):
    a = args[i]
    if a == "-d": decrypt = True
    elif a == "-r": i += 1; recipients.append(args[i])
    elif a == "-i": i += 1; identities.append(args[i])
    elif a == "-o": i += 1; out = args[i]
    else: pos.append(a)
    i += 1
if not decrypt:
    data = Path(pos[0]).read_bytes() if pos else sys.stdin.buffer.read()
    mask = hashlib.sha256(("|".join(sorted(recipients))).encode()).digest()
    cipher = bytes(b ^ mask[idx % len(mask)] for idx, b in enumerate(data))
    blob = json.dumps({"recipients": sorted(recipients), "cipher": cipher.hex()}).encode()
    if out: Path(out).write_bytes(blob)
    else: sys.stdout.buffer.write(blob)
else:
    blob = json.loads((Path(pos[0]).read_bytes() if pos else sys.stdin.buffer.read()))
    pubs = {
        "age1" + hashlib.sha256(line.strip().encode()).hexdigest()[:58]
        for p in identities for line in Path(p).read_text().splitlines()
        if line.startswith("AGE-SECRET-KEY-1")
    }
    if not (pubs & set(blob["recipients"])):
        sys.stderr.write("age: no identity matched any of the recipients\n")
        sys.exit(1)
    mask = hashlib.sha256(("|".join(sorted(blob["recipients"]))).encode()).digest()
    plain = bytes(b ^ mask[idx % len(mask)] for idx, b in enumerate(bytes.fromhex(blob["cipher"])))
    if out: Path(out).write_bytes(plain)
    else: sys.stdout.buffer.write(plain)
"#;

const SYNTHETIC_APP: &str = r#"#!/usr/bin/env bash
set -euo pipefail
cmd=$1
erp=$(cat "$INSTRUKT_APP_CREDENTIALS_DIR/erp_token")
oauth=$(cat "$INSTRUKT_APP_CREDENTIALS_DIR/oauth_grant")
mode=$(jq -r '.mode // "ok"' "$INSTRUKT_APP_CONFIG_FILE")
target_dir=$(jq -r '.external_dir // ""' "$INSTRUKT_APP_CONFIG_FILE")
state_ver=$(jq -r '.state_ver // 1' "$INSTRUKT_APP_CONFIG_FILE")

case "$cmd" in
  check)
    if [[ $mode == fail-check ]]; then
      echo '{"schema_version":1,"status":"failed","failure_class":"config_error","retryable":false,"state_schema_version":1,"state_dirty":false}' >"$INSTRUKT_APP_RESULT_FILE"
      exit 20
    fi
    if [[ $mode == rotate-on-check ]]; then
      printf 'rotated-on-check' >"$INSTRUKT_APP_CREDENTIAL_UPDATES_DIR/oauth_grant"
    fi
    echo "dirty-from-check" >"$INSTRUKT_APP_STATE_DIR/check-leak.txt"
    printf '{"schema_version":1,"status":"ok","failure_class":"none","retryable":false,"state_schema_version":%s,"state_dirty":false}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
    ;;
  preview)
    if [[ $mode == rotate-on-preview ]]; then
      printf 'rotated-on-preview' >"$INSTRUKT_APP_CREDENTIAL_UPDATES_DIR/oauth_grant"
    fi
    echo "dirty-from-preview" >"$INSTRUKT_APP_STATE_DIR/preview-leak.txt"
    printf '{"schema_version":1,"status":"ok","failure_class":"none","retryable":false,"state_schema_version":%s,"state_dirty":false}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
    ;;
  migrate)
    printf '{"schema_version":%s,"migrated":true}\n' "$state_ver" >"$INSTRUKT_APP_STATE_DIR/migrated.json"
    printf '{"schema_version":1,"status":"ok","failure_class":"none","retryable":false,"state_schema_version":%s,"state_dirty":true}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
    ;;
  run)
    if [[ $mode == slow-lock ]]; then
      log=$(jq -r '.lock_log' "$INSTRUKT_APP_CONFIG_FILE")
      echo "enter:$INSTRUKT_APP_VERSION" >>"$log"
      sleep 1
      echo "exit:$INSTRUKT_APP_VERSION" >>"$log"
    fi
    if [[ $mode == fail-with-secrets ]]; then
      printf 'rotated-during-failure' >"$INSTRUKT_APP_CREDENTIAL_UPDATES_DIR/oauth_grant"
      printf 'SENSITIVE_TITLE_Payroll_Alice_TOKEN_%s_GRANT_%s\n' "$erp" "$oauth" >&2
      echo '{"schema_version":1,"status":"failed","failure_class":"provider_error","retryable":true,"state_schema_version":1,"state_dirty":false}' >"$INSTRUKT_APP_RESULT_FILE"
      exit 10
    fi
    runs=0
    if [[ -f "$INSTRUKT_APP_STATE_DIR/cursor.json" ]]; then
      runs=$(jq -r '.runs' "$INSTRUKT_APP_STATE_DIR/cursor.json")
    fi
    runs=$((runs + 1))
    jq -n --argjson runs "$runs" --arg oauth "$oauth" --arg erp "$erp" --arg ver "$INSTRUKT_APP_VERSION" --arg comp "$INSTRUKT_APP_COMPANY" \
      '{runs:$runs, oauth:$oauth, erp:$erp, version:$ver, company:$comp}' >"$INSTRUKT_APP_STATE_DIR/cursor.json"
    if [[ -n $target_dir ]]; then
      echo "owned:$INSTRUKT_APP_COMPANY:$INSTRUKT_APP_NAME" >"$target_dir/owned-$INSTRUKT_APP_COMPANY-$INSTRUKT_APP_NAME.txt"
    fi
    printf '{"schema_version":1,"status":"ok","failure_class":"none","retryable":false,"state_schema_version":%s,"state_dirty":true}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
    ;;
  cleanup)
    if [[ -n $target_dir ]]; then
      rm -f "$target_dir/owned-$INSTRUKT_APP_COMPANY-$INSTRUKT_APP_NAME.txt"
    fi
    printf '{"schema_version":1,"status":"ok","failure_class":"none","retryable":false,"state_schema_version":%s,"state_dirty":false}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
    ;;
esac
"#;

fn write_exec(path: &Path, content: &str) -> Result<()> {
    std::fs::write(path, content)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn sha256_hex(path: &Path) -> Result<String> {
    let out = if Command::new("sha256sum").arg("--version").output().is_ok() {
        Command::new("sha256sum").arg(path).output()?
    } else {
        Command::new("shasum")
            .args(["-a", "256"])
            .arg(path)
            .output()?
    };
    if !out.status.success() {
        return Err(anyhow!("sha256 failed"));
    }
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("empty sha256 output"))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn path_str(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| anyhow!("non-utf8 path: {}", path.display()))
}

struct GuestFixture {
    env: TestEnv,
    bin_dir: PathBuf,
    host_cred_key: PathBuf,
    recovery_key: PathBuf,
    recovery_pub: String,
}

impl GuestFixture {
    fn new() -> Result<Self> {
        let mut env = TestEnv::new();
        let bin_dir = env.path("bin");
        for dir in [
            &bin_dir,
            &env.path("install-root"),
            &env.path("etc-root"),
            &env.path("systemd-dir"),
            &env.path("run-root"),
            &env.instrukt_home().join("state"),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(
            env.instrukt_home().join("instrukt.yaml"),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{}}\n"),
        )?;
        std::fs::write(
            env.instrukt_home().join("secrets.env"),
            "GLOBAL_SECRET=host-global-secret\n",
        )?;
        std::fs::set_permissions(
            env.instrukt_home().join("secrets.env"),
            std::fs::Permissions::from_mode(0o600),
        )?;

        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_instrukt"), bin_dir.join("instrukt"))?;
        let root = env.path("").display().to_string();
        write_exec(
            &bin_dir.join("systemctl"),
            &SYSTEMCTL_STUB.replace("[ROOT]", root.trim_end_matches('/')),
        )?;
        write_exec(&bin_dir.join("systemd-creds"), SYSTEMD_CREDS_STUB)?;

        let real_age = Command::new("age").arg("--version").output().is_ok()
            && Command::new("age-keygen").arg("--version").output().is_ok();
        if !real_age {
            write_exec(&bin_dir.join("age"), AGE_FALLBACK)?;
            write_exec(&bin_dir.join("age-keygen"), AGE_KEYGEN_FALLBACK)?;
        }

        let host_cred_key = env.path("host-credential.secret");
        std::fs::write(&host_cred_key, "guest-host-key-v1\n")?;

        let recovery_key = env.path("off-guest-recovery.key");
        let recovery_pub = if real_age {
            let id = age::x25519::Identity::generate();
            std::fs::write(
                &recovery_key,
                format!("{}\n", id.to_string().expose_secret()),
            )?;
            id.to_public().to_string()
        } else {
            let kg = Command::new(bin_dir.join("age-keygen"))
                .args(["-o", path_str(&recovery_key)?])
                .output()?;
            if !kg.status.success() {
                return Err(anyhow!("age-keygen failed"));
            }
            let pub_out = Command::new(bin_dir.join("age-keygen"))
                .args(["-y", path_str(&recovery_key)?])
                .output()?;
            text(&pub_out.stdout).trim().to_owned()
        };
        std::fs::set_permissions(&recovery_key, std::fs::Permissions::from_mode(0o600))?;

        let base_path = std::env::var("PATH").unwrap_or_default();
        env.set_env("PATH", &format!("{}:{base_path}", bin_dir.display()));
        env.set_env("TEST_HOST_CRED_KEY", &host_cred_key.display().to_string());
        env.set_env(
            "INSTRUKT_APP_INSTALL_ROOT",
            &env.path("install-root").display().to_string(),
        );
        env.set_env(
            "INSTRUKT_APP_ETC_ROOT",
            &env.path("etc-root").display().to_string(),
        );
        env.set_env(
            "INSTRUKT_APP_SYSTEMD_DIR",
            &env.path("systemd-dir").display().to_string(),
        );
        env.set_env(
            "INSTRUKT_APP_RUN_ROOT",
            &env.path("run-root").display().to_string(),
        );

        Ok(Self {
            env,
            bin_dir,
            host_cred_key,
            recovery_key,
            recovery_pub,
        })
    }

    fn setup_company(&self, company: &str) -> Result<()> {
        let dir = self.env.instrukt_home().join("companies").join(company);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join("company.yaml"),
            format!("schema_version: 7\ncompany: {company}\n"),
        )?;
        std::fs::write(
            dir.join("secrets.env"),
            format!("COMPANY_MCP_SECRET={company}-mcp-token\n"),
        )?;
        std::fs::set_permissions(
            dir.join("secrets.env"),
            std::fs::Permissions::from_mode(0o600),
        )?;
        Ok(())
    }

    fn write_declaration(
        &self,
        company: &str,
        app: &str,
        pkg: &str,
        version: &str,
        sha256: &str,
        config_json: &str,
    ) -> Result<()> {
        let app_dir = self
            .env
            .instrukt_home()
            .join("companies")
            .join(company)
            .join("apps")
            .join(app);
        std::fs::create_dir_all(&app_dir)?;
        std::fs::write(app_dir.join("config.json"), config_json)?;
        let decl = serde_json::json!({
            "schema_version": 1,
            "app": app,
            "package": pkg,
            "enabled": true,
            "release": { "version": version, "sha256": sha256 },
            "config_file": "config.json",
            "schedule": {
                "on_boot_sec": "1min",
                "on_unit_active_sec": "5min",
                "timeout_sec": 30,
                "stale_after_sec": 300
            },
            "credentials": [
                { "name": "erp_token", "renewable": false },
                { "name": "oauth_grant", "renewable": true }
            ]
        });
        std::fs::write(app_dir.join("app.json"), decl.to_string())?;
        Ok(())
    }

    fn build_package_tarball(
        &self,
        name: &str,
        version: &str,
        state_ver: u32,
        min_rb: u32,
        commands: &[&str],
    ) -> Result<(PathBuf, String)> {
        let stage = self.env.path(&format!("pkg-src-{name}"));
        let bin = stage.join("bin");
        std::fs::create_dir_all(&bin)?;
        let manifest = serde_json::json!({
            "schema_version": 1,
            "package": "syn-pub",
            "version": version,
            "runtime": { "kind": "executable", "entrypoint": "bin/app" },
            "state_schema_version": state_ver,
            "min_rollback_state_version": min_rb,
            "commands": commands,
            "credentials": [
                { "name": "erp_token", "required": true, "renewable": false },
                { "name": "oauth_grant", "required": true, "renewable": true }
            ]
        });
        std::fs::write(stage.join("app-package.json"), manifest.to_string())?;
        write_exec(&bin.join("app"), SYNTHETIC_APP)?;
        let archive = self.env.path(&format!("{name}.tar.gz"));
        let tar = Command::new("tar")
            .args(["-czf", path_str(&archive)?, "-C", path_str(&stage)?, "."])
            .output()?;
        if !tar.status.success() {
            return Err(anyhow!("tar failed: {}", text(&tar.stderr)));
        }
        let sha = sha256_hex(&archive)?;
        Ok((archive, sha))
    }

    fn guest_app(&self, args: &[&str]) -> Result<Output> {
        let hosting = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hosting");
        Ok(self
            .env
            .command(&common::tool_executable("bash"), self.env.home())
            .arg(hosting.join("guest-app.sh"))
            .args(args)
            .output()?)
    }

    fn guest_app_with_stdin(&self, args: &[&str], input: &str) -> Result<Output> {
        let hosting = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hosting");
        let mut child = self
            .env
            .command(&common::tool_executable("bash"), self.env.home())
            .arg(hosting.join("guest-app.sh"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .context("child stdin missing")?
            .write_all(input.as_bytes())?;
        Ok(child.wait_with_output()?)
    }

    fn init_and_load_creds(&self, company: &str, app: &str, erp: &str, grant: &str) -> Result<()> {
        let out = self.guest_app(&[
            "init-custody",
            "--company",
            company,
            "--app",
            app,
            "--recovery-recipient",
            &self.recovery_pub,
        ])?;
        if !out.status.success() {
            return Err(anyhow!("init-custody failed: {}", text(&out.stderr)));
        }
        for (slot, val) in [("erp_token", erp), ("oauth_grant", grant)] {
            let set = self.guest_app_with_stdin(
                &[
                    "credential",
                    "set",
                    "--company",
                    company,
                    "--app",
                    app,
                    "--slot",
                    slot,
                ],
                val,
            )?;
            if !set.status.success() {
                return Err(anyhow!("credential set failed: {}", text(&set.stderr)));
            }
        }
        Ok(())
    }

    fn deploy(
        &self,
        company: &str,
        app: &str,
        archive: &Path,
        sha: &str,
        migrate: bool,
    ) -> Result<Output> {
        let mut args = vec![
            "deploy",
            "--company",
            company,
            "--app",
            app,
            "--archive",
            path_str(archive)?,
            "--sha256",
            sha,
        ];
        if migrate {
            args.push("--allow-migrate");
        }
        self.guest_app(&args)
    }

    fn recorded_alerts(&self) -> Result<Vec<(String, String)>> {
        let conn = Connection::open(self.env.instrukt_home().join("state/instrukt.db"))?;
        let mut stmt = conn.prepare(
            "SELECT payload FROM events WHERE name='instrukt.operator.attention_requested' ORDER BY rowid",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let v: serde_json::Value = serde_json::from_str(&row?)?;
            out.push((
                v["episode"].as_str().unwrap_or("").to_owned(),
                v["summary"].as_str().unwrap_or("").to_owned(),
            ));
        }
        Ok(out)
    }
}

// spec: project/instrukt/spec/feature/distribution/company-guest-applications UC-GA1
#[test]
fn deploy_validates_upgrades_and_safely_rolls_back_pinned_guest_app() -> Result<()> {
    let f = GuestFixture::new()?;
    f.setup_company("acme")?;
    f.init_and_load_creds("acme", "sync-app", "erp-v1", "grant-v1")?;

    let (arch_v1, sha_v1) =
        f.build_package_tarball("v1", "1.0.0", 1, 1, &["check", "preview", "run", "cleanup"])?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.0",
        &sha_v1,
        r#"{"mode":"ok"}"#,
    )?;

    // Wrong digest rejected BEFORE extraction.
    assert!(
        !f.deploy("acme", "sync-app", &arch_v1, &"0".repeat(64), false)?
            .status
            .success()
    );

    // Unsafe symlink entry in archive rejected BEFORE extraction.
    let evil_dir = f.env.path("evil-pkg");
    std::fs::create_dir_all(&evil_dir)?;
    std::os::unix::fs::symlink("/etc/passwd", evil_dir.join("escape"))?;
    let evil_arch = f.env.path("evil.tar.gz");
    assert!(
        Command::new("tar")
            .args([
                "-czf",
                path_str(&evil_arch)?,
                "-C",
                path_str(&evil_dir)?,
                "."
            ])
            .status()?
            .success()
    );
    let evil_sha = sha256_hex(&evil_arch)?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.0",
        &evil_sha,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        !f.deploy("acme", "sync-app", &evil_arch, &evil_sha, false)?
            .status
            .success()
    );

    // Valid deploy v1.0.0 succeeds and activates timer.
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.0",
        &sha_v1,
        r#"{"mode":"ok"}"#,
    )?;
    let dep1 = f.deploy("acme", "sync-app", &arch_v1, &sha_v1, false)?;
    assert!(dep1.status.success(), "{}", text(&dep1.stderr));
    assert!(
        f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );

    // Failed staged validation for v1.1.0 leaves v1.0.0 running and discards staging.
    let (arch_bad, sha_bad) =
        f.build_package_tarball("v1_1_bad", "1.1.0", 1, 1, &["check", "run"])?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.1.0",
        &sha_bad,
        r#"{"mode":"fail-check"}"#,
    )?;
    assert!(
        !f.deploy("acme", "sync-app", &arch_bad, &sha_bad, false)?
            .status
            .success()
    );
    let st: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    assert_eq!(st["standing"]["active_version"], "1.0.0");
    assert_eq!(st["timer_active"], true);

    // Compatible upgrade rotating oauth_grant during check, then safe rollback preserves rotated grant.
    let (arch_v1_1, sha_v1_1) =
        f.build_package_tarball("v1_1_ok", "1.1.0", 1, 1, &["check", "run"])?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.1.0",
        &sha_v1_1,
        r#"{"mode":"rotate-on-check"}"#,
    )?;
    let dep_ok = f.deploy("acme", "sync-app", &arch_v1_1, &sha_v1_1, false)?;
    assert!(dep_ok.status.success(), "{}", text(&dep_ok.stderr));

    let rb = f.guest_app(&["rollback", "--company", "acme", "--app", "sync-app"])?;
    assert!(rb.status.success(), "{}", text(&rb.stderr));
    assert!(
        f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    let cursor: serde_json::Value = serde_json::from_slice(&std::fs::read(
        f.env
            .instrukt_home()
            .join("companies/acme/.instrukt/apps/sync-app/state/cursor.json"),
    )?)?;
    assert_eq!(cursor["version"], "1.0.0");
    assert_eq!(cursor["oauth"], "rotated-on-check");

    // State-advancing upgrade v2.0.0 requires --allow-migrate, and rollback to v1.0.0 is refused.
    let (arch_v2, sha_v2) =
        f.build_package_tarball("v2", "2.0.0", 2, 2, &["check", "run", "migrate"])?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "2.0.0",
        &sha_v2,
        r#"{"mode":"ok","state_ver":2}"#,
    )?;
    assert!(
        !f.deploy("acme", "sync-app", &arch_v2, &sha_v2, false)?
            .status
            .success()
    );
    let dep_v2 = f.deploy("acme", "sync-app", &arch_v2, &sha_v2, true)?;
    assert!(dep_v2.status.success(), "{}", text(&dep_v2.stderr));
    assert!(
        !f.guest_app(&["rollback", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/distribution/company-guest-applications UC-GA2
#[test]
fn exclusive_lock_serializes_runs_and_preserves_rotated_grants_while_check_and_preview_keep_state_clean()
-> Result<()> {
    let f = GuestFixture::new()?;
    f.setup_company("acme")?;
    f.init_and_load_creds("acme", "sync-app", "erp-secret", "grant-initial")?;

    let lock_log = f.env.path("lock-order.log");
    let cfg = serde_json::json!({"mode": "slow-lock", "lock_log": lock_log.display().to_string()})
        .to_string();
    let (arch, sha) =
        f.build_package_tarball("excl", "1.0.0", 1, 1, &["check", "preview", "run"])?;
    f.write_declaration("acme", "sync-app", "syn-pub", "1.0.0", &sha, &cfg)?;
    assert!(
        f.deploy("acme", "sync-app", &arch, &sha, false)?
            .status
            .success()
    );

    let hosting = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hosting/guest-app.sh");
    let mut c1 = f
        .env
        .command(&common::tool_executable("bash"), f.env.home())
        .args([
            path_str(&hosting)?,
            "run",
            "--company",
            "acme",
            "--app",
            "sync-app",
        ])
        .spawn()?;
    std::thread::sleep(Duration::from_millis(150));
    let mut c2 = f
        .env
        .command(&common::tool_executable("bash"), f.env.home())
        .args([
            path_str(&hosting)?,
            "run",
            "--company",
            "acme",
            "--app",
            "sync-app",
            "--manual",
        ])
        .spawn()?;
    assert!(c1.wait()?.success());
    assert!(c2.wait()?.success());
    let events: Vec<String> = std::fs::read_to_string(&lock_log)?
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        events,
        vec!["enter:1.0.0", "exit:1.0.0", "enter:1.0.0", "exit:1.0.0"]
    );

    // Preview rotates renewable grant while discarding state mutations.
    let (arch_prev, sha_prev) =
        f.build_package_tarball("prev-rot", "1.0.1", 1, 1, &["check", "preview", "run"])?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.1",
        &sha_prev,
        r#"{"mode":"rotate-on-preview"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_prev, &sha_prev, false)?
            .status
            .success()
    );
    assert!(
        f.guest_app(&["preview", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    let state_dir = f
        .env
        .instrukt_home()
        .join("companies/acme/.instrukt/apps/sync-app/state");
    assert!(!state_dir.join("preview-leak.txt").exists());
    assert!(!state_dir.join("check-leak.txt").exists());

    // Failing run ALSO persists rotated grant immediately.
    let (arch_fail, sha_fail) =
        f.build_package_tarball("fail-rot", "1.0.2", 1, 1, &["check", "preview", "run"])?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.2",
        &sha_fail,
        r#"{"mode":"fail-with-secrets"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_fail, &sha_fail, false)?
            .status
            .success()
    );
    assert!(
        !f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );

    assert!(
        f.guest_app(&["rollback", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    assert!(
        f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    let cursor: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state_dir.join("cursor.json"))?)?;
    assert_eq!(cursor["oauth"], "rotated-during-failure");
    assert_eq!(cursor["runs"], 3);
    Ok(())
}

// spec: project/instrukt/spec/feature/distribution/company-guest-applications UC-GA3
#[test]
fn two_synthetic_companies_stay_isolated_and_recover_state_and_credentials_via_home_backup_restore()
-> Result<()> {
    let s3 = FakeS3::start()?;
    let backup_id = age::x25519::Identity::generate();
    let backup_pub = backup_id.to_public().to_string();

    let alpha = GuestFixture::new()?;
    let beta = GuestFixture::new()?;
    let alpha_rebuilt = GuestFixture::new()?;

    let write_backup_cfg = |g: &GuestFixture| -> Result<()> {
        std::fs::write(
            g.env.instrukt_home().join("instrukt.yaml"),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{}}\nbackup:\n  endpoint: {}\n  region: auto\n  bucket: guest-backups\n  access_key_id: ${{BACKUP_KEY}}\n  secret_access_key: ${{BACKUP_SEC}}\n  age_recipient: {backup_pub}\n  keep: 3\n",
                s3.endpoint()
            ),
        )?;
        std::fs::write(
            g.env.instrukt_home().join("secrets.env"),
            "BACKUP_KEY=ak-test\nBACKUP_SEC=sk-test\n",
        )?;
        std::fs::set_permissions(
            g.env.instrukt_home().join("secrets.env"),
            std::fs::Permissions::from_mode(0o600),
        )?;
        Ok(())
    };

    for (guest, slug, token) in [
        (&alpha, "alpha", "alpha-only-token"),
        (&beta, "beta", "beta-only-token"),
    ] {
        guest.setup_company(slug)?;
        write_backup_cfg(guest)?;
        guest.init_and_load_creds(slug, "cal-pub", token, &format!("grant-{slug}"))?;
        let (arch, sha) = guest.build_package_tarball(slug, "1.0.0", 1, 1, &["check", "run"])?;
        guest.write_declaration(
            slug,
            "cal-pub",
            "syn-pub",
            "1.0.0",
            &sha,
            r#"{"mode":"ok"}"#,
        )?;
        assert!(
            guest
                .deploy(slug, "cal-pub", &arch, &sha, false)?
                .status
                .success()
        );
        assert!(
            guest
                .guest_app(&["run", "--company", slug, "--app", "cal-pub"])?
                .status
                .success()
        );
    }

    let alpha_cursor: serde_json::Value = serde_json::from_slice(&std::fs::read(
        alpha
            .env
            .instrukt_home()
            .join("companies/alpha/.instrukt/apps/cal-pub/state/cursor.json"),
    )?)?;
    let beta_cursor: serde_json::Value = serde_json::from_slice(&std::fs::read(
        beta.env
            .instrukt_home()
            .join("companies/beta/.instrukt/apps/cal-pub/state/cursor.json"),
    )?)?;
    assert_eq!(alpha_cursor["company"], "alpha");
    assert_eq!(alpha_cursor["erp"], "alpha-only-token");
    assert_eq!(beta_cursor["company"], "beta");
    assert_eq!(beta_cursor["erp"], "beta-only-token");

    // Quiesce alpha before backup & cutover.
    assert!(
        alpha
            .guest_app(&["quiesce", "--company", "alpha", "--app", "cal-pub"])?
            .status
            .success()
    );
    let status_q: serde_json::Value = serde_json::from_slice(
        &alpha
            .guest_app(&["status", "--company", "alpha", "--app", "cal-pub", "--json"])?
            .stdout,
    )?;
    assert_eq!(status_q["timer_active"], false);
    assert_eq!(status_q["standing"]["quiesced"], true);

    let backup_out = alpha
        .env
        .instrukt(alpha.env.home())
        .args(["backup", "run"])
        .output()?;
    assert!(backup_out.status.success(), "{}", text(&backup_out.stderr));
    let machine_id = std::fs::read_to_string(alpha.env.instrukt_home().join("state/machine-id"))?
        .trim()
        .to_owned();

    // Live-home restore refuses while `app-cal-pub.lock` is actively held.
    let backup_id_file = alpha.env.path("backup.id");
    std::fs::write(
        &backup_id_file,
        format!("{}\n", backup_id.to_string().expose_secret()),
    )?;
    std::fs::set_permissions(&backup_id_file, std::fs::Permissions::from_mode(0o600))?;
    {
        let _held = LockGuard::try_acquire(
            &alpha
                .env
                .instrukt_home()
                .join("companies/alpha/.instrukt/app-cal-pub.lock"),
        )?
        .context("expected lock acquisition")?;
        let blocked = alpha
            .env
            .instrukt(alpha.env.home())
            .args([
                "backup",
                "restore",
                "--machine",
                &machine_id,
                "--identity",
                path_str(&backup_id_file)?,
                "--yes",
            ])
            .output()?;
        assert!(!blocked.status.success());
    }

    // Restore onto brand-new guest with a NEW host credential secret.
    std::fs::write(&alpha_rebuilt.host_cred_key, "rebuilt-guest-new-host-key\n")?;
    write_backup_cfg(&alpha_rebuilt)?;
    let restore_out = alpha_rebuilt
        .env
        .instrukt(alpha_rebuilt.env.home())
        .args([
            "backup",
            "restore",
            "--machine",
            &machine_id,
            "--identity",
            path_str(&backup_id_file)?,
            "--yes",
        ])
        .output()?;
    assert!(
        restore_out.status.success(),
        "{}",
        text(&restore_out.stderr)
    );

    let rec_out = alpha_rebuilt.guest_app(&[
        "recover-credentials",
        "--company",
        "alpha",
        "--app",
        "cal-pub",
        "--recovery-identity",
        path_str(&alpha.recovery_key)?,
        "--recovery-recipient",
        &alpha.recovery_pub,
    ])?;
    assert!(rec_out.status.success(), "{}", text(&rec_out.stderr));

    let (arch_r, sha_r) =
        alpha_rebuilt.build_package_tarball("rebuilt", "1.0.0", 1, 1, &["check", "run"])?;
    alpha_rebuilt.write_declaration(
        "alpha",
        "cal-pub",
        "syn-pub",
        "1.0.0",
        &sha_r,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        alpha_rebuilt
            .deploy("alpha", "cal-pub", &arch_r, &sha_r, false)?
            .status
            .success()
    );
    assert!(
        alpha_rebuilt
            .guest_app(&["run", "--company", "alpha", "--app", "cal-pub"])?
            .status
            .success()
    );

    let rebuilt_cursor: serde_json::Value = serde_json::from_slice(&std::fs::read(
        alpha_rebuilt
            .env
            .instrukt_home()
            .join("companies/alpha/.instrukt/apps/cal-pub/state/cursor.json"),
    )?)?;
    assert_eq!(rebuilt_cursor["runs"], 2);
    assert_eq!(rebuilt_cursor["erp"], "alpha-only-token");
    assert_eq!(rebuilt_cursor["oauth"], "grant-alpha");
    Ok(())
}

// spec: project/instrukt/spec/feature/distribution/company-guest-applications UC-GA4
#[test]
fn redacted_failure_alerts_and_host_fleet_stale_app_checks_deduplicate_cleanly() -> Result<()> {
    let f = GuestFixture::new()?;
    f.setup_company("acme")?;
    f.init_and_load_creds(
        "acme",
        "cal-pub",
        "TOP-SECRET-ERP-999",
        "TOP-SECRET-OAUTH-888",
    )?;

    let (arch, sha) = f.build_package_tarball("alert-fail", "1.0.0", 1, 1, &["check", "run"])?;
    f.write_declaration(
        "acme",
        "cal-pub",
        "syn-pub",
        "1.0.0",
        &sha,
        r#"{"mode":"fail-with-secrets"}"#,
    )?;
    assert!(
        f.deploy("acme", "cal-pub", &arch, &sha, false)?
            .status
            .success()
    );

    assert!(
        !f.guest_app(&["run", "--company", "acme", "--app", "cal-pub"])?
            .status
            .success()
    );
    assert!(
        !f.guest_app(&["run", "--company", "acme", "--app", "cal-pub"])?
            .status
            .success()
    );
    let alerts = f.recorded_alerts()?;
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].0, "app.acme.cal-pub.provider_error.0");
    assert!(!alerts[0].1.contains("TOP-SECRET-ERP-999"));
    assert!(!alerts[0].1.contains("TOP-SECRET-OAUTH-888"));
    assert!(!alerts[0].1.contains("Payroll"));
    assert!(!alerts[0].1.contains("Alice"));
    assert!(alerts[0].1.contains("provider_error"));

    let guests_dir = f.env.path("guests");
    std::fs::create_dir_all(&guests_dir)?;
    std::fs::write(guests_dir.join("acme"), "Running\n")?;
    std::fs::write(guests_dir.join("paused"), "Stopped\n")?;
    let root = f.env.path("").display().to_string();
    let root_trim = root.trim_end_matches('/');
    write_exec(&f.bin_dir.join("uname"), "#!/bin/sh\necho Darwin\n")?;
    write_exec(&f.bin_dir.join("hostname"), "#!/bin/sh\necho host-box\n")?;
    write_exec(
        &f.bin_dir.join("df"),
        "#!/bin/sh\necho header\necho disk 0 0 99999999\n",
    )?;
    write_exec(
        &f.env.path("runtime-bin/t3"),
        "#!/bin/sh\necho '[{\"environmentId\":\"env-acme\",\"status\":\"reachable\"}]'\n",
    )?;
    let guest_bin = f.env.path("guest-only-bin");
    std::fs::create_dir_all(&guest_bin)?;
    write_exec(
        &guest_bin.join("instrukt"),
        "#!/bin/sh\necho '{\"backup\":{\"standing\":\"ok\",\"stale\":false}}'\n",
    )?;
    write_exec(
        &f.bin_dir.join("limactl"),
        &format!(
            "#!/bin/sh\ncd '{root_trim}/guests' || exit 1\ncase \"$*\" in\n  'list --format {{{{.Status}}}} '*) cat \"$4\" ;;\n  'shell --workdir / '*) shift 4; [ \"$2\" != -ls ] || set -- bash -s; exec env PATH='{guest_bin}:{bin}:{path}' \"$@\" ;;\n  *) exit 64 ;;\nesac\n",
            guest_bin = guest_bin.display(),
            bin = f.bin_dir.display(),
            path = std::env::var("PATH").unwrap_or_default(),
        ),
    )?;
    let manifest = serde_json::json!({
        "guests": [
            {
                "slug": "acme", "environmentId": "env-acme", "ring": "customer",
                "host": "host-box", "profile": "assistant", "backupKey": "vault-ref",
                "apps": [{ "name": "cal-pub", "maxAgeSeconds": 300 }]
            },
            {
                "slug": "paused", "environmentId": "env-paused", "ring": "customer",
                "host": "host-box", "profile": "assistant", "backupKey": "vault-ref",
                "suspended": "maintenance",
                "apps": [{ "name": "cal-pub", "maxAgeSeconds": 300 }]
            }
        ]
    });
    let manifest_path = f.env.path("fleet.json");
    std::fs::write(&manifest_path, manifest.to_string())?;
    let hosting = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hosting");
    let run_fleet = || -> Result<Output> {
        Ok(f.env
            .command(&common::tool_executable("bash"), f.env.home())
            .env("INSTRUKT_FLEET_MANIFEST", &manifest_path)
            .env("INSTRUKT_FLEET_STATE", f.env.path("fleet-state"))
            .arg(hosting.join("fleet-smoke.sh"))
            .output()?)
    };

    let out1 = run_fleet()?;
    assert!(out1.status.success(), "{}", text(&out1.stderr));
    assert!(
        text(&out1.stdout).contains("application cal-pub is stale or inactive (never-succeeded)")
    );
    assert!(run_fleet()?.status.success());
    let alerts_after_stale = f.recorded_alerts()?;
    assert_eq!(alerts_after_stale.len(), 2);
    assert!(
        alerts_after_stale[1]
            .0
            .starts_with("fleet.acme.app-cal-pub.")
    );

    let (arch_ok, sha_ok) =
        f.build_package_tarball("alert-ok", "1.0.1", 1, 1, &["check", "run"])?;
    f.write_declaration(
        "acme",
        "cal-pub",
        "syn-pub",
        "1.0.1",
        &sha_ok,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        f.deploy("acme", "cal-pub", &arch_ok, &sha_ok, false)?
            .status
            .success()
    );
    assert!(
        f.guest_app(&["run", "--company", "acme", "--app", "cal-pub"])?
            .status
            .success()
    );
    let out_fresh = run_fleet()?;
    assert!(out_fresh.status.success(), "{}", text(&out_fresh.stderr));
    assert_eq!(text(&out_fresh.stdout).trim(), "");
    Ok(())
}

// spec: project/instrukt/spec/feature/distribution/company-guest-applications UC-GA5
#[test]
fn retire_cleans_owned_resources_and_preserves_unrelated_company_resources_and_sibling_app()
-> Result<()> {
    let f = GuestFixture::new()?;
    f.setup_company("acme")?;
    let ext_dir = f.env.path("external-resources");
    std::fs::create_dir_all(&ext_dir)?;
    std::fs::write(ext_dir.join("unrelated-human-event.txt"), "keep-me\n")?;

    for app in ["retire-me", "keep-sibling"] {
        f.init_and_load_creds("acme", app, &format!("erp-{app}"), &format!("grant-{app}"))?;
        let (arch, sha) =
            f.build_package_tarball(app, "1.0.0", 1, 1, &["check", "run", "cleanup"])?;
        let cfg = serde_json::json!({"mode": "ok", "external_dir": ext_dir.display().to_string()})
            .to_string();
        f.write_declaration("acme", app, "syn-pub", "1.0.0", &sha, &cfg)?;
        assert!(f.deploy("acme", app, &arch, &sha, false)?.status.success());
        assert!(
            f.guest_app(&["run", "--company", "acme", "--app", app])?
                .status
                .success()
        );
    }

    assert!(
        !f.guest_app(&[
            "retire",
            "--company",
            "acme",
            "--app",
            "retire-me",
            "--cleanup-external"
        ])?
        .status
        .success()
    );
    let ret = f.guest_app(&[
        "retire",
        "--company",
        "acme",
        "--app",
        "retire-me",
        "--cleanup-external",
        "--yes",
    ])?;
    assert!(ret.status.success(), "{}", text(&ret.stderr));

    assert!(!ext_dir.join("owned-acme-retire-me.txt").exists());
    assert!(ext_dir.join("unrelated-human-event.txt").exists());
    assert!(ext_dir.join("owned-acme-keep-sibling.txt").exists());
    assert!(!f.env.path("etc-root/acme/retire-me").exists());
    assert!(!f.env.path("install-root/acme/retire-me").exists());
    assert!(
        !f.env
            .path("systemd-dir/instrukt-app-acme-retire-me.service")
            .exists()
    );
    assert!(
        !f.env
            .path("systemd-dir/instrukt-app-acme-retire-me.timer")
            .exists()
    );
    assert!(
        !f.env
            .instrukt_home()
            .join("companies/acme/.instrukt/apps/retire-me/credentials")
            .exists()
    );

    assert!(
        !f.guest_app(&["run", "--company", "acme", "--app", "retire-me"])?
            .status
            .success()
    );
    assert!(
        f.env
            .instrukt_home()
            .join("companies/acme/company.yaml")
            .exists()
    );
    assert_eq!(
        std::fs::read_to_string(f.env.instrukt_home().join("companies/acme/secrets.env"))?,
        "COMPANY_MCP_SECRET=acme-mcp-token\n"
    );
    assert!(
        f.guest_app(&["run", "--company", "acme", "--app", "keep-sibling"])?
            .status
            .success()
    );
    Ok(())
}
