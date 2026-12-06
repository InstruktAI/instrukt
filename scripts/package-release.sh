#!/bin/sh
# Package a built release binary for one target into
# instrukt-<tag>-<target>.tar.gz in the current directory.
# Usage: scripts/package-release.sh <tag> <archive-target> [<build-target>]
set -eu
tag="$1"
target="$2"
build_target=${3:-$target}
binary="target/${build_target}/release/instrukt"
case "$build_target" in
    *-linux-musl)
        elf=$(readelf --program-headers --dynamic --wide "$binary")
        if printf '%s\n' "$elf" | grep -Eq '^[[:space:]]*INTERP[[:space:]]|\(NEEDED\)'; then
            echo "Linux release binary requires a dynamic loader or shared library" >&2
            exit 1
        fi
        "$binary" --version
        ;;
esac
name="instrukt-${tag}-${target}"
mkdir "$name"
cp "$binary" README.md "$name/"
tar -czf "$name.tar.gz" "$name"
rm -r "$name"
