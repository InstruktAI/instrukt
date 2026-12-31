#!/bin/sh
# Decide which canonical main revision proceeds through the nightly rolling
# edge refresh, or confirm one selected revision after hosted macOS checks pass
# (project/instrukt/spec/domain/distribution), and which platforms' targets
# still have to move to it.
#
#   --select (nightly prepare):
#     Observes origin/main and refs/tags/edge once. If they match and the live
#     edge release manifest already names that commit for every target, skips
#     with zero Actions reads. Otherwise selects the newest canonical
#     first-parent main commit through refs/tags/edge (inclusive) whose latest
#     ci.yml push run on main succeeded via bounded BudgetTracker reads
#     (scripts/ci-evidence.sh).
#   default (confirm, requires HEAD_SHA):
#     Re-checks origin/main ancestry, edge-tag forward order, live manifest
#     state on tag equality, and the exact commit's latest ci.yml push run via
#     scripts/ci-evidence.sh --edge-confirm.
#
# Always derives the workspace version from the selected commit's Cargo.toml
# via scripts/workspace-version.sh, appends linux, macos (whether that
# platform's targets move to the commit), head_sha, tag_sha, and release_label
# to $GITHUB_OUTPUT, and reports Git and release read counts
# to $GITHUB_STEP_SUMMARY when set.
# Usage:
#   GITHUB_OUTPUT=<file> GITHUB_REPOSITORY=<owner/name> GH_TOKEN=<token> \
#     scripts/prepare-edge-release.sh --select
#   HEAD_SHA=<commit> GITHUB_OUTPUT=<file> GITHUB_REPOSITORY=<owner/name> GH_TOKEN=<token> \
#     scripts/prepare-edge-release.sh
set -eu
fail() { printf 'prepare-edge-release: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }

mode=confirm
case ${1:-} in
    '') [ "$#" -eq 0 ] || fail 'unexpected extra arguments' ;;
    --select)
        [ "$#" -eq 1 ] || fail 'unexpected extra arguments'
        mode=select
        ;;
    --stage-scripts)
        [ "$#" -eq 2 ] && [ -n "$2" ] || fail 'usage: scripts/prepare-edge-release.sh --stage-scripts <dir>'
        dest=$2
        script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
        mkdir -p "$dest"
        cp -p \
            "$script_dir/prepare-edge-release.sh" \
            "$script_dir/edge-release-state.sh" \
            "$script_dir/release-targets.sh" \
            "$script_dir/workspace-version.sh" \
            "$script_dir/ci-evidence.sh" \
            "$script_dir/ci-evidence.py" \
            "$dest/"
        exit 0
        ;;
    *) fail "unknown argument: $1" ;;
esac

output=${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}
: "${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}"
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

# Exit 0 when $1 is an ancestor of $2, 1 when it is not; anything else fails.
is_ancestor() {
    if git merge-base --is-ancestor "$1" "$2"; then return 0; else status=$?; fi
    [ "$status" -eq 1 ] || fail "cannot compare $1 with $2 (git merge-base exit $status)"
    return 1
}

git_observations=0
release_list_pages=0
release_asset_reads=0
release_manifest_downloads=0
release_state=
# Every target moves to a commit the tag is not at yet; decide_at_tag narrows it.
linux=true
macos=true

accumulate_release_counts() {
    [ -f "$1" ] || return 0
    while IFS='=' read -r k v; do
        case $k in
            release_list_pages) release_list_pages=$((release_list_pages + v)) ;;
            release_asset_reads) release_asset_reads=$((release_asset_reads + v)) ;;
            release_manifest_downloads) release_manifest_downloads=$((release_manifest_downloads + v)) ;;
        esac
    done < "$1"
}

read_release_state() {
    counts_file="$tmp/release-counts"
    rm -f "$counts_file"
    if ! release_state=$(EDGE_RELEASE_COUNTS_OUT="$counts_file" "$script_dir/edge-release-state.sh"); then
        accumulate_release_counts "$counts_file"
        write_observation_summary "$1" 'release-state-error'
        fail 'cannot read the edge release'
    fi
    accumulate_release_counts "$counts_file"
}

