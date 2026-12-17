#!/bin/sh
# Prints, as GitHub step outputs, which CI checks and Rust packages a change
# reaches (project/instrukt/policy/testing). A pull request classifies the
# merge-base diff; an explicit ancestor-to-head range classifies base..head;
# unreadable diffs, empty input, unknown paths, unresolved crate ownership, or
# classifier failures select everything (including release binary impact). A
# moved file counts as both its old and new paths (`git diff --no-renames`).
#   scripts/ci-changes.sh                    classify GITHUB_EVENT_NAME
#   scripts/ci-changes.sh --classify         classify newline-separated stdin
#   scripts/ci-changes.sh --range BASE HEAD  classify ancestor range BASE..HEAD
#   scripts/ci-changes.sh --edge             decide edge macOS and build work
#   scripts/ci-changes.sh --resolve-edge     validate edge selector outputs or default full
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
        scripts/edge-release-state.sh | scripts/publish-release.sh | \
        scripts/check-release-version.sh)
        return 0 ;;
    *) return 1 ;;
    esac
}

is_known_non_rust() {
    case "$1" in
    .pre-commit-config.yaml | .githooks/* | ratchet-baseline.json | deny.toml | \
        scripts/enable-hooks.sh | scripts/lint.sh | scripts/check-contracts.sh | \
        scripts/t3-nightly.sh | \
        docs/* | skills/* | *.md | instrukt.yaml | instrukt-coverage-baseline.json)
        return 0 ;;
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
    Cargo.toml | Cargo.lock) deps=true graphify=true t3=true ;;
    crates/*/Cargo.toml) deps=true ;;
    rust-toolchain* | .cargo/* | .config/*) graphify=true t3=true ;;
    deny.toml) deps=true ;;
    esac
    case "$1" in
    crates/instrukt-test-support/* | crates/instrukt-cli/* | crates/instrukt-blueprint/* | \
        crates/instrukt-runner/* | crates/instrukt-runtime/* | crates/instrukt-runtime-t3/* | \
        crates/instrukt-core/* | crates/instrukt-connector/* | crates/instrukt-outside/*)
        graphify=true ;;
    esac
    case "$1" in
    crates/instrukt-test-support/* | crates/instrukt-cli/* | crates/instrukt-runner/* | \
        crates/instrukt-runtime/* | crates/instrukt-runtime-t3/* | crates/instrukt-blueprint/* | \
        crates/instrukt-core/* | crates/instrukt-connector/* | crates/instrukt-outside/* | \
        crates/instrukt-todos/*)
        t3=true ;;
    esac
    case "$1" in
    docs/* | skills/* | *.md | instrukt.yaml | instrukt-coverage-baseline.json)
        docs=true ;;
    esac
}

apply_rust_result() {
    r_rust='' r_binary='' r_mode='' r_lib_mode='' r_pkgs='' r_lib_pkgs='' r_unknown=''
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
        *) return 1 ;;
        esac
    done < "$1"
    case "$r_rust:$r_binary:$r_mode:$r_lib_mode:$r_unknown" in
    true:true:workspace:workspace:false | true:false:workspace:workspace:false | \
        true:true:workspace:workspace:true | \
        true:true:selected:selected:false | true:false:selected:selected:false | \
        true:true:selected:none:false | true:false:selected:none:false | \
        false:false:none:none:false) ;;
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
    if [ "$force_workspace_rust" = true ]; then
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

emit() {
    validate=false
    if [ "$rust" = true ] || [ "$docs" = true ] || [ "$ratchet" = true ]; then
        validate=true
    fi
    skip=''
    [ "$rust" = true ] || skip="$skip,cargo-fmt,cargo-clippy-and-unit-tests"
    [ "$shell" = true ] || skip="$skip,shellcheck"
    [ "$python" = true ] || skip="$skip,ruff-check,mypy"
    [ "$ratchet" = true ] || skip="$skip,ratchet"
    if [ "$reused" = true ]; then
        status_note="reused: verified by pull request ($reason)"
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

emit_edge() {
    printf '%s\n' \
        "run_macos=$1" \
        "run_build=$2" \
        "rust_mode=$3" \
        "rust_lib_mode=$4" \
        "rust_packages=$5" \
        "rust_lib_packages=$6" \
        "reason=$7" \
        "selection_complete=true"
}

edge_full() {
    emit_edge true true workspace workspace '' '' "$1"
    exit 0
}

run_edge_mode() {
    head_sha="${HEAD_SHA:-}"
    tag_sha="${TAG_SHA:-}"
    if ! is_sha "$head_sha" || ! git rev-parse --verify "${head_sha}^{commit}" >/dev/null 2>&1; then
        edge_full invalid-head-sha
    fi
    if [ -z "$tag_sha" ]; then
        edge_full no-published-baseline
    fi
    if ! is_sha "$tag_sha" || ! git merge-base --is-ancestor "$tag_sha" "$head_sha" 2>/dev/null; then
        edge_full unusable-tag-baseline
    fi
    tag_short=$(printf '%s' "$tag_sha" | cut -c1-12)
    if ! release_state=$("$script_dir/edge-release-state.sh" 2>/dev/null) || [ "$release_state" != "published $tag_short" ]; then
        edge_full unfinished-publication
    fi
    if [ "$tag_sha" = "$head_sha" ]; then
        emit_edge false false none none '' '' already-published
        exit 0
    fi
    reset_state
    if ! diff_to_file "$tag_sha..$head_sha" "$tmp/edge_paths"; then
        edge_full unreadable-published-diff
    fi
    classify_file "$tmp/edge_paths"
    if [ "$fallback_all" = true ]; then
        edge_full "$reason"
    fi
    edge_build=$binary
    edge_macos=$rust
    edge_mode=$rust_mode
    edge_lib_mode=$rust_lib_mode
    edge_pkgs=$rust_packages
    edge_lib_pkgs=$rust_lib_packages
    edge_reason=$reason

    if [ "$edge_macos" = false ]; then
        emit_edge false "$edge_build" none none '' '' "$edge_reason"
        exit 0
    fi

    verified_sha=''
    if evidence_out=$("$script_dir/ci-evidence.sh" --edge-macos-base "$tag_sha" "$head_sha" 2>/dev/null); then
        verified_sha=$(printf '%s\n' "$evidence_out" | sed -n 's/^verified_sha=//p' | head -n 1)
    fi
    if is_sha "$verified_sha" && [ "$verified_sha" != "$tag_sha" ] && \
        git merge-base --is-ancestor "$tag_sha" "$verified_sha" 2>/dev/null && \
        git merge-base --is-ancestor "$verified_sha" "$head_sha" 2>/dev/null; then
        if [ "$verified_sha" = "$head_sha" ]; then
            edge_macos=false
            edge_mode=none
            edge_lib_mode=none
            edge_pkgs=''
            edge_lib_pkgs=''
            edge_reason=macos-verified-at-head
        elif diff_to_file "$verified_sha..$head_sha" "$tmp/macos_paths"; then
            reset_state
            classify_file "$tmp/macos_paths"
            edge_macos=$rust
            edge_mode=$rust_mode
            edge_lib_mode=$rust_lib_mode
            edge_pkgs=$rust_packages
            edge_lib_pkgs=$rust_lib_packages
            edge_reason=narrowed-from-verified-macos
        fi
    fi
    emit_edge "$edge_macos" "$edge_build" "$edge_mode" "$edge_lib_mode" "$edge_pkgs" "$edge_lib_pkgs" "$edge_reason"
    exit 0
}

resolve_edge_outputs() {
    sel_outcome="${SELECT_OUTCOME:-}"
    sel_complete="${SELECT_COMPLETE:-}"
    sel_macos="${SELECT_MACOS:-}"
    sel_build="${SELECT_BUILD:-}"
    if [ "$sel_outcome" = success ] && [ "$sel_complete" = true ] && \
        { [ "$sel_macos" = true ] || [ "$sel_macos" = false ]; } && \
        { [ "$sel_build" = true ] || [ "$sel_build" = false ]; }; then
        printf '%s\n' \
            "run_macos=$sel_macos" \
            "run_build=$sel_build" \
            "rust_mode=${SELECT_RUST_MODE:-}" \
            "rust_lib_mode=${SELECT_RUST_LIB_MODE:-}" \
            "rust_packages=${SELECT_RUST_PACKAGES:-}" \
            "rust_lib_packages=${SELECT_RUST_LIB_PACKAGES:-}"
    else
        echo "::warning::edge input selection did not complete cleanly; running full macOS and build" >&2
        printf '%s\n' \
            "run_macos=true" \
            "run_build=true" \
            "rust_mode=workspace" \
            "rust_lib_mode=workspace" \
            "rust_packages=" \
            "rust_lib_packages="
    fi
}

report_ubuntu_mode() {
    if [ "${CHANGES_RESULT:-}" = success ] && [ "${CHANGES_REUSED:-}" = true ]; then
        printf 'mode: reused (%s)\n' "${CHANGES_REASON:-verified-pr-run}"
    elif [ "${CHANGES_RESULT:-}" = success ] && [ "${CHANGES_VALIDATE:-}" = false ] && [ "${CHANGES_RUST:-}" = false ]; then
        printf 'mode: skipped (%s)\n' "${CHANGES_REASON:-classified}"
    else
        printf 'mode: ran (%s)\n' "${CHANGES_REASON:-fallback}"
    fi
}

case "${1:-}" in
--classify)
    [ "$#" -eq 1 ] || { echo "usage: scripts/ci-changes.sh [--classify | --range BASE HEAD | --edge | --resolve-edge | --report-ubuntu-mode]" >&2; exit 2; }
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
--edge)
    [ "$#" -eq 1 ] || { echo "usage: scripts/ci-changes.sh --edge" >&2; exit 2; }
    run_edge_mode
    ;;
--resolve-edge)
    [ "$#" -eq 1 ] || { echo "usage: scripts/ci-changes.sh --resolve-edge" >&2; exit 2; }
    resolve_edge_outputs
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
    echo "usage: scripts/ci-changes.sh [--classify | --range BASE HEAD | --edge | --resolve-edge | --report-ubuntu-mode]" >&2
    exit 2
    ;;
esac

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
