#!/bin/sh
# Prints, as GitHub step outputs, which of CI's checks the change under test
# reaches (project/instrukt/policy/testing). A pull request runs the checks its
# changed files reach; every other event (a push to main, a release calling the
# pipeline) runs every check. A pull request whose changed files cannot be
# read, or that changes a file no rule below names, runs every check too. A
# moved file counts as both the path it left and the path it reached.
#   scripts/ci-changes.sh               the change of GITHUB_EVENT_NAME, between BASE_SHA and HEAD_SHA
#   scripts/ci-changes.sh --classify    the outputs for the paths read from standard input, one per line
# The outputs, each true or false:
#   shell     shellcheck
#   rust      fmt, clippy, the doctests and the test suite sharded across
#             runners (Linux)
#   docs      document, entrypoint, use-case coverage and configuration checks (Linux)
#   deps      the dependency audit
#   graphify  the pinned Graphify contract
#   t3        the pinned T3 contract
#   python    the Python lint and type check among the commit checks
#   validate  the Linux build job builds instrukt and validates (rust, docs,
#             or a file the size and suppression ratchet reads, whose commit
#             check runs in that job):
#             with validate true and rust false it validates and no test runs;
#             with both false neither the Linux build job, the archive job
#             nor the shard job starts, while the required jobs still start
#             and report
# and precommit_skip, the commit checks (.pre-commit-config.yaml hook ids) this
# classification leaves out: the Rust ones unless rust, shellcheck unless
# shell, the Python ones unless python, the ratchet unless a file it reads
# changed; empty when every check runs. The
# workflow applies it only when this job succeeded, and adds to it, always,
# the hooks whose checks run in other steps and jobs (.github/workflows/ci.yml).
set -eu

shell=false rust=false docs=false deps=false graphify=false t3=false python=false
# Not an output: whether the ratchet's commit check runs, which also starts
# the Linux build job (validate).
ratchet=false

everything() {
    shell=true rust=true docs=true deps=true graphify=true t3=true python=true
    ratchet=true
}

