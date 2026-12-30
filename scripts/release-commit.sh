#!/bin/sh
# Materialize a deterministic release commit on HEAD when the decided release
# tag steps past the checked-out workspace version. Leaves HEAD untouched when
# Cargo.toml and skills/instrukt/SKILL.md already match the tag.
# Usage: scripts/release-commit.sh vX.Y.Z
set -eu

fail() { printf 'release-commit: %s\n' "$*" >&2; exit 1; }

[ "$#" -eq 1 ] || fail 'usage: scripts/release-commit.sh vX.Y.Z'
tag=$1
case "$tag" in
    v*) version=${tag#v} ;;
    *) fail "release tag must start with v: $tag" ;;
esac
if ! printf '%s\n' "$version" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'; then
    fail "release tag must carry a stable SemVer version: $tag"
fi

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

# Precondition: Cargo.toml and the cockpit skill agree on the judged commit.
"$script_dir/check-release-version.sh"
current=$("$script_dir/workspace-version.sh")

if [ "$current" = "$version" ]; then
    exit 0
fi

git diff --quiet || fail 'tracked working tree has uncommitted changes'
git diff --cached --quiet || fail 'index has staged changes'

for required in Cargo.toml Cargo.lock skills/instrukt/SKILL.md; do
    [ -f "$required" ] || fail "required release file missing: $required"
done

umask 077
tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

# Collect every workspace member package name from crates/*/Cargo.toml.
awk '
    FNR == 1 { pkg = 0 }
    /^\[package\]$/ { pkg = 1; next }
    /^\[/ { pkg = 0 }
    pkg && /^name = / {
        val = $3
        gsub(/"/, "", val)
        print val
        pkg = 0
    }
' crates/*/Cargo.toml | sort -u > "$tmp/members"
member_count=$(wc -l < "$tmp/members" | tr -d ' ')
[ "$member_count" -gt 0 ] || fail 'no workspace members discovered under crates/*/Cargo.toml'

# 1. Stamp Cargo.toml ([workspace.package] version and workspace-internal path deps).
awk -v old="$current" -v new="$version" '
    BEGIN {
        section = ""
        pkg_hits = 0
        old_kv = "version = \"" old "\""
        new_kv = "version = \"" new "\""
    }
    /^\[/ { section = $0 }
    section == "[workspace.package]" && $0 == old_kv {
        print new_kv
        pkg_hits++
        next
    }
    section == "[workspace.dependencies]" && index($0, "path = \"crates/") > 0 && index($0, old_kv) > 0 {
        pos = index($0, old_kv)
        print substr($0, 1, pos - 1) new_kv substr($0, pos + length(old_kv))
        next
    }
    { print }
    END {
        if (pkg_hits != 1) {
            printf "release-commit: expected 1 [workspace.package] version = \"%s\" in Cargo.toml, found %d\n", old, pkg_hits > "/dev/stderr"
            exit 1
        }
    }
' Cargo.toml > "$tmp/Cargo.toml"

# 2. Stamp Cargo.lock workspace member package stanzas (no source = line).
awk -v old="$current" -v new="$version" -v members_file="$tmp/members" -v expected="$member_count" '
    BEGIN {
        while ((getline m < members_file) > 0) {
            if (m != "") members[m] = 1
        }
        close(members_file)
        in_pkg = 0
        buf = ""
        hits = 0
    }
    function flush_pkg(    lines, n, i, pkg_name, has_source, ver_idx, out) {
        if (!in_pkg) return
        n = split(buf, lines, "\n")
        pkg_name = ""
        has_source = 0
        ver_idx = 0
        for (i = 1; i <= n; i++) {
            if (lines[i] ~ /^name = "/) {
                pkg_name = lines[i]
                sub(/^name = "/, "", pkg_name)
                sub(/"$/, "", pkg_name)
            } else if (lines[i] ~ /^source = /) {
                has_source = 1
            } else if (ver_idx == 0 && lines[i] == "version = \"" old "\"") {
                ver_idx = i
            }
        }
        if (!has_source && (pkg_name in members)) {
            if (ver_idx == 0) {
                printf "release-commit: workspace package %s in Cargo.lock does not have version \"%s\"\n", pkg_name, old > "/dev/stderr"
                exit 1
            }
            lines[ver_idx] = "version = \"" new "\""
            hits++
        }
        out = lines[1]
        for (i = 2; i <= n; i++) out = out "\n" lines[i]
        printf "%s\n", out
        buf = ""
        in_pkg = 0
    }
    /^\[\[package\]\]$/ {
        flush_pkg()
        in_pkg = 1
        buf = $0
        next
    }
    in_pkg {
        buf = buf "\n" $0
        next
    }
    { print }
    END {
        flush_pkg()
        if (hits != expected + 0) {
            printf "release-commit: expected %d workspace package stanzas in Cargo.lock, stamped %d\n", expected + 0, hits > "/dev/stderr"
            exit 1
        }
    }
' Cargo.lock > "$tmp/Cargo.lock"

# 3. Stamp skills/instrukt/SKILL.md metadata.version inside frontmatter.
awk -v new="$version" '
    BEGIN { in_fm = 0; fm_done = 0; in_meta = 0; hits = 0 }
    NR == 1 && $0 == "---" { in_fm = 1; print; next }
    in_fm && $0 == "---" { in_fm = 0; fm_done = 1; in_meta = 0; print; next }
    in_fm && /^metadata:$/ { in_meta = 1; print; next }
    in_fm && in_meta && /^[^[:space:]]/ { in_meta = 0 }
    in_fm && in_meta && /^  version:/ {
        print "  version: \"" new "\""
        hits++
        next
    }
    { print }
    END {
        if (hits != 1) {
            printf "release-commit: expected 1 metadata.version entry in skills/instrukt/SKILL.md, found %d\n", hits > "/dev/stderr"
            exit 1
        }
    }
' skills/instrukt/SKILL.md > "$tmp/SKILL.md"

cp "$tmp/Cargo.toml" Cargo.toml
cp "$tmp/Cargo.lock" Cargo.lock
cp "$tmp/SKILL.md" skills/instrukt/SKILL.md

"$script_dir/check-release-version.sh" "$tag"

git add Cargo.toml Cargo.lock skills/instrukt/SKILL.md
staged=$(git diff --cached --name-only | LC_ALL=C sort)
expected_staged=$(printf 'Cargo.lock\nCargo.toml\nskills/instrukt/SKILL.md')
[ "$staged" = "$expected_staged" ] || fail "unexpected staged files for release commit: $staged"

commit_date=$(git show -s --format='%ct %cz' HEAD) || fail 'cannot read HEAD committer timestamp'
GIT_AUTHOR_NAME='github-actions[bot]' \
GIT_AUTHOR_EMAIL='41898282+github-actions[bot]@users.noreply.github.com' \
GIT_AUTHOR_DATE="$commit_date" \
GIT_COMMITTER_NAME='github-actions[bot]' \
GIT_COMMITTER_EMAIL='41898282+github-actions[bot]@users.noreply.github.com' \
GIT_COMMITTER_DATE="$commit_date" \
git -c commit.gpgsign=false commit --quiet --no-verify -m "release: $tag"
