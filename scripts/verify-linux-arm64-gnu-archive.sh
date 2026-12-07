#!/bin/sh
# Verify a packaged Linux ARM64 GNU/glibc release archive inside a clean,
# network-isolated Debian 12 runtime container using the job's cached image tag.
# Usage: scripts/verify-linux-arm64-gnu-archive.sh <archive> <release-label> [edge-sha]
set -eu

fail() { printf 'verify-linux-arm64-gnu-archive: %s\n' "$*" >&2; exit 1; }
is_sha() { [ "${#1}" -eq 40 ] && case $1 in *[!0-9a-f]*) false ;; esac; }

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
# shellcheck source=scripts/release-linux-arm64-baseline.env
. "$script_dir/release-linux-arm64-baseline.env"

if [ "${1:-}" = "--in-container" ]; then
    [ "$#" -eq 4 ] || fail "usage: $0 --in-container <archive> <release-label> <expected-version>"
    archive=$2
    release_label=$3
    expected_version=$4

    [ -r /etc/os-release ] || fail "/etc/os-release is unreadable"
    grep -Fxq 'ID=debian' /etc/os-release || fail "expected Debian container (ID=debian)"
    grep -Fxq 'VERSION_ID="12"' /etc/os-release || fail "expected Debian 12 container (VERSION_ID=\"12\")"

    ldd_line=$(ldd --version | head -n 1)
    case "$ldd_line" in
        *GLIBC*" $LINUX_ARM64_GLIBC_MAX"|*glibc*" $LINUX_ARM64_GLIBC_MAX") ;;
        *) fail "expected glibc $LINUX_ARM64_GLIBC_MAX runtime (got: $ldd_line)" ;;
    esac

    umask 077
    tmp=$(mktemp -d) || fail "cannot create temporary directory"
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    tar -xzf "$archive" -C "$tmp" || fail "cannot unpack $archive"
    binary="$tmp/instrukt-${release_label}-aarch64-unknown-linux-gnu/instrukt"
    [ -x "$binary" ] || fail "unpacked executable not found: $binary"

    ldd_out=$(ldd "$binary")
    if printf '%s\n' "$ldd_out" | grep -Fq 'not found'; then
        printf '%s\n' "$ldd_out" >&2
        fail "packaged binary has unresolved shared libraries"
    fi
    if ! printf '%s\n' "$ldd_out" | grep -Eq '^[[:space:]]*libc\.so\.6 => /'; then
        printf '%s\n' "$ldd_out" >&2
        fail "packaged binary did not resolve libc.so.6"
    fi

    reported=$("$binary" --version) || fail "cannot execute $binary --version"
    [ "$reported" = "instrukt $expected_version" ] \
        || fail "binary reports '$reported', expected 'instrukt $expected_version'"
    "$binary" --help >/dev/null || fail "cannot execute $binary --help"
    exit 0
fi

[ "$#" -eq 2 ] || [ "$#" -eq 3 ] \
    || fail "usage: $0 <archive> <release-label> [edge-sha]"
archive=$1
release_label=$2
edge_sha=${3:-}

[ -f "$archive" ] || fail "archive not found: $archive"

if [ -z "$edge_sha" ]; then
    case "$release_label" in
        v*) ;;
        *) fail "stable release label must start with v: $release_label" ;;
    esac
    expected_version=${release_label#v}
    case "$expected_version" in
        ''|*[!0-9A-Za-z.-]*) fail "release label $release_label has no valid version" ;;
    esac
else
    is_sha "$edge_sha" || fail "edge SHA is not 40 lowercase hexadecimal characters: $edge_sha"
    short=$(printf '%s' "$edge_sha" | cut -c1-12)
    case "$release_label" in
        v*-edge."$short") ;;
        *) fail "release label $release_label does not name edge build $short" ;;
    esac
    version=${release_label#v}
    version=${version%-edge."$short"}
    case "$version" in
        ''|*[!0-9A-Za-z.-]*) fail "release label $release_label has no valid version" ;;
    esac
    expected_version="${version}+edge.${short}"
fi

digest=${DEBIAN_12_SLIM_IMAGE#*@sha256:}
[ "$digest" != "$DEBIAN_12_SLIM_IMAGE" ] && [ -n "$digest" ] \
    || fail "DEBIAN_12_SLIM_IMAGE must pin a @sha256: digest"
local_tag="instrukt-debian-12-slim:${digest}"

archive_dir=$(CDPATH='' cd -- "$(dirname -- "$archive")" && pwd)
archive_base=$(basename -- "$archive")

exec docker run --rm --pull=never --platform linux/arm64 --network none \
    -v "$archive_dir:/release:ro" \
    -v "$script_dir:/scripts:ro" \
    "$local_tag" \
    /bin/sh /scripts/verify-linux-arm64-gnu-archive.sh --in-container \
    "/release/$archive_base" "$release_label" "$expected_version"
