#!/bin/sh
# Plan a release workflow run on canonical main:
# - Verify Cargo.toml and skills/instrukt/SKILL.md agree on HEAD.
# - Detect an unpublished promoted release-preparation commit on HEAD (or an
#   unpublished ancestor on main when workspace_version exceeds baseline) and
#   route to `promote` (stated shared-workflow handoff) or `finish-draft`
#   (interrupted publish recovery after tag push).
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

git ls-remote --heads origin "refs/heads/$candidate_branch" > "$tmp/branch.txt" \
    || fail "cannot read remote branch refs/heads/$candidate_branch"
pending_branch_sha=$(awk -v ref="refs/heads/$candidate_branch" '$2 == ref { print $1; exit }' "$tmp/branch.txt")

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

# Validate that a promoted release-preparation commit has a single parent equal
# to Release-Source-Commit and modifies only the three version files.
validate_promoted_commit() {
    c_sha=$1
    c_source=$2
    parents=$(git rev-list --parents -n 1 "$c_sha") || fail "cannot read parents of $c_sha"
    parent_count=$(printf '%s\n' "$parents" | awk '{ print NF - 1 }')
    [ "$parent_count" -eq 1 ] || fail "promoted release commit $c_sha must have exactly one parent"
    parent_sha=$(printf '%s\n' "$parents" | awk '{ print $2 }')
    [ "$parent_sha" = "$c_source" ] \
        || fail "promoted release commit $c_sha parent $parent_sha does not match Release-Source-Commit $c_source"

    changed_files=$(git diff --name-only "$parent_sha" "$c_sha" | LC_ALL=C sort)
    [ -n "$changed_files" ] || fail "promoted release commit $c_sha modifies no files"
    while IFS= read -r changed_path; do
        case "$changed_path" in
            Cargo.toml | Cargo.lock | skills/instrukt/SKILL.md) ;;
            *) fail "promoted release commit $c_sha modifies unexpected file: $changed_path" ;;
        esac
    done <<EOF
$changed_files
EOF
}

# Emit `promote` or `finish-draft` for a validated unpublished release commit.
route_promoted_release() {
    r_prep_sha=$1
    r_publish_sha=$2
    r_ver=$3
    r_tag=$4
    r_summary_file=$5

    existing_tag_sha=$(tag_remote_sha "$r_tag")
    if [ -z "$existing_tag_sha" ]; then
        write_note "Promoting integrated release \`$r_tag\` at \`$r_publish_sha\` (prepared by \`$r_prep_sha\`)."
        emit_plan promote release "$r_ver" "$r_summary_file" "$r_publish_sha" "$r_tag" "" "$pending_branch_sha" false
        exit 0
    fi
    if ! git merge-base --is-ancestor "$existing_tag_sha" "$head_sha" 2>/dev/null; then
        fail "remote tag $r_tag already points to $existing_tag_sha, which is not an ancestor of $head_sha"
    fi
    targets=$("$script_dir/release-targets.sh")
    draft_id=$(python3 -I "$script_dir/release-handoff.py" --check-draft-assets "$tmp/releases.json" "$r_tag" "$targets") \
        || fail "remote tag $r_tag points to $existing_tag_sha without a complete draft release; manual recovery required without moving the tag"
    write_note "Recovering interrupted publication of \`$r_tag\` at \`$existing_tag_sha\` from complete draft \`$draft_id\`."
    : > "$tmp/empty.txt"
    emit_plan finish-draft release "$r_ver" "$tmp/empty.txt" "$existing_tag_sha" "$r_tag" "$draft_id" "$pending_branch_sha" false
    exit 0
}

baseline_version=$(json_field "$tmp/state.json" baseline_version)
baseline_commit=$(json_field "$tmp/state.json" baseline_commit)

# 1. Check whether HEAD itself is an unpublished release-preparation commit.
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
        validate_promoted_commit "$head_sha" "$head_source_commit"
        [ "$head_ver" = "$workspace_version" ] \
            || fail "promoted release commit version $head_ver does not match workspace version $workspace_version"

        # Honor explicit maintainer dry-run or version override on workflow_dispatch.
        if [ "$input_operation" != "dry-run" ] && [ -z "$input_version" ]; then
            [ "$head_base_commit" = "$baseline_commit" ] \
                || fail "promoted release commit baseline $head_base_commit does not match current published baseline $baseline_commit"
            route_promoted_release "$head_sha" "$head_sha" "$head_ver" "$head_tag" "$tmp/head-summary.txt"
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

