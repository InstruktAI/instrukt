#!/bin/sh
# Publish a judged stable release per platform from an exact commit on canonical
# main without mutating main or replacing any published target build:
#   --publish-linux (default):
#     Verify origin/main ancestry, handoff, both Linux archives and x86-64
#     binary version identity, create draft with both Linux builds + SHA256SUMS
#     + install.sh + judged notes, create-only tag v<version> at HEAD, and
#     publish as latest.
#   --finish-draft:
#     Verify origin/main ancestry, remote tag at HEAD, and complete Linux draft
#     release, then publish as latest without moving the tag.
#   --join-macos:
#     Run from trusted triggering main scripts; verify origin/main ancestry,
#     existing remote tag at RELEASE_COMMIT, and published stable release;
#     idempotently attach aarch64-apple-darwin without ever replacing a
#     published Linux or uploaded macOS archive, updating SHA256SUMS safely via
#     SHA256SUMS.next.
set -eu

fail() { printf 'publish-release: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }

mode=publish-linux
case "${1:-}" in
    ''|--publish-linux)
        [ "$#" -le 1 ] || fail 'usage: scripts/publish-release.sh [--publish-linux | --finish-draft | --join-macos]'
        mode=publish-linux
        ;;
    --finish-draft)
        [ "$#" -eq 1 ] || fail 'usage: scripts/publish-release.sh [--publish-linux | --finish-draft | --join-macos]'
        mode=finish-draft
        ;;
    --join-macos)
        [ "$#" -eq 1 ] || fail 'usage: scripts/publish-release.sh [--publish-linux | --finish-draft | --join-macos]'
        mode=join-macos
        ;;
    *)
        fail 'usage: scripts/publish-release.sh [--publish-linux | --finish-draft | --join-macos]'
        ;;
esac

tag=${RELEASE_TAG:?RELEASE_TAG is required}
commit=${RELEASE_COMMIT:?RELEASE_COMMIT is required}
repository=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}
base_ref=${RELEASE_BASE_REF:-main}
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

case "$tag" in
    v*) version=${tag#v} ;;
    *) fail "RELEASE_TAG must start with v: $tag" ;;
esac
if ! printf '%s\n' "$version" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'; then
    fail "RELEASE_TAG must carry canonical stable SemVer: $tag"
fi
is_sha "$commit" || fail "RELEASE_COMMIT is not 40 lowercase hexadecimal characters: $commit"
expected_commit=${EXPECTED_COMMIT:-}
if [ -n "$expected_commit" ]; then
    is_sha "$expected_commit" || fail "EXPECTED_COMMIT is not 40 lowercase hexadecimal characters: $expected_commit"
    [ "$commit" = "$expected_commit" ] \
        || fail "RELEASE_COMMIT ($commit) does not match CI-verified commit ($expected_commit)"
fi

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{ print $1 }'
    else
        shasum -a 256 "$1" | awk '{ print $1 }'
    fi
}

# Every stable release tag must lie on canonical main (ancestry, not tip equality,
# so later commits advancing main do not block publication or macOS catch-up).
git fetch --no-tags --quiet origin "refs/heads/$base_ref" \
    || fail "cannot fetch origin/$base_ref to verify ancestry"
main_sha=$(git rev-parse --verify 'FETCH_HEAD^{commit}') || fail "cannot resolve origin/$base_ref"
git merge-base --is-ancestor "$commit" "$main_sha" \
    || fail "release commit $commit is not an ancestor of origin/$base_ref ($main_sha)"

if [ "$mode" != "join-macos" ]; then
    head_sha=$(git rev-parse --verify 'HEAD^{commit}') || fail 'cannot resolve HEAD commit'
    [ "$head_sha" = "$commit" ] || fail "HEAD ($head_sha) does not match RELEASE_COMMIT ($commit)"
fi

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

collect_all_releases() {
    mkdir -p "$tmp/pages"
    rm -f "$tmp/pages/"*.json "$tmp/matches"
    : > "$tmp/matches"
    page=1
    while :; do
        page_file="$tmp/pages/page-$(printf '%04d' "$page").json"
        gh api "repos/$repository/releases?per_page=100&page=$page" > "$page_file" \
            || fail 'cannot list releases'
        page_count=$(python3 -I "$script_dir/release-handoff.py" --parse-releases "$page_file" "$tag" "$tmp/matches") \
            || fail 'cannot parse releases page'
        [ "$page_count" -eq 100 ] || break
        page=$((page + 1))
    done
    python3 -I "$script_dir/release-handoff.py" --collect-releases "$tmp/pages" "$tmp/releases.json" \
        || fail 'cannot collect releases'
}

read_remote_tag() {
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
        [ "$remote_sha" = "$commit" ] \
            || fail "remote tag $tag points to $remote_sha, expected $commit"
        tag_present=true
    fi
}

