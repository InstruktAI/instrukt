#!/bin/sh
# Plan a release workflow run on canonical main:
# - Verify Cargo.toml and skills/instrukt/SKILL.md agree on HEAD.
# - Detect an unpublished promoted release-preparation commit on HEAD and route
#   to `promote` (stated shared-workflow handoff) or `finish-draft` (interrupted
#   publish recovery after tag push).
# - Ignore ordinary pushes to main (`noop`).
# - Deduplicate identical pending candidates on origin/release/stable (`noop`),
#   preserve explicit `stated` requests across refreshes, and route fresh
#   decisions to `judge`.
set -eu

fail() { printf 'plan-release: %s\n' "$*" >&2; exit 1; }

event_name=${GITHUB_EVENT_NAME:?GITHUB_EVENT_NAME is required}
repository=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}
github_output=${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}
step_summary=${GITHUB_STEP_SUMMARY:-}
input_operation=${INPUT_OPERATION:-release}
input_version=${INPUT_VERSION:-}
input_summary=${INPUT_SUMMARY:-}
candidate_branch=${RELEASE_CANDIDATE_BRANCH:-release/stable}

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

"$script_dir/check-release-version.sh"
workspace_version=$("$script_dir/workspace-version.sh")
head_sha=$(git rev-parse --verify 'HEAD^{commit}') || fail 'cannot resolve HEAD commit'

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

mkdir -p "$tmp/pages"
page=1
while :; do
    page_file="$tmp/pages/page-$(printf '%04d' "$page").json"
    gh api "repos/$repository/releases?per_page=100&page=$page" > "$page_file" \
        || fail 'cannot list GitHub releases'
    page_count=$(python3 -I "$script_dir/release-handoff.py" --parse-releases "$page_file" "__none__" "$tmp/unused") \
        || fail 'cannot parse releases page'
    [ "$page_count" -eq 100 ] || break
    page=$((page + 1))
done
python3 -I "$script_dir/release-handoff.py" --collect-releases "$tmp/pages" "$tmp/releases.json" \
    || fail 'cannot collect releases'

git ls-remote --tags origin 'refs/tags/v*' > "$tmp/tags.txt" \
    || fail 'cannot list remote tags'
python3 -I "$script_dir/release-handoff.py" --inspect-releases "$tmp/releases.json" "$tmp/tags.txt" \
    > "$tmp/state.json" || fail 'cannot inspect releases state'

pending_branch_sha=$(git ls-remote --heads origin "refs/heads/$candidate_branch" \
    | awk -v ref="refs/heads/$candidate_branch" '$2 == ref { print $1; exit }') \
    || fail "cannot read remote branch refs/heads/$candidate_branch"

emit_plan() {
    p_action=$1
    p_operation=$2
    p_version=$3
    p_summary_file=$4
    p_target_commit=$5
    p_tag=$6
    p_draft_id=$7
    p_pending_sha=$8
    p_stale=$9
    {
        printf 'action=%s\n' "$p_action"
        printf 'operation=%s\n' "$p_operation"
        printf 'version=%s\n' "$p_version"
        printf 'workspace_version=%s\n' "$workspace_version"
        printf 'target_commit=%s\n' "$p_target_commit"
        printf 'tag=%s\n' "$p_tag"
        printf 'draft_id=%s\n' "$p_draft_id"
        printf 'pending_branch_sha=%s\n' "$p_pending_sha"
        printf 'stale_candidate=%s\n' "$p_stale"
    } >> "$github_output"
    python3 -I "$script_dir/release-handoff.py" --write-github-output summary "$p_summary_file" "$github_output" \
        || fail 'cannot write summary output'
}

write_note() {
    if [ -n "$step_summary" ]; then
        printf '%s\n' "$1" >> "$step_summary"
    fi
}

json_field() {
    python3 -I -c 'import json, sys; d = json.load(open(sys.argv[1], encoding="utf-8")); v = d.get(sys.argv[2], ""); print(json.dumps(v) if isinstance(v, (bool, list, dict)) else v)' "$1" "$2"
}

