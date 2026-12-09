#!/bin/sh
# CI's macOS check (project/instrukt/policy/testing), run inside the edge
# refresh on a green head of main, by hand, and on every tagged release
# (.github/workflows/macos.yml): workspace clippy, the full workspace suite and
# the doctests. Formatting, document, configuration, coverage, Python and
# shell checks are OS-independent and run on Linux alone.
#   scripts/ci-macos.sh
#
# Optional diagnostic/filtered dispatch inputs (empty/false preserves default):
#   CI_MACOS_STT_TIMINGS      "true" to capture speech-to-text stand-in timings,
#                             stand-in stderr, install.log, and sysctl settings
#   CI_MACOS_TEST_FILTER      nextest -E filter expression to run a subset alone
#                             (skips clippy and doctests when non-empty)
#   CI_MACOS_STT_TIMINGS_OUT  file path to write the rendered timings readout
set -eu
if [ "$#" -ne 0 ]; then
    echo "usage: scripts/ci-macos.sh" >&2
    exit 2
fi

stt_timings="${CI_MACOS_STT_TIMINGS:-false}"
case "$stt_timings" in
    "" | false | true) ;;
    *)
        echo "ci-macos.sh: CI_MACOS_STT_TIMINGS must be true, false, or empty (got '$stt_timings')" >&2
        exit 2
        ;;
esac
test_filter="${CI_MACOS_TEST_FILTER:-}"

timings_dir=""
cleanup() {
    if [ -n "$timings_dir" ] && [ -d "$timings_dir" ]; then
        rm -rf "$timings_dir"
    fi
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

if [ "$stt_timings" = true ]; then
    timings_dir=$(mktemp -d "${TMPDIR:-/tmp}/instrukt-stt-timings.XXXXXX")
    trap cleanup EXIT
    export INSTRUKT_STT_TIMINGS_DIR="$timings_dir"
fi

if [ -n "$test_filter" ]; then
    status=0
    cargo nextest run --workspace --locked --profile ci -E "$test_filter" || status=$?
    if [ "$stt_timings" = true ]; then
        publish_stt_timings
    fi
    exit "$status"
fi

cargo clippy --workspace --all-targets --locked -- -D warnings
status=0
cargo nextest run --workspace --locked --profile ci || status=$?
if [ "$stt_timings" = true ]; then
    publish_stt_timings
fi
[ "$status" -eq 0 ] || exit "$status"
cargo test --workspace --locked --doc
