#!/bin/sh
# Build the Linux ARM64 GNU/glibc release binary inside the pinned Debian 12
# baseline container so its linked glibc/libgcc symbols stay on Debian 12's floor.
# Usage: scripts/build-linux-arm64-gnu.sh [--in-container]
set -eu

fail() { printf 'build-linux-arm64-gnu: %s\n' "$*" >&2; exit 1; }

if [ "${1:-}" = "--in-container" ]; then
    [ "$#" -eq 1 ] || fail "usage: $0 [--in-container]"
    [ -r /etc/os-release ] || fail "/etc/os-release is unreadable"
    grep -Fxq 'ID=debian' /etc/os-release || fail "expected Debian container (ID=debian)"
    grep -Fxq 'VERSION_ID="12"' /etc/os-release || fail "expected Debian 12 container (VERSION_ID=\"12\")"
    : "${CARGO_BIN_DIR:?CARGO_BIN_DIR is required}"
    : "${HOST_UID:?HOST_UID is required}"
    : "${HOST_GID:?HOST_GID is required}"
    DEBIAN_FRONTEND=noninteractive apt-get update -qq
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends build-essential
    export HOME=/tmp
    export PATH="$CARGO_BIN_DIR:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    export RUSTC="$CARGO_BIN_DIR/rustc"
    cd /work
    exec setpriv --reuid="$HOST_UID" --regid="$HOST_GID" --clear-groups \
        "$CARGO_BIN_DIR/cargo" build --release --locked --offline \
        --bin instrukt --target aarch64-unknown-linux-gnu
fi

[ "$#" -eq 0 ] || fail "usage: $0 [--in-container]"

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
# shellcheck source=scripts/release-linux-arm64-baseline.env
. "$script_dir/release-linux-arm64-baseline.env"

digest=${DEBIAN_12_SLIM_IMAGE#*@sha256:}
[ "$digest" != "$DEBIAN_12_SLIM_IMAGE" ] && [ -n "$digest" ] \
    || fail "DEBIAN_12_SLIM_IMAGE must pin a @sha256: digest"
local_tag="instrukt-debian-12-slim:${digest}"

rustup_home=$(rustup show home)
cargo_bin_dir=$(dirname "$(rustup which cargo)")
cargo_home_raw=${CARGO_HOME:-$HOME/.cargo}
mkdir -p "$cargo_home_raw"
cargo_home=$(CDPATH='' cd -- "$cargo_home_raw" && pwd)
target_dir_raw=${CARGO_TARGET_DIR:-$PWD/target}
mkdir -p "$target_dir_raw"
target_dir=$(CDPATH='' cd -- "$target_dir_raw" && pwd)
host_uid=$(id -u)
host_gid=$(id -g)

if ! docker image inspect "$local_tag" >/dev/null 2>&1; then
    if [ -n "${DEBIAN_IMAGE_CACHE_FILE:-}" ] && [ -s "$DEBIAN_IMAGE_CACHE_FILE" ]; then
        docker load --input "$DEBIAN_IMAGE_CACHE_FILE"
    else
        docker pull --platform linux/arm64 "$DEBIAN_12_SLIM_IMAGE"
        docker tag "$DEBIAN_12_SLIM_IMAGE" "$local_tag"
        if [ -n "${DEBIAN_IMAGE_CACHE_FILE:-}" ]; then
            cache_dir=$(dirname -- "$DEBIAN_IMAGE_CACHE_FILE")
            mkdir -p "$cache_dir"
            tmp=$(mktemp "${cache_dir}/.debian-12-slim.XXXXXX")
            trap 'rm -f "$tmp"' EXIT
            trap 'exit 1' HUP INT TERM
            docker save "$local_tag" --output "$tmp"
            mv "$tmp" "$DEBIAN_IMAGE_CACHE_FILE"
            trap - EXIT HUP INT TERM
        fi
    fi
fi

cargo fetch --locked --target aarch64-unknown-linux-gnu

set -- \
    -v "$PWD:/work:ro" \
    -v "$target_dir:/target" \
    -v "$rustup_home:$rustup_home:ro" \
    -v "$cargo_home:$cargo_home" \
    -e "CARGO_BIN_DIR=$cargo_bin_dir" \
    -e "CARGO_HOME=$cargo_home" \
    -e "CARGO_TARGET_DIR=/target" \
    -e "HOST_UID=$host_uid" \
    -e "HOST_GID=$host_gid" \
    -e "INSTRUKT_EDGE_SHA=${INSTRUKT_EDGE_SHA:-}" \
    -e "INSTRUKT_SOURCE_SHA=${INSTRUKT_SOURCE_SHA:-}" \
    -e "INSTRUKT_RELEASE_BUILD=${INSTRUKT_RELEASE_BUILD:-}" \
    -e "INSTRUKT_RELEASE_VERSION=${INSTRUKT_RELEASE_VERSION:-}"
if [ -n "${CARGO_BUILD_JOBS:-}" ]; then
    set -- "$@" -e "CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS"
fi

exec docker run --rm --pull=never --platform linux/arm64 \
    "$@" \
    "$local_tag" \
    /bin/sh /work/scripts/build-linux-arm64-gnu.sh --in-container