# Each rule names the checks that read the paths it matches; a path takes the
# union of every rule it matches.
classify() {
    case $1 in
    # The pipeline itself, this script, the pinned tool versions (nextest,
    # cargo-deny, uv and pre-commit), and the scripts the workflow's jobs
    # delegate to, which are the pipeline's body: each selects every check.
    # A pipeline script added later selects every check only once it is
    # named here.
    .github/workflows/ci.yml | scripts/ci-changes.sh | scripts/test-tools.env | \
        scripts/ci-ubuntu-build.sh | scripts/ci-ubuntu-shard.sh | \
        scripts/ci-verify-jobs.sh | scripts/install-nats-server.sh)
        everything; return 0 ;;
    esac
    known=false
    case $1 in
    # The commit checks' definition and the scripts they run; the CLI's
    # integration tests also read scripts (dev-instrukt, with-build-lock.sh,
    # install.sh, publish-release.sh).
    .pre-commit-config.yaml | scripts/*)
        known=true shell=true rust=true docs=true ;;
    esac
    case $1 in
    # What the Python lint and type check read. This rule alone names no
    # path as known: a Python file outside scripts/ and crates/, or a Python
    # project file, still runs every check.
    .pre-commit-config.yaml | *.py | pyproject.toml | uv.lock) python=true ;;
    esac
    case $1 in
    .githooks/* | *.sh) known=true shell=true ;;
    esac
    case $1 in
    # What the size and suppression ratchet reads. This rule alone names no
    # path as known, except the baseline, which no other check reads.
    *.rs | *.py | *.sh | scripts/* | .githooks/* | .pre-commit-config.yaml) ratchet=true ;;
    ratchet-baseline.json) known=true ratchet=true ;;
    esac
    case $1 in
    Cargo.toml | Cargo.lock) known=true rust=true deps=true graphify=true t3=true ;;
    # A crate's manifest names its dependencies and its licence.
    crates/*/Cargo.toml) known=true rust=true deps=true ;;
    # The toolchain, cargo and nextest configuration, and the shared test
    # support compiled into the CLI's integration tests.
    rust-toolchain* | .cargo/* | .config/* | tests/*)
        known=true rust=true graphify=true t3=true ;;
    clippy.toml | schemas/*) known=true rust=true ;;
    deny.toml) known=true deps=true ;;
    esac
    case $1 in
    crates/*) known=true rust=true ;;
    esac
    case $1 in
    # What the Graphify contract test runs: the CLI and its harness, the
    # engine and its pin (instrukt-blueprint), module installation and the
    # generation the runner drives, the runtime facade and T3 adapter, and the
    # crates those build on.
    crates/instrukt-cli/* | crates/instrukt-blueprint/* | crates/instrukt-runner/* | crates/instrukt-runtime/* | crates/instrukt-runtime-t3/* | crates/instrukt-core/* | crates/instrukt-connector/* | crates/instrukt-outside/*)
        graphify=true ;;
    esac
    case $1 in
    # What the T3 contract test runs: the CLI and its harness, the runtime
    # facade and T3 adapter with its pin (instrukt-runtime-t3), the crates it
    # builds on (instrukt-blueprint among them), and dispatch.
    crates/instrukt-cli/* | crates/instrukt-runner/* | crates/instrukt-runtime/* | crates/instrukt-runtime-t3/* | crates/instrukt-blueprint/* | crates/instrukt-core/* | crates/instrukt-connector/* | crates/instrukt-outside/* | crates/instrukt-todos/*)
        t3=true ;;
    esac
    case $1 in
    # Release-authored sources compiled by instrukt-core, with optional assets
    # admitted by the same compiler inventory, and the authored reading
    # guidance it embeds.
    docs/domain/company-base/* | docs/_compressed/domain/company-base/* | docs/_assets/company-home/company.md | docs/_assets/publication/knowledge-reading.md)
        known=true rust=true docs=true ;;
    # Shipped documents the workspace tests read: the instrukt-todos unit
    # tests run against the workflow flavor (docs/domain/sdlc/workflow/), the
    # CLI's integration tests read every Markdown document under
    # docs/domain/sdlc/, docs/system/ and docs/domain/general/, and the
    # instrukt-company unit tests compile
    # docs/domain/company/procedure/assistance.md and
    # docs/domain/general/procedure/technical-coordinator.md in. In a case
    # pattern `*` also matches `/`, so the Markdown patterns reach every depth.
    docs/domain/sdlc/workflow/* | docs/domain/sdlc/*.md | docs/system/*.md | \
        docs/domain/general/*.md | docs/domain/company/procedure/assistance.md)
        known=true rust=true docs=true ;;
    # Documents no test reads (the index and schema files of those trees
    # among them), the rendered instruction file and skills, the
    # committed project layer and the use-case coverage baseline. Root
    # instrukt.yaml belongs here, not to rust: only the configuration and
    # instruction-file checks read it; no crate compiles or tests it.
    docs/* | skills/* | *.md | instrukt.yaml | instrukt-coverage-baseline.json)
        known=true docs=true ;;
    esac
    [ "$known" = true ] || everything
}

emit() {
    validate=false
    if [ "$rust" = true ] || [ "$docs" = true ] || [ "$ratchet" = true ]; then
        validate=true
    fi
    skip=
    [ "$rust" = true ] || skip="$skip,cargo-fmt,cargo-clippy-and-unit-tests"
    [ "$shell" = true ] || skip="$skip,shellcheck"
    [ "$python" = true ] || skip="$skip,ruff-check,mypy"
    [ "$ratchet" = true ] || skip="$skip,ratchet"
    printf '%s\n' "shell=$shell" "rust=$rust" "docs=$docs" "deps=$deps" \
        "graphify=$graphify" "t3=$t3" "python=$python" \
        "validate=$validate" "precommit_skip=${skip#,}"
}

classify_lines() {
    seen=false
    while IFS= read -r path || [ -n "$path" ]; do
        [ -n "$path" ] || continue
        seen=true
        classify "$path"
    done
    # A change without a single path is one this script cannot read.
    [ "$seen" = true ] || everything
    emit
}

# Every check, when the pull request's changed files cannot be read.
unreadable() {
    echo "::warning::$1; every check runs" >&2
    everything
    emit
    exit 0
}

if [ "${1:-}" = "--classify" ]; then
    classify_lines
    exit 0
fi
if [ "${GITHUB_EVENT_NAME:-}" != "pull_request" ]; then
    everything
    emit
    exit 0
fi
if [ -z "${BASE_SHA:-}" ] || [ -z "${HEAD_SHA:-}" ]; then
    unreadable "the pull request's base or head commit is not given"
fi
# Without rename detection a move lists both its old and its new path.
if ! paths=$(git diff --no-renames --name-only "$BASE_SHA...$HEAD_SHA"); then
    unreadable "the pull request's changed files could not be read"
fi
printf '%s\n' "$paths" | classify_lines
