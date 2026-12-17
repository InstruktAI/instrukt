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
# Optional EDGE_RELEASE_COUNTS_OUT receives release_list_pages,
# release_asset_reads, and release_manifest_downloads without altering stdout.
# Usage: GITHUB_REPOSITORY=<owner/name> GH_TOKEN=<token>
#   scripts/edge-release-state.sh [--archives]
set -eu
release_list_pages=0
release_asset_reads=0
release_manifest_downloads=0

write_counts() {
    counts_out=${EDGE_RELEASE_COUNTS_OUT:-}
    [ -n "$counts_out" ] || return 0
    {
        printf 'release_list_pages=%s\n' "$release_list_pages"
        printf 'release_asset_reads=%s\n' "$release_asset_reads"
        printf 'release_manifest_downloads=%s\n' "$release_manifest_downloads"
    } > "$counts_out"
}

fail() {
    write_counts
    printf 'edge-release-state: %s\n' "$*" >&2
    exit 1
}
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
    release_asset_reads=1
    gh release view edge --repo "$repository" --json assets --jq '.assets[].name' > "$tmp/assets" || fail 'cannot list edge assets'
    write_counts
    edge_builds 1 0 "$tmp/assets"
    exit 0
fi

# Page releases explicitly (drafts included: fetching by tag omits them) so
# every page read including empty results is counted using actual boundaries.
page=1
: > "$tmp/matches"
while :; do
    release_list_pages=$((release_list_pages + 1))
    gh api "repos/$repository/releases?per_page=100&page=$page" > "$tmp/page.json" || fail 'cannot list releases'
    page_info=$(python3 - "$tmp/page.json" "$tmp/matches" <<'PY'
import json, sys

with open(sys.argv[1], "r", encoding="utf-8") as fh:
    data = json.load(fh)
if not isinstance(data, list):
    sys.exit(2)
with open(sys.argv[2], "a", encoding="utf-8") as out:
    for item in data:
        if isinstance(item, dict) and item.get("tag_name") == "edge":
            out.write("draft\n" if item.get("draft") else "published\n")
print(len(data))
PY
    ) || fail 'cannot parse releases page'
    [ "$page_info" -eq 100 ] || break
    page=$((page + 1))
done

state=$(cat "$tmp/matches")
case $state in
    '') state=absent ;;
    draft|published) ;;
    *) fail "more than one edge release: $state" ;;
esac

build=-
if [ "$state" = published ]; then
    release_asset_reads=1
    gh release view edge --repo "$repository" --json assets --jq '.assets[].name' > "$tmp/assets" || fail 'cannot list edge assets'
    if grep -qx SHA256SUMS "$tmp/assets"; then
        release_manifest_downloads=1
        gh release download edge --repo "$repository" --pattern SHA256SUMS --output "$tmp/live" || fail 'cannot download the live SHA256SUMS'
        named=$(edge_builds 2 1 "$tmp/live") || fail 'the live SHA256SUMS has a line that names no edge archive'
        build=$(printf '%s\n' "$named" | awk '{print $2}' | sort -u)
        case $build in
            *[!0-9a-f]*|'') fail "the live SHA256SUMS does not name exactly one build: $(printf '%s' "$build" | tr '\n' ' ')" ;;
        esac
    fi
fi
write_counts
printf '%s %s\n' "$state" "$build"
