#!/bin/sh
# Publish a judged stable release from an exact commit already on canonical
# main: verify ancestry on origin/main, version agreement, handoff, target
# archives and checksums, create the draft release with judged notes, push the
# immutable tag at HEAD, and publish as latest.
# Usage:
#   RELEASE_TAG=v<version> RELEASE_COMMIT=<40-hex-sha>
#   RELEASE_HANDOFF_DIR=<dir> GITHUB_REPOSITORY=<owner/name> GH_TOKEN=<token>
#   scripts/publish-release.sh
#
#   RELEASE_TAG=v<version> RELEASE_COMMIT=<40-hex-sha>
#   GITHUB_REPOSITORY=<owner/name> GH_TOKEN=<token>
#   scripts/publish-release.sh --finish-draft
set -eu

fail() { printf 'publish-release: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }

finish_draft=false
if [ "${1:-}" = "--finish-draft" ]; then
    [ "$#" -eq 1 ] || fail 'usage: scripts/publish-release.sh [--finish-draft]'
    finish_draft=true
elif [ "$#" -ne 0 ]; then
    fail 'usage: scripts/publish-release.sh [--finish-draft]'
fi

tag=${RELEASE_TAG:?RELEASE_TAG is required}
commit=${RELEASE_COMMIT:?RELEASE_COMMIT is required}
repository=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}
base_ref=${RELEASE_BASE_REF:-main}
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

is_sha "$commit" || fail "RELEASE_COMMIT is not 40 lowercase hexadecimal characters: $commit"
head_sha=$(git rev-parse --verify 'HEAD^{commit}') || fail 'cannot resolve HEAD commit'
[ "$head_sha" = "$commit" ] || fail "HEAD ($head_sha) does not match RELEASE_COMMIT ($commit)"

# Every stable release tag must lie on canonical main (ancestry, not tip equality,
# so later commits advancing main do not block publication of a promoted commit).
git fetch --no-tags --quiet origin "refs/heads/$base_ref" \
    || fail "cannot fetch origin/$base_ref to verify ancestry"
main_sha=$(git rev-parse --verify 'FETCH_HEAD^{commit}') || fail "cannot resolve origin/$base_ref"
git merge-base --is-ancestor "$head_sha" "$main_sha" \
    || fail "release commit $head_sha is not an ancestor of origin/$base_ref ($main_sha)"

# Version files at HEAD must already agree with the release tag (no stamping).
"$script_dir/check-release-version.sh" "$tag"

floor_applied=${RELEASE_FLOOR_APPLIED:-false}
case "$floor_applied" in
    true|false) ;;
    *) fail "invalid RELEASE_FLOOR_APPLIED value: $floor_applied" ;;
esac

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

if [ "$finish_draft" != true ]; then
    handoff_dir=${RELEASE_HANDOFF_DIR:?RELEASE_HANDOFF_DIR is required}
    body_file="$handoff_dir/github-release-body.md"
    notes_file="$handoff_dir/release-notes.md"
    handoff_file="$handoff_dir/release-handoff.json"
    [ -s "$body_file" ] || fail "missing or empty release body: $body_file"
    [ -s "$notes_file" ] || fail "missing or empty release notes: $notes_file"
    [ -s "$handoff_file" ] || fail "missing or empty release handoff: $handoff_file"

    if [ "$floor_applied" = true ]; then
        handoff_out=$(python3 -I "$script_dir/release-handoff.py" --prepare-floor-handoff "$handoff_dir" "$tag" "$commit" "$tmp/floor-handoff") \
            || fail 'release floor handoff preparation failed'
        body_file="$tmp/floor-handoff/github-release-body.md"
        notes_file="$tmp/floor-handoff/release-notes.md"
    else
        handoff_out=$(python3 -I "$script_dir/release-handoff.py" --check-handoff "$handoff_file" "$tag" "$commit") \
            || fail 'release handoff verification failed'
    fi
    truncated=$(printf '%s\n' "$handoff_out" | sed -n 's/^truncated=//p' | head -n 1)
    case "$truncated" in
        true|false) ;;
        *) fail "unexpected truncation flag from handoff: $handoff_out" ;;
    esac

    targets=$("$script_dir/release-targets.sh")
    set --
    for target in $targets; do
        asset="instrukt-$tag-$target.tar.gz"
        [ -f "$asset" ] || fail "missing release asset: $asset"
        set -- "$@" "$asset"
    done
