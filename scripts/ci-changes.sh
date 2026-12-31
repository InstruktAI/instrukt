#!/bin/sh
# Prints, as GitHub step outputs, which CI checks and Rust packages a change
# reaches (project/instrukt/policy/testing). A pull request classifies the
# merge-base diff; an explicit ancestor-to-head range classifies base..head;
# unreadable diffs, empty input, unknown paths, unresolved crate ownership, or
# classifier failures select everything (including release binary impact). A
# moved file counts as both its old and new paths (`git diff --no-renames`).
# `suite` selects the test archive and its shards. `embedded_docs` selects the
# tests that read the platform documents compiled into the program, when those
# documents are the only Rust input a change reaches. A todo's own pull request
# (`<slug>/work` in this repository) is in the `development` lane, which defers
# both and the pinned contracts to the integration candidate; every other event
# is in `integration`.
#   scripts/ci-changes.sh                    classify GITHUB_EVENT_NAME
#   scripts/ci-changes.sh --classify         classify newline-separated stdin
#   scripts/ci-changes.sh --range BASE HEAD  classify ancestor range BASE..HEAD
#   scripts/ci-changes.sh --report-ubuntu-mode  print Linux aggregate run/skip/reuse mode
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

reset_state() {
    shell=false rust=false docs=false deps=false graphify=false t3=false python=false
    ratchet=false binary=false
    rust_mode=none rust_lib_mode=none rust_packages='' rust_lib_packages=''
    force_workspace_rust=false
    embedded_docs=false
    lane=integration
    fallback_all=false
    reused=false
    pr_proof_eligible=false
    reason=classified
}

reset_state

everything() {
    shell=true rust=true docs=true deps=true graphify=true t3=true python=true
    ratchet=true binary=true
    rust_mode=workspace rust_lib_mode=workspace
    rust_packages='' rust_lib_packages=''
    embedded_docs=false
    fallback_all=true
    reason=$1
}

is_sha() {
    [ "${#1}" -eq 40 ] && case "$1" in *[!0-9a-f]*) false ;; esac
}

