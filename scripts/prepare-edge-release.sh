#!/bin/sh
# Decide whether a green main revision may refresh the rolling edge release:
# the edge tag only moves forward along main. Runs in a full-history checkout
# whose origin is the repository, and appends should_publish, head_sha,
# tag_sha (empty when the tag is absent) and release_label to $GITHUB_OUTPUT.
# Usage: HEAD_SHA=<commit> GITHUB_OUTPUT=<file> scripts/prepare-edge-release.sh
set -eu
fail() { printf 'prepare-edge-release: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }
head_sha=${HEAD_SHA:?HEAD_SHA is required}
output=${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}
is_sha "$head_sha" || fail "HEAD_SHA is not 40 lowercase hexadecimal characters: $head_sha"
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
version=$("$script_dir/workspace-version.sh")
[ -n "$version" ] || fail 'no [workspace.package] version in Cargo.toml'

# Exit 0 when $1 is an ancestor of $2, 1 when it is not; anything else fails.
is_ancestor() {
    if git merge-base --is-ancestor "$1" "$2"; then return 0; else status=$?; fi
    [ "$status" -eq 1 ] || fail "cannot compare $1 with $2 (git merge-base exit $status)"
    return 1
}

git fetch --quiet origin +refs/heads/main:refs/remotes/origin/main || fail 'cannot fetch origin main'
listed=$(git ls-remote --tags origin refs/tags/edge) || fail 'cannot read the remote edge tag'
tag_sha=
if [ -n "$listed" ]; then
    tag_sha=$(printf '%s\n' "$listed" | awk '$2 == "refs/tags/edge" {print $1}')
    is_sha "$tag_sha" || fail "unexpected remote edge tag listing: $listed"
fi

if ! is_ancestor "$head_sha" origin/main; then
    publish=false; reason='not on origin/main'
elif [ -z "$tag_sha" ]; then
    publish=true; reason='no edge tag yet'
elif [ "$head_sha" = "$tag_sha" ]; then
    publish=true; reason='edge tag already here; finish the refresh'
elif is_ancestor "$tag_sha" "$head_sha"; then
    publish=true; reason="descends from edge $tag_sha"
else
    publish=false; reason="not ahead of edge $tag_sha"
fi
short=$(printf '%s' "$head_sha" | cut -c1-12)
label=v$version-edge.$short
printf 'edge %s: should_publish=%s (%s)\n' "$head_sha" "$publish" "$reason"
{
    printf 'should_publish=%s\n' "$publish"
    printf 'head_sha=%s\n' "$head_sha"
    printf 'tag_sha=%s\n' "$tag_sha"
    printf 'release_label=%s\n' "$label"
} >> "$output"
