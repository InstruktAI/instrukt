#!/bin/sh
# Route the post-judge release action using deterministic SemVer comparison:
# - `publish` (floor_applied=false): decided version equals workspace_version ->
#   verify, build, tag, and publish HEAD.
# - `prepare-candidate`: decided version > workspace_version -> commit version
#   bump on origin/release/stable for standing integrator promotion.
# - `publish` (floor_applied=true): in `judged` mode only, when main already
#   carries an unpublished higher workspace_version than Claude's re-judgment,
#   keep workspace_version as a monotonic floor and publish HEAD with the fresh
#   judged notes (explicit `stated` downgrades are refused).
# - `retire-candidate`: no release warranted and a stale candidate branch exists.
# - `noop`: dry-run or no release warranted with nothing to retire.
set -eu

fail() { printf 'route-release: %s\n' "$*" >&2; exit 1; }

released=${JUDGE_RELEASED:-false}
dry_run=${JUDGE_DRY_RUN:-false}
decision_mode=${JUDGE_DECISION_MODE:-}
decided_version=${JUDGE_VERSION:-}
judge_commit=${JUDGE_COMMIT:-}
expected_commit=${EXPECTED_COMMIT:-}
workspace_version=${WORKSPACE_VERSION:?WORKSPACE_VERSION is required}
stale_candidate=${PLAN_STALE_CANDIDATE:-false}
pending_sha=${PLAN_PENDING_BRANCH_SHA:-}
github_output=${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}
step_summary=${GITHUB_STEP_SUMMARY:-}

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

emit_route() {
    {
        printf 'next_action=%s\n' "$1"
        printf 'release_tag=%s\n' "$2"
        printf 'floor_applied=%s\n' "$3"
    } >> "$github_output"
}

write_note() {
    if [ -n "$step_summary" ]; then
        printf '%s\n' "$1" >> "$step_summary"
    fi
}

if [ "$dry_run" = "true" ]; then
    emit_route noop "" false
    exit 0
fi

if [ "$released" != "true" ]; then
    if [ "$stale_candidate" = "true" ] && [ -n "$pending_sha" ] \
        && { [ "$decision_mode" = "no-release" ] || [ "$decision_mode" = "no-change" ]; }; then
        emit_route retire-candidate "" false
        exit 0
    fi
    emit_route noop "" false
    exit 0
fi

[ -n "$decided_version" ] || fail 'JUDGE_VERSION is empty for a released decision'

if [ -n "$expected_commit" ]; then
    [ -n "$judge_commit" ] || fail 'JUDGE_COMMIT is empty for a released decision'
    [ "$judge_commit" = "$expected_commit" ] \
        || fail "judged commit $judge_commit does not match workflow commit $expected_commit"
fi

if [ "$decided_version" = "$workspace_version" ]; then
    emit_route publish "v$workspace_version" false
    exit 0
fi

if python3 -I "$script_dir/release-handoff.py" --semver-gt "$decided_version" "$workspace_version"; then
    emit_route prepare-candidate "" false
    exit 0
fi

if [ "$decision_mode" != "judged" ]; then
    fail "refusing to downgrade unpublished workspace version $workspace_version to $decision_mode version $decided_version"
fi

write_note "Re-judgment selected \`$decided_version\`, below unpublished \`main\` version \`$workspace_version\`; publishing \`v$workspace_version\` with the fresh judged notes."
emit_route publish "v$workspace_version" true