tag_is_published() {
    python3 -I -c 'import json, sys; d = json.load(open(sys.argv[1], encoding="utf-8")); sys.exit(0 if sys.argv[2] in d["published_tags"] else 1)' "$tmp/state.json" "$1"
}

tag_remote_sha() {
    python3 -I -c 'import json, sys; d = json.load(open(sys.argv[1], encoding="utf-8")); print(d["tag_commits"].get(sys.argv[2], ""))' "$tmp/state.json" "$1"
}

baseline_commit=$(json_field "$tmp/state.json" baseline_commit)

# Check whether HEAD is a release-preparation commit.
git show -s --format=%B "$head_sha" > "$tmp/head-msg.txt" \
    || fail 'cannot read HEAD commit message'
python3 -I "$script_dir/release-handoff.py" --parse-candidate-message "$tmp/head-msg.txt" \
    > "$tmp/head-meta.json" || fail 'cannot parse HEAD commit metadata'

head_has_trailers=$(json_field "$tmp/head-meta.json" has_trailers)
head_valid=$(json_field "$tmp/head-meta.json" valid)

if [ "$head_has_trailers" = "true" ]; then
    if [ "$head_valid" != "true" ]; then
        head_err=$(json_field "$tmp/head-meta.json" error)
        fail "HEAD carries malformed release-preparation metadata: $head_err"
    fi
    head_ver=$(json_field "$tmp/head-meta.json" version)
    head_tag=$(json_field "$tmp/head-meta.json" tag)
    head_base_commit=$(json_field "$tmp/head-meta.json" baseline_commit)
    head_source_commit=$(json_field "$tmp/head-meta.json" source_commit)
    json_field "$tmp/head-meta.json" summary > "$tmp/head-summary.txt"

    if ! tag_is_published "$head_tag"; then
        # Validate exact single-parent version-only commit provenance before promoting.
        parents=$(git rev-list --parents -n 1 "$head_sha") || fail 'cannot read HEAD parents'
        parent_count=$(printf '%s\n' "$parents" | awk '{ print NF - 1 }')
        [ "$parent_count" -eq 1 ] || fail "promoted release commit $head_sha must have exactly one parent"
        parent_sha=$(printf '%s\n' "$parents" | awk '{ print $2 }')
        [ "$parent_sha" = "$head_source_commit" ] \
            || fail "promoted release commit $head_sha parent $parent_sha does not match Release-Source-Commit $head_source_commit"
        [ "$head_ver" = "$workspace_version" ] \
            || fail "promoted release commit version $head_ver does not match workspace version $workspace_version"

        changed_files=$(git diff --name-only "$parent_sha" "$head_sha" | LC_ALL=C sort)
        [ -n "$changed_files" ] || fail "promoted release commit $head_sha modifies no files"
        while IFS= read -r changed_path; do
            case "$changed_path" in
                Cargo.toml | Cargo.lock | skills/instrukt/SKILL.md) ;;
                *) fail "promoted release commit $head_sha modifies unexpected file: $changed_path" ;;
            esac
        done <<EOF
$changed_files
EOF

        # Honor explicit maintainer dry-run or version override on workflow_dispatch.
        if [ "$input_operation" != "dry-run" ] && [ -z "$input_version" ]; then
            [ "$head_base_commit" = "$baseline_commit" ] \
                || fail "promoted release commit baseline $head_base_commit does not match current published baseline $baseline_commit"

            existing_tag_sha=$(tag_remote_sha "$head_tag")
            if [ -z "$existing_tag_sha" ]; then
                write_note "Promoting integrated release commit \`$head_sha\` as \`$head_tag\`."
                emit_plan promote release "$head_ver" "$tmp/head-summary.txt" "$head_sha" "$head_tag" "" "$pending_branch_sha" false
                exit 0
            fi
            if [ "$existing_tag_sha" != "$head_sha" ]; then
                fail "remote tag $head_tag already points to $existing_tag_sha, expected $head_sha"
            fi
            targets=$("$script_dir/release-targets.sh")
            draft_id=$(python3 -I "$script_dir/release-handoff.py" --check-draft-assets "$tmp/releases.json" "$head_tag" "$targets") \
                || fail "remote tag $head_tag points to $head_sha without a complete draft release; manual recovery required without moving the tag"
            write_note "Recovering interrupted publication of \`$head_tag\` at \`$head_sha\` from complete draft \`$draft_id\`."
            : > "$tmp/empty.txt"
            emit_plan finish-draft release "$head_ver" "$tmp/empty.txt" "$head_sha" "$head_tag" "$draft_id" "$pending_branch_sha" false
            exit 0
        fi
    fi