is_pipeline_override() {
    case "$1" in
    .github/workflows/* | \
        scripts/ci-changes.sh | scripts/rust-crates.py | scripts/ci-packages.sh | \
        scripts/ci-evidence.sh | scripts/ci-evidence.py | scripts/test-tools.env | \
        scripts/ci-ubuntu-build.sh | scripts/ci-ubuntu-shard.sh | \
        scripts/ci-verify-jobs.sh | scripts/ci-macos.sh | \
        scripts/install-nats-server.sh | scripts/commit-checks.sh | \
        scripts/commit-check.py | scripts/build-check-instrukt.sh | \
        scripts/check-test-tool.sh | scripts/check-coverage.sh | \
        scripts/check-committed-config.sh | scripts/check-entrypoints.sh | \
        scripts/check-docs-units-and-budget.sh | scripts/with-runtime-homes.py | \
        scripts/check-ratchet.py | scripts/instrukt-for-checks | \
        scripts/check-rust.sh | \
        scripts/build-linux-arm64-gnu.sh | scripts/release-linux-arm64-baseline.env | \
        scripts/package-release.sh | scripts/verify-linux-arm64-gnu-archive.sh | \
        scripts/release-targets.sh | scripts/workspace-version.sh | \
        scripts/prepare-edge-release.sh | scripts/publish-edge-release.sh | \
        scripts/edge-release-state.sh | scripts/checkout-edge-commit.sh | \
        scripts/publish-release.sh | \
        scripts/plan-release.sh | \
        scripts/release-handoff.py)
        return 0 ;;
    *) return 1 ;;
    esac
}

is_known_non_rust() {
    case "$1" in
    .pre-commit-config.yaml | .githooks/* | ratchet-baseline.json | deny.toml | \
        scripts/enable-hooks.sh | scripts/lint.sh | scripts/check-contracts.sh | \
        renovate.json | .gitignore | Makefile | assets/* | schemas/* | \
        docs/* | skills/* | *.md | instrukt.yaml | instrukt-coverage-baseline.json)
        return 0 ;;
    *) return 1 ;;
    esac
}

# What the pinned contract jobs can judge: the instrukt code that meets the real
# program, and the check itself. A mistake the ordinary tests show as well, with
# their stand-ins, is theirs and selects neither job
# (project/instrukt/policy/testing).

# Both jobs: how a program is started and read, the environment the tests give
# it, the features that select the checks, the toolchain and the time budget.
reaches_real_program() {
    case "$1" in
    crates/instrukt-core/src/process* | \
        crates/instrukt-cli/tests/common/mod.rs | crates/instrukt-cli/Cargo.toml | \
        rust-toolchain* | .cargo/* | .config/*)
        return 0 ;;
    *) return 1 ;;
    esac
}

reaches_real_t3() {
    if reaches_real_program "$1"; then return 0; fi
    case "$1" in
    # The adapter with its pin, the runtime interface that types T3's answers
    # and derives the deletion identity T3 stores, and the HTTP client. The
    # stand-in speaks through the adapter's own libraries, so an update of one
    # that changes both sides alike shows only against the release.
    crates/instrukt-runtime-t3/* | crates/instrukt-runtime/* | crates/instrukt-outside/* | \
        Cargo.toml | Cargo.lock) return 0 ;;
    # The check, its support and the stand-in it holds to the release, all
    # named after T3, and the documents its `instrukt sync` publishes.
    crates/instrukt-cli/tests/*t3* | crates/instrukt-cli/tests/support/documented.rs) return 0 ;;
    # Opening the database T3 keeps, and reading the identities T3 makes.
    crates/instrukt-core/src/fsx* | crates/instrukt-core/src/ids.rs) return 0 ;;
    # `instrukt sync`, whose link in an agent home T3 accepts or refuses.
    crates/instrukt-core/src/publication* | crates/instrukt-cli/src/commands/sync.rs) return 0 ;;
    # `instrukt history`, which keeps what T3 itself wrote of a conversation.
    crates/instrukt-runner/src/history* | crates/instrukt-cli/src/commands/history.rs) return 0 ;;
    *) return 1 ;;
    esac
}

reaches_real_graphify() {
    if reaches_real_program "$1"; then return 0; fi
    case "$1" in
    # The pin, the installation, the adapter and the reader of its output.
    crates/instrukt-blueprint/* | \
        crates/instrukt-cli/tests/cases/graph-engine.rs | \
        crates/instrukt-cli/tests/support/mapped.rs) return 0 ;;
    *) return 1 ;;
    esac
}

classify_non_rust_checks() {
    if is_pipeline_override "$1"; then
        everything pipeline-change
        return 0
    fi
    case "$1" in
    .pre-commit-config.yaml)
        shell=true docs=true python=true ratchet=true force_workspace_rust=true ;;
    esac
    case "$1" in
    *.py | pyproject.toml | uv.lock) python=true ;;
    esac
    case "$1" in
    .githooks/* | *.sh | scripts/dev-instrukt | scripts/instrukt-for-checks)
        shell=true ;;
    esac
    case "$1" in
    *.rs | *.py | *.sh | scripts/dev-instrukt | scripts/instrukt-for-checks | .githooks/* | ratchet-baseline.json)
        ratchet=true ;;
    esac
    case "$1" in
    Cargo.toml | Cargo.lock | crates/*/Cargo.toml | deny.toml) deps=true ;;
    esac
    if reaches_real_t3 "$1"; then t3=true; fi
    if reaches_real_graphify "$1"; then graphify=true; fi
    case "$1" in
    docs/* | skills/* | *.md | instrukt.yaml | instrukt-coverage-baseline.json)
        docs=true ;;
    esac
}

apply_rust_result() {
    r_rust='' r_binary='' r_mode='' r_lib_mode='' r_pkgs='' r_lib_pkgs='' r_unknown='' r_embedded=''
    while IFS= read -r line || [ -n "$line" ]; do
        key=${line%%=*}
        val=${line#*=}
        case "$key" in
        rust) r_rust=$val ;;
        binary) r_binary=$val ;;
        rust_mode) r_mode=$val ;;
        rust_lib_mode) r_lib_mode=$val ;;
        rust_packages) r_pkgs=$val ;;
        rust_lib_packages) r_lib_pkgs=$val ;;
        unknown_rust) r_unknown=$val ;;
        embedded_docs) r_embedded=$val ;;
        *) return 1 ;;
        esac
    done < "$1"
    case "$r_rust:$r_binary:$r_mode:$r_lib_mode:$r_unknown:$r_embedded" in
    true:true:workspace:workspace:false:false | true:false:workspace:workspace:false:false | \
        true:true:workspace:workspace:true:false | \
        true:true:selected:selected:false:false | true:false:selected:selected:false:false | \
        true:true:selected:none:false:false | true:false:selected:none:false:false | \
        false:true:none:none:false:true | \
        false:false:none:none:false:false) ;;
    *) return 1 ;;
    esac
    if [ "$r_mode" = selected ] && [ -z "$r_pkgs" ]; then
        return 1
    fi
    if [ "$r_lib_mode" = selected ] && [ -z "$r_lib_pkgs" ]; then
        return 1
    fi
    if [ "$r_unknown" = true ]; then
        everything unknown-crate
        return 0
    fi
    rust=$r_rust binary=$r_binary rust_mode=$r_mode rust_lib_mode=$r_lib_mode
    rust_packages=$r_pkgs rust_lib_packages=$r_lib_pkgs
    embedded_docs=$r_embedded
    if [ "$force_workspace_rust" = true ]; then
        embedded_docs=false
        rust=true rust_mode=workspace rust_lib_mode=workspace
        rust_packages='' rust_lib_packages=''
    fi
}

classify_file() {
    paths_file=$1
    seen=false
    while IFS= read -r path || [ -n "$path" ]; do
        [ -n "$path" ] || continue
        seen=true
        classify_non_rust_checks "$path"
        [ "$fallback_all" = false ] || break
    done < "$paths_file"
    if [ "$seen" = false ]; then
        everything empty-input
        return 0
    fi
    [ "$fallback_all" = false ] || return 0

    if ! python3 "$script_dir/rust-crates.py" --ci --unowned-out "$tmp/unowned" < "$paths_file" > "$tmp/rust.out"; then
        everything metadata-error
        return 0
    fi
    if ! apply_rust_result "$tmp/rust.out"; then
        everything invalid-rust-selection
        return 0
    fi
    [ "$fallback_all" = false ] || return 0

    while IFS= read -r path || [ -n "$path" ]; do
        [ -n "$path" ] || continue
        if ! is_known_non_rust "$path"; then
            everything unknown-path
            return 0
        fi
    done < "$tmp/unowned"
}

diff_to_file() {
    spec=$1 out=$2
    if ! git diff --no-renames --name-only -z "$spec" > "$tmp/raw"; then
        return 1
    fi
    [ -s "$tmp/raw" ] || return 1
    # Reject paths containing literal newlines, which line-based rules cannot carry.
    if [ "$(wc -l < "$tmp/raw" | tr -d ' ')" -ne 0 ]; then
        return 1
    fi
    tr '\000' '\n' < "$tmp/raw" > "$out"
}

# A todo's pull request inside this repository. The job names in
# .github/workflows/ci.yml apply the same repository and `/work` conditions, so
# a run in this lane never reports under a required name it did not earn.
is_development_pr() {
    [ -n "${GITHUB_REPOSITORY:-}" ] && [ "${PR_HEAD_REPO:-}" = "$GITHUB_REPOSITORY" ] || return 1
    scope=$("$script_dir/check-docs-units-and-budget.sh" --scope) && [ "$scope" = pre-fold ]
}

emit() {
    validate=false
    if [ "$rust" = true ] || [ "$docs" = true ] || [ "$ratchet" = true ]; then
        validate=true
    fi
    suite=$rust
    if [ "$lane" = development ]; then
        suite=false embedded_docs=false graphify=false t3=false
    fi
    skip=''
    [ "$rust" = true ] || skip="$skip,cargo-fmt,cargo-clippy-and-unit-tests"
    [ "$shell" = true ] || skip="$skip,shellcheck"
    [ "$python" = true ] || skip="$skip,ruff-check,mypy"
    [ "$ratchet" = true ] || skip="$skip,ratchet"
    if [ "$reused" = true ]; then
        status_note="reused: verified by pull request ($reason)"
    elif [ "$lane" = development ]; then
        status_note="skipped: no changed inputs reached, or left to the integration candidate ($reason)"
    else
        status_note="skipped: no changed inputs reached ($reason)"
    fi
    printf '%s\n' \
        "shell=$shell" \
        "rust=$rust" \
        "docs=$docs" \
        "deps=$deps" \
        "graphify=$graphify" \
        "t3=$t3" \
        "python=$python" \
        "validate=$validate" \
        "lane=$lane" \
        "suite=$suite" \
        "embedded_docs=$embedded_docs" \
        "binary=$binary" \
        "rust_mode=$rust_mode" \
        "rust_lib_mode=$rust_lib_mode" \
        "rust_packages=$rust_packages" \
        "rust_lib_packages=$rust_lib_packages" \
        "precommit_skip=${skip#,}" \
        "reused=$reused" \
        "pr_proof_eligible=$pr_proof_eligible" \
        "reason=$reason" \
        "status_note=$status_note" \
        "selection_complete=true"
}

unreadable() {
    echo "::warning::$1; every check runs" >&2
    everything "$2"
    emit
    exit 0
}

report_ubuntu_mode() {
    if [ "${CHANGES_RESULT:-}" = success ] && [ "${CHANGES_REUSED:-}" = true ]; then
        printf 'mode: reused (%s)\n' "${CHANGES_REASON:-verified-pr-run}"
    elif [ "${CHANGES_RESULT:-}" = success ] && [ "${CHANGES_VALIDATE:-}" = false ] && [ "${CHANGES_RUST:-}" = false ]; then
        printf 'mode: skipped (%s)\n' "${CHANGES_REASON:-classified}"
    elif [ "${CHANGES_RESULT:-}" = success ] && [ "${CHANGES_LANE:-}" = development ]; then
        printf 'mode: ran the fast checks; the integration candidate runs the suite (%s)\n' "${CHANGES_REASON:-classified}"
    else
        printf 'mode: ran (%s)\n' "${CHANGES_REASON:-fallback}"
    fi
}

case "${1:-}" in
--classify)
    [ "$#" -eq 1 ] || { echo "usage: scripts/ci-changes.sh [--classify | --range BASE HEAD | --report-ubuntu-mode]" >&2; exit 2; }
    cat > "$tmp/paths"
    classify_file "$tmp/paths"
    emit
    exit 0
    ;;
--range)
    [ "$#" -eq 3 ] || { echo "usage: scripts/ci-changes.sh --range BASE HEAD" >&2; exit 2; }
    base=$2 head=$3
    if ! is_sha "$base" || ! is_sha "$head"; then
        unreadable "range commits must be 40 lowercase hex characters" invalid-range
    fi
    if ! git merge-base --is-ancestor "$base" "$head" 2>/dev/null; then
        unreadable "range base is not an ancestor of head" invalid-range
    fi
    if ! diff_to_file "$base..$head" "$tmp/paths"; then
        unreadable "range changed files could not be read" unreadable-diff
    fi
    classify_file "$tmp/paths"
    emit
    exit 0
    ;;
--report-ubuntu-mode)
    [ "$#" -eq 1 ] || { echo "usage: scripts/ci-changes.sh --report-ubuntu-mode" >&2; exit 2; }
    report_ubuntu_mode
    exit 0
    ;;
'')
    ;;
*)
    echo "usage: scripts/ci-changes.sh [--classify | --range BASE HEAD | --report-ubuntu-mode]" >&2
    exit 2
    ;;
esac

if [ "${FORCE_FULL:-}" = "true" ]; then
    everything forced-full
    emit
    exit 0
fi
if [ "${GITHUB_EVENT_NAME:-}" = "push" ]; then
    if [ "${PUSH_REUSED:-}" = "true" ]; then
        reused=true
        reason=${PUSH_PROOF_REASON:-verified-pr-run}
        emit
        exit 0
    fi
    everything "${PUSH_PROOF_REASON:-push-no-verified-pr}"
    emit
    exit 0
fi
if [ "${GITHUB_EVENT_NAME:-}" != "pull_request" ]; then
    everything non-pr-event
    emit
    exit 0
fi
if is_development_pr; then
    lane=development
fi
if [ -z "${BASE_SHA:-}" ] || [ -z "${HEAD_SHA:-}" ] || ! is_sha "$BASE_SHA" || ! is_sha "$HEAD_SHA"; then
    unreadable "the pull request's base or head commit is not a valid 40-character SHA" invalid-pr-sha
fi
if ! diff_to_file "$BASE_SHA...$HEAD_SHA" "$tmp/paths"; then
    unreadable "the pull request's changed files could not be read" unreadable-diff
fi
classify_file "$tmp/paths"
if proof_out=$("$script_dir/ci-evidence.sh" --pr-eligible 2>/dev/null); then
    case "$proof_out" in
    *"eligible=true"*) pr_proof_eligible=true ;;
    esac
fi
emit
