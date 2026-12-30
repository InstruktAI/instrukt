#!/bin/sh
# Prepare and push (or retire) the release version-preparation candidate branch
# for standing integrator review and promotion to canonical main.
# Usage:
#   scripts/prepare-release-candidate.sh
#   scripts/prepare-release-candidate.sh --retire
set -eu

fail() { printf 'prepare-release-candidate: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }

candidate_branch=${RELEASE_CANDIDATE_BRANCH:-release/stable}
pending_sha=${PENDING_BRANCH_SHA:-}

if [ "${1:-}" = "--retire" ]; then
    [ "$#" -eq 1 ] || fail 'usage: scripts/prepare-release-candidate.sh [--retire]'
    is_sha "$pending_sha" || fail "PENDING_BRANCH_SHA must be a 40-hex commit SHA to retire: $pending_sha"
    git push --force-with-lease="refs/heads/$candidate_branch:$pending_sha" origin ":refs/heads/$candidate_branch" \
        || fail "cannot retire stale candidate branch $candidate_branch at $pending_sha"
    exit 0
fi
[ "$#" -eq 0 ] || fail 'usage: scripts/prepare-release-candidate.sh [--retire]'

version=${RELEASE_VERSION:?RELEASE_VERSION is required}
tag=${RELEASE_TAG:?RELEASE_TAG is required}
commit=${RELEASE_COMMIT:?RELEASE_COMMIT is required}
decision_mode=${RELEASE_DECISION_MODE:?RELEASE_DECISION_MODE is required}
classification=${RELEASE_CLASSIFICATION:-}
baseline_version=${RELEASE_BASELINE_VERSION:-}
baseline_commit=${RELEASE_BASELINE_COMMIT:-}
handoff_dir=${RELEASE_HANDOFF_DIR:?RELEASE_HANDOFF_DIR is required}
attempt_dir=${RELEASE_ATTEMPT_DIR:-}
explicit_summary=${RELEASE_SUMMARY:-}

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

is_sha "$commit" || fail "RELEASE_COMMIT is not 40 lowercase hexadecimal characters: $commit"
head_sha=$(git rev-parse --verify 'HEAD^{commit}') || fail 'cannot resolve HEAD commit'
[ "$head_sha" = "$commit" ] || fail "HEAD ($head_sha) does not match RELEASE_COMMIT ($commit)"

handoff_file="$handoff_dir/release-handoff.json"
[ -s "$handoff_file" ] || fail "missing or empty release handoff: $handoff_file"
python3 -I "$script_dir/release-handoff.py" --check-handoff "$handoff_file" "$tag" "$commit" >/dev/null \
    || fail 'release handoff verification failed'

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

attempt_arg='-'
if [ -n "$attempt_dir" ] && [ -f "$attempt_dir/attempt.json" ]; then
    attempt_arg="$attempt_dir/attempt.json"
fi
summary_input_arg='-'
if [ -n "$explicit_summary" ]; then
    printf '%s' "$explicit_summary" > "$tmp/explicit-summary.txt"
    summary_input_arg="$tmp/explicit-summary.txt"
fi

python3 -I "$script_dir/release-handoff.py" --extract-summary \
    "$handoff_file" "$attempt_arg" "$summary_input_arg" "$tmp/summary.txt" \
    || fail 'cannot extract validated release summary'

python3 -I "$script_dir/release-handoff.py" --format-candidate-message \
    "$version" "$decision_mode" "$classification" \
    "$baseline_version" "$baseline_commit" "$commit" \
    "$tmp/summary.txt" "$tmp/commit-msg.txt" \
    || fail 'cannot format release-candidate commit message'

"$script_dir/release-commit.sh" "$tag" --message-file "$tmp/commit-msg.txt"

if [ -n "$pending_sha" ]; then
    is_sha "$pending_sha" || fail "PENDING_BRANCH_SHA is not a 40-hex commit SHA: $pending_sha"
    git push --force-with-lease="refs/heads/$candidate_branch:$pending_sha" origin "HEAD:refs/heads/$candidate_branch" \
        || fail "cannot update candidate branch $candidate_branch from $pending_sha"
else
    git push --force-with-lease="refs/heads/$candidate_branch:" origin "HEAD:refs/heads/$candidate_branch" \
        || fail "cannot create candidate branch $candidate_branch"
fi