fi

# Check remote tag before mutating GitHub Releases. An existing tag is accepted
# only when it already points to the exact release commit.
listed=$(git ls-remote --tags origin "refs/tags/$tag" "refs/tags/$tag^{}") \
    || fail "cannot read remote tag refs/tags/$tag"
tag_present=false
if [ -n "$listed" ]; then
    remote_sha=$(printf '%s\n' "$listed" | awk -v ref="refs/tags/$tag" '
        $2 == ref "^{}" { peeled = $1 }
        $2 == ref { direct = $1 }
        END { print (peeled != "" ? peeled : direct) }
    ')
    is_sha "$remote_sha" || fail "unexpected remote tag listing for $tag: $listed"
    [ "$remote_sha" = "$head_sha" ] \
        || fail "remote tag $tag points to $remote_sha, expected $head_sha"
    tag_present=true
fi

# Inspect existing releases (drafts included: tag lookup omits drafts).
mkdir -p "$tmp/pages"
page=1
: > "$tmp/matches"
while :; do
    page_file="$tmp/pages/page-$(printf '%04d' "$page").json"
    gh api "repos/$repository/releases?per_page=100&page=$page" > "$page_file" \
        || fail 'cannot list releases'
    page_count=$(python3 -I "$script_dir/release-handoff.py" --parse-releases "$page_file" "$tag" "$tmp/matches") \
        || fail 'cannot parse releases page'
    [ "$page_count" -eq 100 ] || break
    page=$((page + 1))
done

if grep -q '^published ' "$tmp/matches"; then
    fail "stable release $tag is already published; stable releases are immutable"
fi

if [ "$finish_draft" = true ]; then
    [ "$tag_present" = true ] \
        || fail "cannot finish draft for $tag: remote tag refs/tags/$tag does not exist at $head_sha"
    python3 -I "$script_dir/release-handoff.py" --collect-releases "$tmp/pages" "$tmp/releases.json" \
        || fail 'cannot collect releases'
    targets=$("$script_dir/release-targets.sh")
    python3 -I "$script_dir/release-handoff.py" --check-draft-assets "$tmp/releases.json" "$tag" "$targets" >/dev/null \
        || fail "cannot finish draft for $tag: complete draft release not found"
    gh release edit "$tag" --repo "$repository" --draft=false --latest --verify-tag \
        || fail "cannot publish release $tag"
    exit 0
fi

# Remove any leftover draft(s) from an interrupted publish attempt.
while read -r kind rel_id; do
    [ "$kind" = draft ] || continue
    gh api -X DELETE "repos/$repository/releases/$rel_id" >/dev/null \
        || fail "cannot delete leftover draft release $rel_id for $tag"
done < "$tmp/matches"

if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$@" > SHA256SUMS
else
    shasum -a 256 "$@" > SHA256SUMS
fi

set -- "$@" SHA256SUMS "$script_dir/install.sh"
if [ "$truncated" = true ]; then
    set -- "$@" "$notes_file"
fi

gh release create "$tag" "$@" \
    --repo "$repository" \
    --title "$tag" \
    --notes-file "$body_file" \
    --draft \
    || fail "cannot create draft release $tag"

if [ "$tag_present" != true ]; then
    git push --force-with-lease="refs/tags/$tag:" origin "$head_sha:refs/tags/$tag" \
        || fail "cannot push release tag $tag at $head_sha"
fi

gh release edit "$tag" --repo "$repository" --draft=false --latest --verify-tag \
    || fail "cannot publish release $tag"
