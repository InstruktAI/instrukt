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
use std::time::{Duration, Instant};

const SYSTEMCTL_STUB: &str = r#"#!/usr/bin/env python3
import os, shlex, subprocess, sys, uuid
from pathlib import Path

root = Path("[ROOT]")
state = root / "systemd-state"
units = root / "systemd-dir"
state.mkdir(parents=True, exist_ok=True)
args = sys.argv[1:]
verb = args[0] if args else ""

if os.environ.get("TEST_SYSTEMCTL_FAIL_ACTION", "") == verb:
    sys.exit(1)
if os.environ.get("TEST_SYSTEMCTL_FAIL_ONCE", "") == verb:
    marker = state / f"failed-once-{verb}"
    if not marker.exists():
        marker.write_text("1")
        sys.exit(1)

if verb == "daemon-reload":
    sys.exit(0)
elif verb == "enable":
    rest = args[1:]
    now = False
    if rest and rest[0] == "--now":
        now = True
        rest = rest[1:]
    unit = rest[0]
    (state / f"{unit}.enabled").write_text("")
    if os.environ.get("TEST_SYSTEMCTL_FAIL_ENABLE_AFTER_REGISTER"):
        (state / f"{unit}.enable-failed").write_text("1")
        sys.exit(1)
    if now:
        (state / f"{unit}.active").write_text("")
elif verb == "disable":
    rest = args[1:]
    now = False
    if rest and rest[0] == "--now":
        now = True
        rest = rest[1:]
    unit = rest[0]
    if os.environ.get("TEST_SYSTEMCTL_FAIL_DISABLE_AFTER_ENABLE") and (state / f"{unit}.enable-failed").exists():
        sys.exit(1)
    (state / f"{unit}.enabled").unlink(missing_ok=True)
    (state / f"{unit}.enable-failed").unlink(missing_ok=True)
    if now:
        (state / f"{unit}.active").unlink(missing_ok=True)
elif verb == "stop":
    (state / f"{args[1]}.active").unlink(missing_ok=True)
elif verb == "start":
    unit = args[1]
    unit_file = units / unit
    if not unit_file.is_file():
        sys.stderr.write(f"unit {unit} not found\n")
        sys.exit(5)
    exec_start = None
    exec_stop_post = None
    unit_env = dict(os.environ)
    for raw in unit_file.read_text().splitlines():
        line = raw.strip()
        if line.startswith("Environment="):
            k, v = line[len("Environment="):].split("=", 1)
            if k == "PATH":
                unit_env[k] = f"{root / 'bin'}:{v}:{os.environ.get('PATH', '')}"
            else:
                unit_env[k] = v
        elif line.startswith("ExecStart="):
            exec_start = shlex.split(line[len("ExecStart="):])
        elif line.startswith("ExecStopPost="):
            exec_stop_post = shlex.split(line[len("ExecStopPost="):])
    if not exec_start:
        sys.stderr.write(f"unit {unit} missing ExecStart\n")
        sys.exit(1)
    inv_id = uuid.uuid4().hex
    unit_env["INVOCATION_ID"] = inv_id
    proc = subprocess.run(exec_start, env=unit_env)
    if proc.returncode != 0 and exec_stop_post:
        post_env = dict(unit_env)
        post_env["SERVICE_RESULT"] = "exit-code"
        post_env["EXIT_STATUS"] = str(proc.returncode)
        subprocess.run(exec_stop_post, env=post_env)
    sys.exit(proc.returncode)
elif verb == "is-active":
    rest = args[1:]
    quiet = False
    if rest and rest[0] == "--quiet":
        quiet = True
        rest = rest[1:]
    unit = rest[0]
    if (state / f"{unit}.active").exists():
        if not quiet:
            print("active")
        sys.exit(0)
    if not quiet:
        print("inactive")
    sys.exit(3)
elif verb == "is-enabled":
    rest = args[1:]
    quiet = False
    if rest and rest[0] == "--quiet":
        quiet = True
        rest = rest[1:]
    unit = rest[0]
    if os.environ.get("TEST_SYSTEMCTL_FORCE_ENABLED"):
        if not quiet:
            print("enabled")
        sys.exit(0)
    if (state / f"{unit}.enabled").exists():
        if not quiet:
            print("enabled")
        sys.exit(0)
    if (units / unit).exists():
        if not quiet:
            print("disabled")
        sys.exit(1)
    if not quiet:
        print("not-found")
    sys.exit(4)
"#;

const FAKE_ID_STUB: &str = r#"#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

db_path = Path(os.environ["TEST_ACCOUNTS_DB"])
args = sys.argv[1:]
mode = "u"
user = None
for a in args:
    if a == "-u":
        mode = "u"
    elif a == "-g":
        mode = "g"
    elif not a.startswith("-"):
        user = a

if user is None:
    print(os.environ.get("TEST_FAKE_UID", "0"))
    sys.exit(0)

db = json.loads(db_path.read_text()) if db_path.exists() else {}
if user not in db:
    sys.exit(1)
print(db[user]["uid" if mode == "u" else "gid"])
"#;

const FAKE_USERADD_STUB: &str = r#"#!/usr/bin/env python3
import hashlib, json, os, sys
from pathlib import Path

db_path = Path(os.environ["TEST_ACCOUNTS_DB"])
log_path = Path(os.environ["TEST_ACCOUNTS_LOG"])
user = sys.argv[-1]
db = json.loads(db_path.read_text()) if db_path.exists() else {}
if user in db:
    sys.stderr.write(f"useradd: user '{user}' already exists\n")
    sys.exit(9)
uid = 20000 + (int(hashlib.sha256(user.encode()).hexdigest()[:4], 16) % 10000)
db[user] = {"uid": uid, "gid": uid, "home": "/nonexistent"}
db_path.parent.mkdir(parents=True, exist_ok=True)
db_path.write_text(json.dumps(db))
with log_path.open("a") as fh:
    fh.write("useradd " + " ".join(sys.argv[1:]) + "\n")
"#;

const FAKE_USERDEL_STUB: &str = r#"#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

db_path = Path(os.environ["TEST_ACCOUNTS_DB"])
log_path = Path(os.environ["TEST_ACCOUNTS_LOG"])
user = sys.argv[-1]
db = json.loads(db_path.read_text()) if db_path.exists() else {}
if user not in db:
    sys.stderr.write(f"userdel: user '{user}' does not exist\n")
    sys.exit(6)
del db[user]
db_path.write_text(json.dumps(db))
with log_path.open("a") as fh:
    fh.write("userdel " + " ".join(sys.argv[1:]) + "\n")
"#;

const FAKE_CHOWN_STUB: &str = r#"#!/usr/bin/env python3
import os, sys
from pathlib import Path

log_path = Path(os.environ["TEST_ACCOUNTS_LOG"])
log_path.parent.mkdir(parents=True, exist_ok=True)
with log_path.open("a") as fh:
    fh.write("chown " + " ".join(sys.argv[1:]) + "\n")
"#;

const FAKE_SETPRIV_STUB: &str = r#"#!/usr/bin/env python3
import os, sys
from pathlib import Path

log_path = Path(os.environ["TEST_ACCOUNTS_LOG"])
args = sys.argv[1:]
idx = 0
while idx < len(args) and args[idx].startswith("-"):
    idx += 1
log_path.parent.mkdir(parents=True, exist_ok=True)
with log_path.open("a") as fh:
    fh.write("setpriv " + " ".join(args[:idx]) + "\n")
cmd = args[idx:]
os.execvp(cmd[0], cmd)
"#;

const FAKE_GETENT_STUB: &str = r#"#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

db_path = Path(os.environ["TEST_ACCOUNTS_DB"])
if len(sys.argv) < 3 or sys.argv[1] != "passwd":
    sys.exit(2)
user = sys.argv[2]
db = json.loads(db_path.read_text()) if db_path.exists() else {}
if user not in db:
    sys.exit(2)
