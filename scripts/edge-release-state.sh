#!/bin/sh
# Read the rolling edge release from GitHub Releases: whether it exists, is a
# draft or is published, and which build its live SHA256SUMS names. Only a
# published release has a live SHA256SUMS. The edge publisher and the edge
# publication decision both read the release through this one parse.
#   default:    prints "<absent|draft|published> <sha12|->"; "-" when no live
#               SHA256SUMS names a build
#   --archives: prints "<asset> <sha12>" for each edge archive on the release
# Fails on a failed read, more than one edge release, or a live SHA256SUMS
# with a line that names no edge archive or that names more than one build.
# Usage: GITHUB_REPOSITORY=<owner/name> GH_TOKEN=<token>
#   scripts/edge-release-state.sh [--archives]
set -eu
fail() { printf 'edge-release-state: %s\n' "$*" >&2; exit 1; }
repository=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}
case ${1:-} in
    ''|--archives) mode=${1:-state} ;;
    *) fail "unknown argument: $1" ;;
esac
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
targets=$("$script_dir/release-targets.sh")
umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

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

if [ "$mode" = --archives ]; then
    gh release view edge --repo "$repository" --json assets --jq '.assets[].name' > "$tmp/assets" || fail 'cannot list edge assets'
    edge_builds 1 0 "$tmp/assets"
    exit 0
fi

# Drafts included: fetching by tag omits them.
state=$(gh api --paginate "repos/$repository/releases?per_page=100" --jq '.[] | select(.tag_name == "edge") | if .draft then "draft" else "published" end') || fail 'cannot list releases'
case $state in
    '') state=absent ;;
    draft|published) ;;
    *) fail "more than one edge release: $state" ;;
esac

build=-
if [ "$state" = published ]; then
    gh release view edge --repo "$repository" --json assets --jq '.assets[].name' > "$tmp/assets" || fail 'cannot list edge assets'
    if grep -qx SHA256SUMS "$tmp/assets"; then
        gh release download edge --repo "$repository" --pattern SHA256SUMS --output "$tmp/live" || fail 'cannot download the live SHA256SUMS'
        named=$(edge_builds 2 1 "$tmp/live") || fail 'the live SHA256SUMS has a line that names no edge archive'
        build=$(printf '%s\n' "$named" | awk '{print $2}' | sort -u)
        case $build in
            *[!0-9a-f]*|'') fail "the live SHA256SUMS does not name exactly one build: $(printf '%s' "$build" | tr '\n' ' ')" ;;
        esac
    fi
fi
printf '%s %s\n' "$state" "$build"