# The tag is at the selected commit $1: set linux, macos, publish and reason
# from the targets that the release read into release_state has at another build.
decide_at_tag() {
    at=$(printf '%s' "$1" | cut -c1-12)
    linux=false
    macos=false
    for target in $("$script_dir/release-targets.sh" linux); do
        printf '%s\n' "$release_state" | grep -qx "$target $at" || linux=true
    done
    for target in $("$script_dir/release-targets.sh" macos); do
        printf '%s\n' "$release_state" | grep -qx "$target $at" || macos=true
    done
    case $linux$macos in
        falsefalse) publish=false; reason='already current' ;;
        falsetrue) publish=true; reason='edge tag already here; macOS still has to move' ;;
        *) publish=true; reason='edge tag already here; finish the refresh' ;;
    esac
}

# Append the decision to $GITHUB_OUTPUT.
write_decision() {
    if [ "$publish" != true ]; then
        linux=false
        macos=false
    fi
    printf 'edge %s: linux=%s macos=%s (%s)\n' "${head_sha:-none}" "$linux" "$macos" "$reason"
    {
        printf 'linux=%s\n' "$linux"
        printf 'macos=%s\n' "$macos"
        printf 'head_sha=%s\n' "$head_sha"
        printf 'tag_sha=%s\n' "$tag_sha"
        printf 'release_label=%s\n' "$label"
        printf 'release_version=%s\n' "$release_version"
    } >> "$output"
}

write_observation_summary() {
    summary=${GITHUB_STEP_SUMMARY:-}
    [ -n "$summary" ] || return 0
    phase=$1
    outcome=$2
    {
        printf '### Edge Release Observations (%s)\n' "$phase"
        printf -- '- git_observations: %s\n' "$git_observations"
        printf -- '- release_list_pages: %s\n' "$release_list_pages"
        printf -- '- release_asset_reads: %s\n' "$release_asset_reads"
        printf -- '- release_manifest_downloads: %s\n' "$release_manifest_downloads"
        printf -- '- outcome: %s\n\n' "$outcome"
    } >> "$summary"
}

version_for_commit() {
    commit=$1
    vdir="$tmp/version-$commit"
    mkdir -p "$vdir"
    git show "$commit:Cargo.toml" > "$vdir/Cargo.toml" 2>/dev/null || return 1
    ws_ver=$(cd "$vdir" && "$script_dir/workspace-version.sh")
    [ -n "$ws_ver" ] || return 1
    # Floor the edge numeric core at the highest canonical vX.Y.Z release tag
    # reachable from commit so edge never stalls behind newer stable releases.
    git tag --merged "$commit" --list 'v*' 2>/dev/null | awk -v base="$ws_ver" '
        function parse(s, a) {
            if (s !~ /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/) return 0
            split(s, a, ".")
            return 1
        }
        function gt(a, b) {
            if (a[1] + 0 != b[1] + 0) return a[1] + 0 > b[1] + 0
            if (a[2] + 0 != b[2] + 0) return a[2] + 0 > b[2] + 0
            return a[3] + 0 > b[3] + 0
        }
        BEGIN {
            best = base
            parse(best, best_parts)
        }
        {
            if (substr($0, 1, 1) != "v") next
            cand = substr($0, 2)
            if (!parse(cand, cand_parts)) next
            if (gt(cand_parts, best_parts)) {
                best = cand
                best_parts[1] = cand_parts[1]
                best_parts[2] = cand_parts[2]
                best_parts[3] = cand_parts[3]
            }
        }
        END { print best }
    '
}

# Observe origin/main (with canonical v* release tags for version flooring)
# and refs/tags/edge once each.
git fetch --quiet origin +refs/heads/main:refs/remotes/origin/main +refs/tags/v*:refs/tags/v* || fail 'cannot fetch origin main'
git_observations=$((git_observations + 1))
main_sha=$(git rev-parse --verify 'refs/remotes/origin/main^{commit}') || fail 'cannot resolve origin/main'
is_sha "$main_sha" || fail "unexpected origin/main revision: $main_sha"

listed=$(git ls-remote --tags origin refs/tags/edge) || fail 'cannot read the remote edge tag'
git_observations=$((git_observations + 1))
tag_sha=
if [ -n "$listed" ]; then
    tag_sha=$(printf '%s\n' "$listed" | awk '$2 == "refs/tags/edge" {print $1}')
    is_sha "$tag_sha" || fail "unexpected remote edge tag listing: $listed"
fi

