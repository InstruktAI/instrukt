#!/bin/sh
# Single argv adapter for selected Cargo clippy, doctest, nextest archive, and
# nextest run invocations on Linux and macOS (project/instrukt/policy/testing).
# Validates CI_RUST_MODE, CI_RUST_PACKAGES, CI_RUST_LIB_MODE, and
# CI_RUST_LIB_PACKAGES against Cargo workspace metadata via rust-crates.py.
# Any absent, unrecognized, or invalid selection falls back to --workspace.
#   scripts/ci-packages.sh clippy
#   scripts/ci-packages.sh doctest
#   scripts/ci-packages.sh nextest-archive <archive-file>
#   scripts/ci-packages.sh nextest-run
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

usage() {
    echo "usage: scripts/ci-packages.sh <clippy|doctest|nextest-archive FILE|nextest-run>" >&2
    exit 2
}

[ "$#" -ge 1 ] || usage
action=$1
shift
archive_file=''
case "$action" in
clippy | doctest | nextest-run)
    [ "$#" -eq 0 ] || usage ;;
nextest-archive)
    [ "$#" -eq 1 ] && [ -n "$1" ] || usage
    archive_file=$1 ;;
*)
    usage ;;
esac

use_selected=false
valid_pkgs=''
valid_libs=''
mode="${CI_RUST_MODE:-}"

if [ "$mode" = selected ]; then
    if validated=$(python3 "$script_dir/rust-crates.py" --validate-packages 2>/dev/null); then
        valid_pkgs=$(printf '%s\n' "$validated" | sed -n 1p)
        valid_libs=$(printf '%s\n' "$validated" | sed -n 2p)
        if [ -n "$valid_pkgs" ]; then
            use_selected=true
        fi
    fi
    if [ "$use_selected" != true ]; then
        echo "::warning::invalid Rust package selection; falling back to --workspace" >&2
    fi
elif [ -n "$mode" ] && [ "$mode" != workspace ]; then
    echo "::warning::unknown CI_RUST_MODE '$mode'; falling back to --workspace" >&2
fi

if [ "$action" = doctest ]; then
    if [ "$use_selected" = true ] && [ -z "$valid_libs" ]; then
        echo "no library targets in selected packages; skipping doctests"
        exit 0
    fi
    set -- cargo test
    if [ "$use_selected" = true ]; then
        rest=$valid_libs
        while [ -n "$rest" ]; do
            pkg=${rest%% *}
            if [ "$pkg" = "$rest" ]; then rest=''; else rest=${rest#* }; fi
            set -- "$@" -p "$pkg"
        done
    else
        set -- "$@" --workspace
    fi
    exec "$@" --locked --doc
fi

case "$action" in
clippy)
    set -- cargo clippy ;;
nextest-archive)
    set -- cargo nextest archive ;;
nextest-run)
    set -- cargo nextest run ;;
esac

if [ "$use_selected" = true ]; then
    rest=$valid_pkgs
    while [ -n "$rest" ]; do
        pkg=${rest%% *}
        if [ "$pkg" = "$rest" ]; then rest=''; else rest=${rest#* }; fi
        set -- "$@" -p "$pkg"
    done
else
    set -- "$@" --workspace
fi

case "$action" in
clippy)
    exec "$@" --all-targets --locked -- -D warnings ;;
nextest-archive)
    exec "$@" --locked --archive-file "$archive_file" ;;
nextest-run)
    exec "$@" --locked --profile ci ;;
esac
