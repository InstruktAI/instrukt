#!/bin/sh
# Route the post-judge release action using deterministic SemVer comparison:
# - `publish`: judged version equals workspace_version -> verify, build, tag, publish.
# - `prepare-candidate`: judged version > workspace_version -> commit version bump
#   on origin/release/stable for standing integrator promotion.
# - `promote-floor`: main already carries an unpublished higher workspace_version
#   than Claude's re-judgment -> emit the fresh validated summary paired with
#   workspace_version for a stated shared-workflow handoff on HEAD (never downgrade
#   main and never publish stale notes).
# - `retire-candidate`: no release warranted and a stale candidate branch exists.
# - `noop`: dry-run or no release warranted with nothing to retire.
set -eu

fail() { printf 'route-release: %s\n' "$*" >&2; exit 1; }

released=${JUDGE_RELEASED:-false}
dry_run=${JUDGE_DRY_RUN:-false}
decision_mode=${JUDGE_DECISION_MODE:-}
decided_version=${JUDGE_VERSION:-}
workspace_version=${WORKSPACE_VERSION:?WORKSPACE_VERSION is required}
stale_candidate=${PLAN_STALE_CANDIDATE:-false}
pending_sha=${PLAN_PENDING_BRANCH_SHA:-}
handoff_dir=${RELEASE_HANDOFF_DIR:-}
attempt_dir=${RELEASE_ATTEMPT_DIR:-}
plan_summary=${PLAN_SUMMARY:-}
github_output=${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}
step_summary=${GITHUB_STEP_SUMMARY:-}

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

emit_route() {
    r_action=$1
    r_floor_version=$2
    r_floor_summary_file=$3
    {
        printf 'next_action=%s\n' "$r_action"
        printf 'floor_version=%s\n' "$r_floor_version"
    } >> "$github_output"
    python3 -I "$script_dir/release-handoff.py" --write-github-output floor_summary "$r_floor_summary_file" "$github_output" \
        || fail 'cannot write floor_summary output'
}

write_note() {
    if [ -n "$step_summary" ]; then
        printf '%s\n' "$1" >> "$step_summary"
    fi
}

: > "$tmp/empty.txt"

if [ "$dry_run" = "true" ]; then
    emit_route noop "" "$tmp/empty.txt"
    exit 0
fi

if [ "$released" != "true" ]; then
    if [ "$stale_candidate" = "true" ] && [ -n "$pending_sha" ] \
        && { [ "$decision_mode" = "no-release" ] || [ "$decision_mode" = "no-change" ]; }; then
        emit_route retire-candidate "" "$tmp/empty.txt"
        exit 0
    fi
    emit_route noop "" "$tmp/empty.txt"
    exit 0
fi

[ -n "$decided_version" ] || fail 'JUDGE_VERSION is empty for a released decision'

if [ "$decided_version" = "$workspace_version" ]; then
    emit_route publish "" "$tmp/empty.txt"
    exit 0
fi

if python3 -I "$script_dir/release-handoff.py" --semver-gt "$decided_version" "$workspace_version"; then
    emit_route prepare-candidate "" "$tmp/empty.txt"
    exit 0
fi

# decided_version < workspace_version: main already carries an unpublished higher
# version; keep workspace_version as the floor while using the fresh validated
# release summary from this judgment.
handoff_file="$handoff_dir/release-handoff.json"
[ -s "$handoff_file" ] || fail "missing or empty release handoff: $handoff_file"
attempt_arg='-'
if [ -n "$attempt_dir" ] && [ -f "$attempt_dir/attempt.json" ]; then
    attempt_arg="$attempt_dir/attempt.json"
fi
summary_input_arg='-'
if [ -n "$plan_summary" ]; then
    printf '%s' "$plan_summary" > "$tmp/plan-summary.txt"
    summary_input_arg="$tmp/plan-summary.txt"
fi

python3 -I "$script_dir/release-handoff.py" --extract-summary \
    "$handoff_file" "$attempt_arg" "$summary_input_arg" "$tmp/fresh-summary.txt" \
    || fail 'cannot extract validated release summary for workspace version floor'

write_note "Re-judgment selected \`$decided_version\`, below unpublished \`main\` version \`$workspace_version\`; promoting \`v$workspace_version\` with the fresh summary."
emit_route promote-floor "$workspace_version" "$tmp/fresh-summary.txt"
