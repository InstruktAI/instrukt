#!/bin/sh
# Advance targets of the rolling edge release to the build of one green main
# commit. TARGETS selects the targets whose checks and builds passed on that
# commit. Each selected target not already at this build moves to it; every
# other target keeps its published line and archives. Publishes nothing while a
# supported target would be left without a line. Writes in the order that keeps
# every reader on a consistent set: uniquely named archives first, then the
# edge tag by compare-and-swap, then install.sh, and SHA256SUMS (the pointer to
# each target's build) last. The archive each moved target had before stays for
# in-flight downloads. Runs in the checkout of HEAD_SHA, which holds the
# downloaded archives.
# Usage: HEAD_SHA=<commit> TAG_SHA=<commit prepare read, or empty>
#   TARGETS=<all|linux|macos> RELEASE_LABEL=v<version>-edge.<sha12>
#   GITHUB_REPOSITORY=<owner/name> GH_TOKEN=<token>
#   scripts/publish-edge-release.sh
set -eu
fail() { printf 'publish-edge-release: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }
head_sha=${HEAD_SHA:?HEAD_SHA is required}
tag_sha=${TAG_SHA-}
label=${RELEASE_LABEL:?RELEASE_LABEL is required}
repository=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
targets=$("$script_dir/release-targets.sh")
selected=$("$script_dir/release-targets.sh" "${TARGETS:?TARGETS is required}") || fail 'cannot read the selected targets'
own_target=x86_64-unknown-linux-gnu

# Validate the inputs and the archive of every selected target.
is_sha "$head_sha" || fail "HEAD_SHA is not 40 lowercase hexadecimal characters: $head_sha"
[ -z "$tag_sha" ] || is_sha "$tag_sha" || fail "TAG_SHA is neither empty nor 40 lowercase hexadecimal characters: $tag_sha"
short=$(printf '%s' "$head_sha" | cut -c1-12)
version=${label#v}
version=${version%-edge."$short"}
case $label in v*-edge."$short") ;; *) fail "RELEASE_LABEL $label does not name build $short" ;; esac
case $version in ''|*[!0-9A-Za-z.-]*) fail "RELEASE_LABEL $label has no valid version" ;; esac
identity=$version+edge.$short
for target in $selected; do
    [ -f "instrukt-$label-$target.tar.gz" ] || fail "missing edge archive: instrukt-$label-$target.tar.gz"
done

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

state=$(EDGE_RELEASE_MANIFEST_OUT="$tmp/published" "$script_dir/edge-release-state.sh") || fail 'cannot read the edge release'
state=$(printf '%s\n' "$state" | head -n 1)

# Write the new manifest: the line of each target this publication moves, and
# the published line of every other. A selected target already at this build
# keeps its line too, because a rebuilt archive has another digest.
# The positional parameters hold the moved targets' archives from here on.
set --
: > "$tmp/keep"
: > "$tmp/moved"
: > SHA256SUMS
held=
missing=
for target in $targets; do
    asset=instrukt-$label-$target.tar.gz
    published=$(awk -v suffix="-$target.tar.gz" 'substr($2, length($2) - length(suffix) + 1) == suffix' "$tmp/published")
    case " $selected " in
        *" $target "*)
            if [ "${published##* }" != "$asset" ]; then
                if command -v sha256sum >/dev/null 2>&1; then sha256sum "$asset" >> SHA256SUMS
                else shasum -a 256 "$asset" >> SHA256SUMS; fi
                set -- "$@" "$asset"
                printf '%s\n' "$target" >> "$tmp/moved"
                printf '%s\n%s\n' "$asset" "${published##* }" >> "$tmp/keep"
                continue
            fi ;;
    esac
    if [ -z "$published" ]; then missing="$missing $target"; continue; fi
    printf '%s\n' "$published" >> SHA256SUMS
    [ "${published##* }" = "$asset" ] || held="$held ${published##* }"
