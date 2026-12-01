#!/bin/sh
# Keeps a cargo tool in DIR, the directory .github/actions/pinned-cargo-tool
# caches, and puts DIR on the GitHub Actions PATH. When DIR does not hold the
# program yet, the action has just installed it with taiki-e/install-action,
# which puts it in ~/.cargo/bin or, where cargo lives elsewhere (macOS), in a
# directory of its own; the program found on the PATH is copied into DIR, so
# the cached copy has one place on every runner.
#   scripts/ci-keep-cargo-tool.sh <tool> <dir>
set -eu
if [ "$#" -ne 2 ]; then
    echo "usage: scripts/ci-keep-cargo-tool.sh <tool> <dir>" >&2
    exit 2
fi
tool=$1 dir=$2
if [ ! -x "$dir/$tool" ]; then
    program=$(command -v "$tool")
    mkdir -p "$dir"
    cp "$program" "$dir/$tool"
fi
printf '%s\n' "$dir" >> "$GITHUB_PATH"