if [ "$mode" = select ]; then
    head_sha=
    publish=false
    reason=

    if [ -n "$tag_sha" ] && ! is_ancestor "$tag_sha" "$main_sha"; then
        publish=false
        reason="edge tag $tag_sha is not an ancestor of origin/main $main_sha"
    else
        already_checked_same_tag=false
        if [ -n "$tag_sha" ] && [ "$main_sha" = "$tag_sha" ]; then
            already_checked_same_tag=true
            read_release_state edge_prepare
            decide_at_tag "$main_sha"
            if [ "$publish" = false ]; then head_sha=$main_sha; fi
        fi

        if [ -z "$head_sha" ]; then
            publish=false
            if [ -n "$tag_sha" ]; then
                ev=$("$script_dir/ci-evidence.sh" --edge-select "$main_sha" "$tag_sha") || {
                    write_observation_summary edge_prepare 'evidence-error'
                    fail 'nightly edge evidence selection failed'
                }
            else
                ev=$("$script_dir/ci-evidence.sh" --edge-select "$main_sha") || {
                    write_observation_summary edge_prepare 'evidence-error'
                    fail 'nightly edge evidence selection failed'
                }
            fi
            selected=$(printf '%s\n' "$ev" | sed -n 's/^selected_sha=//p' | head -n 1)
            ev_reason=$(printf '%s\n' "$ev" | sed -n 's/^reason=//p' | head -n 1)
            if [ -z "$selected" ]; then
                publish=false
                reason=${ev_reason:-no eligible green main commit}
            else
                is_sha "$selected" || fail "unexpected selected_sha from ci-evidence: $selected"
                head_sha=$selected
                if [ -z "$tag_sha" ]; then
                    publish=true
                    reason='no edge tag yet'
                elif [ "$selected" = "$tag_sha" ]; then
                    [ "$already_checked_same_tag" = true ] || read_release_state edge_prepare
                    decide_at_tag "$selected"
                elif is_ancestor "$tag_sha" "$selected"; then
                    publish=true
                    reason="descends from edge $tag_sha"
                else
                    publish=false
                    reason="not ahead of edge $tag_sha"
                fi
            fi
        fi
    fi

    label=
    release_version=
    if [ -n "$head_sha" ]; then
        if version=$(version_for_commit "$head_sha") && [ -n "$version" ]; then
            short=$(printf '%s' "$head_sha" | cut -c1-12)
            label=v$version-edge.$short
            release_version=$version
        elif [ "$publish" = true ]; then
            write_observation_summary edge_prepare 'missing-workspace-version'
            fail "no [workspace.package] version in Cargo.toml at $head_sha"
        fi
    fi
    write_observation_summary edge_prepare "$reason"
    write_decision
    exit 0
fi

# Confirm mode: verify exact selected HEAD_SHA after hosted macOS checks pass.
head_sha=${HEAD_SHA:?HEAD_SHA is required}
is_sha "$head_sha" || fail "HEAD_SHA is not 40 lowercase hexadecimal characters: $head_sha"
short=$(printf '%s' "$head_sha" | cut -c1-12)

ev=$("$script_dir/ci-evidence.sh" --edge-confirm "$head_sha") || {
    write_observation_summary edge_confirm 'evidence-error'
    fail 'cannot confirm ci runs for selected revision'
}
confirmed=$(printf '%s\n' "$ev" | sed -n 's/^confirmed=//p' | head -n 1)
ev_reason=$(printf '%s\n' "$ev" | sed -n 's/^reason=//p' | head -n 1)

if [ "$confirmed" != true ]; then
    publish=false
    reason="not green: ${ev_reason:-unconfirmed}"
elif ! is_ancestor "$head_sha" origin/main; then
    publish=false
    reason='not on origin/main'
elif [ -z "$tag_sha" ]; then
    publish=true
    reason='no edge tag yet'
elif [ "$head_sha" = "$tag_sha" ]; then
    read_release_state edge_confirm
    decide_at_tag "$head_sha"
elif is_ancestor "$tag_sha" "$head_sha"; then
    publish=true
    reason="descends from edge $tag_sha"
else
    publish=false
    reason="not ahead of edge $tag_sha"
fi

label=
release_version=
if version=$(version_for_commit "$head_sha") && [ -n "$version" ]; then
    label=v$version-edge.$short
    release_version=$version
elif [ "$publish" = true ]; then
    write_observation_summary edge_confirm 'missing-workspace-version'
    fail "no [workspace.package] version in Cargo.toml at $head_sha"
fi
write_observation_summary edge_confirm "$reason"
write_decision
