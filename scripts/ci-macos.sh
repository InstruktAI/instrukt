#!/bin/sh
# CI's macOS check (project/instrukt/policy/testing), run inside the nightly
# edge refresh on the selected green main revision, by hand, and on every
# live stable release (.github/workflows/macos.yml): clippy, the nextest suite, and
# workspace doctests. Formatting, document, configuration, coverage, Python and
# shell checks are OS-independent and run on Linux alone.
#   scripts/ci-macos.sh
#
# Optional dispatch/call inputs (empty/false preserves default behavior):
#   CI_MACOS_STT_TIMINGS         "true" to capture speech-to-text stand-in
#                                timings, stand-in stderr, install.log, sysctl
#   CI_MACOS_TEST_FILTER         nextest -E filter (skips clippy and doctests)
#   CI_MACOS_STT_TIMINGS_OUT     file path for rendered timings readout
#   CI_MACOS_EDGE_VERIFIED_SHA   exact 40-char edge SHA verified against HEAD
set -eu

die() {
    echo "ci-macos.sh: $2" >&2
    exit "$1"
}

if [ "$#" -ne 0 ]; then
    echo "usage: scripts/ci-macos.sh" >&2
    exit 2
fi

is_valid_sha() {
    [ "${#1}" -eq 40 ] || return 1
    case "$1" in *[!0123456789abcdef]*) return 1 ;; esac
}

edge_verified_sha="${CI_MACOS_EDGE_VERIFIED_SHA:-}"
if [ -n "$edge_verified_sha" ]; then
    is_valid_sha "$edge_verified_sha" || die 2 "CI_MACOS_EDGE_VERIFIED_SHA must be a 40-character lowercase hex commit SHA (got '$edge_verified_sha')"
    edge_head=$(git rev-parse HEAD 2>/dev/null) || die 1 "failed to resolve checked-out HEAD"
    [ "$edge_head" = "$edge_verified_sha" ] || die 1 "checked-out HEAD '$edge_head' does not match CI_MACOS_EDGE_VERIFIED_SHA '$edge_verified_sha'"
fi

stt_timings="${CI_MACOS_STT_TIMINGS:-false}"
case "$stt_timings" in
    "" | false | true) ;;
    *) die 2 "CI_MACOS_STT_TIMINGS must be true, false, or empty (got '$stt_timings')" ;;
esac
test_filter="${CI_MACOS_TEST_FILTER:-}"

timings_dir=""
hostile_git_config=""
cleanup() {
    if [ -n "$timings_dir" ] && [ -d "$timings_dir" ]; then
        rm -rf "$timings_dir"
    fi
    if [ -n "$hostile_git_config" ]; then
        rm -f "$hostile_git_config"
    fi
}

setup_hostile_git_config() {
    tmp_base=${RUNNER_TEMP:-${TMPDIR:-/tmp}}
    tmp_base=${tmp_base%/}
    hostile_git_config=$(mktemp "${tmp_base:-/tmp}/instrukt-ci-gitconfig.XXXXXX")
    cat > "$hostile_git_config" <<'EOF'
[commit]
	gpgsign = true
[tag]
	gpgsign = true
[gpg]
	program = /nonexistent/gpg
EOF
    unset GIT_CONFIG_SYSTEM
}

emit_stt_timings() {
    printf '%s\n' '=== STT TIMINGS READOUT ==='
    printf '%s\n' '--- host sysctl ---'
    sysctl net.inet.tcp.randomize_ports net.inet.ip.portrange
    found=0
    for entry in "$timings_dir"/*; do
        [ -d "$entry" ] || continue
        found=1
        printf '\n=== TEST: %s ===\n' "$(basename "$entry")"
        printf '%s\n' '[timeline]'
        if [ -f "$entry/timeline.log" ]; then
            cat "$entry/timeline.log"
        else
            printf '%s\n' '(missing)'
        fi
        printf '%s\n' '[install.log]'
        live_log=""
        if [ -f "$entry/install-log-path.txt" ]; then
            IFS= read -r live_log < "$entry/install-log-path.txt" || [ -n "$live_log" ]
        fi
        if [ -n "$live_log" ] && [ -f "$live_log" ]; then
            cat "$live_log"
        elif [ -f "$entry/install.log" ]; then
            cat "$entry/install.log"
        else
            printf '%s\n' '(missing)'
        fi
        printf '%s\n' '[stand-in.stderr]'
        if [ -f "$entry/stand-in.stderr" ]; then
            cat "$entry/stand-in.stderr"
        else
            printf '%s\n' '(missing)'
        fi
    done
    if [ "$found" -eq 0 ]; then
        printf '%s\n' '(no stand-in timing directories captured)'
    fi
    printf '%s\n' '=== END STT TIMINGS READOUT ==='
}

publish_stt_timings() {
    out_file="${CI_MACOS_STT_TIMINGS_OUT:-$timings_dir/readout.txt}"
    mkdir -p "$(dirname "$out_file")"
    emit_stt_timings > "$out_file"
    cat "$out_file"
}

run_nextest() {
    set -- cargo nextest run --workspace --locked --profile ci
    if [ -n "$test_filter" ]; then
        set -- "$@" -E "$test_filter"
    fi
    GIT_CONFIG_GLOBAL="$hostile_git_config" GIT_CONFIG_NOSYSTEM=1 "$@"
}

trap cleanup EXIT
trap 'cleanup; exit 129' HUP
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

setup_hostile_git_config

if [ "$stt_timings" = true ]; then
    timings_dir=$(mktemp -d "${TMPDIR:-/tmp}/instrukt-stt-timings.XXXXXX")
    export INSTRUKT_STT_TIMINGS_DIR="$timings_dir"
fi

# Dedicated CI macOS runners run one build per host; restore Cargo's CPU
# default over `.cargo/config.toml`'s multi-worktree `build.jobs = 1` cap
# unless the caller explicitly set CARGO_BUILD_JOBS.
CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-default}"
export CARGO_BUILD_JOBS

if [ -n "$test_filter" ]; then
    status=0
    run_nextest || status=$?
    if [ "$stt_timings" = true ]; then
        publish_stt_timings
    fi
    exit "$status"
fi

cargo clippy --workspace --all-targets --locked -- -D warnings
status=0
run_nextest || status=$?
if [ "$stt_timings" = true ]; then
    publish_stt_timings
fi
[ "$status" -eq 0 ] || exit "$status"
GIT_CONFIG_GLOBAL="$hostile_git_config" GIT_CONFIG_NOSYSTEM=1 cargo test --workspace --locked --doc