entry = db[user]
print(f"{user}:x:{entry['uid']}:{entry['gid']}::{entry['home']}:/bin/sh")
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
    if [[ $mode == migrate-partial ]]; then
      printf '{"schema_version":%s,"partial":true}\n' "$state_ver" >"$INSTRUKT_APP_STATE_DIR/migrated.json"
      printf '{"schema_version":1,"status":"partial","failure_class":"transient","retryable":true,"state_schema_version":%s,"state_dirty":true}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
      exit 10
    fi
    printf '{"schema_version":%s,"migrated":true}\n' "$state_ver" >"$INSTRUKT_APP_STATE_DIR/migrated.json"
    printf '{"schema_version":1,"status":"ok","failure_class":"none","retryable":false,"state_schema_version":%s,"state_dirty":true}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
    ;;
  run)
    if [[ $mode == barrier-lock ]]; then
      log=$(jq -r '.lock_log' "$INSTRUKT_APP_CONFIG_FILE")
      entered=$(jq -r '.entered_flag' "$INSTRUKT_APP_CONFIG_FILE")
      release=$(jq -r '.release_flag' "$INSTRUKT_APP_CONFIG_FILE")
      echo "enter:$INSTRUKT_APP_VERSION" >>"$log"
      if [[ ! -f $entered ]]; then
        : >"$entered"
        waited=0
        while [[ ! -f $release && $waited -lt 200 ]]; do
          sleep 0.05
          waited=$((waited + 1))
        done
      fi
      echo "exit:$INSTRUKT_APP_VERSION" >>"$log"
    fi
    if [[ $mode == fail-with-secrets ]]; then
      printf 'rotated-during-failure' >"$INSTRUKT_APP_CREDENTIAL_UPDATES_DIR/oauth_grant"
      printf 'SENSITIVE_STDOUT_Payroll_Alice_TOKEN_%s\n' "$erp"
      printf 'SENSITIVE_STDERR_Payroll_Alice_TOKEN_%s_GRANT_%s\n' "$erp" "$oauth" >&2
      echo '{"schema_version":1,"status":"failed","failure_class":"provider_error","retryable":true,"state_schema_version":1,"state_dirty":false}' >"$INSTRUKT_APP_RESULT_FILE"
      exit 10
    fi
    if [[ $mode == tamper-nonrenewable ]]; then
      printf 'hijacked-erp' >"$INSTRUKT_APP_CREDENTIAL_UPDATES_DIR/erp_token"
      printf '{"schema_version":1,"status":"ok","failure_class":"none","retryable":false,"state_schema_version":%s,"state_dirty":true}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
      exit 0
    fi
    if [[ $mode == tamper-secret-name ]]; then
      printf 'hijacked-erp' >"$INSTRUKT_APP_CREDENTIAL_UPDATES_DIR/SECRET_FILENAME_LEAK_777"
      printf '{"schema_version":1,"status":"ok","failure_class":"none","retryable":false,"state_schema_version":%s,"state_dirty":true}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
      exit 0
    fi
    if [[ $mode == contradictory-result ]]; then
      echo 'should-not-commit' >"$INSTRUKT_APP_STATE_DIR/contradictory.txt"
      printf '{"schema_version":1,"status":"ok","failure_class":"none","retryable":false,"state_schema_version":99,"state_dirty":true}\n' >"$INSTRUKT_APP_RESULT_FILE"
      exit 10
    fi
    if [[ $mode == failed-nonretryable-dirty ]]; then
      echo 'should-not-commit' >"$INSTRUKT_APP_STATE_DIR/failed-dirty.txt"
      printf '{"schema_version":1,"status":"failed","failure_class":"provider_error","retryable":false,"state_schema_version":%s,"state_dirty":true}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
      exit 10
    fi
    if [[ $mode == partial-transient ]]; then
      printf '{"schema_version":1,"status":"partial","failure_class":"transient","retryable":true,"state_schema_version":%s,"state_dirty":false}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
      exit 10
    fi
    if [[ $mode == exit-75-no-result ]]; then
      exit 75
    fi
    if [[ -e "$INSTRUKT_APP_CREDENTIALS_DIR/extra_opt" ]]; then
      echo 'unauthorized-optional-slot-present' >&2
      exit 30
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
    if [[ $mode == fail-cleanup ]]; then
      printf '{"schema_version":1,"status":"failed","failure_class":"provider_error","retryable":true,"state_schema_version":%s,"state_dirty":false}\n' "$state_ver" >"$INSTRUKT_APP_RESULT_FILE"
      exit 10
    fi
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

struct DeclOptions<'a> {
    pkg: &'a str,
    version: &'a str,
    sha256: &'a str,
    enabled: bool,
    config_json: &'a str,
    schedule: serde_json::Value,
    credentials: serde_json::Value,
}

impl<'a> DeclOptions<'a> {
    fn standard(pkg: &'a str, version: &'a str, sha256: &'a str, config_json: &'a str) -> Self {
        Self {
            pkg,
            version,
            sha256,
            enabled: true,
            config_json,
            schedule: serde_json::json!({
                "on_boot_sec": "1min",
                "on_unit_active_sec": "5min",
                "timeout_sec": 30,
                "stale_after_sec": 300
            }),
            credentials: serde_json::json!([
                { "name": "erp_token", "renewable": false },
                { "name": "oauth_grant", "renewable": true }
            ]),
        }
    }
}

struct GuestFixture {
    env: TestEnv,
    bin_dir: PathBuf,
    host_cred_key: PathBuf,
    recovery_key: PathBuf,
    recovery_pub: String,
    accounts_db: PathBuf,
    accounts_log: PathBuf,
    notify_log: PathBuf,
}

