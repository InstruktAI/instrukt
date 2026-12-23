#!/bin/sh
# Read the rolling edge release from GitHub Releases: whether it exists, is a
# draft or is published, and which build its live SHA256SUMS names for each
# supported target. Only a published release has a live SHA256SUMS. The edge
# publisher and the edge publication decision both read the release through
# this one parse.
#   default:    prints "<absent|draft|incomplete|published>", then
#               "<target> <sha12|->" for each supported target; "-" when no
#               live SHA256SUMS names a build of it. "incomplete" is a
#               published release without a live SHA256SUMS.
#   --archives: prints "<asset> <target>" for each edge archive on the release
# Fails on a failed read, more than one edge release, or a manifest with a line
# that is not the digest of an edge archive or with two lines for one target.
# Optional EDGE_RELEASE_MANIFEST_OUT receives the last published manifest: the
# live SHA256SUMS or, when a publisher stopped while replacing it, the copy
# that publisher left as SHA256SUMS.next; empty when there is neither.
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

# Print "<archive name> <target> <sha12>" for each edge archive named in field
# $1 of file $3; with $2 = 1, a line that is not one digest and archive, or a
# second archive of one target, fails.
edge_builds() {
    awk -v field="$1" -v strict="$2" -v targets="$targets" '
        BEGIN { n = split(targets, t, " ") }
        {
            f = $field; b = ""; target = ""
            for (i = 1; i <= n; i++) {
                s = "-" t[i] ".tar.gz"
                if (length(f) > length(s) && substr(f, length(f) - length(s) + 1) == s) { b = substr(f, 1, length(f) - length(s)); target = t[i] }
            }
            sha = substr(b, length(b) - 11)
            if (b == "" || f ~ /[^0-9A-Za-z._-]/ || substr(b, 1, 10) != "instrukt-v" || length(b) <= 28 || substr(b, length(b) - 17, 6) != "-edge." || sha ~ /[^0-9a-f]/ || (strict && (NF != 2 || length($1) != 64 || $1 ~ /[^0-9a-f]/ || seen[target]++))) {
                if (strict) bad = 1
                next
            }
            print f, target, sha
        }
        END { if (bad) exit 1 }
    ' "$3"
}

if [ "$mode" = --archives ]; then
    release_asset_reads=1
    gh release view edge --repo "$repository" --json assets --jq '.assets[].name' > "$tmp/assets" || fail 'cannot list edge assets'
    write_counts
    edge_builds 1 0 "$tmp/assets" | awk '{print $1, $2}'
    exit 0
fi

# Page releases explicitly (drafts included: fetching by tag omits them) so
# every page read including empty results is counted using actual boundaries.
page=1
: > "$tmp/matches"
while :; do
    release_list_pages=$((release_list_pages + 1))
    gh api "repos/$repository/releases?per_page=100&page=$page" > "$tmp/page.json" || fail 'cannot list releases'
    page_info=$("$script_dir/ci-evidence.sh" --parse-edge-releases "$tmp/page.json" "$tmp/matches") || fail 'cannot parse releases page'
    [ "$page_info" -eq 100 ] || break
    page=$((page + 1))
done

state=$(cat "$tmp/matches")
case $state in
    '') state=absent ;;
    draft|published) ;;
    *) fail "more than one edge release: $state" ;;
esac

: > "$tmp/manifest"
: > "$tmp/live"
if [ "$state" = published ]; then
    release_asset_reads=1
    gh release view edge --repo "$repository" --json assets --jq '.assets[].name' > "$tmp/assets" || fail 'cannot list edge assets'
    manifest=
    if grep -qx SHA256SUMS "$tmp/assets"; then
        manifest=SHA256SUMS
    else
        state=incomplete
        if grep -qx 'SHA256SUMS\.next' "$tmp/assets"; then manifest=SHA256SUMS.next; fi
    fi
    if [ -n "$manifest" ]; then
        release_manifest_downloads=1
        gh release download edge --repo "$repository" --pattern "$manifest" --output "$tmp/manifest" --clobber || fail "cannot download the edge $manifest"
        edge_builds 2 1 "$tmp/manifest" > "$tmp/named" || fail "the edge $manifest has a line that is not the one digest of a target's edge archive"
        [ "$state" = incomplete ] || cp "$tmp/named" "$tmp/live"
    fi
fi
[ -z "${EDGE_RELEASE_MANIFEST_OUT:-}" ] || cp "$tmp/manifest" "$EDGE_RELEASE_MANIFEST_OUT"
write_counts
printf '%s\n' "$state"
for target in $targets; do
    awk -v target="$target" '$2 == target { sha = $3 } END { print target, (sha == "" ? "-" : sha) }' "$tmp/live"
done