if [ "$mode" = "join-macos" ]; then
    target=aarch64-apple-darwin
    asset="instrukt-$tag-$target.tar.gz"
    asset_dir=${RELEASE_ASSET_DIR:-.}
    asset_path="$asset_dir/$asset"
    all_targets=$("$script_dir/release-targets.sh" all)

    read_remote_tag
    [ "$tag_present" = true ] \
        || fail "cannot join macOS for $tag: remote tag refs/tags/$tag does not exist at $commit"

    collect_all_releases
    python3 -I "$script_dir/release-handoff.py" --inspect-release-assets "$tmp/releases.json" "$tag" "$target" \
        > "$tmp/rel-info.json" || fail "cannot inspect published release $tag"

    json_field() {
        python3 -I -c 'import json, sys; d = json.load(open(sys.argv[1], encoding="utf-8")); v = d[sys.argv[2]]; print(json.dumps(v) if isinstance(v, (bool, list, dict)) else v)' "$tmp/rel-info.json" "$1"
    }
    has_sums=$(json_field has_sums)
    has_sums_next=$(json_field has_sums_next)
    uploaded_id=$(json_field target_uploaded_id)
    starter_ids=$(python3 -I -c 'import json, sys; print(" ".join(str(x) for x in json.load(open(sys.argv[1], encoding="utf-8"))["target_starter_ids"]))' "$tmp/rel-info.json")

    if [ "$has_sums" = "true" ]; then
        manifest_name=SHA256SUMS
    elif [ "$has_sums_next" = "true" ]; then
        manifest_name=SHA256SUMS.next
    else
        fail "published release $tag has neither SHA256SUMS nor SHA256SUMS.next"
    fi

    gh release download "$tag" --repo "$repository" --pattern "$manifest_name" --output "$tmp/existing-sums" --clobber \
        || fail "cannot download $manifest_name for $tag"

    # If macOS is already listed in live SHA256SUMS (and no recovery .next remains),
    # treat as an idempotent no-op without modifying anything.
    if [ "$has_sums" = "true" ] && [ "$has_sums_next" != "true" ] \
        && awk -v file="$asset" '$2 == file { found = 1 } END { exit(found ? 0 : 1) }' "$tmp/existing-sums"; then
        printf 'stable release %s already carries verified %s; nothing to do\n' "$tag" "$target"
        exit 0
    fi

    # Remove any incomplete starter uploads before uploading.
    for starter_id in $starter_ids; do
        gh api -X DELETE "repos/$repository/releases/assets/$starter_id" >/dev/null \
            || fail "cannot delete incomplete starter asset $starter_id for $tag"
    done

    if [ "$uploaded_id" -gt 0 ]; then
        # An uploaded macOS archive already exists on the release (interrupted
        # before SHA256SUMS completed): never replace it; compute its digest
        # directly from the already-uploaded asset.
        gh release download "$tag" --repo "$repository" --pattern "$asset" --output "$tmp/uploaded-$asset" --clobber \
            || fail "cannot download existing uploaded $asset for $tag"
        macos_digest=$(sha256_file "$tmp/uploaded-$asset")
    else
        [ -f "$asset_path" ] || fail "missing macOS release asset: $asset_path"
        macos_digest=$(sha256_file "$asset_path")
        gh release upload "$tag" "$asset_path" --repo "$repository" \
            || fail "cannot upload $asset to $tag"
    fi

    python3 -I "$script_dir/release-handoff.py" --merge-checksums \
        "$tmp/existing-sums" "$tag" "$target" "$macos_digest" "$all_targets" "$tmp/SHA256SUMS" >/dev/null \
        || fail "cannot merge SHA256SUMS for $tag"

    cp "$tmp/SHA256SUMS" "$tmp/SHA256SUMS.next"
    gh release upload "$tag" "$tmp/SHA256SUMS.next" --repo "$repository" --clobber \
        || fail "cannot upload SHA256SUMS.next for $tag"
    gh release upload "$tag" "$tmp/SHA256SUMS" --repo "$repository" --clobber \
        || fail "cannot replace SHA256SUMS for $tag"
    gh release delete-asset "$tag" SHA256SUMS.next --repo "$repository" --yes \
        || fail "cannot delete SHA256SUMS.next for $tag"
    printf 'joined %s onto stable release %s\n' "$target" "$tag"
    exit 0
fi

linux_targets=$("$script_dir/release-targets.sh" linux)

if [ "$mode" = "publish-linux" ]; then
    handoff_dir=${RELEASE_HANDOFF_DIR:?RELEASE_HANDOFF_DIR is required}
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

    set --
    for target in $linux_targets; do
        asset="instrukt-$tag-$target.tar.gz"
        [ -f "$asset" ] || fail "missing release asset: $asset"
        set -- "$@" "$asset"
    done

    # Verify the Linux x86-64 binary reports the decided release version when
    # running on Linux x86-64 (skipped only when cross-tested on another host).
    if [ "$(uname -s)/$(uname -m)" = "Linux/x86_64" ]; then
        x86_name="instrukt-$tag-x86_64-unknown-linux-gnu"
        tar -xzf "$x86_name.tar.gz" -C "$tmp" || fail "cannot unpack $x86_name.tar.gz"
        [ -x "$tmp/$x86_name/instrukt" ] || fail "missing executable binary in $x86_name.tar.gz"
        reported=$("$tmp/$x86_name/instrukt" --version) || fail "cannot run $x86_name/instrukt"
        [ "$reported" = "instrukt $version" ] \
            || fail "binary reports '$reported', expected 'instrukt $version'"
    fi
fi

read_remote_tag
collect_all_releases

if grep -q '^published ' "$tmp/matches"; then
    fail "stable release $tag is already published; stable releases are immutable"
fi

if [ "$mode" = "finish-draft" ]; then
    [ "$tag_present" = true ] \
        || fail "cannot finish draft for $tag: remote tag refs/tags/$tag does not exist at $commit"
    python3 -I "$script_dir/release-handoff.py" --check-draft-assets "$tmp/releases.json" "$tag" "$linux_targets" >/dev/null \
        || fail "cannot finish draft for $tag: complete Linux draft release not found"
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
    git push --force-with-lease="refs/tags/$tag:" origin "$commit:refs/tags/$tag" \
        || fail "cannot push release tag $tag at $commit"
fi

gh release edit "$tag" --repo "$repository" --draft=false --latest --verify-tag \
    || fail "cannot publish release $tag"