impl Drop for GuestFixture {
    fn drop(&mut self) {
        let _ = Command::new("chmod")
            .args(["-R", "u+w"])
            .arg(self.env.path("install-root"))
            .status();
        let _ = Command::new("chmod")
            .args(["-R", "u+w"])
            .arg(self.env.path("run-root"))
            .status();
    }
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
            &env.path("fake-accounts"),
            &env.instrukt_home().join("state"),
        ] {
            std::fs::create_dir_all(dir)?;
        }

        let notify_log = env.path("notify.log");
        let notify_script = env.path("notify-sink.sh");
        write_exec(
            &notify_script,
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\n",
                notify_log.display()
            ),
        )?;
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
        write_exec(&bin_dir.join("id"), FAKE_ID_STUB)?;
        write_exec(&bin_dir.join("useradd"), FAKE_USERADD_STUB)?;
        write_exec(&bin_dir.join("userdel"), FAKE_USERDEL_STUB)?;
        write_exec(&bin_dir.join("chown"), FAKE_CHOWN_STUB)?;
        write_exec(&bin_dir.join("setpriv"), FAKE_SETPRIV_STUB)?;
        write_exec(&bin_dir.join("getent"), FAKE_GETENT_STUB)?;

        let accounts_db = env.path("fake-accounts/users.json");
        let accounts_log = env.path("fake-accounts/ops.log");
        let company_home_dir = env.path("company-user-home");
        std::fs::create_dir_all(&company_home_dir)?;
        let initial_accounts = serde_json::json!({
            "company": { "uid": 1001, "gid": 1001, "home": company_home_dir.display().to_string() }
        });
        std::fs::write(&accounts_db, initial_accounts.to_string())?;
        std::fs::write(&accounts_log, "")?;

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
        env.set_env("TEST_ACCOUNTS_DB", &accounts_db.display().to_string());
        env.set_env("TEST_ACCOUNTS_LOG", &accounts_log.display().to_string());
        env.set_env("TEST_FAKE_UID", "0");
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
            accounts_db,
            accounts_log,
            notify_log,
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

    fn write_decl(&self, company: &str, app: &str, opts: DeclOptions<'_>) -> Result<()> {
        let app_dir = self
            .env
            .instrukt_home()
            .join("companies")
            .join(company)
            .join("apps")
            .join(app);
        std::fs::create_dir_all(&app_dir)?;
        std::fs::write(app_dir.join("config.json"), opts.config_json)?;
        let decl = serde_json::json!({
            "schema_version": 1,
            "app": app,
            "package": opts.pkg,
            "enabled": opts.enabled,
            "release": { "version": opts.version, "sha256": opts.sha256 },
            "config_file": "config.json",
            "schedule": opts.schedule,
            "credentials": opts.credentials
        });
        std::fs::write(app_dir.join("app.json"), decl.to_string())?;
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
        self.write_decl(
            company,
            app,
            DeclOptions::standard(pkg, version, sha256, config_json),
        )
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
                { "name": "oauth_grant", "required": true, "renewable": true },
                { "name": "extra_opt", "required": false, "renewable": true }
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

    fn build_wheelhouse_tarball(
        &self,
        name: &str,
        requirements_override: Option<&str>,
        include_preexisting_venv: bool,
    ) -> Result<(PathBuf, String)> {
        let stage = self.env.path(&format!("whl-src-{name}"));
        let wheels = stage.join("wheels");
        std::fs::create_dir_all(&wheels)?;
        if include_preexisting_venv {
            std::fs::create_dir_all(stage.join("venv/bin"))?;
            write_exec(&stage.join("venv/bin/pip"), "#!/bin/sh\nexit 0\n")?;
        }
        let wheel_path = wheels.join("synwheel-1.0.0-py3-none-any.whl");
        let build = Command::new("python3")
            .args([
                "-c",
                r#"
import base64, hashlib, sys, zipfile
from pathlib import Path

whl = Path(sys.argv[1])
files = {
    "synwheel/__init__.py": b"",
    "synwheel/cli.py": (
        b"import json, os, sys\n"
        b"from pathlib import Path\n"
        b"def main():\n"
        b"    cmd = sys.argv[1]\n"
        b"    erp = Path(os.environ['INSTRUKT_APP_CREDENTIALS_DIR'], 'erp_token').read_text()\n"
        b"    if cmd == 'run':\n"
        b"        Path(os.environ['INSTRUKT_APP_STATE_DIR'], 'wheel.json').write_text(json.dumps({'erp': erp}))\n"
        b"    Path(os.environ['INSTRUKT_APP_RESULT_FILE']).write_text(json.dumps({\n"
        b"        'schema_version': 1, 'status': 'ok', 'failure_class': 'none',\n"
        b"        'retryable': False, 'state_schema_version': 1, 'state_dirty': cmd == 'run'\n"
        b"    }))\n"
    ),
    "synwheel-1.0.0.dist-info/METADATA": b"Metadata-Version: 2.1\nName: synwheel\nVersion: 1.0.0\n",
    "synwheel-1.0.0.dist-info/WHEEL": b"Wheel-Version: 1.0\nGenerator: test\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
    "synwheel-1.0.0.dist-info/entry_points.txt": b"[console_scripts]\nsynwheel = synwheel.cli:main\n",
}
records = []
with zipfile.ZipFile(whl, "w", zipfile.ZIP_DEFLATED) as zf:
    for rel, data in files.items():
        zf.writestr(rel, data)
        digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()
        records.append(f"{rel},sha256={digest},{len(data)}")
    records.append("synwheel-1.0.0.dist-info/RECORD,,")
    zf.writestr("synwheel-1.0.0.dist-info/RECORD", ("\n".join(records) + "\n").encode())
"#,
                path_str(&wheel_path)?,
            ])
            .output()?;
        if !build.status.success() {
            return Err(anyhow!("wheel build failed: {}", text(&build.stderr)));
        }
        let whl_sha = sha256_hex(&wheel_path)?;
        let req_text = requirements_override.map_or_else(
            || format!("synwheel==1.0.0 \\\n    --hash=sha256:{whl_sha}\n"),
            str::to_owned,
        );
        std::fs::write(stage.join("requirements.txt"), req_text)?;
        let manifest = serde_json::json!({
            "schema_version": 1,
            "package": "syn-wheel",
            "version": "1.0.0",
            "runtime": {
                "kind": "python-wheelhouse",
                "python_min": "3.9",
                "requirements": "requirements.txt",
                "wheels_dir": "wheels",
                "entrypoint": "bin/synwheel"
            },
            "state_schema_version": 1,
            "min_rollback_state_version": 1,
            "commands": ["check", "run"],
            "credentials": [
                { "name": "erp_token", "required": true, "renewable": false },
                { "name": "oauth_grant", "required": true, "renewable": true }
            ]
        });
        std::fs::write(stage.join("app-package.json"), manifest.to_string())?;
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

    fn guest_app_with_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Result<Output> {
        let hosting = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hosting");
        let mut cmd = self
            .env
            .command(&common::tool_executable("bash"), self.env.home());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        Ok(cmd.arg(hosting.join("guest-app.sh")).args(args).output()?)
    }

    fn guest_app(&self, args: &[&str]) -> Result<Output> {
        self.guest_app_with_env(args, &[])
    }

    fn start_service_unit(&self, company: &str, app: &str) -> Result<Output> {
        let unit = format!("instrukt-app-{company}-{app}.service");
        Ok(self
            .env
            .command(&self.bin_dir.join("systemctl"), self.env.home())
            .args(["start", &unit])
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

    fn fake_accounts(&self) -> Result<serde_json::Value> {
        Ok(serde_json::from_slice(&std::fs::read(&self.accounts_db)?)?)
    }

    fn accounts_ops_log(&self) -> Result<String> {
        Ok(std::fs::read_to_string(&self.accounts_log)?)
    }
}

// spec: project/instrukt/spec/feature/distribution/company-guest-applications UC-GA1
#[test]
fn deploy_validates_upgrades_and_safely_rolls_back_pinned_guest_app() -> Result<()> {
    let f = GuestFixture::new()?;
    f.setup_company("acme")?;

    // Unprivileged non-root invocation is unconditionally refused (no test bypass hook).
    let nonroot = f.guest_app_with_env(
        &[
            "init-custody",
            "--company",
            "acme",
            "--app",
            "sync-app",
            "--recovery-recipient",
            &f.recovery_pub,
        ],
        &[("TEST_FAKE_UID", "1000")],
    )?;
    assert!(!nonroot.status.success());
    insta::assert_snapshot!(
        text(&nonroot.stderr).trim(),
        @"guest-app: must run as root for dedicated unprivileged app execution"
    );

    f.init_and_load_creds("acme", "sync-app", "erp-v1", "grant-v1")?;

    // Unprivileged credential list works after privileged provisioning (even when run-root is 0711).
    let cred_list = f.guest_app_with_env(
        &[
            "credential",
            "list",
            "--company",
            "acme",
            "--app",
            "sync-app",
        ],
        &[("TEST_FAKE_UID", "1000")],
    )?;
    assert!(cred_list.status.success(), "{}", text(&cred_list.stderr));
    insta::assert_snapshot!(
        text(&cred_list.stdout).trim(),
        @"
    erp_token
    oauth_grant
    "
    );

    let (arch_v1, sha_v1) =
        f.build_package_tarball("v1", "1.0.0", 1, 1, &["check", "preview", "run", "cleanup"])?;

    // Tampered archive bytes where --sha256 matches app.json pin, so ONLY actual archive digest catches it.
    let tampered = f.env.path("tampered.tar.gz");
    let mut tampered_bytes = std::fs::read(&arch_v1)?;
    tampered_bytes.push(0x00);
    std::fs::write(&tampered, tampered_bytes)?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.0",
        &sha_v1,
        r#"{"mode":"ok"}"#,
    )?;
    let bad_bytes = f.deploy("acme", "sync-app", &tampered, &sha_v1, false)?;
    assert!(!bad_bytes.status.success());
    assert!(text(&bad_bytes.stderr).contains("archive digest mismatch"));

    // Unsafe symlink entry inside an archive that ALSO has a valid manifest + bin/app.
    let evil_dir = f.env.path("evil-pkg");
    std::fs::create_dir_all(evil_dir.join("bin"))?;
    let evil_manifest = serde_json::json!({
        "schema_version": 1,
        "package": "syn-pub",
        "version": "1.0.0",
        "runtime": { "kind": "executable", "entrypoint": "bin/app" },
        "state_schema_version": 1,
        "min_rollback_state_version": 1,
        "commands": ["check", "run"],
        "credentials": [
            { "name": "erp_token", "required": true, "renewable": false },
            { "name": "oauth_grant", "required": true, "renewable": true }
        ]
    });
    std::fs::write(evil_dir.join("app-package.json"), evil_manifest.to_string())?;
    write_exec(&evil_dir.join("bin/app"), SYNTHETIC_APP)?;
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
    let bad_tar = f.deploy("acme", "sync-app", &evil_arch, &evil_sha, false)?;
    assert!(!bad_tar.status.success());
    insta::assert_snapshot!(
        text(&bad_tar.stderr).trim(),
        @"guest-app: refusing unsafe archive entry type in package archive"
    );

    // Path-traversal member archive yields ONLY fixed redacted diagnostic (zero native tar warning or secret name).
    let trav_arch = f.env.path("trav.tar.gz");
    assert!(
        Command::new("python3")
            .args([
                "-c",
                "import io, sys, tarfile\nwith tarfile.open(sys.argv[1], 'w:gz') as tf:\n  ti = tarfile.TarInfo('../SECRET_TAR_PATH_999')\n  ti.size = 1\n  tf.addfile(ti, io.BytesIO(b'x'))\n",
                path_str(&trav_arch)?,
            ])
            .status()?
            .success()
    );
    let trav_sha = sha256_hex(&trav_arch)?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.0",
        &trav_sha,
        r#"{"mode":"ok"}"#,
    )?;
    let bad_trav = f.deploy("acme", "sync-app", &trav_arch, &trav_sha, false)?;
    assert!(!bad_trav.status.success());
    insta::assert_snapshot!(
        text(&bad_trav.stderr).trim(),
        @"guest-app: refusing path traversal entry in package archive"
    );

    // Interval-only schedule without initial trigger and newline-injected schedule are rejected.
    let mut bad_sched = DeclOptions::standard("syn-pub", "1.0.0", &sha_v1, r#"{"mode":"ok"}"#);
    bad_sched.schedule = serde_json::json!({
        "on_unit_active_sec": "5min",
        "timeout_sec": 30,
        "stale_after_sec": 300
    });
    f.write_decl("acme", "sync-app", bad_sched)?;
    assert!(
        !f.deploy("acme", "sync-app", &arch_v1, &sha_v1, false)?
            .status
            .success()
    );
    let mut newline_sched = DeclOptions::standard("syn-pub", "1.0.0", &sha_v1, r#"{"mode":"ok"}"#);
    newline_sched.schedule = serde_json::json!({
        "on_calendar": "*-*-* 00:00:00\nExecStart=/bin/sh",
        "timeout_sec": 30,
        "stale_after_sec": 300
    });
    f.write_decl("acme", "sync-app", newline_sched)?;
    assert!(
        !f.deploy("acme", "sync-app", &arch_v1, &sha_v1, false)?
            .status
            .success()
    );

    // Valid deploy v1.0.0 succeeds, writes single-trigger timer + executable service unit, and runs via systemctl start.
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
    let svc_text =
        std::fs::read_to_string(f.env.path("systemd-dir/instrukt-app-acme-sync-app.service"))?;
    let tmr_text =
        std::fs::read_to_string(f.env.path("systemd-dir/instrukt-app-acme-sync-app.timer"))?;
    assert!(svc_text.contains("Type=oneshot"));
    assert!(svc_text.contains("TimeoutStartSec=210"));
    assert!(svc_text.contains("TimeoutStopSec=30"));
    assert!(svc_text.contains("KillMode=control-group"));
    assert!(svc_text.contains("StandardOutput=null"));
    assert!(svc_text.contains("StandardError=journal"));
    let manager = f.env.path("install-root/acme/sync-app/guest-app.sh");
    assert!(svc_text.contains(&format!("ExecStart={} run ", manager.display())));
    assert!(svc_text.contains(&format!(
        "ExecStopPost={} report-service-failure ",
        manager.display()
    )));
    assert!(svc_text.contains("Environment=PATH=/usr/local/bin:/usr/bin:/bin\n"));
    assert_eq!(
        std::fs::metadata(&manager)?.permissions().mode() & 0o777,
        0o700
    );
    // Single initial trigger (OnActiveSec) + recurrence (OnUnitActiveSec), NEVER duplicate OnBootSec.
    assert!(!tmr_text.contains("OnBootSec="));
    assert!(tmr_text.contains("OnActiveSec=1min"));
    assert!(tmr_text.contains("OnUnitActiveSec=5min"));

    let install_mode = std::fs::metadata(f.env.path("install-root/acme/sync-app"))?
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(install_mode, 0o750);
    let cfg_mode = std::fs::metadata(
        f.env
            .path("install-root/acme/sync-app/current/config.snapshot"),
    )?
    .permissions()
    .mode()
        & 0o777;
    assert_eq!(cfg_mode, 0o440);

    // Execute via systemctl start parsing the generated unit's Environment= and ExecStart=.
    let started = f.start_service_unit("acme", "sync-app")?;
    assert!(started.status.success(), "{}", text(&started.stderr));

    // Failed install_units where recovery daemon-reload succeeds restores prior units AND resumes timer.
    let (arch_reload_fail, sha_reload_fail) =
        f.build_package_tarball("v1_0_reload", "1.0.9", 1, 1, &["check", "run"])?;
    let mut reload_opts =
        DeclOptions::standard("syn-pub", "1.0.9", &sha_reload_fail, r#"{"mode":"ok"}"#);
    reload_opts.schedule = serde_json::json!({
        "on_boot_sec": "9min",
        "on_unit_active_sec": "99min",
        "timeout_sec": 60,
        "stale_after_sec": 900
    });
    f.write_decl("acme", "sync-app", reload_opts)?;
    let dep_reload_once = f.guest_app_with_env(
        &[
            "deploy",
            "--company",
            "acme",
            "--app",
            "sync-app",
            "--archive",
            path_str(&arch_reload_fail)?,
            "--sha256",
            &sha_reload_fail,
        ],
        &[("TEST_SYSTEMCTL_FAIL_ONCE", "daemon-reload")],
    )?;
    assert!(!dep_reload_once.status.success());
    let tmr_restored =
        std::fs::read_to_string(f.env.path("systemd-dir/instrukt-app-acme-sync-app.timer"))?;
    assert!(tmr_restored.contains("OnUnitActiveSec=5min"));
    assert!(!tmr_restored.contains("OnUnitActiveSec=99min"));
    let st_restored: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    assert_eq!(st_restored["timer_active"], true);

    // When recovery daemon-reload ALSO fails, timer stays quiesced (NOT resumed as unchanged).
    let dep_reload_unverified = f.guest_app_with_env(
        &[
            "deploy",
            "--company",
            "acme",
            "--app",
            "sync-app",
            "--archive",
            path_str(&arch_reload_fail)?,
            "--sha256",
            &sha_reload_fail,
        ],
        &[("TEST_SYSTEMCTL_FAIL_ACTION", "daemon-reload")],
    )?;
    assert!(!dep_reload_unverified.status.success());
    let st_unverified: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    assert_eq!(st_unverified["timer_active"], false);
    // Re-deploy v1.0.0 cleanly to restore active state for subsequent checks.
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.0",
        &sha_v1,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_v1, &sha_v1, false)?
            .status
            .success()
    );

    // Same-pin redeploy with failing check preserves running release, config snapshot, and active timer.
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.0",
        &sha_v1,
        r#"{"mode":"fail-check"}"#,
    )?;
    assert!(
        !f.deploy("acme", "sync-app", &arch_v1, &sha_v1, false)?
            .status
            .success()
    );
    // Read the independent symlink target and deployed.json before checking status.
    let expected_same_rel = std::fs::read_link(f.env.path("install-root/acme/sync-app/current"))?
        .file_name()
        .context("expected symlink basename")?
        .to_string_lossy()
        .into_owned();
    let initial_rel = format!("1.0.0-{}", &sha_v1[..12]);
    assert_ne!(expected_same_rel, initial_rel);
    let dep_same: serde_json::Value = serde_json::from_slice(&std::fs::read(
        f.env.path("etc-root/acme/sync-app/deployed.json"),
    )?)?;
    assert_eq!(dep_same["release_id"], expected_same_rel);
    let st_same: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    assert_eq!(st_same["current_release"], expected_same_rel);
    assert_eq!(st_same["release_selector"], "readable");
    assert_eq!(st_same["standing"]["active_version"], "1.0.0");
    assert_eq!(st_same["timer_active"], true);
    assert_eq!(st_same["timer_enabled"], true);

    // Simulate non-traversable 0750 root:<app-user> install_dir seen by the non-root company account:
    // status reads guest-local deployed.json (not backed-up standing.json) for the exact same-pin
    // release id, and reports unreadable (never absent/none) if deployed.json is missing.
    let app_install_dir = f.env.path("install-root/acme/sync-app");
    let standing_path = f
        .env
        .instrukt_home()
        .join("companies/acme/.instrukt/apps/sync-app/standing.json");
    let saved_v1_standing = std::fs::read(&standing_path)?;
    let deployed_path = f.env.path("etc-root/acme/sync-app/deployed.json");
    let saved_deployed = std::fs::read(&deployed_path)?;
    std::fs::set_permissions(&app_install_dir, std::fs::Permissions::from_mode(0o000))?;
    let st_deployed_rec_json_out =
        f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?;
    let st_deployed_rec_txt_out =
        f.guest_app(&["status", "--company", "acme", "--app", "sync-app"])?;
    std::fs::remove_file(&deployed_path)?;
    let st_no_dep_json_out =
        f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?;
    let st_no_dep_txt_out = f.guest_app(&["status", "--company", "acme", "--app", "sync-app"])?;
    std::fs::write(&deployed_path, &saved_deployed)?;
    std::fs::set_permissions(&app_install_dir, std::fs::Permissions::from_mode(0o750))?;

    assert!(st_deployed_rec_json_out.status.success());
    let st_deployed_rec_json: serde_json::Value =
        serde_json::from_slice(&st_deployed_rec_json_out.stdout)?;
    assert_eq!(st_deployed_rec_json["current_release"], expected_same_rel);
    assert_eq!(st_deployed_rec_json["release_selector"], "deployed_record");
    insta::assert_snapshot!(
        text(&st_deployed_rec_txt_out.stdout)
            .trim()
            .replace(&expected_same_rel, "<same-pin-rel>"),
        @"company=acme app=sync-app release=<same-pin-rel> release_selector=deployed_record timer_active=true timer_enabled=true"
    );
    let st_no_dep_json: serde_json::Value = serde_json::from_slice(&st_no_dep_json_out.stdout)?;
    assert_eq!(st_no_dep_json["current_release"], "");
    assert_eq!(st_no_dep_json["release_selector"], "unreadable");
    insta::assert_snapshot!(
        text(&st_no_dep_txt_out.stdout).trim(),
        @"company=acme app=sync-app release=unreadable release_selector=unreadable timer_active=true timer_enabled=true"
    );
    assert!(f.start_service_unit("acme", "sync-app")?.status.success());

    // Compatible upgrade with different schedule rotating oauth_grant during check,
    // then rollback restores units, schedule, deployed.json, AND keeps rotated grant.
    let (arch_v1_1, sha_v1_1) =
        f.build_package_tarball("v1_1_ok", "1.1.0", 1, 1, &["check", "run"])?;
    let mut v1_1_opts = DeclOptions::standard(
        "syn-pub",
        "1.1.0",
        &sha_v1_1,
        r#"{"mode":"rotate-on-check"}"#,
    );
    v1_1_opts.schedule = serde_json::json!({
        "on_boot_sec": "3min",
        "on_unit_active_sec": "15min",
        "timeout_sec": 45,
        "stale_after_sec": 600
    });
    f.write_decl("acme", "sync-app", v1_1_opts)?;
    let dep_ok = f.deploy("acme", "sync-app", &arch_v1_1, &sha_v1_1, false)?;
    assert!(dep_ok.status.success(), "{}", text(&dep_ok.stderr));
    let tmr_v1_1 =
        std::fs::read_to_string(f.env.path("systemd-dir/instrukt-app-acme-sync-app.timer"))?;
    assert!(tmr_v1_1.contains("OnUnitActiveSec=15min"));

    let rb = f.guest_app(&["rollback", "--company", "acme", "--app", "sync-app"])?;
    assert!(rb.status.success(), "{}", text(&rb.stderr));
    let tmr_rb =
        std::fs::read_to_string(f.env.path("systemd-dir/instrukt-app-acme-sync-app.timer"))?;
    let svc_rb =
        std::fs::read_to_string(f.env.path("systemd-dir/instrukt-app-acme-sync-app.service"))?;
    let dep_rec: serde_json::Value = serde_json::from_slice(&std::fs::read(
        f.env.path("etc-root/acme/sync-app/deployed.json"),
    )?)?;
    assert!(tmr_rb.contains("OnUnitActiveSec=5min"));
    assert!(svc_rb.contains("TimeoutStartSec=210"));
    assert_eq!(dep_rec["version"], "1.0.0");

    assert!(f.start_service_unit("acme", "sync-app")?.status.success());
    let cursor: serde_json::Value = serde_json::from_slice(&std::fs::read(
        f.env
            .instrukt_home()
            .join("companies/acme/.instrukt/apps/sync-app/state/cursor.json"),
    )?)?;
    assert_eq!(cursor["version"], "1.0.0");
    assert_eq!(cursor["oauth"], "rotated-on-check");

    // Rollback from enabled release to a previously disabled target keeps target disabled (enabled: false).
    let mut dis_opts = DeclOptions::standard("syn-pub", "1.0.0", &sha_v1, r#"{"mode":"ok"}"#);
    dis_opts.enabled = false;
    f.write_decl("acme", "sync-app", dis_opts)?;
    assert!(
        f.deploy("acme", "sync-app", &arch_v1, &sha_v1, false)?
            .status
            .success()
    );
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.1.0",
        &sha_v1_1,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_v1_1, &sha_v1_1, false)?
            .status
            .success()
    );
    assert!(
        f.guest_app(&["rollback", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    let st_dis: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    let dep_dis: serde_json::Value = serde_json::from_slice(&std::fs::read(
        f.env.path("etc-root/acme/sync-app/deployed.json"),
    )?)?;
    assert_eq!(st_dis["timer_active"], false);
    assert_eq!(st_dis["standing"]["quiesced"], true);
    assert_eq!(dep_dis["enabled"], false);
    // Re-enable v1.0.0 for migration tests below.
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.0",
        &sha_v1,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_v1, &sha_v1, false)?
            .status
            .success()
    );

    // Partial/failed migration (exit 10 + state_dirty) must NOT publish migrated state or disable v1.0.0.
    let (arch_v2, sha_v2) =
        f.build_package_tarball("v2", "2.0.0", 2, 2, &["check", "run", "migrate"])?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "2.0.0",
        &sha_v2,
        r#"{"mode":"migrate-partial","state_ver":2}"#,
    )?;
    assert!(
        !f.deploy("acme", "sync-app", &arch_v2, &sha_v2, true)?
            .status
            .success()
    );
    assert!(
        !f.env
            .instrukt_home()
            .join("companies/acme/.instrukt/apps/sync-app/state/migrated.json")
            .exists()
    );
    let st_after_partial: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    assert_eq!(st_after_partial["standing"]["active_version"], "1.0.0");
    assert_eq!(st_after_partial["standing"]["state_schema_version"], 1);
    assert_eq!(st_after_partial["timer_active"], true);

    // State-advancing upgrade v2.0.0 requires --allow-migrate.
    // Case A: enable registers boot enablement then fails, while disable succeeds -> timer confirmed
    // disabled + inactive, standing records state_schema_version 2 + quiesced: true, rollback to v1 refused.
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
    let dep_v2_enfail = f.guest_app_with_env(
        &[
            "deploy",
            "--company",
            "acme",
            "--app",
            "sync-app",
            "--archive",
            path_str(&arch_v2)?,
            "--sha256",
            &sha_v2,
            "--allow-migrate",
        ],
        &[("TEST_SYSTEMCTL_FAIL_ENABLE_AFTER_REGISTER", "1")],
    )?;
    assert!(!dep_v2_enfail.status.success());
    let is_en_after_fail = f
        .env
        .command(&f.bin_dir.join("systemctl"), f.env.home())
        .args(["is-enabled", "instrukt-app-acme-sync-app.timer"])
        .output()?;
    assert_eq!(text(&is_en_after_fail.stdout).trim(), "disabled");
    let st_v2_q: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    assert_eq!(st_v2_q["standing"]["state_schema_version"], 2);
    assert_eq!(st_v2_q["standing"]["quiesced"], true);
    assert_eq!(st_v2_q["timer_active"], false);
    assert!(
        !f.guest_app(&["rollback", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );

    // Case B: enable registers boot enablement then fails AND disable cannot confirm quiescence ->
    // deploy surfaces unresolved recovery and does NOT falsely record quiesced: true.
    let (arch_v2_1, sha_v2_1) =
        f.build_package_tarball("v2_1", "2.1.0", 2, 2, &["check", "run"])?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "2.1.0",
        &sha_v2_1,
        r#"{"mode":"ok","state_ver":2}"#,
    )?;
    let dep_v2_unres = f.guest_app_with_env(
        &[
            "deploy",
            "--company",
            "acme",
            "--app",
            "sync-app",
            "--archive",
            path_str(&arch_v2_1)?,
            "--sha256",
            &sha_v2_1,
        ],
        &[
            ("TEST_SYSTEMCTL_FAIL_ENABLE_AFTER_REGISTER", "1"),
            ("TEST_SYSTEMCTL_FAIL_DISABLE_AFTER_ENABLE", "1"),
        ],
    )?;
    assert!(!dep_v2_unres.status.success());
    let unres_stderr =
        text(&dep_v2_unres.stderr).replace(&format!("2.1.0-{}", &sha_v2_1[..12]), "2.1.0-<sha12>");
    insta::assert_snapshot!(
        unres_stderr.trim(),
        @"guest-app: failed enabling instrukt-app-acme-sync-app.timer after switching 2.1.0-<sha12> and could not confirm timer quiesced (unresolved recovery; recorded state schema v2)"
    );
    let is_en_unres = f
        .env
        .command(&f.bin_dir.join("systemctl"), f.env.home())
        .args(["is-enabled", "instrukt-app-acme-sync-app.timer"])
        .output()?;
    assert_eq!(text(&is_en_unres.stdout).trim(), "enabled");
    let st_v2_unres: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    assert_eq!(st_v2_unres["timer_active"], false);
    assert_eq!(st_v2_unres["standing"]["quiesced"], false);
    assert_eq!(st_v2_unres["standing"]["state_schema_version"], 2);

    // Case C: clean authorized state-advancing migration v2 -> v3 succeeds end-to-end, publishes
    // migrated data durably, preserves it across resumed service execution, and refuses downgrade to v2.
    let (arch_v3, sha_v3) =
        f.build_package_tarball("v3", "3.0.0", 3, 3, &["check", "run", "migrate"])?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "3.0.0",
        &sha_v3,
        r#"{"mode":"ok","state_ver":3}"#,
    )?;
    let dep_v3 = f.deploy("acme", "sync-app", &arch_v3, &sha_v3, true)?;
    assert!(dep_v3.status.success(), "{}", text(&dep_v3.stderr));
    let migrated_path = f
        .env
        .instrukt_home()
        .join("companies/acme/.instrukt/apps/sync-app/state/migrated.json");
    let migrated_after_deploy: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&migrated_path)?)?;
    assert_eq!(migrated_after_deploy["schema_version"], 3);
    assert_eq!(migrated_after_deploy["migrated"], true);
    let st_v3: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    assert_eq!(st_v3["standing"]["active_version"], "3.0.0");
    assert_eq!(st_v3["standing"]["state_schema_version"], 3);
    assert_eq!(st_v3["standing"]["quiesced"], false);
    assert_eq!(st_v3["timer_active"], true);
    assert!(f.start_service_unit("acme", "sync-app")?.status.success());
    let migrated_after_run: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&migrated_path)?)?;
    assert_eq!(migrated_after_run["schema_version"], 3);
    assert_eq!(migrated_after_run["migrated"], true);
    assert!(
        !f.guest_app(&["rollback", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );

    // In-place backup restore interval: after quiescing and restoring the historical v1.0.0
    // standing.json while v3.0.0 remains the local installed release, non-root status MUST still
    // report the v3.0.0 local executable (from guest-local deployed.json) rather than historical
    // standing.json, and then report v1.0.0 once executable rollback completes.
    let expected_v3_rel = std::fs::read_link(f.env.path("install-root/acme/sync-app/current"))?
        .file_name()
        .context("expected v3 symlink basename")?
        .to_string_lossy()
        .into_owned();
    assert!(
        f.guest_app(&["quiesce", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    std::fs::write(&standing_path, &saved_v1_standing)?;
    std::fs::set_permissions(&app_install_dir, std::fs::Permissions::from_mode(0o000))?;
    let st_restore_interval_json_out =
        f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?;
    let st_restore_interval_txt_out =
        f.guest_app(&["status", "--company", "acme", "--app", "sync-app"])?;
    std::fs::set_permissions(&app_install_dir, std::fs::Permissions::from_mode(0o750))?;
    let st_restore_interval_json: serde_json::Value =
        serde_json::from_slice(&st_restore_interval_json_out.stdout)?;
    assert_eq!(st_restore_interval_json["current_release"], expected_v3_rel);
    assert_eq!(
        st_restore_interval_json["release_selector"],
        "deployed_record"
    );
    assert_eq!(
        st_restore_interval_json["standing"]["active_version"],
        "1.0.0"
    );
    insta::assert_snapshot!(
        text(&st_restore_interval_txt_out.stdout)
            .trim()
            .replace(&expected_v3_rel, "<v3-rel>"),
        @"company=acme app=sync-app release=<v3-rel> release_selector=deployed_record timer_active=false timer_enabled=false"
    );
    let rb_after_restore = f.guest_app(&[
        "rollback",
        "--company",
        "acme",
        "--app",
        "sync-app",
        "--to",
        &expected_same_rel,
    ])?;
    assert!(
        rb_after_restore.status.success(),
        "{}",
        text(&rb_after_restore.stderr)
    );
    std::fs::set_permissions(&app_install_dir, std::fs::Permissions::from_mode(0o000))?;
    let st_post_rb_json_out =
        f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?;
    std::fs::set_permissions(&app_install_dir, std::fs::Permissions::from_mode(0o750))?;
    let st_post_rb_json: serde_json::Value = serde_json::from_slice(&st_post_rb_json_out.stdout)?;
    assert_eq!(st_post_rb_json["current_release"], expected_same_rel);
    assert_eq!(st_post_rb_json["release_selector"], "deployed_record");

    // Offline python-wheelhouse: external URL AND pre-existing venv/ rejected; clean wheelhouse deploys & runs.
    f.init_and_load_creds("acme", "whl-app", "erp-whl", "grant-whl")?;
    let (bad_whl, bad_whl_sha) = f.build_wheelhouse_tarball(
        "whl-bad",
        Some("synwheel @ https://example.invalid/synwheel-1.0.0-py3-none-any.whl\n"),
        false,
    )?;
    f.write_declaration(
        "acme",
        "whl-app",
        "syn-wheel",
        "1.0.0",
        &bad_whl_sha,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        !f.deploy("acme", "whl-app", &bad_whl, &bad_whl_sha, false)?
            .status
            .success()
    );
    let (prevenv_whl, prevenv_sha) = f.build_wheelhouse_tarball("whl-prevenv", None, true)?;
    f.write_declaration(
        "acme",
        "whl-app",
        "syn-wheel",
        "1.0.0",
        &prevenv_sha,
        r#"{"mode":"ok"}"#,
    )?;
    let prevenv_out = f.deploy("acme", "whl-app", &prevenv_whl, &prevenv_sha, false)?;
    assert!(!prevenv_out.status.success());
    insta::assert_snapshot!(
        text(&prevenv_out.stderr).trim(),
        @"
    guest-app: refusing package archive containing pre-existing venv directory
    guest-app: python-wheelhouse validation failed (python3 >= 3.9 and strict hash-pinned local wheels required)
    "
    );

    let (good_whl, good_whl_sha) = f.build_wheelhouse_tarball("whl-ok", None, false)?;
    f.write_declaration(
        "acme",
        "whl-app",
        "syn-wheel",
        "1.0.0",
        &good_whl_sha,
        r#"{"mode":"ok"}"#,
    )?;
    let dep_whl = f.deploy("acme", "whl-app", &good_whl, &good_whl_sha, false)?;
    assert!(dep_whl.status.success(), "{}", text(&dep_whl.stderr));
    let run_whl = f.start_service_unit("acme", "whl-app")?;
    assert!(run_whl.status.success(), "{}", text(&run_whl.stderr));
    let whl_state: serde_json::Value = serde_json::from_slice(&std::fs::read(
        f.env
            .instrukt_home()
            .join("companies/acme/.instrukt/apps/whl-app/state/wheel.json"),
    )?)?;
    assert_eq!(whl_state["erp"], "erp-whl");
    Ok(())
}

// spec: project/instrukt/spec/feature/distribution/company-guest-applications UC-GA2
#[test]
fn exclusive_lock_serializes_runs_and_preserves_rotated_grants_while_check_and_preview_keep_state_clean()
-> Result<()> {
    let f = GuestFixture::new()?;
    f.setup_company("acme")?;
    f.init_and_load_creds("acme", "sync-app", "erp-secret", "grant-initial")?;

    // Store an optional credential slot NOT granted by app.json; app must never see it decrypted.
    assert!(
        f.guest_app_with_stdin(
            &[
                "credential",
                "set",
                "--company",
                "acme",
                "--app",
                "sync-app",
                "--slot",
                "extra_opt",
            ],
            "ungranted-secret",
        )?
        .status
        .success()
    );

    let (arch, sha) =
        f.build_package_tarball("excl", "1.0.0", 1, 1, &["check", "preview", "run"])?;

    // Declaration granting a slot absent from app-package.json is rejected at deploy.
    let mut undecl = DeclOptions::standard("syn-pub", "1.0.0", &sha, r#"{"mode":"ok"}"#);
    undecl.credentials = serde_json::json!([
        { "name": "erp_token", "renewable": false },
        { "name": "oauth_grant", "renewable": true },
        { "name": "stale_legacy_slot", "renewable": false }
    ]);
    f.write_decl("acme", "sync-app", undecl)?;
    assert!(
        !f.deploy("acme", "sync-app", &arch, &sha, false)?
            .status
            .success()
    );

    let lock_log = f.env.path("lock-order.log");
    let entered_flag = f.env.path("lock-entered.flag");
    let release_flag = f.env.path("lock-release.flag");
    let cfg = serde_json::json!({
        "mode": "barrier-lock",
        "lock_log": lock_log.display().to_string(),
        "entered_flag": entered_flag.display().to_string(),
        "release_flag": release_flag.display().to_string()
    })
    .to_string();
    f.write_declaration("acme", "sync-app", "syn-pub", "1.0.0", &sha, &cfg)?;
    assert!(
        f.deploy("acme", "sync-app", &arch, &sha, false)?
            .status
            .success()
    );

    // Deterministic barrier contention proof (zero guessed sleep):
    // 1. c1 acquires lock and writes entered_flag.
    // 2. c2_timeout attempts manual run with INSTRUKT_APP_LOCK_WAIT_SEC=1 and MUST time out on real flock.
    // 3. c2_wait queues behind c1, then release_flag lets both finish serially with non-overlapping log.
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
    let wait_start = Instant::now();
    while !entered_flag.exists() {
        if wait_start.elapsed() > Duration::from_secs(10) {
            return Err(anyhow!("timed out waiting for first run to acquire lock"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let c2_timeout = f.guest_app_with_env(
        &["run", "--company", "acme", "--app", "sync-app", "--manual"],
        &[("INSTRUKT_APP_LOCK_WAIT_SEC", "1")],
    )?;
    assert!(!c2_timeout.status.success());
    assert!(c1.try_wait()?.is_none());
    assert_eq!(std::fs::read_to_string(&lock_log)?, "enter:1.0.0\n");

    let mut c2_wait = f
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
    std::fs::write(&release_flag, "go\n")?;
    assert!(c1.wait()?.success());
    assert!(c2_wait.wait()?.success());
    let events: Vec<String> = std::fs::read_to_string(&lock_log)?
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        events,
        vec!["enter:1.0.0", "exit:1.0.0", "enter:1.0.0", "exit:1.0.0"]
    );

    // Preview rotates renewable grant while discarding state mutations — read back BEFORE next rotation.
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
    assert!(
        f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    let cursor_after_preview: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state_dir.join("cursor.json"))?)?;
    assert_eq!(cursor_after_preview["oauth"], "rotated-on-preview");

    // 1. Declared non-renewable slot update (erp_token) is refused and leaves erp_token unchanged.
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.1",
        &sha_prev,
        r#"{"mode":"tamper-nonrenewable"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_prev, &sha_prev, false)?
            .status
            .success()
    );
    let tamper_decl = f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?;
    assert!(!tamper_decl.status.success());
    insta::assert_snapshot!(
        text(&tamper_decl.stderr).trim(),
        @"guest-app: refusing unauthorized or non-renewable credential update"
    );

    // 2. Unknown secret-named update file emits ONLY fixed redacted diagnostic (never echoes filename).
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.1",
        &sha_prev,
        r#"{"mode":"tamper-secret-name"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_prev, &sha_prev, false)?
            .status
            .success()
    );
    let tamper_out = f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?;
    assert!(!tamper_out.status.success());
    insta::assert_snapshot!(
        text(&tamper_out.stderr).trim(),
        @"guest-app: refusing unauthorized or non-renewable credential update"
    );

    // 3. Contradictory result (exit 10 + status=ok + schema v99) is rejected without committing or altering standing.
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.1",
        &sha_prev,
        r#"{"mode":"contradictory-result"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_prev, &sha_prev, false)?
            .status
            .success()
    );
    assert!(
        !f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    assert!(!state_dir.join("contradictory.txt").exists());
    let st_contra: serde_json::Value = serde_json::from_slice(
        &f.guest_app(&["status", "--company", "acme", "--app", "sync-app", "--json"])?
            .stdout,
    )?;
    assert_eq!(st_contra["standing"]["state_schema_version"], 1);

    // 4. Exit 10 with status=failed, retryable=false, state_dirty=true (matching schema v1) must NOT commit state.
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.1",
        &sha_prev,
        r#"{"mode":"failed-nonretryable-dirty"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_prev, &sha_prev, false)?
            .status
            .success()
    );
    assert!(
        !f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    assert!(!state_dir.join("failed-dirty.txt").exists());

    // 5. Malformed standing.json fails closed on run, deploy, and rollback without overwriting compatibility metadata.
    let standing_path = f
        .env
        .instrukt_home()
        .join("companies/acme/.instrukt/apps/sync-app/standing.json");
    let saved_standing = std::fs::read(&standing_path)?;
    std::fs::write(&standing_path, "{malformed")?;
    assert_eq!(
        f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?
            .status
            .code(),
        Some(40)
    );
    assert_eq!(std::fs::read_to_string(&standing_path)?, "{malformed");
    assert!(
        !f.deploy("acme", "sync-app", &arch_prev, &sha_prev, false)?
            .status
            .success()
    );
    assert!(
        !f.guest_app(&["rollback", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    std::fs::write(&standing_path, saved_standing)?;

    // A generation that is not a number counts as no earlier success; its text is never computed with.
    let mut mistyped: serde_json::Value = serde_json::from_slice(&std::fs::read(&standing_path)?)?;
    mistyped["last_success_generation"] = serde_json::json!("3 + 4");
    std::fs::write(&standing_path, mistyped.to_string())?;
    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.1",
        &sha_prev,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_prev, &sha_prev, false)?
            .status
            .success()
    );
    std::fs::write(&standing_path, mistyped.to_string())?;
    assert!(
        f.guest_app(&["run", "--company", "acme", "--app", "sync-app"])?
            .status
            .success()
    );
    let restarted: serde_json::Value = serde_json::from_slice(&std::fs::read(&standing_path)?)?;
    assert_eq!(restarted["last_success_generation"], 1);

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

    f.write_declaration(
        "acme",
        "sync-app",
        "syn-pub",
        "1.0.1",
        &sha_prev,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        f.deploy("acme", "sync-app", &arch_prev, &sha_prev, false)?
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
    assert_eq!(cursor["erp"], "erp-secret");
    assert_eq!(cursor["runs"], 5);

    // The company home is written as the company account, so nothing there needs its owner repaired.
    let ops = f.accounts_ops_log()?;
    assert!(ops.contains("setpriv --reuid=1001 --regid=1001 --init-groups"));
    let company_home = f.env.instrukt_home().join("companies");
    assert!(!ops.lines().any(
        |line| line.starts_with("chown ") && line.contains(&company_home.display().to_string())
    ));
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
        let dep = guest.deploy(slug, "cal-pub", &arch, &sha, false)?;
        assert!(dep.status.success(), "{}", text(&dep.stderr));
        let run = guest.start_service_unit(slug, "cal-pub")?;
        assert!(run.status.success(), "{}", text(&run.stderr));
    }

    // Distinct iapp-* accounts created, chown applied, setpriv drops privileges with --no-new-privs.
    let alpha_ops = alpha.accounts_ops_log()?;
    let beta_ops = beta.accounts_ops_log()?;
    assert!(
        alpha_ops.contains("useradd --system --no-create-home --shell /usr/sbin/nologin iapp-")
    );
    assert!(alpha_ops.contains("setpriv --reuid="));
    assert!(alpha_ops.contains("--clear-groups --no-new-privs"));
    assert!(beta_ops.contains("useradd --system --no-create-home --shell /usr/sbin/nologin iapp-"));
    let alpha_user = alpha
        .fake_accounts()?
        .as_object()
        .context("accounts object")?
        .keys()
        .find(|k| k.starts_with("iapp-"))
        .cloned()
        .context("missing alpha iapp user")?;
    let beta_user = beta
        .fake_accounts()?
        .as_object()
        .context("accounts object")?
        .keys()
        .find(|k| k.starts_with("iapp-"))
        .cloned()
        .context("missing beta iapp user")?;
    assert_ne!(alpha_user, beta_user);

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

    // Quiesce fails closed if timer still reports enabled; succeeds once disabled+inactive.
    assert!(
        !alpha
            .guest_app_with_env(
                &["quiesce", "--company", "alpha", "--app", "cal-pub"],
                &[("TEST_SYSTEMCTL_FORCE_ENABLED", "1")],
            )?
            .status
            .success()
    );
    let q_out = alpha.guest_app(&["quiesce", "--company", "alpha", "--app", "cal-pub"])?;
    assert!(q_out.status.success(), "{}", text(&q_out.stderr));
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

    // Restore onto brand-new guest with a NEW host credential secret; stream recovery key via stdin.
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

    let recovery_key_text = std::fs::read_to_string(&alpha.recovery_key)?;
    let rec_out = alpha_rebuilt.guest_app_with_stdin(
        &[
            "recover-credentials",
            "--company",
            "alpha",
            "--app",
            "cal-pub",
            "--recovery-identity",
            "-",
            "--recovery-recipient",
            &alpha.recovery_pub,
        ],
        &recovery_key_text,
    )?;
    assert!(rec_out.status.success(), "{}", text(&rec_out.stderr));
    assert_eq!(
        std::fs::read_dir(alpha_rebuilt.env.path("run-root"))?.count(),
        0
    );

    // Before deploying on the rebuilt guest, status reports release=none / release_selector=absent
    // even though restored standing.json carries the source guest's historical standing.
    let pre_dep_json: serde_json::Value = serde_json::from_slice(
        &alpha_rebuilt
            .guest_app(&["status", "--company", "alpha", "--app", "cal-pub", "--json"])?
            .stdout,
    )?;
    assert_eq!(pre_dep_json["current_release"], "");
    assert_eq!(pre_dep_json["release_selector"], "absent");
    let pre_dep_txt =
        alpha_rebuilt.guest_app(&["status", "--company", "alpha", "--app", "cal-pub"])?;
    insta::assert_snapshot!(
        text(&pre_dep_txt.stdout).trim(),
        @"company=alpha app=cal-pub release=none release_selector=absent timer_active=false timer_enabled=false"
    );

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
            .start_service_unit("alpha", "cal-pub")?
            .status
            .success()
    );
    let post_dep_json: serde_json::Value = serde_json::from_slice(
        &alpha_rebuilt
            .guest_app(&["status", "--company", "alpha", "--app", "cal-pub", "--json"])?
            .stdout,
    )?;
    let expected_rebuilt_rel =
        std::fs::read_link(alpha_rebuilt.env.path("install-root/alpha/cal-pub/current"))?
            .file_name()
            .context("expected rebuilt symlink basename")?
            .to_string_lossy()
            .into_owned();
    assert_eq!(expected_rebuilt_rel, format!("1.0.0-{}", &sha_r[..12]));
    assert_eq!(post_dep_json["current_release"], expected_rebuilt_rel);
    assert_eq!(post_dep_json["release_selector"], "readable");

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
    let nats = f.env.nats_declaration();
    std::fs::write(
        f.env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n  disk_headroom_floor: 1\n  notify: {}\n{nats}",
            f.env.path("notify-sink.sh").display()
        ),
    )?;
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

    // Run through the generated systemd service unit (ExecStart= + Environment=).
    let run1 = f.start_service_unit("acme", "cal-pub")?;
    assert!(!run1.status.success());
    assert_eq!(text(&run1.stdout), "");
    assert_eq!(text(&run1.stderr), "");

    let run2 = f.start_service_unit("acme", "cal-pub")?;
    assert!(!run2.status.success());
    assert_eq!(text(&run2.stdout), "");
    assert_eq!(text(&run2.stderr), "");

    // Scheduled credential decryption failure through the same service unit also records a redacted alert
    // and exits with reserved service code 86 (already reported), while manual mode preserves exit 30.
    std::fs::write(&f.host_cred_key, "corrupted-host-key\n")?;
    let dec_fail = f.start_service_unit("acme", "cal-pub")?;
    assert_eq!(dec_fail.status.code(), Some(86));
    let dec_manual = f.guest_app(&["run", "--company", "acme", "--app", "cal-pub", "--manual"])?;
    assert_eq!(dec_manual.status.code(), Some(30));
    std::fs::write(&f.host_cred_key, "guest-host-key-v1\n")?;

    // Scheduled exit-10 partial run records ONLY one `transient` episode (no duplicate from ExecStopPost),
    // while manual mode preserves exact package exit 10.
    f.write_declaration(
        "acme",
        "cal-pub",
        "syn-pub",
        "1.0.0",
        &sha,
        r#"{"mode":"partial-transient"}"#,
    )?;
    assert!(
        f.deploy("acme", "cal-pub", &arch, &sha, false)?
            .status
            .success()
    );
    let partial_run = f.start_service_unit("acme", "cal-pub")?;
    assert_eq!(partial_run.status.code(), Some(86));
    let partial_manual =
        f.guest_app(&["run", "--company", "acme", "--app", "cal-pub", "--manual"])?;
    assert_eq!(partial_manual.status.code(), Some(10));

    // Package exiting 75 (EX_TEMPFAIL) without valid result is classified as `runtime_error` by
    // invoke_release and translated to 86 in --service mode, so ExecStopPost does NOT double-alert as `timeout`.
    f.write_declaration(
        "acme",
        "cal-pub",
        "syn-pub",
        "1.0.0",
        &sha,
        r#"{"mode":"exit-75-no-result"}"#,
    )?;
    let dep_75 = f.guest_app_with_env(
        &[
            "deploy",
            "--company",
            "acme",
            "--app",
            "cal-pub",
            "--archive",
            path_str(&arch)?,
            "--sha256",
            &sha,
        ],
        &[("INSTRUKT_APP_LOCK_WAIT_SEC", "1")],
    )?;
    assert!(dep_75.status.success(), "{}", text(&dep_75.stderr));
    let pkg_75 = f.start_service_unit("acme", "cal-pub")?;
    assert_eq!(pkg_75.status.code(), Some(86));

    // Real lock-wait timeout (exit 75 from ensure_locked BEFORE invoke_release) IS alerted as `timeout` by ExecStopPost.
    {
        let _held = LockGuard::try_acquire(
            &f.env
                .instrukt_home()
                .join("companies/acme/.instrukt/app-cal-pub.lock"),
        )?
        .context("expected lock acquisition")?;
        let lock_to = f.start_service_unit("acme", "cal-pub")?;
        assert_eq!(lock_to.status.code(), Some(75));
    }

    // Unreported pre-alert exit 1 in ExecStart (e.g. missing current selector) IS caught by ExecStopPost
    // on a separate app so its episode is distinctly observable.
    f.init_and_load_creds("acme", "broken-svc", "erp-b", "grant-b")?;
    f.write_declaration(
        "acme",
        "broken-svc",
        "syn-pub",
        "1.0.0",
        &sha,
        r#"{"mode":"ok"}"#,
    )?;
    assert!(
        f.deploy("acme", "broken-svc", &arch, &sha, false)?
            .status
            .success()
    );
    std::fs::remove_file(f.env.path("install-root/acme/broken-svc/current"))?;
    let pre_alert_fail = f.start_service_unit("acme", "broken-svc")?;
    assert_eq!(pre_alert_fail.status.code(), Some(1));

    // External service-manager timeout (SERVICE_RESULT=timeout, e.g. TimeoutStartSec) is classified
    // independently from lock-wait timeout (EXIT_STATUS=75) with its own episode on broken-svc.
    let ext_svc_timeout = f.guest_app_with_env(
        &[
            "report-service-failure",
            "--company",
            "acme",
            "--app",
            "broken-svc",
        ],
        &[("SERVICE_RESULT", "timeout"), ("EXIT_STATUS", "killed")],
    )?;
    assert!(
        ext_svc_timeout.status.success(),
        "{}",
        text(&ext_svc_timeout.stderr)
    );

    // Native flock open failure (EX_NOINPUT=66) is NOT suppressed as already-reported.
    let flock_ex_noinput = f.guest_app_with_env(
        &[
            "report-service-failure",
            "--company",
            "acme",
            "--app",
            "open-fail",
        ],
        &[("SERVICE_RESULT", "exit-code"), ("EXIT_STATUS", "66")],
    )?;
    assert!(
        flock_ex_noinput.status.success(),
        "{}",
        text(&flock_ex_noinput.stderr)
    );
    assert!(
        !f.env
            .path("etc-root/acme/cal-pub/last-reported-invocation")
            .exists()
    );

    let alerts_snapshot = f
        .recorded_alerts()?
        .into_iter()
        .map(|(ep, sum)| format!("{ep} | {sum}"))
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!(
        alerts_snapshot,
        @"
    app.acme.cal-pub.provider_error.0 | Guest application cal-pub for acme failed (provider_error, retryable=true); inspect standing.json.
    app.acme.cal-pub.auth_error.0 | Guest application cal-pub for acme failed (auth_error, retryable=false); inspect standing.json.
    app.acme.cal-pub.transient.0 | Guest application cal-pub for acme failed (transient, retryable=true); inspect standing.json.
    app.acme.cal-pub.runtime_error.0 | Guest application cal-pub for acme failed (runtime_error, retryable=false); inspect standing.json.
    app.acme.cal-pub.timeout.0 | Guest application cal-pub for acme failed (timeout, retryable=true); inspect standing.json.
    app.acme.broken-svc.runtime_error.0 | Guest application broken-svc for acme failed (runtime_error, retryable=false); inspect standing.json.
    app.acme.broken-svc.timeout.0 | Guest application broken-svc for acme failed (timeout, retryable=true); inspect standing.json.
    app.acme.open-fail.runtime_error.0 | Guest application open-fail for acme failed (runtime_error, retryable=false); inspect standing.json.
    "
    );

    // Drive the real retained operator-alert consumer (`instrukt tick`) and snapshot complete delivery at runner.notify.
    let tick = f.env.instrukt(f.env.home()).arg("tick").output()?;
    assert!(tick.status.success(), "{}", text(&tick.stderr));
    let machine_id = std::fs::read_to_string(f.env.instrukt_home().join("state/machine-id"))?
        .trim()
        .to_owned();
    let delivered_normalized =
        std::fs::read_to_string(&f.notify_log)?.replace(&machine_id, "<machine-id>");
    insta::assert_snapshot!(
        delivered_normalized.trim(),
        @"
    computer:<machine-id>
    computer:<machine-id>
    computer:<machine-id>
    computer:<machine-id>
    computer:<machine-id>
    computer:<machine-id>
    computer:<machine-id>
    computer:<machine-id>
    "
    );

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
            "#!/bin/sh\ncd '{root_trim}/guests' || exit 1\ncase \"$*\" in\n  'list --format {{{{.Status}}}} '*) cat \"$4\" ;;\n  'shell --workdir / '*) shift 4; [ \"$2\" != -ls ] || set -- bash -s; if [ -n \"${{TEST_FLEET_INJECT_GARBAGE:-}}\" ]; then cat >/dev/null; echo 'RAW_GUEST_SECRET_XYZ'; exit 0; fi; exec env PATH='{guest_bin}:{bin}:{path}' \"$@\" ;;\n  *) exit 64 ;;\nesac\n",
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
    let run_fleet = |extra_env: &[(&str, &str)]| -> Result<Output> {
        let mut cmd = f
            .env
            .command(&common::tool_executable("bash"), f.env.home());
        cmd.env("INSTRUKT_FLEET_MANIFEST", &manifest_path)
            .env("INSTRUKT_FLEET_STATE", f.env.path("fleet-state"));
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        Ok(cmd.arg(hosting.join("fleet-smoke.sh")).output()?)
    };

    let fleet_app_marker = f.env.path("fleet-state/acme.app-cal-pub");
    let out1 = run_fleet(&[])?;
    assert!(out1.status.success(), "{}", text(&out1.stderr));
    insta::assert_snapshot!(
        text(&out1.stdout).trim(),
        @"Fleet check: guest acme application cal-pub is stale or inactive (never-succeeded)"
    );
    assert!(run_fleet(&[])?.status.success());
    let stale_first_seen = std::fs::read_to_string(&fleet_app_marker)?
        .trim()
        .to_owned();
    assert!(stale_first_seen.parse::<u64>().is_ok());
    let expected_stale_episode = format!("fleet.acme.app-cal-pub.{stale_first_seen}");
    let alerts_after_stale = f.recorded_alerts()?;
    assert_eq!(alerts_after_stale.len(), 9);
    assert_eq!(alerts_after_stale[8].0, expected_stale_episode);
    insta::assert_snapshot!(
        alerts_after_stale[8].1.as_str(),
        @"Fleet check: guest acme application cal-pub is stale or inactive (never-succeeded)"
    );

    // Unexpected raw guest output is collapsed to allowlisted `unreadable`, never interpolated.
    let out_garbage = run_fleet(&[("TEST_FLEET_INJECT_GARBAGE", "1")])?;
    assert!(out_garbage.status.success());
    insta::assert_snapshot!(
        text(&out_garbage.stdout).trim(),
        @"
    Fleet check: guest acme has less than 20 GiB free or cannot be read
    Fleet check: guest acme has no current offsite backup (unreadable)
    Fleet check: guest acme application cal-pub is stale or inactive (unreadable)
    "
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
    assert!(f.start_service_unit("acme", "cal-pub")?.status.success());
    let out_fresh = run_fleet(&[])?;
    assert!(out_fresh.status.success(), "{}", text(&out_fresh.stderr));
    assert_eq!(text(&out_fresh.stdout).trim(), "");
    assert!(!fleet_app_marker.exists());

    // Disabling the timer without --now leaves it active but disabled; fleet-smoke must alert
    // once (`timer-disabled`) with a fresh episode key distinct from the recovered stale episode,
    // deduplicate repeated checks, and clear the episode marker upon re-enable.
    let dis_boot = std::process::Command::new(f.bin_dir.join("systemctl"))
        .args(["disable", "instrukt-app-acme-cal-pub.timer"])
        .env("TEST_SYSTEMD_ROOT", f.env.path(""))
        .output()?;
    assert!(dis_boot.status.success(), "{}", text(&dis_boot.stderr));
    let before_disabled_alerts = f.recorded_alerts()?.len();
    let out_dis1 = run_fleet(&[])?;
    assert!(out_dis1.status.success(), "{}", text(&out_dis1.stderr));
    insta::assert_snapshot!(
        text(&out_dis1.stdout).trim(),
        @"Fleet check: guest acme application cal-pub is stale or inactive (timer-disabled)"
    );
    let out_dis2 = run_fleet(&[])?;
    assert!(out_dis2.status.success(), "{}", text(&out_dis2.stderr));
    let disabled_first_seen = std::fs::read_to_string(&fleet_app_marker)?
        .trim()
        .to_owned();
    assert!(disabled_first_seen.parse::<u64>().is_ok());
    let expected_disabled_episode = format!("fleet.acme.app-cal-pub.{disabled_first_seen}");
    assert_ne!(expected_disabled_episode, expected_stale_episode);
    let after_disabled_alerts = f.recorded_alerts()?;
    assert_eq!(after_disabled_alerts.len(), before_disabled_alerts + 1);
    let disabled_alert = after_disabled_alerts
        .last()
        .context("expected timer-disabled alert")?;
    assert_eq!(disabled_alert.0, expected_disabled_episode);
    insta::assert_snapshot!(
        disabled_alert.1.as_str(),
        @"Fleet check: guest acme application cal-pub is stale or inactive (timer-disabled)"
    );

    let re_enable = std::process::Command::new(f.bin_dir.join("systemctl"))
        .args(["enable", "instrukt-app-acme-cal-pub.timer"])
        .env("TEST_SYSTEMD_ROOT", f.env.path(""))
        .output()?;
    assert!(re_enable.status.success(), "{}", text(&re_enable.stderr));
    let out_recovered = run_fleet(&[])?;
    assert!(
        out_recovered.status.success(),
        "{}",
        text(&out_recovered.stderr)
    );
    assert_eq!(text(&out_recovered.stdout).trim(), "");
    assert!(!fleet_app_marker.exists());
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

    // Deploy retire-me with failing cleanup first to verify retire preserves custody on cleanup failure.
    f.init_and_load_creds("acme", "retire-me", "erp-retire-me", "grant-retire-me")?;
    let (arch_ret, sha_ret) =
        f.build_package_tarball("retire-me", "1.0.0", 1, 1, &["check", "run", "cleanup"])?;
    let cfg_fail_clean = serde_json::json!({
        "mode": "fail-cleanup",
        "external_dir": ext_dir.display().to_string()
    })
    .to_string();
    f.write_declaration(
        "acme",
        "retire-me",
        "syn-pub",
        "1.0.0",
        &sha_ret,
        &cfg_fail_clean,
    )?;
    assert!(
        f.deploy("acme", "retire-me", &arch_ret, &sha_ret, false)?
            .status
            .success()
    );
    assert!(f.start_service_unit("acme", "retire-me")?.status.success());
    assert!(
        !f.guest_app(&[
            "retire",
            "--company",
            "acme",
            "--app",
            "retire-me",
            "--cleanup-external",
            "--yes",
        ])?
        .status
        .success()
    );
    assert!(
        f.env
            .path("etc-root/acme/retire-me/local.age.cred")
            .exists()
    );
    assert!(
        f.env
            .instrukt_home()
            .join("companies/acme/.instrukt/apps/retire-me/credentials/erp_token.age")
            .exists()
    );

    // Re-deploy retire-me with working cleanup, plus keep-sibling.
    let cfg_ok_ret =
        serde_json::json!({"mode": "ok", "external_dir": ext_dir.display().to_string()})
            .to_string();
    f.write_declaration(
        "acme",
        "retire-me",
        "syn-pub",
        "1.0.0",
        &sha_ret,
        &cfg_ok_ret,
    )?;
    assert!(
        f.deploy("acme", "retire-me", &arch_ret, &sha_ret, false)?
            .status
            .success()
    );
    f.init_and_load_creds(
        "acme",
        "keep-sibling",
        "erp-keep-sibling",
        "grant-keep-sibling",
    )?;
    let (arch_sib, sha_sib) =
        f.build_package_tarball("keep-sibling", "1.0.0", 1, 1, &["check", "run", "cleanup"])?;
    f.write_declaration(
        "acme",
        "keep-sibling",
        "syn-pub",
        "1.0.0",
        &sha_sib,
        &cfg_ok_ret,
    )?;
    assert!(
        f.deploy("acme", "keep-sibling", &arch_sib, &sha_sib, false)?
            .status
            .success()
    );
    assert!(
        f.start_service_unit("acme", "keep-sibling")?
            .status
            .success()
    );

    let retired_user = std::fs::read_to_string(f.env.path("etc-root/acme/retire-me/managed-user"))?
        .trim()
        .to_owned();
    assert!(f.fake_accounts()?.get(&retired_user).is_some());

    // Retire without --yes fails.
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

    // Retire with --yes succeeds, cleans owned resource, deletes managed account, preserves everything else.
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
    assert!(f.fake_accounts()?.get(&retired_user).is_none());
    assert!(
        f.accounts_ops_log()?
            .contains(&format!("userdel {retired_user}"))
    );

    // Pre-existing account with matching iapp-* name is preserved on retirement.
    let pre_hash = Command::new("python3")
        .args([
            "-c",
            "import hashlib; print('iapp-' + hashlib.sha256(b'acme/preexisting').hexdigest()[:10])",
        ])
        .output()?;
    let pre_user = text(&pre_hash.stdout).trim().to_owned();
    let mut accts = f.fake_accounts()?;
    accts.as_object_mut().context("accounts map")?.insert(
        pre_user.clone(),
        serde_json::json!({"uid": 25000, "gid": 25000, "home": "/nonexistent"}),
    );
    std::fs::write(&f.accounts_db, accts.to_string())?;
    f.init_and_load_creds("acme", "preexisting", "erp-pre", "grant-pre")?;
    let ret_pre = f.guest_app(&[
        "retire",
        "--company",
        "acme",
        "--app",
        "preexisting",
        "--yes",
    ])?;
    assert!(ret_pre.status.success(), "{}", text(&ret_pre.stderr));
    assert!(f.fake_accounts()?.get(&pre_user).is_some());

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
        f.start_service_unit("acme", "keep-sibling")?
            .status
            .success()
    );
    Ok(())
}
