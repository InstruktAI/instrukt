#!/bin/sh
# Print the supported release targets on one line, space-separated: all of
# them, or those whose checks and builds the edge refresh runs on one platform.
# Every one must have an archive before the stable or edge publisher publishes
# anything. install.sh and build-release.yml keep their own copies: the
# installer runs standalone and the workflow matrix cannot read a script.
# Usage: scripts/release-targets.sh [all|linux|macos]
set -eu
linux='x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu'
macos=aarch64-apple-darwin
case ${1:-all} in
    all) echo "$macos $linux" ;;
    linux) echo "$linux" ;;
    macos) echo "$macos" ;;
    *) printf 'release-targets: unknown selection: %s\n' "$1" >&2; exit 1 ;;
esac
