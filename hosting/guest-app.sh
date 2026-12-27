#!/usr/bin/env bash
# Operator-controlled deployment and lifecycle manager for versioned external
# applications inside one isolated company Linux guest
# (project/instrukt/spec/feature/distribution/company-guest-applications).
#
#   guest-app.sh init-custody --company SLUG --app SLUG --recovery-recipient AGE_PUB
#   guest-app.sh credential set --company SLUG --app SLUG --slot NAME [--from-file PATH]
#   guest-app.sh credential list --company SLUG --app SLUG
#   guest-app.sh recover-credentials --company SLUG --app SLUG --recovery-identity PATH|- --recovery-recipient AGE_PUB
#   guest-app.sh deploy --company SLUG --app SLUG --archive PATH --sha256 HEX [--allow-migrate]
#   guest-app.sh check|preview|run --company SLUG --app SLUG [--manual]
#   guest-app.sh rollback --company SLUG --app SLUG [--to RELEASE_ID]
#   guest-app.sh quiesce --company SLUG --app SLUG
#   guest-app.sh status --company SLUG --app SLUG [--json]
#   guest-app.sh retire --company SLUG --app SLUG [--cleanup-external] [--keep-state] --yes
#   guest-app.sh report-service-failure --company SLUG --app SLUG
set -euo pipefail

script_path=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)/$(basename -- "$0")

# Stateless ExecStart -> ExecStopPost exit-status partition:
# - 75 (EX_TEMPFAIL): exclusive lock wait timeout in ensure_locked (-E 75 / python3 fallback).
# - 86: --service mode confirmed that invoke_release/record_adapter_failure already emitted its
#   redacted alert. Disjoint from shell/exec (0..2, 126..127), package codes (10..40), util-linux
#   flock sysexits (64..78 incl. EX_NOINPUT=66), timeout (124), signals (128+), and systemd (200..243).
readonly LOCK_TIMEOUT_EXIT=75
readonly SERVICE_ALERT_REPORTED_EXIT=86

say() { printf '%s\n' "$*"; }
warn_err() { printf 'guest-app: %s\n' "$*" >&2; }
fail() { warn_err "$*"; exit 1; }
has() { command -v "$1" >/dev/null 2>&1; }

require_root() {
    [[ $(id -u) -eq 0 ]] || fail 'must run as root for dedicated unprivileged app execution'
}

sha256_file() {
    if has sha256sum; then sha256sum "$1" | awk '{ print $1 }'
    elif has shasum; then shasum -a 256 "$1" | awk '{ print $1 }'
    else fail 'missing sha256sum or shasum'; fi
}

sha256_str() {
    if has sha256sum; then printf '%s' "$1" | sha256sum | awk '{ print $1 }'
    elif has shasum; then printf '%s' "$1" | shasum -a 256 | awk '{ print $1 }'
    else fail 'missing sha256sum or shasum'; fi
}

