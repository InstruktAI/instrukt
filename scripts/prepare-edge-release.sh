#!/bin/sh
# Decide whether a main commit refreshes the rolling edge release. It must be
# green: the latest run of each suite testing runs on it, the ci push run and
# the macos run, completed with success. The edge tag only moves forward along
# main, and a commit whose build the published edge release already names is
# skipped. Runs in a full-history checkout whose origin is the repository, and
# appends should_publish, head_sha, tag_sha (empty when the tag is absent) and
# release_label to $GITHUB_OUTPUT.
# Usage: HEAD_SHA=<commit> GITHUB_OUTPUT=<file> GITHUB_REPOSITORY=<owner/name>
#   GH_TOKEN=<token> scripts/prepare-edge-release.sh
set -eu
fail() { printf 'prepare-edge-release: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }
head_sha=${HEAD_SHA:?HEAD_SHA is required}
output=${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}
repository=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}
is_sha "$head_sha" || fail "HEAD_SHA is not 40 lowercase hexadecimal characters: $head_sha"
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
version=$("$script_dir/workspace-version.sh")
[ -n "$version" ] || fail 'no [workspace.package] version in Cargo.toml'
short=$(printf '%s' "$head_sha" | cut -c1-12)

# The latest run of each suite on this commit, as "<status> <conclusion>",
# or nothing when the suite has no run on it yet.
latest='.[] | "\(.status) \(.conclusion)"'
ci=$(gh run list --repo "$repository" --workflow ci.yml --commit "$head_sha" --branch main --event push --limit 1 --json status,conclusion --jq "$latest") || fail 'cannot read the ci runs'
macos=$(gh run list --repo "$repository" --workflow macos.yml --commit "$head_sha" --branch main --limit 1 --json status,conclusion --jq "$latest") || fail 'cannot read the macos runs'
# Prints why suite $1, whose latest run reads "$2", keeps the commit from
# being green; prints nothing when that run succeeded. A suite whose run is
# missing or unfinished triggers this decision again when it completes.
not_green() {
    case $2 in
        'completed success') ;;
        '') printf 'not green yet: %s has no run' "$1" ;;
        'completed '*) printf 'not green: %s %s' "$1" "${2#completed }" ;;
        *) printf 'not green yet: %s %s' "$1" "${2%% *}" ;;
    esac
}
blocked=$(not_green ci "$ci")
[ -n "$blocked" ] || blocked=$(not_green macos "$macos")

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

if [ -n "$blocked" ]; then
    publish=false; reason=$blocked
elif ! is_ancestor "$head_sha" origin/main; then
    publish=false; reason='not on origin/main'
elif [ -z "$tag_sha" ]; then
    publish=true; reason='no edge tag yet'
elif [ "$head_sha" = "$tag_sha" ]; then
    release=$("$script_dir/edge-release-state.sh") || fail 'cannot read the edge release'
    if [ "$release" = "published $short" ]; then
        publish=false; reason='already current'
    else
        publish=true; reason='edge tag already here; finish the refresh'
    fi
elif is_ancestor "$tag_sha" "$head_sha"; then
    publish=true; reason="descends from edge $tag_sha"
else
    publish=false; reason="not ahead of edge $tag_sha"
fi
label=v$version-edge.$short
printf 'edge %s: should_publish=%s (%s)\n' "$head_sha" "$publish" "$reason"
{
    printf 'should_publish=%s\n' "$publish"
    printf 'head_sha=%s\n' "$head_sha"
    printf 'tag_sha=%s\n' "$tag_sha"
    printf 'release_label=%s\n' "$label"
} >> "$output"
