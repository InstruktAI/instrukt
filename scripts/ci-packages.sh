#!/bin/sh
# Single argv adapter for selected Cargo clippy, doctest, unit test, nextest
# archive, and nextest run invocations on Linux and macOS
# (project/instrukt/policy/testing).
# Validates CI_RUST_MODE, CI_RUST_PACKAGES, CI_RUST_LIB_MODE, and
# CI_RUST_LIB_PACKAGES against Cargo workspace metadata via rust-crates.py.
# Any absent, unrecognized, or invalid selection falls back to --workspace.
#   scripts/ci-packages.sh clippy
#   scripts/ci-packages.sh doctest
#   scripts/ci-packages.sh nextest-archive <archive-file>
#   scripts/ci-packages.sh nextest-run
#   scripts/ci-packages.sh unit-tests
# The next one takes no selection: it runs the tests that read the platform
# documents compiled into the program. Only after they passed does it print its
# completion record, one step-output line; everything else goes to standard
# error.
#   scripts/ci-packages.sh embedded-docs
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

usage() {
    echo "usage: scripts/ci-packages.sh <clippy|doctest|unit-tests|embedded-docs|nextest-archive FILE|nextest-run>" >&2
    exit 2
}

[ "$#" -ge 1 ] || usage
action=$1
shift
archive_file=''
case "$action" in
clippy | doctest | unit-tests | embedded-docs | nextest-run)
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

hostile_git_config=""
cleanup() {
    if [ -n "$hostile_git_config" ]; then
        rm -f "$hostile_git_config"
    fi
}

run_with_hostile_git_config() {
    trap cleanup EXIT
    trap 'cleanup; exit 129' HUP
    trap 'cleanup; exit 130' INT
    trap 'cleanup; exit 143' TERM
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
    GIT_CONFIG_GLOBAL="$hostile_git_config" GIT_CONFIG_NOSYSTEM=1 "$@"
}

# The CLI test files whose outcome depends on the documents the program
# carries. Each names the module of the same name; a listed file that no longer
# exists fails the run, so a rename cannot drop its tests unnoticed.
if [ "$action" = embedded-docs ]; then
    filter=''
    for case in release-platform-docs module-installation self-update task-timing layered-configuration; do
        if [ ! -f "crates/instrukt-cli/tests/cases/$case.rs" ]; then
            echo "scripts/ci-packages.sh: no test file crates/instrukt-cli/tests/cases/$case.rs" >&2
            exit 1
        fi
        module=$(printf '%s' "$case" | tr '-' '_')
        filter="${filter:+$filter | }test(/^$module::/)"
    done
    run_with_hostile_git_config cargo nextest run --locked --profile ci \
        -p instrukt-platform-docs -p instrukt-cli \
        -E "package(instrukt-platform-docs) | $filter" >&2
    printf 'embedded_docs=passed\n'
    exit 0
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
    run_with_hostile_git_config "$@" --locked --doc
    exit 0
fi

case "$action" in
clippy)
    set -- cargo clippy ;;
unit-tests)
    set -- cargo test ;;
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
    # The pinned contract checks are compiled only under their features, and
    # their jobs run for few changes (scripts/ci-changes.sh). Lint them with
    # everything they call, so a change cannot leave them uncompilable.
    case " ${valid_pkgs:-instrukt-cli} " in
    *" instrukt-cli "*)
        set -- "$@" --features instrukt-cli/t3-contract,instrukt-cli/graphify-contract ;;
    esac
    exec "$@" --all-targets --locked -- -D warnings ;;
unit-tests)
    # Cargo refuses --lib when no selected package has a library.
    if [ "$use_selected" = true ] && [ -z "$valid_libs" ]; then
        run_with_hostile_git_config "$@" --locked --bins
    else
        run_with_hostile_git_config "$@" --locked --lib --bins
    fi ;;
nextest-archive)
    exec "$@" --locked --archive-file "$archive_file" ;;
nextest-run)
    run_with_hostile_git_config "$@" --locked --profile ci ;;
esac