validate_slug() {
    local label=$1 value=$2 max=$3
    [[ $value =~ ^[a-z][a-z0-9-]*$ && ${#value} -le $max ]] ||
        fail "invalid $label '$value' (expected lowercase slug <= $max chars)"
}

validate_slot() {
    local value=$1
    [[ $value =~ ^[a-z][a-z0-9_-]*$ && ${#value} -le 64 ]] || {
        warn_err "invalid credential slot '$value'"
        return 1
    }
}

validate_relpath() {
    local label=$1 value=$2
    if [[ -z $value || $value == /* ]]; then
        warn_err "invalid $label path"
        return 1
    fi
    case "/$value/" in
        */../* | */./* | *//* )
            warn_err "unsafe $label path"
            return 1 ;;
    esac
}

list_tree_nul() {
    local root=$1 out=$2
    find "$root" -mindepth 1 -print0 >"$out" || return 1
}

make_list_tmp() {
    local base=${run_root:-${TMPDIR:-/tmp}}
    if [[ ! -d $base || ! -w $base ]]; then
        base=${TMPDIR:-/tmp}
    fi
    mktemp "$base/list.XXXXXX"
}

# Takes the account that owns the tree as its first argument (as_company or as_app).
ensure_no_symlink_tree() {
    local as_owner=$1 root=$2 link
    if [[ -L $root ]]; then
        warn_err 'refusing symlink at managed root'
        return 1
    fi
    [[ -d $root ]] || return 0
    link=$("$as_owner" find "$root" -mindepth 1 -type l -print -quit 2>/dev/null) || {
        warn_err 'failed enumerating managed directory'
        return 1
    }
    if [[ -n $link ]]; then
        warn_err 'refusing symlink inside managed directory'
        return 1
    fi
}

remove_dir_force() {
    local target=$1
    [[ -n $target && -e $target ]] || return 0
    chmod -R u+w "$target" 2>/dev/null || true
    rm -rf "$target"
}

resolve_company_home_dir() {
    if [[ $(id -u) -eq 0 ]] && has getent; then
        local c_home
        c_home=$(getent passwd "$company_user" 2>/dev/null | cut -d: -f6 || true)
        if [[ -n $c_home ]]; then
            printf '%s' "$c_home"
            return 0
        fi
    fi
    printf '%s' "${HOME:-}"
}

resolve_roots() {
    company_user=${INSTRUKT_APP_COMPANY_USER:-company}
    company_group=$company_user
    company_home_dir=$(resolve_company_home_dir)
    # Set only for a root caller, which then drops to this account; any other caller already is unprivileged.
    company_uid="" company_gid=""
    if [[ $(id -u) -eq 0 ]]; then
        id -u "$company_user" >/dev/null 2>&1 ||
            fail "company user '$company_user' not found; set INSTRUKT_APP_COMPANY_USER"
        company_uid=$(id -u "$company_user")
        company_gid=$(id -g "$company_user")
    fi
    if [[ $(id -u) -eq 0 && -z ${INSTRUKT_HOME:-} ]]; then
        [[ -n $company_home_dir ]] || fail "company user '$company_user' not found; set INSTRUKT_HOME"
        instrukt_home="$company_home_dir/.instrukt"
    else
        instrukt_home=${INSTRUKT_HOME:-$HOME/.instrukt}
    fi
    install_root=${INSTRUKT_APP_INSTALL_ROOT:-/opt/instrukt-apps}
    etc_root=${INSTRUKT_APP_ETC_ROOT:-/etc/instrukt-apps}
    systemd_dir=${INSTRUKT_APP_SYSTEMD_DIR:-/etc/systemd/system}
    lock_wait_sec=${INSTRUKT_APP_LOCK_WAIT_SEC:-120}
    [[ $lock_wait_sec =~ ^[0-9]+$ && $lock_wait_sec -ge 1 && $lock_wait_sec -le 3600 ]] ||
        fail "invalid INSTRUKT_APP_LOCK_WAIT_SEC '$lock_wait_sec'"
    run_root=${INSTRUKT_APP_RUN_ROOT:-/run/instrukt-apps}

    company_home="$instrukt_home/companies/$company"
    decl_dir="$company_home/apps/$app"
    decl_file="$decl_dir/app.json"
    dot_instrukt="$company_home/.instrukt"
    lock_file="$dot_instrukt/app-$app.lock"
    dot_app="$dot_instrukt/apps/$app"
    creds_dir="$dot_app/credentials"
    state_dir="$dot_app/state"
    standing_file="$dot_app/standing.json"
    etc_dir="$etc_root/$company/$app"
    install_dir="$install_root/$company/$app"
    manager_file="$install_dir/guest-app.sh"
    unit_base="instrukt-app-$company-$app"
    local hash
    hash=$(sha256_str "$company/$app" | cut -c1-10)
    app_user="iapp-$hash"
}

# Root works on root-owned locations only. Whatever lives under the company home, or in a directory
# the application account owns, is read and changed as that account, and data crosses between
# accounts as a stream. The dropped process starts in / and holds neither the application lock nor,
# unless it is handed a stream, the operator's stdin.
pipe_to_company() {
    if [[ -n $company_uid ]]; then
        (cd / && exec setpriv --reuid="$company_uid" --regid="$company_gid" --init-groups "$@" 9<&-)
    else
        (cd / && exec "$@" 9<&-)
    fi
}

as_company() {
    pipe_to_company "$@" </dev/null
}

pipe_to_app() {
    (cd / && exec setpriv --reuid="$app_uid" --regid="$app_gid" --clear-groups --no-new-privs \
        env -i PATH="$PATH" "$@" 9<&-)
}

as_app() {
    pipe_to_app "$@" </dev/null
}

ensure_company_dir() {
    local dir
    for dir in "$@"; do
        if ! as_company mkdir -p "$dir" || ! as_company chmod 0700 "$dir"; then
            warn_err "account '$company_user' must own $dir and be able to create it"
            return 1
        fi
    done
}

# Atomically replaces a file under the company home with stdin.
store_company_file() {
    local dest=$1 mode=$2 tmp
    tmp="${dest%/*}/.${dest##*/}.tmp.$$"
    if (umask 077 && pipe_to_company tee "$tmp" >/dev/null) &&
        as_company chmod "$mode" "$tmp" && as_company mv -f "$tmp" "$dest"; then
        return 0
    fi
    as_company rm -f "$tmp"
    return 1
}

fix_root_company_group() {
    local target=$1
    if id -u "$company_user" >/dev/null 2>&1; then
        chown "root:$company_group" "$target" || return 1
    fi
}

ensure_etc_dir() {
    mkdir -p "$etc_dir"
    chmod 0711 "$etc_root" "$etc_root/$company"
    fix_root_company_group "$etc_dir"
    chmod 0710 "$etc_dir"
}

# Holds the application lock on fd 9 until this process exits.
ensure_locked() {
    ensure_company_dir "$dot_instrukt" || exit 1
    if [[ ! -e $lock_file && ! -L $lock_file ]]; then
        (umask 077 && as_company touch "$lock_file") || fail "failed creating lock file $lock_file"
    fi
    [[ -f $lock_file && ! -L $lock_file ]] || fail "refusing symlink or non-regular lock file $lock_file"
    # Opened for reading, so this never creates or truncates what the path names.
    exec 9<"$lock_file"
    local rc=0
    if has flock; then
        flock -E "$LOCK_TIMEOUT_EXIT" -w "$lock_wait_sec" 9 || rc=$?
    elif has python3; then
        python3 -I -c '
import errno, fcntl, sys, time
wait_sec, timeout_rc = int(sys.argv[1]), int(sys.argv[2])
deadline = time.monotonic() + wait_sec
while True:
    try:
        fcntl.flock(9, fcntl.LOCK_EX | fcntl.LOCK_NB)
        break
    except OSError as exc:
        if exc.errno not in (errno.EAGAIN, errno.EACCES, errno.EWOULDBLOCK):
            raise
        if time.monotonic() >= deadline:
            sys.stderr.write("guest-app: timed out waiting for exclusive application lock\n")
            sys.exit(timeout_rc)
        time.sleep(0.05)
' "$lock_wait_sec" "$LOCK_TIMEOUT_EXIT" || rc=$?
    else
        fail 'missing flock and python3 for exclusive locking'
    fi
    [[ $rc -eq 0 ]] || exit "$rc"
}

cleanup_tmp() {
    if [[ -n ${ephemeral_dir:-} && -d $ephemeral_dir ]]; then
        chmod -R u+w "$ephemeral_dir" 2>/dev/null || true
        rm -rf "$ephemeral_dir"
    fi
    ephemeral_dir=""
    [[ -z ${archive_copy:-} ]] || rm -f "$archive_copy"
    archive_copy=""
}

atomic_symlink() {
    local target=$1 link=$2 tmp
    tmp="${link}.tmp.$$"
    ln -sfn "$target" "$tmp" || return 1
    if mv -Tf "$tmp" "$link" 2>/dev/null; then
        return 0
    fi
    if has python3; then
        python3 -I -c 'import os, sys; os.replace(sys.argv[1], sys.argv[2])' "$tmp" "$link" || {
            rm -f "$tmp"
            return 1
        }
    else
        rm -f "$tmp"
        ln -sfn "$target" "$link" || return 1
    fi
}

make_ephemeral() {
    cleanup_tmp
    mkdir -p "$run_root" || return 1
    chmod 0711 "$run_root" || return 1
    ephemeral_dir=$(mktemp -d "$run_root/run.XXXXXX") || return 1
    chmod 0700 "$ephemeral_dir" || return 1
    trap cleanup_tmp EXIT
}

require_tools() {
    local tool
    for tool in "$@"; do
        has "$tool" || fail "missing required tool: $tool"
    done
}

validate_schedule_values() {
    local on_boot=$1 on_active=$2 on_cal=$3
    local sched_re='^[0-9A-Za-z .:_/*,-]+$'
    if [[ -n $on_cal ]]; then
        [[ $on_cal != *$'\n'* && $on_cal != *$'\r'* && $on_cal =~ $sched_re && ${#on_cal} -le 128 ]] || {
            warn_err 'invalid on_calendar schedule value'
            return 1
        }
        if has systemd-analyze; then
            systemd-analyze calendar "$on_cal" >/dev/null 2>&1 || {
                warn_err "systemd-analyze rejected on_calendar schedule: $on_cal"
                return 1
            }
        fi
        return 0
    fi
    [[ -n $on_boot && -n $on_active ]] || {
        warn_err 'interval schedule requires both on_boot_sec and on_unit_active_sec'
        return 1
    }
    local v
    for v in "$on_boot" "$on_active"; do
        [[ $v != *$'\n'* && $v != *$'\r'* && $v =~ $sched_re && ${#v} -le 64 ]] || {
            warn_err 'invalid interval schedule value'
            return 1
        }
        if has systemd-analyze; then
            systemd-analyze timespan "$v" >/dev/null 2>&1 || {
                warn_err "systemd-analyze rejected timespan: $v"
                return 1
            }
        fi
    done
}

# Takes one copy of the declaration and its config file, validates it and leaves decl_copy and
# config_copy: deployment uses only what was validated.
snapshot_declaration() {
    [[ -f $decl_file && ! -L $decl_file ]] || fail "missing application declaration: $decl_file"
    decl_copy="$ephemeral_dir/app.json"
    config_copy="$ephemeral_dir/config"
    as_company cat "$decl_file" >"$decl_copy" || fail "unreadable application declaration: $decl_file"
    jq -e --arg app "$app" '
        def safe_sched(max): type == "string" and length > 0 and length <= max
            and (test("[\\n\\r]") | not) and test("^[0-9A-Za-z .:_/*,-]+$");
        type == "object"
        and .schema_version == 1
        and .app == $app
        and (.package | type == "string" and test("^[a-z][a-z0-9-]*$"))
        and (.enabled | type == "boolean")
        and (.release | type == "object"
            and (.version | type == "string" and test("^[0-9]+\\.[0-9]+\\.[0-9]+([+-][0-9A-Za-z.-]+)?$"))
            and (.sha256 | type == "string" and test("^[0-9a-f]{64}$")))
        and (.config_file | type == "string" and length > 0)
        and (.schedule | type == "object"
            and (.timeout_sec | type == "number" and floor == . and . >= 10 and . <= 86400)
            and (.stale_after_sec | type == "number" and floor == . and . >= 60)
            and (
                ((has("on_calendar")) and (.on_calendar | safe_sched(128)))
                or ((has("on_boot_sec")) and (has("on_unit_active_sec"))
                    and (.on_boot_sec | safe_sched(64))
                    and (.on_unit_active_sec | safe_sched(64)))
            )
            and ((has("on_boot_sec") | not) or (.on_boot_sec | safe_sched(64)))
            and ((has("on_unit_active_sec") | not) or (.on_unit_active_sec | safe_sched(64)))
            and ((has("on_calendar") | not) or (.on_calendar | safe_sched(128))))
        and (.credentials | type == "array" and all(
            type == "object"
            and (.name | type == "string" and test("^[a-z][a-z0-9_-]*$"))
            and (.renewable | type == "boolean")))
    ' "$decl_copy" >/dev/null || fail "invalid application declaration: $decl_file"
    local cfg_rel
    cfg_rel=$(jq -r '.config_file' "$decl_copy")
    validate_relpath 'config_file' "$cfg_rel" || exit 1
    [[ -f "$decl_dir/$cfg_rel" && ! -L "$decl_dir/$cfg_rel" ]] ||
        fail "missing or symlinked config_file: $decl_dir/$cfg_rel"
    as_company cat "$decl_dir/$cfg_rel" >"$config_copy" || fail "unreadable config_file: $decl_dir/$cfg_rel"
}

validate_package_manifest() {
    local manifest=$1
    if [[ ! -f $manifest || -L $manifest ]]; then
        warn_err 'missing app-package.json in release'
        return 1
    fi
    jq -e '
        type == "object"
        and .schema_version == 1
        and (.package | type == "string" and test("^[a-z][a-z0-9-]*$"))
        and (.version | type == "string" and test("^[0-9]+\\.[0-9]+\\.[0-9]+([+-][0-9A-Za-z.-]+)?$"))
        and (.state_schema_version | type == "number" and floor == . and . >= 1)
        and (.min_rollback_state_version | type == "number" and floor == . and . >= 1)
        and (.min_rollback_state_version <= .state_schema_version)
        and (.commands | type == "array" and any(. == "check") and any(. == "run")
            and all(. == "check" or . == "preview" or . == "run" or . == "migrate" or . == "cleanup"))
        and (.credentials | type == "array" and all(
            type == "object"
            and (.name | type == "string" and test("^[a-z][a-z0-9_-]*$"))
            and (.required | type == "boolean")
            and (.renewable | type == "boolean")))
        and (.runtime | type == "object" and (
            (.kind == "executable" and (.entrypoint | type == "string" and length > 0))
            or (.kind == "python-wheelhouse"
                and (.python_min | type == "string" and test("^[0-9]+\\.[0-9]+$"))
                and (.requirements | type == "string" and length > 0)
                and (.wheels_dir | type == "string" and length > 0)
                and (.entrypoint | type == "string" and length > 0))))
    ' "$manifest" >/dev/null || {
        warn_err 'invalid app-package.json'
        return 1
    }
}

validate_tar_safety() {
    local archive=$1 tv_list tz_list line path kind rc=0 err_msg=""
    tv_list=$(make_list_tmp) || fail 'failed preparing archive inspection'
    tz_list=$(make_list_tmp) || { rm -f "$tv_list"; fail 'failed preparing archive inspection'; }
    if ! tar -P -tvzf "$archive" >"$tv_list" 2>/dev/null || ! tar -P -tzf "$archive" >"$tz_list" 2>/dev/null; then
        rm -f "$tv_list" "$tz_list"
        fail 'failed inspecting package archive'
    fi
    while IFS= read -r line; do
        [[ -n $line ]] || continue
        kind=${line:0:1}
        case $kind in
            - | d) ;;
            *) err_msg='refusing unsafe archive entry type in package archive'; rc=1; break ;;
        esac
    done <"$tv_list"
    if [[ $rc -eq 0 ]]; then
        while IFS= read -r path; do
            [[ -n $path ]] || continue
            if [[ $path == /* ]]; then
                err_msg='refusing absolute path entry in package archive'
                rc=1
                break
            fi
            case "/$path/" in
                */../*) err_msg='refusing path traversal entry in package archive'; rc=1; break ;;
            esac
        done <"$tz_list"
    fi
    rm -f "$tv_list" "$tz_list"
    [[ $rc -eq 0 ]] || fail "$err_msg"
}

validate_wheelhouse_bundle() {
    local release_dir=$1 req_rel=$2 wheels_rel=$3
    local req_path="$release_dir/$req_rel"
    local wheels_path="$release_dir/$wheels_rel"
    if [[ -e "$release_dir/venv" || -L "$release_dir/venv" ]]; then
        warn_err 'refusing package archive containing pre-existing venv directory'
        return 1
    fi
    [[ -f $req_path && ! -L $req_path ]] || { warn_err 'missing or symlinked requirements file'; return 1; }
    [[ -d $wheels_path && ! -L $wheels_path ]] || { warn_err 'missing or symlinked wheels_dir'; return 1; }

    local list_file wheel_count=0 entry rc=0
    list_file=$(make_list_tmp) || return 1
    if ! list_tree_nul "$wheels_path" "$list_file"; then
        rm -f "$list_file"
        return 1
    fi
    while IFS= read -r -d '' entry; do
        if [[ ! -f $entry || -L $entry || $entry != *.whl ]]; then
            warn_err 'refusing non-wheel or symlink entry in wheels_dir'
            rc=1
            break
        fi
        wheel_count=$((wheel_count + 1))
    done <"$list_file"
    rm -f "$list_file"
    [[ $rc -eq 0 ]] || return 1
    [[ $wheel_count -ge 1 ]] || { warn_err 'wheels_dir contains no wheel files'; return 1; }

    python3 -I -c '
import re, sys
from pathlib import Path

req_re = re.compile(r"^[A-Za-z0-9]([A-Za-z0-9._-]*[A-Za-z0-9])?==[A-Za-z0-9.+_-]+$")
hash_re = re.compile(r"^--hash=sha256:[0-9a-fA-F]{64}$")

raw = Path(sys.argv[1]).read_text(encoding="utf-8")
logical = []
buf = ""
for line in raw.splitlines():
    stripped = line.strip()
    if not stripped or stripped.startswith("#"):
        if buf:
            sys.stderr.write("guest-app: invalid continuation before blank/comment in requirements\n")
            sys.exit(1)
        continue
    if stripped.endswith("\\"):
        buf += stripped[:-1].strip() + " "
    else:
        logical.append((buf + stripped).strip())
        buf = ""
if buf:
    sys.stderr.write("guest-app: dangling line continuation in requirements\n")
    sys.exit(1)
if not logical:
    sys.stderr.write("guest-app: requirements file contains no pinned packages\n")
    sys.exit(1)
for item in logical:
    if any(tok in item for tok in ("://", "@", "/", "..")):
        sys.stderr.write("guest-app: refusing URL, VCS, or path reference in requirements\n")
        sys.exit(1)
    parts = item.split()
    if len(parts) < 2 or not req_re.match(parts[0]):
        sys.stderr.write("guest-app: requirements entry must be pinned pkg==ver with --hash=sha256\n")
        sys.exit(1)
    for h in parts[1:]:
        if not hash_re.match(h):
            sys.stderr.write("guest-app: refusing non-hash directive in requirements\n")
            sys.exit(1)
' "$req_path"
}

finalize_release_permissions() {
    local release_dir=$1
    id -u "$app_user" >/dev/null 2>&1 || fail "missing dedicated app user $app_user; run init-custody"
    chmod 0711 "$install_root" "$install_root/$company"
    chown "root:$app_user" "$install_dir" "$install_dir/releases"
    chown -R "root:$app_user" "$release_dir"
    chmod 0750 "$install_dir" "$install_dir/releases"
    chmod -R g+rX,o-rwx,a-w "$release_dir"
    find "$release_dir" -type d -exec chmod 0550 {} +
    chmod 0440 "$release_dir/config.snapshot" "$release_dir/release.meta.json" "$release_dir/app-package.json"
}

decrypt_local_age_key() {
    local out=$1
    if [[ ! -f "$etc_dir/local.age.cred" ]]; then
        warn_err "missing local credential custody at $etc_dir/local.age.cred; run init-custody"
        return 1
    fi
    systemd-creds decrypt --name=local-age-key "$etc_dir/local.age.cred" "$out" >/dev/null 2>&1 && chmod 0600 "$out"
}

encrypt_slot_file() {
    local slot=$1 src=$2 local_pub recovery_pub sealed="$ephemeral_dir/sealed.age"
    validate_slot "$slot" || return 1
    if [[ ! -f "$etc_dir/local.pub" || ! -f "$etc_dir/recovery.pub" ]]; then
        warn_err "missing custody public recipients under $etc_dir; run init-custody"
        return 1
    fi
    local_pub=$(<"$etc_dir/local.pub")
    recovery_pub=$(<"$etc_dir/recovery.pub")
    ensure_company_dir "$creds_dir" || return 1
    ensure_no_symlink_tree as_company "$creds_dir" || return 1
    rm -f "$sealed"
    if ! age -r "$local_pub" -r "$recovery_pub" -o "$sealed" "$src" >/dev/null 2>&1 || [[ ! -s $sealed ]]; then
        rm -f "$sealed"
        warn_err "failed encrypting credential slot '$slot'"
        return 1
    fi
    if ! store_company_file "$creds_dir/$slot.age" 0600 <"$sealed"; then
        rm -f "$sealed"
        warn_err "failed storing encrypted credential slot '$slot'"
        return 1
    fi
    rm -f "$sealed"
}

# Decrypts a stored slot to a root-owned file with the given identity.
decrypt_slot_file() {
    local slot=$1 identity=$2 out=$3
    as_company cat "$creds_dir/$slot.age" 2>/dev/null | age -d -i "$identity" -o "$out" >/dev/null 2>&1
}

recover_interrupted_state() {
    local prev="$dot_app/.state.prev" stage="$dot_app/.state.stage"
    [[ ! -e $stage ]] || as_company rm -rf "$stage" || return 1
    if [[ -d $prev ]]; then
        if [[ ! -e $state_dir ]]; then
            as_company mv "$prev" "$state_dir" || return 1
        else
            as_company rm -rf "$prev" || return 1
        fi
    fi
}

# Prints one field of standing.json as plain decimal digits, or fails: the file belongs to the company
# account, so a value of any other type counts as absent.
standing_number() {
    local value
    value=$(as_company cat "$standing_file" 2>/dev/null | jq -rs --arg field "$1" '
        if length == 1 and (.[0] | type == "object") then .[0][$field] else null end
        | if type == "number" and floor == . and . >= 0 then . else empty end' 2>/dev/null) || return 1
    [[ $value =~ ^[0-9]{1,15}$ ]] || return 1
    printf '%s' "$value"
}

read_standing_state_ver() {
    if [[ -L $standing_file ]]; then
        warn_err 'standing.json must not be a symlink'
        return 1
    fi
    if [[ -e $standing_file ]]; then
        if [[ ! -f $standing_file ]] || ! standing_number state_schema_version; then
            warn_err 'standing.json is unreadable or malformed'
            return 1
        fi
        return 0
    fi
    if [[ -d $state_dir ]]; then
        local first_entry
        first_entry=$(as_company find "$state_dir" -mindepth 1 -maxdepth 1 -print -quit 2>/dev/null) || {
            warn_err 'failed inspecting durable state directory'
            return 1
        }
        if [[ -n $first_entry ]]; then
            warn_err 'durable state exists without standing.json compatibility metadata'
            return 1
        fi
    fi
    printf '0'
}

write_standing() {
    local command=$1 outcome=$2 failure_class=$3 active_ver=$4 active_sha=$5 state_ver=$6
    local stale_sec=$7 quiesced=$8 pkg=$9
    local now last_succ last_gen standing
    now=$(date +%s) || return 1
    last_succ=$(standing_number last_success_at) || last_succ=null
    last_gen=$(standing_number last_success_generation) || last_gen=0
    if [[ $command == run && $outcome == ok ]]; then
        last_succ=$now
        last_gen=$((last_gen + 1))
    fi
    ensure_company_dir "$dot_app" || return 1
    standing=$(jq -n \
        --arg company "$company" \
        --arg app "$app" \
        --arg pkg "$pkg" \
        --arg ver "$active_ver" \
        --arg sha "$active_sha" \
        --argjson state_ver "$state_ver" \
        --arg cmd "$command" \
        --argjson now "$now" \
        --arg outcome "$outcome" \
        --arg fclass "$failure_class" \
        --argjson last_succ "$last_succ" \
        --argjson last_gen "$last_gen" \
        --argjson stale_sec "$stale_sec" \
        --argjson quiesced "$quiesced" \
        '{
            schema_version: 1,
            company: $company,
            app: $app,
            package: $pkg,
            active_version: $ver,
            active_sha256: $sha,
            state_schema_version: $state_ver,
            last_command: $cmd,
            last_attempt_at: $now,
            last_outcome: $outcome,
            last_failure_class: $fclass,
            last_success_at: $last_succ,
            last_success_generation: $last_gen,
            stale_after_seconds: $stale_sec,
            quiesced: $quiesced
        }') || return 1
    printf '%s\n' "$standing" | store_company_file "$standing_file" 0644
}

emit_redacted_alert() {
    local failure_class=$1 retryable=$2 gen=$3 episode summary
    episode="app.${company}.${app}.${failure_class}.${gen}"
    summary="Guest application ${app} for ${company} failed (${failure_class}, retryable=${retryable}); inspect standing.json."
    if ! as_company env HOME="$company_home_dir" PATH="${company_home_dir:+$company_home_dir/.local/bin:}$PATH" \
        INSTRUKT_HOME="$instrukt_home" instrukt events alert --episode "$episode" --summary "$summary" >/dev/null 2>&1; then
        warn_err "failed recording redacted operator alert (episode=${episode})"
        return 1
    fi
}

install_units() {
    local timeout_sec=$1 on_boot=$2 on_active=$3 on_cal=$4
    local svc="$systemd_dir/$unit_base.service"
    local tmr="$systemd_dir/$unit_base.timer"
    local svc_bak="$systemd_dir/.${unit_base}.service.bak.$$"
    local tmr_bak="$systemd_dir/.${unit_base}.timer.bak.$$"
    local svc_tmp="$systemd_dir/.${unit_base}.service.tmp.$$"
    local tmr_tmp="$systemd_dir/.${unit_base}.timer.tmp.$$"
    local had_svc=false had_tmr=false
    local svc_timeout=$((timeout_sec + lock_wait_sec + 60))

    # The units run a root-owned copy of this manager, wherever the operator ran it from.
    if ! cp "$script_path" "$manager_file.tmp.$$" || ! chmod 0700 "$manager_file.tmp.$$" ||
        ! mv -f "$manager_file.tmp.$$" "$manager_file"; then
        rm -f "$manager_file.tmp.$$"
        warn_err 'failed installing the application manager'
        return 1
    fi

    mkdir -p "$systemd_dir" || return 1
    if [[ -f $svc ]]; then cp -p "$svc" "$svc_bak" || return 1; had_svc=true; fi
    if [[ -f $tmr ]]; then cp -p "$tmr" "$tmr_bak" || { rm -f "$svc_bak"; return 1; }; had_tmr=true; fi

    restore_unit_backups() {
        local ok=true
        rm -f "$svc_tmp" "$tmr_tmp"
        if [[ $had_svc == true ]]; then
            mv -f "$svc_bak" "$svc" >/dev/null 2>&1 || ok=false
        else
            rm -f "$svc" "$svc_bak" >/dev/null 2>&1 || ok=false
        fi
        if [[ $had_tmr == true ]]; then
            mv -f "$tmr_bak" "$tmr" >/dev/null 2>&1 || ok=false
        else
            rm -f "$tmr" "$tmr_bak" >/dev/null 2>&1 || ok=false
        fi
        if ! systemctl daemon-reload >/dev/null 2>&1; then
            ok=false
        fi
        [[ $ok == true ]]
    }

    fail_install_units() {
        if restore_unit_backups; then
            warn_err 'failed installing or reloading systemd units; prior units restored'
            return 1
        fi
        warn_err 'failed installing systemd units and could not verify prior unit restoration'
        return 2
    }

    cat >"$svc_tmp" <<EOF || { fail_install_units; return $?; }
[Unit]
Description=Company guest application ${company}/${app}
After=network-online.target

[Service]
Type=oneshot
TimeoutStartSec=${svc_timeout}
TimeoutStopSec=30
KillMode=control-group
StandardOutput=null
StandardError=journal
Environment=PATH=/usr/local/bin:/usr/bin:/bin
Environment=INSTRUKT_HOME=${instrukt_home}
Environment=INSTRUKT_APP_COMPANY_USER=${company_user}
Environment=INSTRUKT_APP_INSTALL_ROOT=${install_root}
Environment=INSTRUKT_APP_ETC_ROOT=${etc_root}
Environment=INSTRUKT_APP_SYSTEMD_DIR=${systemd_dir}
Environment=INSTRUKT_APP_RUN_ROOT=${run_root}
Environment=INSTRUKT_APP_LOCK_WAIT_SEC=${lock_wait_sec}
ExecStart=${manager_file} run --company ${company} --app ${app} --service
ExecStopPost=${manager_file} report-service-failure --company ${company} --app ${app}
EOF
    chmod 0644 "$svc_tmp" || { fail_install_units; return $?; }

    {
        printf '[Unit]\nDescription=Schedule for company guest application %s/%s\n\n[Timer]\n' "$company" "$app"
        if [[ -n $on_cal ]]; then
            printf 'OnCalendar=%s\nPersistent=true\n' "$on_cal"
        else
            printf 'OnActiveSec=%s\nOnUnitActiveSec=%s\n' "$on_boot" "$on_active"
        fi
        printf '\n[Install]\nWantedBy=timers.target\n'
    } >"$tmr_tmp" || { fail_install_units; return $?; }
    chmod 0644 "$tmr_tmp" || { fail_install_units; return $?; }

    if ! mv -f "$svc_tmp" "$svc" || ! mv -f "$tmr_tmp" "$tmr" || ! systemctl daemon-reload >/dev/null 2>&1; then
        fail_install_units
        return $?
    fi
    rm -f "$svc_bak" "$tmr_bak"
}

validate_state_tree() {
    local src_state=$1 entry
    ensure_no_symlink_tree as_app "$src_state" || return 1
    entry=$(as_app find "$src_state" -mindepth 1 \
        \( -name '*.lock' -o -name '*-wal' -o -name '*-shm' -o -name '*-journal' \) -print -quit 2>/dev/null) || {
        warn_err 'failed enumerating INSTRUKT_APP_STATE_DIR'
        return 1
    }
    if [[ -n $entry ]]; then
        warn_err 'refusing forbidden lock or WAL artifact in INSTRUKT_APP_STATE_DIR'
        return 1
    fi
    entry=$(as_app find "$src_state" -mindepth 1 ! -type f ! -type d -print -quit 2>/dev/null) || return 1
    if [[ -n $entry ]]; then
        warn_err 'refusing non-regular entry in INSTRUKT_APP_STATE_DIR'
        return 1
    fi
}

# Streams a tree from the account that owns it into an existing directory of the other account.
copy_tree() {
    local as_reader=$1 src=$2 as_writer=$3 dst=$4
    "$as_reader" tar -C "$src" -cf - . 2>/dev/null |
        "pipe_to_${as_writer#as_}" tar -C "$dst" --no-same-owner -xf - >/dev/null 2>&1 || return 1
    "$as_writer" find "$dst" -type d -exec chmod 0700 {} + 2>/dev/null || return 1
    "$as_writer" find "$dst" -type f -exec chmod 0600 {} + 2>/dev/null
}

# Validates the application's working state and copies it beside the durable state.
stage_state() {
    local src_state=$1 stage=$2
    validate_state_tree "$src_state" || return 1
    ensure_company_dir "$dot_app" || return 1
    as_company rm -rf "$stage" || return 1
    as_company mkdir -m 0700 "$stage" || return 1
    if ! copy_tree as_app "$src_state" as_company "$stage"; then
        as_company rm -rf "$stage"
        return 1
    fi
}

# Replaces the durable state with a staged one, keeping the earlier state if the switch fails.
commit_state() {
    local stage=$1 prev="$dot_app/.state.prev"
    ensure_no_symlink_tree as_company "$state_dir" || return 1
    if [[ -d $state_dir ]]; then
        as_company mv "$state_dir" "$prev" || { as_company rm -rf "$stage"; return 1; }
    fi
    if as_company mv "$stage" "$state_dir"; then
        as_company rm -rf "$prev" || return 1
    else
        [[ ! -d $prev ]] || as_company mv "$prev" "$state_dir" || true
        as_company rm -rf "$stage"
        return 1
    fi
}

sync_state_back() {
    local stage="$dot_app/.state.stage"
    recover_interrupted_state || return 1
    stage_state "$1" "$stage" || return 1
    commit_state "$stage"
}

run_child_bounded() {
    local timeout_sec=$1
    shift
    local rc=0
    if has timeout; then
        timeout -k 10 "$timeout_sec" "$@" </dev/null >/dev/null 2>&1 || rc=$?
        return "$rc"
    elif has python3; then
        python3 -I -c '
import os, signal, subprocess, sys
timeout_sec = int(sys.argv[1])
cmd = sys.argv[2:]
proc = subprocess.Popen(
    cmd,
    stdin=subprocess.DEVNULL,
    stdout=subprocess.DEVNULL,
    stderr=subprocess.DEVNULL,
    start_new_session=True,
)
try:
    sys.exit(proc.wait(timeout=timeout_sec))
except subprocess.TimeoutExpired:
    try:
        os.killpg(proc.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.wait()
    sys.exit(124)
' "$timeout_sec" "$@" || rc=$?
        return "$rc"
    else
        warn_err 'missing timeout and python3 for bounded child execution'
        return 1
    fi
}

record_adapter_failure() {
    local record_standing=$1 cmd=$2 fclass=$3 ver=$4 sha=$5 stale_sec=$6 pkg=$7 rc=$8
    local prev_sv gen=0
    if [[ $record_standing == true ]]; then
        if prev_sv=$(read_standing_state_ver); then
            write_standing "$cmd" failed "$fclass" "$ver" "$sha" "$prev_sv" "$stale_sec" false "$pkg" || {
                warn_err 'failed writing standing.json'
                return 1
            }
            gen=$(standing_number last_success_generation) || gen=0
        else
            warn_err 'preserving unavailable standing.json compatibility metadata without overwriting'
            fclass=state_error
            rc=40
        fi
        if [[ $cmd == run ]]; then
            emit_redacted_alert "$fclass" false "$gen" || return 1
            if [[ ${service_mode:-false} == true ]]; then
                return "$SERVICE_ALERT_REPORTED_EXIT"
            fi
        fi
    fi
    return "$rc"
}

invoke_release() {
    local release_dir=$1 cmd=$2 record_standing=$3 extra_arg=${4:-} stage_state_out=${5:-}
    local manifest="$release_dir/app-package.json"
    local meta="$release_dir/release.meta.json"
    validate_package_manifest "$manifest" || return 1
    if ! jq -e --arg cmd "$cmd" '.commands | any(. == $cmd)' "$manifest" >/dev/null; then
        warn_err "release does not declare command '$cmd'"
        return 1
    fi
    if [[ ! -f $meta || -L $meta ]] || ! jq -e 'type == "object" and (.credentials | type == "array")' "$meta" >/dev/null; then
        warn_err 'missing or invalid release.meta.json'
        return 1
    fi

    local pkg ver state_ver rt_kind entry_rel entry_bin path_env timeout_sec stale_sec active_sha
    pkg=$(jq -r '.package' "$manifest")
    ver=$(jq -r '.version' "$manifest")
    state_ver=$(jq -r '.state_schema_version' "$manifest")
    rt_kind=$(jq -r '.runtime.kind' "$manifest")
    entry_rel=$(jq -r '.runtime.entrypoint' "$manifest")
    validate_relpath 'entrypoint' "$entry_rel" || return 1
    if [[ $rt_kind == python-wheelhouse ]]; then
        entry_bin="$release_dir/venv/$entry_rel"
        path_env="$release_dir/venv/bin:/usr/local/bin:/usr/bin:/bin"
    else
        entry_bin="$release_dir/$entry_rel"
        path_env="/usr/local/bin:/usr/bin:/bin"
    fi
    if [[ ! -x $entry_bin || -L $entry_bin ]]; then
        warn_err 'release entrypoint is not executable'
        return 1
    fi
    if [[ ! -f "$release_dir/config.snapshot" || -L "$release_dir/config.snapshot" ]]; then
        warn_err 'missing config snapshot in release'
        return 1
    fi

    timeout_sec=$(jq -r '.schedule.timeout_sec // 300' "$meta")
    stale_sec=$(jq -r '.schedule.stale_after_sec // 3600' "$meta")
    active_sha=$(jq -r '.sha256 // ""' "$meta")

    recover_interrupted_state || {
        record_adapter_failure "$record_standing" "$cmd" state_error "$ver" "$active_sha" "$stale_sec" "$pkg" 40
        return $?
    }
    if [[ $record_standing == true ]] && ! read_standing_state_ver >/dev/null; then
        record_adapter_failure "$record_standing" "$cmd" state_error "$ver" "$active_sha" "$stale_sec" "$pkg" 40
        return $?
    fi

    make_ephemeral || { warn_err 'failed creating ephemeral execution directory'; return 1; }
    local key_file="$ephemeral_dir/local.key"
    local work_creds="$ephemeral_dir/creds"
    local work_upd="$ephemeral_dir/cred-updates"
    local work_state="$ephemeral_dir/state"
    local work_home="$ephemeral_dir/home"
    local work_tmp="$ephemeral_dir/tmp"
    local result_file="$ephemeral_dir/result.json"
    local upd_list="$ephemeral_dir/upd.list"
    local upd_plain="$ephemeral_dir/upd.plain"
    mkdir -m 0700 "$work_creds" "$work_upd" "$work_state" "$work_home" "$work_tmp" || { cleanup_tmp; return 1; }
    : >"$result_file" || { cleanup_tmp; return 1; }
    chmod 0600 "$result_file" || { cleanup_tmp; return 1; }

    if ! decrypt_local_age_key "$key_file"; then
        rm -f "$key_file"
        cleanup_tmp
        record_adapter_failure "$record_standing" "$cmd" auth_error "$ver" "$active_sha" "$stale_sec" "$pkg" 30
        return $?
    fi
    if ! ensure_no_symlink_tree as_company "$creds_dir"; then
        rm -f "$key_file"
        cleanup_tmp
        record_adapter_failure "$record_standing" "$cmd" auth_error "$ver" "$active_sha" "$stale_sec" "$pkg" 30
        return $?
    fi

    # Decrypt ONLY slots authorized by BOTH release.meta.json AND app-package.json with matching renewability.
    local slot required
    while IFS=$'\t' read -r slot required; do
        [[ -n $slot ]] || continue
        if [[ -f "$creds_dir/$slot.age" ]]; then
            if ! decrypt_slot_file "$slot" "$key_file" "$work_creds/$slot" ||
                ! chmod 0400 "$work_creds/$slot"; then
                rm -f "$key_file"
                warn_err "failed decrypting credential slot '$slot'"
                cleanup_tmp
                record_adapter_failure "$record_standing" "$cmd" auth_error "$ver" "$active_sha" "$stale_sec" "$pkg" 30
                return $?
            fi
        elif [[ $required == true ]]; then
            rm -f "$key_file"
            warn_err "missing required encrypted credential slot '$slot'"
            cleanup_tmp
            record_adapter_failure "$record_standing" "$cmd" auth_error "$ver" "$active_sha" "$stale_sec" "$pkg" 30
            return $?
        fi
    done < <(jq -r --slurpfile mf "$manifest" '
        ($mf[0].credentials | map({key: .name, value: .}) | from_entries) as $m |
        .credentials[] | . as $c | select(($m | has($c.name)) and ($m[$c.name].renewable == $c.renewable)) |
        [$c.name, ($m[$c.name].required | tostring)] | @tsv
    ' "$meta")
    rm -f "$key_file"

    if ! id -u "$app_user" >/dev/null 2>&1; then
        warn_err "missing dedicated app user $app_user; run init-custody"
        cleanup_tmp
        return 1
    fi
    app_uid=$(id -u "$app_user") || { cleanup_tmp; return 1; }
    app_gid=$(id -g "$app_user") || { cleanup_tmp; return 1; }
    chown -R "$app_uid:$app_gid" "$work_creds" "$work_upd" "$work_state" "$work_home" "$work_tmp" "$result_file" || { cleanup_tmp; return 1; }
    chmod 0500 "$work_creds" || { cleanup_tmp; return 1; }
    chmod 0711 "$ephemeral_dir" || { cleanup_tmp; return 1; }

    if ! ensure_no_symlink_tree as_company "$state_dir" ||
        { [[ -d $state_dir ]] && ! copy_tree as_company "$state_dir" as_app "$work_state"; }; then
        warn_err 'failed copying durable state into ephemeral workspace'
        cleanup_tmp
        record_adapter_failure "$record_standing" "$cmd" state_error "$ver" "$active_sha" "$stale_sec" "$pkg" 40
        return $?
    fi

    local env_cmd=(
        env -i
        "PATH=$path_env"
        "HOME=$work_home"
        "TMPDIR=$work_tmp"
        "INSTRUKT_APP_COMPANY=$company"
        "INSTRUKT_APP_NAME=$app"
        "INSTRUKT_APP_PACKAGE=$pkg"
        "INSTRUKT_APP_VERSION=$ver"
        "INSTRUKT_APP_COMMAND=$cmd"
        "INSTRUKT_APP_CONFIG_FILE=$release_dir/config.snapshot"
        "INSTRUKT_APP_CREDENTIALS_DIR=$work_creds"
        "INSTRUKT_APP_CREDENTIAL_UPDATES_DIR=$work_upd"
        "INSTRUKT_APP_STATE_DIR=$work_state"
        "INSTRUKT_APP_RESULT_FILE=$result_file"
        "INSTRUKT_APP_LOCK_HELD=1"
    )

    local exec_cmd=(setpriv --reuid="$app_uid" --regid="$app_gid" --clear-groups --no-new-privs "${env_cmd[@]}" "$entry_bin" "$cmd")
    [[ -z $extra_arg ]] || exec_cmd+=("$extra_arg")

    local rc=0
    run_child_bounded "$timeout_sec" "${exec_cmd[@]}" 9<&- || rc=$?

    # Immediately persist authorized renewable grants (matching BOTH declaration & manifest),
    # and refuse any unauthorized, non-renewable, empty, or non-regular entry using fixed redacted diagnostics.
    local cred_update_err=false upd_entry upd_name
    if ! as_app find "$work_upd" -mindepth 1 -maxdepth 1 -print0 >"$upd_list"; then
        warn_err 'failed enumerating credential updates directory'
        cred_update_err=true
    else
        while IFS= read -r -d '' upd_entry; do
            upd_name=$(basename -- "$upd_entry")
            if [[ ! -f $upd_entry || -L $upd_entry || ! -s $upd_entry ]]; then
                warn_err 'refusing non-regular or empty entry in INSTRUKT_APP_CREDENTIAL_UPDATES_DIR'
                cred_update_err=true
                continue
            fi
            if ! jq -e --slurpfile mf "$manifest" --arg s "$upd_name" '
                (.credentials | any(.name == $s and .renewable == true))
                and ($mf[0].credentials | any(.name == $s and .renewable == true))
            ' "$meta" >/dev/null; then
                warn_err 'refusing unauthorized or non-renewable credential update'
                cred_update_err=true
                continue
            fi
            if ! (umask 077 && as_app cat "$upd_entry" >"$upd_plain") || [[ ! -s $upd_plain ]] ||
                ! encrypt_slot_file "$upd_name" "$upd_plain"; then
                cred_update_err=true
            fi
            rm -f "$upd_plain"
        done <"$upd_list"
    fi

    # One bounded copy, so what is validated is what is used.
    local outcome failure_class retryable state_dirty valid_res=false res_bytes=0
    local result_copy="$ephemeral_dir/result.copy"
    if [[ -f $result_file && ! -L $result_file ]] && as_app head -c 16385 "$result_file" >"$result_copy" 2>/dev/null; then
        res_bytes=$(wc -c <"$result_copy" | tr -d ' ')
    fi
    if [[ $res_bytes -gt 0 && $res_bytes -le 16384 ]] && jq -es --argjson sv "$state_ver" '
        length == 1
        and (.[0] | type == "object"
            and ((keys - ["schema_version","status","failure_class","retryable","state_schema_version","state_dirty","metrics"]) | length == 0)
            and .schema_version == 1
            and (.status == "ok" or .status == "partial" or .status == "failed")
            and (.failure_class == "none" or .failure_class == "transient" or .failure_class == "config_error"
                or .failure_class == "auth_error" or .failure_class == "permission_error"
                or .failure_class == "state_error" or .failure_class == "provider_error"
                or .failure_class == "runtime_error" or .failure_class == "timeout"
                or .failure_class == "invalid_result")
            and (.retryable | type == "boolean")
            and (.state_schema_version | type == "number" and floor == . and . == $sv)
            and (.state_dirty | type == "boolean")
            and ((has("metrics") | not) or (.metrics | type == "object" and all(.[]; type == "number" and floor == . and . >= 0))))
    ' "$result_copy" >/dev/null 2>&1; then
        valid_res=true
    fi

    if [[ $rc -eq 124 || $rc -eq 137 ]]; then
        outcome=failed; failure_class='timeout'; retryable=true; state_dirty=false; rc=124
    elif [[ $valid_res == true ]]; then
        outcome=$(jq -r '.status' "$result_copy")
        failure_class=$(jq -r '.failure_class' "$result_copy")
        retryable=$(jq -r '.retryable' "$result_copy")
        state_dirty=$(jq -r '.state_dirty' "$result_copy")
        if [[ $rc -ne 0 && $outcome == ok ]]; then
            outcome=failed; failure_class=invalid_result; retryable=false; state_dirty=false; rc=1
        elif [[ $rc -eq 0 && $outcome != ok ]]; then
            outcome=failed; failure_class=invalid_result; retryable=false; state_dirty=false; rc=1
        fi
    else
        state_dirty=false
        case $rc in
            0) outcome=failed; failure_class=invalid_result; retryable=false; rc=1 ;;
            10) outcome=partial; failure_class=transient; retryable=true ;;
            20) outcome=failed; failure_class=config_error; retryable=false ;;
            30) outcome=failed; failure_class=auth_error; retryable=false ;;
            40) outcome=failed; failure_class=state_error; retryable=false ;;
            *) outcome=failed; failure_class=runtime_error; retryable=false ;;
        esac
    fi

    if [[ $cred_update_err == true ]]; then
        outcome=failed; failure_class=auth_error; retryable=false; state_dirty=false; rc=30
    fi

    # Check and preview never advance durable state. Migrate commits ONLY on clean exit 0.
    # Run/cleanup on exit 10 commit ONLY on explicit retryable partial progress with dirty state.
    local state_committed=false
    if [[ $cmd == migrate ]]; then
        if [[ $rc -eq 0 && $valid_res == true && $cred_update_err == false ]]; then
            if [[ -n $stage_state_out ]]; then
                if ! stage_state "$work_state" "$stage_state_out"; then
                    outcome=failed; failure_class=state_error; retryable=false; rc=40
                else
                    state_committed=true
                fi
            else
                if ! sync_state_back "$work_state"; then
                    outcome=failed; failure_class=state_error; retryable=false; rc=40
                else
                    state_committed=true
                fi
            fi
        fi
    elif [[ $cmd == run || $cmd == cleanup ]]; then
        if [[ $cred_update_err == false && ( $rc -eq 0 || ( $rc -eq 10 && $valid_res == true && $outcome == partial && $retryable == true && $state_dirty == true ) ) ]]; then
            if ! sync_state_back "$work_state"; then
                outcome=failed; failure_class=state_error; retryable=false; rc=40
            else
                state_committed=true
            fi
        fi
    fi

    local standing_sv="" standing_writable=true
    if [[ $state_committed == true ]]; then
        standing_sv=$state_ver
    elif ! standing_sv=$(read_standing_state_ver); then
        warn_err 'preserving unavailable standing.json compatibility metadata without overwriting'
        standing_writable=false
        failure_class=state_error
        retryable=false
        rc=40
    fi

    if [[ $record_standing == true ]]; then
        local gen=0
        if [[ $standing_writable == true ]]; then
            if ! write_standing "$cmd" "$outcome" "$failure_class" "$ver" "$active_sha" "$standing_sv" "$stale_sec" false "$pkg"; then
                warn_err 'failed writing standing.json'
                cleanup_tmp
                return 1
            fi
            gen=$(standing_number last_success_generation) || gen=0
        fi
        if [[ $cmd == run && $rc -ne 0 ]]; then
            if ! emit_redacted_alert "$failure_class" "$retryable" "$gen"; then
                cleanup_tmp
                return 1
            fi
            if [[ ${service_mode:-false} == true ]]; then
                cleanup_tmp
                return "$SERVICE_ALERT_REPORTED_EXIT"
            fi
        fi
    fi

    cleanup_tmp
    return "$rc"
}

init_local_age_custody() {
    ensure_etc_dir
    if ! id -u "$app_user" >/dev/null 2>&1; then
        useradd --system --no-create-home --shell /usr/sbin/nologin "$app_user"
        printf '%s\n' "$app_user" >"$etc_dir/managed-user"
        chmod 0600 "$etc_dir/managed-user"
    fi
    local tmp_key="$ephemeral_dir/local.key" local_pub
    if [[ $recovery_recipient == age1pq1* ]]; then
        age-keygen -o "$tmp_key" >/dev/null 2>&1
    else
        age-keygen -pq=false -o "$tmp_key" >/dev/null 2>&1 || age-keygen -o "$tmp_key" >/dev/null 2>&1
    fi
    local_pub=$(age-keygen -y "$tmp_key")
    if [[ $recovery_recipient == age1pq1* && $local_pub != age1pq1* ]]; then
        rm -f "$tmp_key"
        fail 'installed age-keygen does not support post-quantum recipients; use a classic X25519 age1... recovery recipient'
    fi
    systemd-creds encrypt --with-key=host --name=local-age-key "$tmp_key" "$etc_dir/local.age.cred.tmp.$$"
    chmod 0600 "$etc_dir/local.age.cred.tmp.$$"
    mv -f "$etc_dir/local.age.cred.tmp.$$" "$etc_dir/local.age.cred"
    rm -f "$tmp_key"
    printf '%s\n' "$local_pub" >"$etc_dir/local.pub"
    printf '%s\n' "$recovery_recipient" >"$etc_dir/recovery.pub"
    fix_root_company_group "$etc_dir/local.pub"
    fix_root_company_group "$etc_dir/recovery.pub"
    chmod 0640 "$etc_dir/local.pub" "$etc_dir/recovery.pub"
}

cmd_init_custody() {
    require_tools age-keygen systemd-creds jq
    [[ $recovery_recipient =~ ^age1[0-9a-z]+$ ]] || fail "invalid --recovery-recipient '$recovery_recipient'"
    [[ -d $company_home ]] || fail "company home does not exist: $company_home"
    ensure_company_dir "$dot_app" "$creds_dir" "$state_dir" || exit 1
    make_ephemeral
    init_local_age_custody
    say "initialized custody for $company/$app (user=$app_user)"
}

cmd_credential_set() {
    require_tools age jq
    validate_slot "$slot" || exit 1
    make_ephemeral
    local plain="$ephemeral_dir/plain"
    if [[ -n $from_file ]]; then
        [[ -f $from_file && ! -L $from_file ]] || fail "missing or symlinked --from-file: $from_file"
        cp "$from_file" "$plain"
    else
        cat >"$plain"
    fi
    chmod 0600 "$plain"
    [[ -s $plain ]] || fail "credential value for slot '$slot' is empty"
    encrypt_slot_file "$slot" "$plain" || exit 1
    rm -f "$plain"
    say "stored encrypted credential slot $slot for $company/$app"
}

cmd_credential_list() {
    ensure_no_symlink_tree as_company "$creds_dir" || exit 1
    [[ -d $creds_dir ]] || return 0
    local f
    for f in "$creds_dir"/*.age; do
        [[ -e $f ]] || continue
        basename -- "$f" .age
    done | sort
}

cmd_recover_credentials() {
    require_tools age age-keygen systemd-creds jq
    [[ $recovery_recipient =~ ^age1[0-9a-z]+$ ]] || fail "invalid --recovery-recipient '$recovery_recipient'"
    [[ -n $recovery_identity ]] || fail '--recovery-identity is required'
    [[ -d $creds_dir ]] || fail "no encrypted credentials directory at $creds_dir"
    ensure_no_symlink_tree as_company "$creds_dir" || exit 1
    make_ephemeral
    local rec_id="$ephemeral_dir/recovery.key"
    if [[ $recovery_identity == '-' ]]; then
        cat >"$rec_id"
    else
        [[ -f $recovery_identity && ! -L $recovery_identity ]] ||
            fail "missing or symlinked --recovery-identity: $recovery_identity"
        cp "$recovery_identity" "$rec_id"
    fi
    chmod 0600 "$rec_id"

    local plain_dir="$ephemeral_dir/recovered" f slot_name tmp_plain count=0
    mkdir -m 0700 "$plain_dir"
    for f in "$creds_dir"/*.age; do
        [[ -e $f ]] || continue
        slot_name=$(basename -- "$f" .age)
        tmp_plain="$plain_dir/$slot_name"
        decrypt_slot_file "$slot_name" "$rec_id" "$tmp_plain" || fail "failed decrypting credential slot '$slot_name' with recovery identity"
        chmod 0600 "$tmp_plain"
        count=$((count + 1))
    done
    rm -f "$rec_id"

    init_local_age_custody
    for tmp_plain in "$plain_dir"/*; do
        [[ -e $tmp_plain ]] || continue
        slot_name=$(basename -- "$tmp_plain")
        encrypt_slot_file "$slot_name" "$tmp_plain" || exit 1
        rm -f "$tmp_plain"
    done
    say "recovered and re-encrypted $count credential slot(s) for $company/$app"
}

write_deployed_record() {
    local pkg=$1 ver=$2 sha=$3 rel_id=$4 enabled=$5
    ensure_etc_dir
    jq -n \
        --arg company "$company" \
        --arg app "$app" \
        --arg pkg "$pkg" \
        --arg ver "$ver" \
        --arg sha "$sha" \
        --arg rel "$rel_id" \
        --argjson enabled "$enabled" \
        '{company: $company, app: $app, package: $pkg, version: $ver, sha256: $sha, release_id: $rel, enabled: $enabled}' \
        >"$etc_dir/deployed.json.tmp.$$"
    fix_root_company_group "$etc_dir/deployed.json.tmp.$$"
    chmod 0640 "$etc_dir/deployed.json.tmp.$$"
    mv -f "$etc_dir/deployed.json.tmp.$$" "$etc_dir/deployed.json"
}

quiesce_and_confirm() {
    if [[ -e "$systemd_dir/$unit_base.timer" ]]; then
        systemctl disable --now "$unit_base.timer" >/dev/null 2>&1 || return 1
    fi
    if [[ -e "$systemd_dir/$unit_base.service" ]]; then
        systemctl stop "$unit_base.service" >/dev/null 2>&1 || return 1
    fi
    local t_act s_act t_en
    t_act=$(systemctl is-active "$unit_base.timer" 2>/dev/null || true)
    s_act=$(systemctl is-active "$unit_base.service" 2>/dev/null || true)
    t_en=$(systemctl is-enabled "$unit_base.timer" 2>/dev/null || true)
    case $t_act in inactive | dead | failed | not-found) ;; *) return 1 ;; esac
    case $s_act in inactive | dead | failed | not-found) ;; *) return 1 ;; esac
    case $t_en in disabled | masked | static | not-found) ;; *) return 1 ;; esac
}

verify_units_quiesced() {
    quiesce_and_confirm || fail "could not confirm $unit_base inactive and disabled"
}

# Shared fail-closed activation transition for both deploy and rollback.
activate_release() {
    local target_dir=$1 cmd_name=$2 pkg=$3 ver=$4 sha=$5 rel_id=$6 enabled=$7
    local timeout_sec=$8 on_boot=$9 on_active=${10} on_cal=${11} stale_sec=${12}
    local need_migrate=${13} cur_state_ver=${14} pkg_state_ver=${15} remove_on_fail=${16}

    local was_active=false
    if systemctl is-active --quiet "$unit_base.timer" 2>/dev/null; then
        was_active=true
    fi
    verify_units_quiesced

    restore_prior_timer_and_fail() {
        local reason=$1
        [[ $remove_on_fail != true ]] || remove_dir_force "$target_dir"
        if [[ ! -L "$install_dir/current" ]]; then
            rm -f "$manager_file"
            rmdir "$install_dir/releases" "$install_dir" 2>/dev/null || true
        fi
        if [[ $was_active == true ]]; then
            if ! systemctl enable --now "$unit_base.timer" >/dev/null 2>&1; then
                if quiesce_and_confirm; then
                    fail "$reason; failed resuming prior timer (app confirmed quiesced for recovery)"
                fi
                fail "$reason; failed resuming prior timer and could not confirm timer quiesced (unresolved recovery required)"
            fi
        fi
        fail "$reason; running release unchanged"
    }

    if ! invoke_release "$target_dir" check false; then
        restore_prior_timer_and_fail "staged validation failed for $rel_id"
    fi

    local migrated_stage=""
    if [[ $need_migrate == true ]]; then
        migrated_stage="$dot_app/.migrate-stage.$$"
        as_company rm -rf "$migrated_stage"
        if ! invoke_release "$target_dir" migrate false "" "$migrated_stage"; then
            as_company rm -rf "$migrated_stage"
            restore_prior_timer_and_fail "state migration failed for $rel_id"
        fi
    fi

    local iu_rc=0
    install_units "$timeout_sec" "$on_boot" "$on_active" "$on_cal" || iu_rc=$?
    if [[ $iu_rc -ne 0 ]]; then
        [[ -z $migrated_stage ]] || as_company rm -rf "$migrated_stage"
        if [[ $iu_rc -eq 1 ]]; then
            restore_prior_timer_and_fail "failed installing systemd units for $rel_id"
        fi
        [[ $remove_on_fail != true ]] || remove_dir_force "$target_dir"
        fail "failed installing systemd units for $rel_id and could not confirm prior unit restoration; timer left quiesced for recovery"
    fi

    local final_state_ver=$cur_state_ver
    if [[ $need_migrate == true ]]; then
        if ! commit_state "$migrated_stage"; then
            as_company rm -rf "$migrated_stage"
            fail "failed committing migrated state for $rel_id; timer remains quiesced for operator recovery"
        fi
        final_state_ver=$pkg_state_ver
    fi

    if [[ -L "$install_dir/current" ]]; then
        local old_target
        old_target=$(readlink "$install_dir/current")
        if [[ $old_target != "$target_dir" ]]; then
            atomic_symlink "$old_target" "$install_dir/previous"
        fi
    fi
    atomic_symlink "$target_dir" "$install_dir/current"
    write_deployed_record "$pkg" "$ver" "$sha" "$rel_id" "$enabled"
    # Persist compatibility standing (quiesced: true) BEFORE enabling timer so an enable failure
    # never leaves a migrated state paired with the pre-migration schema version.
    write_standing "$cmd_name" ok none "$ver" "$sha" "$final_state_ver" "$stale_sec" true "$pkg"

    if [[ $enabled == true ]]; then
        if ! systemctl enable --now "$unit_base.timer" >/dev/null 2>&1; then
            if quiesce_and_confirm; then
                fail "failed enabling $unit_base.timer after switching $rel_id; timer confirmed quiesced with recorded state schema v$final_state_ver"
            fi
            write_standing "$cmd_name" failed runtime_error "$ver" "$sha" "$final_state_ver" "$stale_sec" false "$pkg" || true
            fail "failed enabling $unit_base.timer after switching $rel_id and could not confirm timer quiesced (unresolved recovery; recorded state schema v$final_state_ver)"
        fi
        write_standing "$cmd_name" ok none "$ver" "$sha" "$final_state_ver" "$stale_sec" false "$pkg"
    else
        verify_units_quiesced
    fi
}

cmd_deploy() {
    require_tools age jq tar systemctl
    [[ -f $archive && ! -L $archive ]] || fail "missing or symlinked --archive: $archive"
    [[ $expected_sha =~ ^[0-9a-f]{64}$ ]] || fail "invalid --sha256 '$expected_sha'"
    make_ephemeral
    snapshot_declaration
    recover_interrupted_state || fail 'failed recovering interrupted state before deploy'

    local decl_pkg decl_ver decl_sha decl_enabled timeout_sec stale_sec on_boot on_active on_cal decl_creds
    decl_pkg=$(jq -r '.package' "$decl_copy")
    decl_ver=$(jq -r '.release.version' "$decl_copy")
    decl_sha=$(jq -r '.release.sha256' "$decl_copy")
    decl_enabled=$(jq -r '.enabled' "$decl_copy")
    timeout_sec=$(jq -r '.schedule.timeout_sec' "$decl_copy")
    stale_sec=$(jq -r '.schedule.stale_after_sec' "$decl_copy")
    on_boot=$(jq -r '.schedule.on_boot_sec // ""' "$decl_copy")
    on_active=$(jq -r '.schedule.on_unit_active_sec // ""' "$decl_copy")
    on_cal=$(jq -r '.schedule.on_calendar // ""' "$decl_copy")
    decl_creds=$(jq -c '.credentials' "$decl_copy")

    validate_schedule_values "$on_boot" "$on_active" "$on_cal" || exit 1
    [[ $expected_sha == "$decl_sha" ]] ||
        fail 'operator --sha256 does not match declaration release.sha256'
    local actual_sha
    # One private copy is hashed, inspected and extracted.
    mkdir -p "$install_root"
    archive_copy=$(mktemp "$install_root/.archive.XXXXXX")
    cp "$archive" "$archive_copy"
    actual_sha=$(sha256_file "$archive_copy")
    [[ $actual_sha == "$expected_sha" ]] ||
        fail "archive digest mismatch (expected $expected_sha, got $actual_sha)"

    validate_tar_safety "$archive_copy"

    local release_id="${decl_ver}-${expected_sha:0:12}"
    mkdir -p "$install_dir/releases"
    if [[ -e "$install_dir/releases/$release_id" ]]; then
        release_id="${release_id}-g$(date +%s)-$$"
    fi
    local release_dir="$install_dir/releases/$release_id"
    local stage_dir="$install_dir/releases/.stage-${release_id}.$$"
    rm -rf "$stage_dir"
    mkdir -m 0750 "$stage_dir"

    if ! tar --no-same-owner --no-same-permissions -xzf "$archive_copy" -C "$stage_dir" >/dev/null 2>&1 ||
        ! validate_package_manifest "$stage_dir/app-package.json"; then
        remove_dir_force "$stage_dir"
        fail 'failed extracting or validating package manifest'
    fi

    local pkg_name pkg_ver pkg_state_ver rt_kind entry_rel
    pkg_name=$(jq -r '.package' "$stage_dir/app-package.json")
    pkg_ver=$(jq -r '.version' "$stage_dir/app-package.json")
    pkg_state_ver=$(jq -r '.state_schema_version' "$stage_dir/app-package.json")
    rt_kind=$(jq -r '.runtime.kind' "$stage_dir/app-package.json")
    entry_rel=$(jq -r '.runtime.entrypoint' "$stage_dir/app-package.json")

    if [[ $pkg_name != "$decl_pkg" || $pkg_ver != "$decl_ver" ]]; then
        remove_dir_force "$stage_dir"
        fail "package manifest ($pkg_name@$pkg_ver) does not match declaration ($decl_pkg@$decl_ver)"
    fi
    if ! validate_relpath 'entrypoint' "$entry_rel"; then
        remove_dir_force "$stage_dir"
        exit 1
    fi

    # Bidirectional credential agreement: every required manifest slot must be declared with matching
    # renewability, AND every declared slot must exist in the manifest with matching renewability.
    if ! jq -e --slurpfile decl "$decl_copy" '
        ($decl[0].credentials | map({key: .name, value: .renewable}) | from_entries) as $d |
        (.credentials | map({key: .name, value: .renewable}) | from_entries) as $m |
        (.credentials | all(. as $c |
            if $c.required then ($d | has($c.name)) and ($d[$c.name] == $c.renewable)
            elif ($d | has($c.name)) then ($d[$c.name] == $c.renewable)
            else true end))
        and ($decl[0].credentials | all(. as $c | ($m | has($c.name)) and ($m[$c.name] == $c.renewable)))
    ' "$stage_dir/app-package.json" >/dev/null; then
        remove_dir_force "$stage_dir"
        fail 'declaration credentials and package manifest credential contract do not agree'
    fi

    local cur_state_ver need_migrate=false
    if ! cur_state_ver=$(read_standing_state_ver); then
        remove_dir_force "$stage_dir"
        exit 1
    fi
    if [[ $cur_state_ver -gt 0 ]]; then
        if [[ $pkg_state_ver -lt $cur_state_ver ]]; then
            remove_dir_force "$stage_dir"
            fail "target state schema (v$pkg_state_ver) is older than current state (v$cur_state_ver)"
        elif [[ $pkg_state_ver -gt $cur_state_ver ]]; then
            need_migrate=true
            if [[ $allow_migrate != true ]]; then
                remove_dir_force "$stage_dir"
                fail "state migration from v$cur_state_ver to v$pkg_state_ver requires --allow-migrate after a quiesced backup"
            fi
            jq -e '.commands | any(. == "migrate")' "$stage_dir/app-package.json" >/dev/null || {
                remove_dir_force "$stage_dir"
                fail 'package advances state_schema_version without declaring migrate command'
            }
        fi
    fi

    if [[ $rt_kind == executable ]]; then
        if [[ ! -f "$stage_dir/$entry_rel" || -L "$stage_dir/$entry_rel" || ! -x "$stage_dir/$entry_rel" ]]; then
            remove_dir_force "$stage_dir"
            fail 'executable entrypoint missing or not executable'
        fi
    fi

    cp "$config_copy" "$stage_dir/config.snapshot"
    jq -n \
        --arg sha "$expected_sha" \
        --arg rel "$release_id" \
        --arg on_boot "$on_boot" \
        --arg on_active "$on_active" \
        --arg on_cal "$on_cal" \
        --argjson timeout_sec "$timeout_sec" \
        --argjson stale_after_sec "$stale_sec" \
        --argjson enabled "$decl_enabled" \
        --argjson creds "$decl_creds" \
        '{
            schema_version: 1,
            sha256: $sha,
            release_id: $rel,
            enabled: $enabled,
            schedule: {
                on_boot_sec: $on_boot,
                on_unit_active_sec: $on_active,
                on_calendar: $on_cal,
                timeout_sec: $timeout_sec,
                stale_after_sec: $stale_after_sec
            },
            credentials: $creds
        }' >"$stage_dir/release.meta.json"

    mv "$stage_dir" "$release_dir"

    if [[ $rt_kind == python-wheelhouse ]]; then
        local py_min req_rel wheels_rel
        py_min=$(jq -r '.runtime.python_min' "$release_dir/app-package.json")
        req_rel=$(jq -r '.runtime.requirements' "$release_dir/app-package.json")
        wheels_rel=$(jq -r '.runtime.wheels_dir' "$release_dir/app-package.json")
        if ! validate_relpath 'requirements' "$req_rel" || ! validate_relpath 'wheels_dir' "$wheels_rel" ||
            ! has python3 ||
            ! python3 -I -c "import sys; req=tuple(int(x) for x in '$py_min'.split('.')); sys.exit(0 if sys.version_info[:2] >= req else 1)" ||
            ! validate_wheelhouse_bundle "$release_dir" "$req_rel" "$wheels_rel"; then
            remove_dir_force "$release_dir"
            fail "python-wheelhouse validation failed (python3 >= $py_min and strict hash-pinned local wheels required)"
        fi
        if ! python3 -I -m venv --clear "$release_dir/venv" ||
            ! PIP_NO_INDEX=1 PIP_DISABLE_PIP_VERSION_CHECK=1 PIP_CONFIG_FILE=/dev/null \
                "$release_dir/venv/bin/pip" install --no-index --no-deps --no-build-isolation \
                --find-links "$release_dir/$wheels_rel" --require-hashes --only-binary=:all: \
                -r "$release_dir/$req_rel" >/dev/null 2>&1 ||
            [[ ! -x "$release_dir/venv/$entry_rel" || -L "$release_dir/venv/$entry_rel" ]]; then
            remove_dir_force "$release_dir"
            fail 'offline python wheelhouse installation failed'
        fi
    fi

    finalize_release_permissions "$release_dir"
    activate_release "$release_dir" deploy "$decl_pkg" "$decl_ver" "$expected_sha" "$release_id" \
        "$decl_enabled" "$timeout_sec" "$on_boot" "$on_active" "$on_cal" "$stale_sec" \
        "$need_migrate" "$cur_state_ver" "$pkg_state_ver" true
    say "deployed $company/$app release $release_id"
}

cmd_rollback() {
    require_tools age jq systemctl
    recover_interrupted_state || fail 'failed recovering interrupted state before rollback'
    local target_dir=""
    if [[ -n $rollback_to ]]; then
        [[ $rollback_to =~ ^[0-9A-Za-z._-]+-[0-9a-f]{12}(-g[0-9]+-[0-9]+)?$ ]] || fail "invalid --to release id '$rollback_to'"
        target_dir="$install_dir/releases/$rollback_to"
    elif [[ -L "$install_dir/previous" ]]; then
        target_dir=$(readlink "$install_dir/previous")
    else
        fail "no previous release available for $company/$app"
    fi
    [[ -d $target_dir && -f "$target_dir/app-package.json" && -f "$target_dir/release.meta.json" ]] ||
        fail "rollback target missing manifest or metadata: $target_dir"

    local cur_state_ver tgt_min_rb tgt_state_ver tgt_ver tgt_pkg tgt_sha tgt_rel tgt_enabled
    local tgt_timeout tgt_stale tgt_on_boot tgt_on_active tgt_on_cal
    cur_state_ver=$(read_standing_state_ver) || exit 1
    tgt_pkg=$(jq -r '.package' "$target_dir/app-package.json")
    tgt_ver=$(jq -r '.version' "$target_dir/app-package.json")
    tgt_state_ver=$(jq -r '.state_schema_version' "$target_dir/app-package.json")
    tgt_min_rb=$(jq -r '.min_rollback_state_version' "$target_dir/app-package.json")
    tgt_sha=$(jq -r '.sha256 // ""' "$target_dir/release.meta.json")
    tgt_rel=$(jq -r '.release_id // ""' "$target_dir/release.meta.json")
    [[ -n $tgt_rel ]] || tgt_rel=$(basename -- "$target_dir")
    tgt_enabled=$(jq -r '.enabled' "$target_dir/release.meta.json")
    [[ $tgt_enabled == true || $tgt_enabled == false ]] || fail 'rollback target release.meta.json missing boolean enabled'
    tgt_timeout=$(jq -r '.schedule.timeout_sec // 300' "$target_dir/release.meta.json")
    tgt_stale=$(jq -r '.schedule.stale_after_sec // 3600' "$target_dir/release.meta.json")
    tgt_on_boot=$(jq -r '.schedule.on_boot_sec // ""' "$target_dir/release.meta.json")
    tgt_on_active=$(jq -r '.schedule.on_unit_active_sec // ""' "$target_dir/release.meta.json")
    tgt_on_cal=$(jq -r '.schedule.on_calendar // ""' "$target_dir/release.meta.json")
    validate_schedule_values "$tgt_on_boot" "$tgt_on_active" "$tgt_on_cal" || exit 1

    if [[ $cur_state_ver -gt 0 && ( $cur_state_ver -gt $tgt_state_ver || $cur_state_ver -lt $tgt_min_rb ) ]]; then
        fail "rollback refused: target supports state schema v$tgt_min_rb..v$tgt_state_ver, current state is v$cur_state_ver"
    fi

    activate_release "$target_dir" rollback "$tgt_pkg" "$tgt_ver" "$tgt_sha" "$tgt_rel" \
        "$tgt_enabled" "$tgt_timeout" "$tgt_on_boot" "$tgt_on_active" "$tgt_on_cal" "$tgt_stale" \
        false "$cur_state_ver" "$tgt_state_ver" false
    say "rolled back $company/$app to $(basename -- "$target_dir")"
}

cmd_report_service_failure() {
    local svc_res=${SERVICE_RESULT:-} exit_st=${EXIT_STATUS:-}
    [[ -n $svc_res && $svc_res != success ]] || return 0
    local fclass=runtime_error retryable=false
    if [[ $svc_res == exit-code ]]; then
        case $exit_st in
            "$SERVICE_ALERT_REPORTED_EXIT")
                # --service mode exit 86 confirms invoke_release/record_adapter_failure already emitted its alert.
                return 0 ;;
            "$LOCK_TIMEOUT_EXIT")
                # Lock wait timeout in ensure_locked before invoke_release could execute.
                fclass='timeout'
                retryable=true ;;
            *)
                # Unreported pre-alert failure in ExecStart (incl. exit 1, flock EX_NOINPUT=66, 126, 127).
                fclass=runtime_error
                retryable=false ;;
        esac
    elif [[ $svc_res == timeout ]]; then
        fclass='timeout'
        retryable=true
    fi
    local gen
    gen=$(standing_number last_success_generation) || gen=0
    emit_redacted_alert "$fclass" "$retryable" "$gen"
}

cmd_quiesce() {
    require_tools jq systemctl
    verify_units_quiesced
    if [[ -f $standing_file && ! -L $standing_file ]]; then
        local standing
        standing=$(as_company cat "$standing_file" | jq '.quiesced = true')
        printf '%s\n' "$standing" | store_company_file "$standing_file" 0644
    fi
    say "quiesced $company/$app"
}

cmd_status() {
    require_tools jq
    local timer_active=false timer_enabled=false
    if has systemctl; then
        if systemctl is-active --quiet "$unit_base.timer" 2>/dev/null; then
            timer_active=true
        fi
        if [[ "$(systemctl is-enabled "$unit_base.timer" 2>/dev/null || true)" == enabled ]]; then
            timer_enabled=true
        fi
    fi
    local standing='null'
    if [[ -f $standing_file && ! -L $standing_file ]]; then
        standing=$(as_company cat "$standing_file" 2>/dev/null |
            jq -ces 'if length == 1 and (.[0] | type == "object") then .[0] else empty end' 2>/dev/null) || standing='null'
    fi
    local current_rel="" release_selector="absent"
    if [[ -L "$install_dir/current" ]]; then
        current_rel=$(basename -- "$(readlink "$install_dir/current")")
        release_selector="readable"
    elif [[ -e "$install_dir/current" ]]; then
        release_selector="unreadable"
    elif [[ -d $install_dir && ! -x $install_dir ]] ||
        [[ -d "$install_root/$company" && ! -x "$install_root/$company" ]] ||
        [[ -d $install_root && ! -x $install_root ]]; then
        # Non-root company account cannot traverse 0750 root:<app-user> install_dir; read the
        # guest-local deployed.json (outside ~/.instrukt/, never reverted by home backup restore)
        # instead of historical standing.json, keeping app isolation intact.
        if [[ -f "$etc_dir/deployed.json" && -r "$etc_dir/deployed.json" && ! -L "$etc_dir/deployed.json" ]]; then
            current_rel=$(jq -r 'if (type == "object" and (.release_id | type == "string")) then .release_id else "" end' "$etc_dir/deployed.json" 2>/dev/null || true)
        fi
        if [[ -n $current_rel ]]; then
            release_selector="deployed_record"
        else
            release_selector="unreadable"
        fi
    fi
    local display_rel
    if [[ -n $current_rel ]]; then
        display_rel=$current_rel
    elif [[ $release_selector == unreadable ]]; then
        display_rel=unreadable
    else
        display_rel=none
    fi
    if [[ $json_out == true ]]; then
        jq -n \
            --arg company "$company" \
            --arg app "$app" \
            --arg current "$current_rel" \
            --arg selector "$release_selector" \
            --argjson timer_active "$timer_active" \
            --argjson timer_enabled "$timer_enabled" \
            --argjson standing "$standing" \
            '{company: $company, app: $app, current_release: $current, release_selector: $selector, timer_active: $timer_active, timer_enabled: $timer_enabled, standing: $standing}'
    else
        say "company=$company app=$app release=$display_rel release_selector=$release_selector timer_active=$timer_active timer_enabled=$timer_enabled"
    fi
}

cmd_retire() {
    require_tools jq systemctl
    [[ $confirmed_yes == true ]] || fail 'retire requires --yes'
    verify_units_quiesced

    if [[ $cleanup_external == true ]]; then
        [[ -L "$install_dir/current" ]] || fail 'retire --cleanup-external requires an active release selector'
        local cur_dir
        cur_dir=$(readlink "$install_dir/current")
        [[ -d $cur_dir && -f "$cur_dir/app-package.json" ]] ||
            fail "retire --cleanup-external target release missing: $cur_dir"
        if ! invoke_release "$cur_dir" cleanup false; then
            fail 'external cleanup failed; credentials and custody preserved for recovery'
        fi
    fi

    local managed_user=""
    if [[ -f "$etc_dir/managed-user" && ! -L "$etc_dir/managed-user" ]]; then
        managed_user=$(<"$etc_dir/managed-user")
    fi

    rm -f "$systemd_dir/$unit_base.service" "$systemd_dir/$unit_base.timer"
    systemctl daemon-reload || fail 'systemctl daemon-reload failed during retirement'
    remove_dir_force "$install_dir"
    rm -rf "$etc_dir"
    as_company rm -rf "$creds_dir"
    as_company rm -f "$standing_file"
    if [[ $keep_state != true ]]; then
        as_company rm -rf "$state_dir" "$dot_app/.state.prev" "$dot_app/.state.stage"
        as_company rmdir "$dot_app" 2>/dev/null || true
    fi
    if [[ -n $managed_user && $managed_user == "$app_user" ]]; then
        if id -u "$app_user" >/dev/null 2>&1; then
            userdel "$app_user" || fail "failed deleting managed app user $app_user"
            ! id -u "$app_user" >/dev/null 2>&1 || fail "managed app user $app_user still exists after userdel"
        fi
    fi
    as_company rm -f "$lock_file"
    say "retired $company/$app"
}

main() {
    local sub=${1:-} sub2=""
    [[ -n $sub ]] || fail 'missing subcommand (init-custody|credential|recover-credentials|deploy|check|preview|run|rollback|quiesce|status|retire|report-service-failure)'
    shift
    if [[ $sub == credential ]]; then
        sub2=${1:-}
        [[ $sub2 == set || $sub2 == list ]] || fail 'usage: guest-app.sh credential set|list ...'
        shift
    fi

    ephemeral_dir="" archive_copy=""
    company="" app="" recovery_recipient="" recovery_identity="" slot="" from_file=""
    archive="" expected_sha="" rollback_to=""
    allow_migrate=false json_out=false confirmed_yes=false cleanup_external=false keep_state=false service_mode=false

    while [[ $# -gt 0 ]]; do
        case $1 in
            --allow-migrate) allow_migrate=true; shift ;;
            --manual) service_mode=false; shift ;;
            --service) service_mode=true; shift ;;
            --json) json_out=true; shift ;;
            --yes) confirmed_yes=true; shift ;;
            --cleanup-external) cleanup_external=true; shift ;;
            --keep-state) keep_state=true; shift ;;
            --company | --app | --recovery-recipient | --recovery-identity | --slot | --from-file | --archive | --sha256 | --to)
                [[ $# -ge 2 ]] || fail "$1 needs a value"
                case $1 in
                    --company) company=$2 ;;
                    --app) app=$2 ;;
                    --recovery-recipient) recovery_recipient=$2 ;;
                    --recovery-identity) recovery_identity=$2 ;;
                    --slot) slot=$2 ;;
                    --from-file) from_file=$2 ;;
                    --archive) archive=$2 ;;
                    --sha256) expected_sha=$2 ;;
                    --to) rollback_to=$2 ;;
                esac
                shift 2 ;;
            *) fail "unknown argument: $1" ;;
        esac
    done

    validate_slug 'company' "$company" 63
    validate_slug 'app' "$app" 48
    resolve_roots

    case "$sub:$sub2" in
        status:) cmd_status ;;
        credential:list) cmd_credential_list ;;
        report-service-failure:)
            require_root
            cmd_report_service_failure ;;
        init-custody:)
            require_root
            ensure_locked
            cmd_init_custody ;;
        credential:set)
            require_root
            ensure_locked
            cmd_credential_set ;;
        recover-credentials:)
            require_root
            ensure_locked
            cmd_recover_credentials ;;
        deploy:)
            require_root
            ensure_locked
            cmd_deploy ;;
        check: | preview: | run:)
            require_root
            ensure_locked
            [[ -L "$install_dir/current" ]] || fail "no deployed release for $company/$app"
            local cur_dir
            cur_dir=$(readlink "$install_dir/current")
            if [[ $sub == run ]]; then
                invoke_release "$cur_dir" run true
            else
                invoke_release "$cur_dir" "$sub" false
            fi ;;
        rollback:)
            require_root
            ensure_locked
            cmd_rollback ;;
        quiesce:)
            require_root
            ensure_locked
            cmd_quiesce ;;
        retire:)
            require_root
            [[ $confirmed_yes == true ]] || fail 'retire requires --yes'
            ensure_locked
            cmd_retire ;;
        *) fail "unknown subcommand: $sub" ;;
    esac
}

main "$@"
