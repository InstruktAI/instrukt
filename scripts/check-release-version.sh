#!/bin/sh
# Refuse publishing when workspace and cockpit versions disagree, or when an
# explicit release tag disagrees with them. With --github-output, write
# `version=<workspace>` to $GITHUB_OUTPUT after confirming agreement.
set -eu
emit_output=false
tag=
case ${1:-} in
    --github-output)
        [ "$#" -eq 1 ] || { printf 'usage: check-release-version.sh [--github-output | vVERSION]\n' >&2; exit 2; }
        emit_output=true
        ;;
    '')
        ;;
    *)
        [ "$#" -eq 1 ] || { printf 'usage: check-release-version.sh [--github-output | vVERSION]\n' >&2; exit 2; }
        tag=$1
        ;;
esac
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
workspace=$("$script_dir/workspace-version.sh")
skill=$(awk '/^metadata:$/ {metadata=1; next} metadata && /^  version:/ {gsub(/"/, "", $2); print $2; exit}' skills/instrukt/SKILL.md)
if [ -z "$workspace" ] || [ "$workspace" != "$skill" ]; then
    printf 'release version mismatch: workspace=%s skill=%s\n' "$workspace" "$skill" >&2
    exit 1
fi
if [ -n "$tag" ] && [ "$tag" != "v$workspace" ]; then
    printf 'release version mismatch: tag=%s workspace=%s skill=%s\n' "$tag" "$workspace" "$skill" >&2
    exit 1
fi
if [ "$emit_output" = true ]; then
    output=${GITHUB_OUTPUT:?GITHUB_OUTPUT is required}
    printf 'version=%s\n' "$workspace" >> "$output"
fi
