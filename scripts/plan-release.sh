#!/bin/sh
# Plan stable release actions on canonical main without mutating main:
#   --plan-linux (default):
#     - Detect an interrupted unpublished remote vX.Y.Z tag on origin/main
#       ancestry and route to `finish-draft` (draft verification + publication
#       without re-judging).
#     - Otherwise emit `judge` with workspace_version as initial-version seed.
#   --plan-macos:
#     - Enumerate published non-draft, non-prerelease vX.Y.Z releases on
#       origin/main ancestry that still lack a verified aarch64-apple-darwin
#       build (or need interrupted SHA256SUMS recovery) and emit a bounded JSON
#       matrix of `{tag, version, commit}` objects newest-first.
set -eu

fail() { printf 'plan-release: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }

mode=plan-linux
case "${1:-}" in
    ''|--plan-linux)
        [ "$#" -le 1 ] || fail 'usage: scripts/plan-release.sh [--plan-linux | --plan-macos]'
        mode=plan-linux
        ;;
    --plan-macos)
        [ "$#" -eq 1 ] || fail 'usage: scripts/plan-release.sh [--plan-linux | --plan-macos]'
        mode=plan-macos
        ;;
    *)
        fail 'usage: scripts/plan-release.sh [--plan-linux | --plan-macos]'
        ;;
esac

repository=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required}
github_output=${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}
step_summary=${GITHUB_STEP_SUMMARY:-}
input_operation=${INPUT_OPERATION:-release}
input_version=${INPUT_VERSION:-}
input_summary=${INPUT_SUMMARY:-}
base_ref=${RELEASE_BASE_REF:-main}
max_macos_per_run=${RELEASE_MAX_MACOS_PER_RUN:-5}
max_macos_age_days=${RELEASE_MACOS_MAX_AGE_DAYS:-14}
release_now=${RELEASE_NOW:-}

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

write_note() {
    if [ -n "$step_summary" ]; then
        printf '%s\n' "$1" >> "$step_summary"
    fi
}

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

if [ "$mode" = "plan-linux" ]; then
    workspace_version=$("$script_dir/workspace-version.sh")
    [ -n "$workspace_version" ] || fail 'missing [workspace.package] version in Cargo.toml'
    head_sha=$(git rev-parse --verify 'HEAD^{commit}') || fail 'cannot resolve HEAD commit'

    unfinished_count=$(python3 -I -c 'import json, sys; print(len(json.load(open(sys.argv[1], encoding="utf-8"))["unfinished_tags"]))' "$tmp/state.json")
    if [ "$input_operation" != "dry-run" ] && [ -z "$input_version" ] && [ "$unfinished_count" -gt 0 ]; then
        if [ "$unfinished_count" -gt 1 ]; then
            fail "found $unfinished_count unpublished remote v* tags; refusing ambiguous draft recovery"
        fi
        u_tag=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["unfinished_tags"][0]["tag"])' "$tmp/state.json")
        u_ver=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["unfinished_tags"][0]["version"])' "$tmp/state.json")
        u_sha=$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["unfinished_tags"][0]["commit"])' "$tmp/state.json")
        is_sha "$u_sha" || fail "unpublished tag $u_tag points to invalid commit $u_sha"
        if ! git merge-base --is-ancestor "$u_sha" "$head_sha" 2>/dev/null; then
            fail "unpublished remote tag $u_tag points to $u_sha, which is not an ancestor of $head_sha"
        fi
        write_note "Routing interrupted publication of \`$u_tag\` at \`$u_sha\` to \`finish-draft\`."
        : > "$tmp/empty.txt"
        {
            printf 'action=finish-draft\n'
            printf 'operation=release\n'
            printf 'version=%s\n' "$u_ver"
            printf 'workspace_version=%s\n' "$workspace_version"
            printf 'target_commit=%s\n' "$u_sha"
            printf 'tag=%s\n' "$u_tag"
        } >> "$github_output"
        python3 -I "$script_dir/release-handoff.py" --write-github-output summary "$tmp/empty.txt" "$github_output" \
            || fail 'cannot write summary output'
        exit 0
    fi

    printf '%s' "$input_summary" > "$tmp/summary.txt"
    {
        printf 'action=judge\n'
        printf 'operation=%s\n' "$input_operation"
        printf 'version=%s\n' "$input_version"
        printf 'workspace_version=%s\n' "$workspace_version"
        printf 'target_commit=%s\n' "$head_sha"
        printf 'tag=\n'
    } >> "$github_output"
    python3 -I "$script_dir/release-handoff.py" --write-github-output summary "$tmp/summary.txt" "$github_output" \
        || fail 'cannot write summary output'
    exit 0