fi

# Ordinary pushes to main (not an unpublished promoted release commit) do nothing.
if [ "$event_name" = "push" ]; then
    write_note "Push commit \`$head_sha\` is not an unpublished release-preparation commit; skipping."
    : > "$tmp/empty.txt"
    emit_plan noop release "" "$tmp/empty.txt" "$head_sha" "" "" "$pending_branch_sha" false
    exit 0
fi

# Schedule or workflow_dispatch: inspect any pending candidate branch.
stale_candidate=false
effective_version=$input_version
printf '%s' "$input_summary" > "$tmp/effective-summary.txt"

if [ -n "$pending_branch_sha" ]; then
    git fetch --no-tags --quiet origin "refs/heads/$candidate_branch" \
        || fail "cannot fetch origin/$candidate_branch"
    if git merge-base --is-ancestor "$pending_branch_sha" "$head_sha" 2>/dev/null; then
        stale_candidate=true
    else
        git show -s --format=%B "$pending_branch_sha" > "$tmp/pending-msg.txt" \
            || fail 'cannot read pending candidate commit message'
        python3 -I "$script_dir/release-handoff.py" --parse-candidate-message "$tmp/pending-msg.txt" \
            > "$tmp/pending-meta.json" || fail 'cannot parse pending candidate metadata'
        pending_valid=$(json_field "$tmp/pending-meta.json" valid)
        if [ "$pending_valid" = "true" ]; then
            p_ver=$(json_field "$tmp/pending-meta.json" version)
            p_tag=$(json_field "$tmp/pending-meta.json" tag)
            p_mode=$(json_field "$tmp/pending-meta.json" decision_mode)
            p_base=$(json_field "$tmp/pending-meta.json" baseline_commit)
            p_src=$(json_field "$tmp/pending-meta.json" source_commit)
            if [ "$p_src" = "$head_sha" ] && [ "$p_base" = "$baseline_commit" ] && ! tag_is_published "$p_tag"; then
                if [ "$input_operation" != "dry-run" ] && [ -z "$input_version" ]; then
                    write_note "Release candidate \`$p_tag\` at \`$pending_branch_sha\` for current \`main\` (\`$head_sha\`) is already pending integration on \`$candidate_branch\`."
                    : > "$tmp/empty.txt"
                    emit_plan noop release "" "$tmp/empty.txt" "$head_sha" "$p_tag" "" "$pending_branch_sha" false
                    exit 0
                fi
            else
                stale_candidate=true
                if [ "$input_operation" != "dry-run" ] && [ -z "$input_version" ] \
                    && [ "$p_mode" = "stated" ] && [ "$p_base" = "$baseline_commit" ] && ! tag_is_published "$p_tag"; then
                    effective_version=$p_ver
                    json_field "$tmp/pending-meta.json" summary > "$tmp/effective-summary.txt"
                    write_note "Refreshing stale explicit release request \`$p_tag\` onto current \`main\` (\`$head_sha\`)."
                fi
            fi
        else
            stale_candidate=true
        fi
    fi
fi

emit_plan judge "$input_operation" "$effective_version" "$tmp/effective-summary.txt" "$head_sha" "" "" "$pending_branch_sha" "$stale_candidate"
