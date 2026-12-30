#!/bin/sh
# Publish a judged stable release: validate the handoff, materialize the
# release commit when versions step, verify every target archive and checksum,
# create the draft release with the judged notes, push the immutable tag, and
# publish as latest.
# Usage:
#   RELEASE_TAG=v<version> RELEASE_COMMIT=<40-hex-sha>
#   RELEASE_HANDOFF_DIR=<dir> GITHUB_REPOSITORY=<owner/name> GH_TOKEN=<token>
#   scripts/publish-release.sh
set -eu

fail() { printf 'publish-release: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }

tag=${RELEASE_TAG:?RELEASE_TAG is required}
commit=${RELEASE_COMMIT:?RELEASE_COMMIT is required}
handoff_dir=${RELEASE_HANDOFF_DIR:?RELEASE_HANDOFF_DIR is required}
repository=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

is_sha "$commit" || fail "RELEASE_COMMIT is not 40 lowercase hexadecimal characters: $commit"
head_sha=$(git rev-parse --verify 'HEAD^{commit}') || fail 'cannot resolve HEAD commit'
[ "$head_sha" = "$commit" ] || fail "HEAD ($head_sha) does not match RELEASE_COMMIT ($commit)"

body_file="$handoff_dir/github-release-body.md"
notes_file="$handoff_dir/release-notes.md"
handoff_file="$handoff_dir/release-handoff.json"
[ -s "$body_file" ] || fail "missing or empty release body: $body_file"
[ -s "$notes_file" ] || fail "missing or empty release notes: $notes_file"
[ -s "$handoff_file" ] || fail "missing or empty release handoff: $handoff_file"

handoff_out=$(python3 -I "$script_dir/release-handoff.py" --check-handoff "$handoff_file" "$tag" "$commit") \
    || fail 'release handoff verification failed'
truncated=$(printf '%s\n' "$handoff_out" | sed -n 's/^truncated=//p' | head -n 1)
case "$truncated" in
    true|false) ;;
    *) fail "unexpected truncation flag from handoff: $handoff_out" ;;
esac

"$script_dir/release-commit.sh" "$tag"
target_sha=$(git rev-parse --verify 'HEAD^{commit}') || fail 'cannot resolve release commit'
"$script_dir/check-release-version.sh" "$tag"

targets=$("$script_dir/release-targets.sh")
set --
for target in $targets; do
    asset="instrukt-$tag-$target.tar.gz"
    [ -f "$asset" ] || fail "missing release asset: $asset"
    set -- "$@" "$asset"
done

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

# Check remote tag before mutating GitHub Releases. An existing tag is accepted
# only when it already points to the exact release commit (publish retry).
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
    [ "$remote_sha" = "$target_sha" ] \
        || fail "remote tag $tag points to $remote_sha, expected $target_sha"
    tag_present=true
fi

# Inspect existing releases (drafts included: tag lookup omits drafts).
page=1
: > "$tmp/matches"
while :; do
    gh api "repos/$repository/releases?per_page=100&page=$page" > "$tmp/page.json" \
        || fail 'cannot list releases'
    page_count=$(python3 -I "$script_dir/release-handoff.py" --parse-releases "$tmp/page.json" "$tag" "$tmp/matches") \
        || fail 'cannot parse releases page'
    [ "$page_count" -eq 100 ] || break
    page=$((page + 1))
done

if grep -q '^published ' "$tmp/matches"; then
    fail "stable release $tag is already published; stable releases are immutable"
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
    git push --force-with-lease="refs/tags/$tag:" origin "$target_sha:refs/tags/$tag" \
        || fail "cannot push release tag $tag at $target_sha"
fi

gh release edit "$tag" --repo "$repository" --draft=false --latest --verify-tag \
    || fail "cannot publish release $tag"