fi

# --plan-macos: discover published stable releases on origin/main lacking a
# verified aarch64-apple-darwin build (or needing SHA256SUMS recovery).
git fetch --no-tags --quiet origin "refs/heads/$base_ref" \
    || fail "cannot fetch origin/$base_ref"
main_sha=$(git rev-parse --verify 'FETCH_HEAD^{commit}') || fail "cannot resolve origin/$base_ref"

python3 -I - "$tmp/state.json" "$max_macos_age_days" "$release_now" > "$tmp/candidates.tsv" <<'PY'
from datetime import datetime, timezone
import json, sys

state = json.load(open(sys.argv[1], encoding="utf-8"))
try:
    max_age_days = int(sys.argv[2])
except ValueError as exc:
    raise SystemExit(f"RELEASE_MACOS_MAX_AGE_DAYS must be an integer: {exc}") from exc
if max_age_days < 0:
    raise SystemExit("RELEASE_MACOS_MAX_AGE_DAYS must be >= 0")

now_raw = sys.argv[3].strip()
if now_raw:
    now = datetime.fromisoformat(now_raw.replace("Z", "+00:00"))
    if now.tzinfo is None:
        now = now.replace(tzinfo=timezone.utc)
else:
    now = datetime.now(timezone.utc)

for item in state["published_stable"]:
    pub_raw = item.get("published_at") or ""
    if max_age_days > 0 and isinstance(pub_raw, str) and pub_raw:
        try:
            pub_dt = datetime.fromisoformat(pub_raw.replace("Z", "+00:00"))
            if pub_dt.tzinfo is None:
                pub_dt = pub_dt.replace(tzinfo=timezone.utc)
            if (now - pub_dt).total_seconds() > max_age_days * 86400:
                continue
        except ValueError:
            pass
    print("\t".join([
        item["tag"],
        item["version"],
        item["commit"],
        "true" if item["needs_macos"] else "false",
        "true" if item["needs_sums_check"] else "false",
    ]))
PY

: > "$tmp/selected.tsv"
selected_count=0
while IFS='	' read -r c_tag c_ver c_sha c_needs c_check_sums; do
    [ -n "$c_tag" ] || continue
    [ "$selected_count" -lt "$max_macos_per_run" ] || break
    if ! is_sha "$c_sha"; then
        continue
    fi
    if ! git merge-base --is-ancestor "$c_sha" "$main_sha" 2>/dev/null; then
        continue
    fi
    include=false
    if [ "$c_needs" = "true" ]; then
        include=true
    elif [ "$c_check_sums" = "true" ]; then
        rm -f "$tmp/check-sums"
        if gh release download "$c_tag" --repo "$repository" --pattern SHA256SUMS --output "$tmp/check-sums" --clobber 2>/dev/null; then
            expected_archive="instrukt-$c_tag-aarch64-apple-darwin.tar.gz"
            if ! awk -v file="$expected_archive" '$2 == file { found = 1 } END { exit(found ? 0 : 1) }' "$tmp/check-sums"; then
                include=true
            fi
        else
            include=true
        fi
    fi
    if [ "$include" = "true" ]; then
        printf '%s\t%s\t%s\n' "$c_tag" "$c_ver" "$c_sha" >> "$tmp/selected.tsv"
        selected_count=$((selected_count + 1))
    fi
done < "$tmp/candidates.tsv"

matrix=$(python3 -I -c '
import json, sys
items = []
for line in open(sys.argv[1], encoding="utf-8"):
    line = line.rstrip("\n")
    if not line:
        continue
    tag, version, commit = line.split("\t", 2)
    items.append({"tag": tag, "version": version, "commit": commit})
print(json.dumps(items, separators=(",", ":")))
' "$tmp/selected.tsv")

if [ "$selected_count" -gt 0 ]; then
    has_pending=true
    write_note "Discovered $selected_count published stable release(s) pending macOS build."
else
    has_pending=false
    write_note "All published stable releases on \`origin/$base_ref\` already carry verified macOS builds."
fi

{
    printf 'has_pending=%s\n' "$has_pending"
    printf 'matrix=%s\n' "$matrix"
} >> "$github_output"
