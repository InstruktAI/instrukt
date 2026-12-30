#!/bin/sh
# Verify that an edge build SHA is a 40-character lowercase hexadecimal commit
# on canonical origin/main before checking it out (detached) for build-release.
# Usage: scripts/checkout-edge-commit.sh <40-hex-sha>
set -eu

fail() { printf 'checkout-edge-commit: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }

[ "$#" -eq 1 ] || fail 'usage: scripts/checkout-edge-commit.sh <40-hex-sha>'
edge_sha=$1
base_ref=${EDGE_BASE_REF:-main}

is_sha "$edge_sha" || fail "edge SHA is not 40 lowercase hexadecimal characters: $edge_sha"
if [ "$(git rev-parse --is-shallow-repository 2>/dev/null || printf 'false')" = "true" ]; then
    git fetch --no-tags --quiet --unshallow origin "refs/heads/$base_ref" \
        || fail "cannot unshallow origin/$base_ref"
else
    git fetch --no-tags --quiet origin "refs/heads/$base_ref" \
        || fail "cannot fetch origin/$base_ref"
fi
main_sha=$(git rev-parse --verify 'FETCH_HEAD^{commit}') || fail "cannot resolve origin/$base_ref"
git merge-base --is-ancestor "$edge_sha" "$main_sha" \
    || fail "edge commit $edge_sha is not an ancestor of origin/$base_ref ($main_sha)"
git checkout --quiet --detach "$edge_sha" \
    || fail "cannot check out verified edge commit $edge_sha"