# 2. Schedule or default workflow_dispatch: if main already carries an
# unpublished higher workspace version from an earlier promoted release-preparation
# commit (e.g. a later repair commit landed before publication completed):
# - If the remote tag already points to an ancestor of HEAD with a complete
#   draft release, recover publication via `finish-draft`.
# - If the ancestor was an explicit `stated` request, preserve and promote that
#   stated version and summary on HEAD.
# - If the ancestor was an automatic `judged` decision, fall through to `judge`
#   so Claude judges `baseline..HEAD` fresh (and `route-release.sh` keeps the
#   released version >= workspace_version so a weaker re-judgment never fails
#   with a downgrade while a stronger judgment steps to a new candidate).
workspace_tag="v$workspace_version"
if [ "$input_operation" != "dry-run" ] && [ -z "$input_version" ] \
    && [ -n "$baseline_version" ] \
    && ! tag_is_published "$workspace_tag" \
    && python3 -I "$script_dir/release-handoff.py" --semver-gt "$workspace_version" "$baseline_version"; then
    existing_ws_tag_sha=$(tag_remote_sha "$workspace_tag")
    if [ -n "$existing_ws_tag_sha" ]; then
        if ! git merge-base --is-ancestor "$existing_ws_tag_sha" "$head_sha" 2>/dev/null; then
            fail "remote tag $workspace_tag already points to $existing_ws_tag_sha, which is not an ancestor of $head_sha"
        fi
        targets=$("$script_dir/release-targets.sh")
        draft_id=$(python3 -I "$script_dir/release-handoff.py" --check-draft-assets "$tmp/releases.json" "$workspace_tag" "$targets") \
            || fail "remote tag $workspace_tag points to $existing_ws_tag_sha without a complete draft release; manual recovery required without moving the tag"
        write_note "Recovering interrupted publication of \`$workspace_tag\` at \`$existing_ws_tag_sha\` from complete draft \`$draft_id\`."
        : > "$tmp/empty.txt"
        emit_plan finish-draft release "$workspace_version" "$tmp/empty.txt" "$existing_ws_tag_sha" "$workspace_tag" "$draft_id" "$pending_branch_sha" false
        exit 0
    fi
    if [ -n "$baseline_commit" ] && git merge-base --is-ancestor "$baseline_commit" "$head_sha" 2>/dev/null; then
        range_spec="${baseline_commit}..${head_sha}"
    else
        range_spec="$head_sha"
    fi
    git rev-list --first-parent "$range_spec" > "$tmp/ancestors.txt" \
        || fail 'cannot inspect first-parent ancestry for unpublished release commit'
    while IFS= read -r anc_sha; do
        [ -n "$anc_sha" ] || continue
        [ "$anc_sha" = "$head_sha" ] && continue
        git show -s --format=%B "$anc_sha" > "$tmp/anc-msg.txt" \
            || fail "cannot read commit message of $anc_sha"
        python3 -I "$script_dir/release-handoff.py" --parse-candidate-message "$tmp/anc-msg.txt" \
            > "$tmp/anc-meta.json" || fail "cannot parse metadata of $anc_sha"
        anc_valid=$(json_field "$tmp/anc-meta.json" valid)
        [ "$anc_valid" = "true" ] || continue
        anc_ver=$(json_field "$tmp/anc-meta.json" version)
        anc_tag=$(json_field "$tmp/anc-meta.json" tag)
        anc_mode=$(json_field "$tmp/anc-meta.json" decision_mode)
        anc_base_commit=$(json_field "$tmp/anc-meta.json" baseline_commit)
        anc_source_commit=$(json_field "$tmp/anc-meta.json" source_commit)
        if [ "$anc_ver" = "$workspace_version" ] && [ "$anc_base_commit" = "$baseline_commit" ]; then
            validate_promoted_commit "$anc_sha" "$anc_source_commit"
            if [ "$anc_mode" = "stated" ]; then
                json_field "$tmp/anc-meta.json" summary > "$tmp/anc-summary.txt"
                route_promoted_release "$anc_sha" "$head_sha" "$anc_ver" "$anc_tag" "$tmp/anc-summary.txt"
            fi
            break
        fi
    done < "$tmp/ancestors.txt"
fi

# 3. Schedule or workflow_dispatch: inspect any pending candidate branch.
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