done
if [ -n "$missing" ]; then
    printf 'edge has no verified build yet of:%s; publishing nothing\n' "$missing"
    exit 0
fi
if [ "$state" = published ] && [ "$#" -eq 0 ]; then
    printf 'edge already names build %s for every selected target; nothing to do\n' "$short"
    exit 0
fi

# The packaged binary carries the edge build identity, so a build that lost its
# edge_sha cannot be published under edge archive names. package-release.sh
# checks the same for the targets this host cannot run.
if grep -qx "$own_target" "$tmp/moved"; then
    name=instrukt-$label-$own_target
    tar -xzf "$name.tar.gz" -C "$tmp" || fail "cannot unpack $name.tar.gz"
    reported=$("$tmp/$name/instrukt" --version) || fail "cannot run the $own_target binary"
    [ "$reported" = "instrukt $identity" ] || fail "binary reports '$reported', expected 'instrukt $identity'"
fi

# Move the tag from the commit prepare read; any other move refuses.
swap_tag() {
    listed=$(git ls-remote --tags origin refs/tags/edge) || fail 'cannot read the remote edge tag'
    current=$(printf '%s\n' "$listed" | awk '$2 == "refs/tags/edge" {print $1}')
    if [ "$current" = "$head_sha" ]; then return 0; fi
    git push --force-with-lease="refs/tags/edge:$tag_sha" origin "$head_sha:refs/tags/edge" || fail "the edge tag moved since prepare read ${tag_sha:-its absence}; refusing"
}
title="edge $identity"
notes="Rolling edge build of $head_sha. Install: curl -fsSL https://github.com/$repository/releases/download/edge/install.sh | sh -s -- --channel edge"
[ -z "$held" ] || notes="$notes
Still at an earlier verified build:$held"
case $state in
    absent|draft)
        swap_tag
        if [ "$state" = absent ]; then
            gh release create edge --repo "$repository" --verify-tag --draft --prerelease --latest=false --title "$title" --notes "$notes" || fail 'cannot create the edge draft'
        fi
        gh release upload edge "$@" "$script_dir/install.sh" SHA256SUMS --repo "$repository" --clobber || fail 'cannot upload the edge assets'
        gh release edit edge --repo "$repository" --draft=false --prerelease --latest=false --title "$title" --notes "$notes" || fail 'cannot publish the edge release' ;;
    *)
        if [ "$#" -gt 0 ]; then
            gh release upload edge "$@" --repo "$repository" --clobber || fail 'cannot upload the edge archives'
        fi
        swap_tag
        gh release upload edge "$script_dir/install.sh" --repo "$repository" --clobber || fail 'cannot replace install.sh'
        # Replacing an asset deletes it first. The copy keeps the lines of the
        # targets this build does not supply if the upload then fails.
        cp SHA256SUMS SHA256SUMS.next
        gh release upload edge SHA256SUMS.next --repo "$repository" --clobber || fail 'cannot upload the SHA256SUMS copy'
        gh release upload edge SHA256SUMS --repo "$repository" --clobber || fail 'cannot replace SHA256SUMS'
        gh release delete-asset edge SHA256SUMS.next --repo "$repository" --yes || fail 'cannot remove the SHA256SUMS copy'
        gh release edit edge --repo "$repository" --prerelease --latest=false --title "$title" --notes "$notes" || fail 'cannot update the edge release' ;;
esac

# Prune the moved targets only: keep each one's new archive and the one it
# replaced. A target that did not move keeps every archive it has.
"$script_dir/edge-release-state.sh" --archives > "$tmp/archives" || fail 'cannot list the edge archives'
while read -r asset target; do
    grep -qx "$target" "$tmp/moved" || continue
    if grep -qxF "$asset" "$tmp/keep"; then continue; fi
    gh release delete-asset edge "$asset" --repo "$repository" --yes || fail "cannot prune $asset"
    printf 'pruned %s\n' "$asset"
done < "$tmp/archives"
printf 'edge now names:\n'
cat SHA256SUMS
