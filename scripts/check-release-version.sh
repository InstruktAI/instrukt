#!/bin/sh
# Refuse publishing a tag whose binary and cockpit versions disagree.
set -eu
tag=${1:?Usage: check-release-version.sh vVERSION}
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
workspace=$("$script_dir/workspace-version.sh")
skill=$(awk '/^metadata:$/ {metadata=1; next} metadata && /^  version:/ {gsub(/"/, "", $2); print $2; exit}' skills/instrukt/SKILL.md)
if [ "$tag" != "v$workspace" ] || [ "$workspace" != "$skill" ]; then
    printf 'release version mismatch: tag=%s workspace=%s skill=%s\n' "$tag" "$workspace" "$skill" >&2
    exit 1
fi
