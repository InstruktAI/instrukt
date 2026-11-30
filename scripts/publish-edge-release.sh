#!/bin/sh
# Publish or refresh the rolling edge release from the archives of one green
# main build, in the order that keeps every reader on a consistent set:
# uniquely named archives first, then the edge tag by compare-and-swap, then
# install.sh, and SHA256SUMS (the build pointer) last; the archives of the
# build it replaced stay for in-flight downloads. Runs in the checkout of
# HEAD_SHA, which holds the downloaded archives.
# Usage: HEAD_SHA=<commit> TAG_SHA=<commit prepare read, or empty>
#   RELEASE_LABEL=v<version>-edge.<sha12> GITHUB_REPOSITORY=<owner/name>
#   GH_TOKEN=<token> scripts/publish-edge-release.sh
set -eu
fail() { printf 'publish-edge-release: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }
head_sha=${HEAD_SHA:?HEAD_SHA is required}
tag_sha=${TAG_SHA-}
label=${RELEASE_LABEL:?RELEASE_LABEL is required}
repository=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
targets=$("$script_dir/release-targets.sh")
own_target=x86_64-unknown-linux-gnu

# Validate the inputs and the complete archive set.
is_sha "$head_sha" || fail "HEAD_SHA is not 40 lowercase hexadecimal characters: $head_sha"
[ -z "$tag_sha" ] || is_sha "$tag_sha" || fail "TAG_SHA is neither empty nor 40 lowercase hexadecimal characters: $tag_sha"
short=$(printf '%s' "$head_sha" | cut -c1-12)
version=${label#v}
version=${version%-edge."$short"}
case $label in v*-edge."$short") ;; *) fail "RELEASE_LABEL $label does not name build $short" ;; esac
case $version in ''|*[!0-9A-Za-z.-]*) fail "RELEASE_LABEL $label has no valid version" ;; esac
identity=$version+edge.$short
# The positional parameters hold this build's archives from here on.
set --
for target in $targets; do
    asset=instrukt-$label-$target.tar.gz
    [ -f "$asset" ] || fail "missing edge archive: $asset"
    set -- "$@" "$asset"
done
if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@" > SHA256SUMS
else shasum -a 256 "$@" > SHA256SUMS; fi

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

# The packaged binary carries the edge build identity, so a build that
# lost its edge_sha cannot be published under edge archive names.
name=instrukt-$label-$own_target
tar -xzf "$name.tar.gz" -C "$tmp" || fail "cannot unpack $name.tar.gz"
reported=$("$tmp/$name/instrukt" --version) || fail "cannot run the $own_target binary"
[ "$reported" = "instrukt $identity" ] || fail "binary reports '$reported', expected 'instrukt $identity'"

# Print "<archive name> <sha12>" for each edge archive named in field $1 of
# file $3; with $2 = 1, a line that is not one fails.
edge_builds() {
    awk -v field="$1" -v strict="$2" -v targets="$targets" '
        BEGIN { n = split(targets, t, " ") }
        {
            f = $field; b = ""
            for (i = 1; i <= n; i++) {
                s = "-" t[i] ".tar.gz"
                if (length(f) > length(s) && substr(f, length(f) - length(s) + 1) == s) b = substr(f, 1, length(f) - length(s))
            }
            sha = substr(b, length(b) - 11)
            if (b == "" || substr(b, 1, 10) != "instrukt-v" || length(b) <= 28 || substr(b, length(b) - 17, 6) != "-edge." || sha ~ /[^0-9a-f]/ || (strict && NF != 2)) {
                if (strict) bad = 1
                next
            }
            print f, sha
        }
        END { if (bad) exit 1 }
    ' "$3"
}

# Find the edge release, drafts included (fetching by tag omits drafts).
state=$(gh api --paginate "repos/$repository/releases?per_page=100" --jq '.[] | select(.tag_name == "edge") | if .draft then "draft" else "published" end') || fail 'cannot list releases'
case $state in
    ''|draft|published) ;;
    *) fail "more than one edge release: $state" ;;
esac

# Only a published release has a live SHA256SUMS; it names prev_build.
prev_build=
if [ "$state" = published ]; then
    gh release view edge --repo "$repository" --json assets --jq '.assets[].name' > "$tmp/assets" || fail 'cannot list edge assets'
    if grep -qx SHA256SUMS "$tmp/assets"; then
        gh release download edge --repo "$repository" --pattern SHA256SUMS --output "$tmp/live" || fail 'cannot download the live SHA256SUMS'
        named=$(edge_builds 2 1 "$tmp/live") || fail 'the live SHA256SUMS has a line that names no edge archive'
        prev_build=$(printf '%s\n' "$named" | awk '{print $2}' | sort -u)
        case $prev_build in
            *[!0-9a-f]*|'') fail "the live SHA256SUMS does not name exactly one build: $(printf '%s' "$prev_build" | tr '\n' ' ')" ;;
        esac
    fi
    if [ "$prev_build" = "$short" ]; then
        printf 'edge already names build %s; nothing to do\n' "$short"
        exit 0
    fi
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
if [ "$state" != published ]; then
    swap_tag
    if [ -z "$state" ]; then
        gh release create edge --repo "$repository" --verify-tag --draft --prerelease --latest=false --title "$title" --notes "$notes" || fail 'cannot create the edge draft'
    fi
    gh release upload edge "$@" "$script_dir/install.sh" SHA256SUMS --repo "$repository" --clobber || fail 'cannot upload the edge assets'
    gh release edit edge --repo "$repository" --draft=false --prerelease --latest=false --title "$title" --notes "$notes" || fail 'cannot publish the edge release'
else
    gh release upload edge "$@" --repo "$repository" --clobber || fail 'cannot upload the edge archives'
    swap_tag
    gh release upload edge "$script_dir/install.sh" --repo "$repository" --clobber || fail 'cannot replace install.sh'
    gh release upload edge SHA256SUMS --repo "$repository" --clobber || fail 'cannot replace SHA256SUMS'
    gh release edit edge --repo "$repository" --prerelease --latest=false --title "$title" --notes "$notes" || fail 'cannot update the edge release'
fi

# Prune: keep this build and the one it replaced.
gh release view edge --repo "$repository" --json assets --jq '.assets[].name' > "$tmp/assets" || fail 'cannot list edge assets'
edge_builds 1 0 "$tmp/assets" > "$tmp/builds"
if [ -n "$prev_build" ]; then printf 'pruning edge archives; keeping build %s and the build it replaced, %s\n' "$short" "$prev_build"
else printf 'pruning edge archives; keeping build %s, which replaced no published build\n' "$short"; fi
while read -r asset build; do
    case $build in "$short"|"$prev_build") continue ;; esac
    gh release delete-asset edge "$asset" --repo "$repository" --yes || fail "cannot prune $asset"
    printf 'pruned %s\n' "$asset"
done < "$tmp/builds"
printf 'edge now names build %s (%s)\n' "$short" "$identity"
