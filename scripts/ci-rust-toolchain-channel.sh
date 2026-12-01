#!/bin/sh
# Prints, as a GitHub step output line `channel=<channel>`, the Rust toolchain
# channel rust-toolchain.toml pins, for .github/actions/pinned-rust-toolchain
# to name the toolchain directory it caches.
#   scripts/ci-rust-toolchain-channel.sh >> "$GITHUB_OUTPUT"
set -eu
if [ "$#" -ne 0 ]; then
    echo "usage: scripts/ci-rust-toolchain-channel.sh" >&2
    exit 2
fi
channel=$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$(dirname "$0")/../rust-toolchain.toml")
if [ -z "$channel" ]; then
    echo "rust-toolchain.toml names no channel" >&2
    exit 1
fi
printf 'channel=%s\n' "$channel"
