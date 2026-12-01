#!/bin/sh
# Install the nats-server release instrukt pins into DIR, checked against the
# same pinned checksums `instrukt install` uses, and put DIR on the GitHub
# Actions PATH when it runs there. DIR keeps the release archive, so the
# script is safe to run again: when DIR already holds the pinned archive, as
# .github/actions/pinned-nats-server restores it from the Actions cache, it
# downloads nothing. The archive is checked against the pinned checksum every
# time, whether downloaded or already there, before the binary is extracted.
set -eu
[ "$#" -eq 1 ] || { echo "usage: $0 DIR" >&2; exit 2; }
dir=$1
sums="$(dirname "$0")/../crates/instrukt-runner/src/installation/nats-server.sha256"
case "$(uname -s)" in
    Darwin) os=darwin ;;
    Linux) os=linux ;;
    *) echo "no pinned nats-server for $(uname -s)" >&2; exit 1 ;;
esac
case "$(uname -m)" in
    arm64 | aarch64) arch=arm64 ;;
    x86_64) arch=amd64 ;;
    *) echo "no pinned nats-server for $(uname -m)" >&2; exit 1 ;;
esac
# sha256sum where the system has it (coreutils on Linux), so a Linux job
# installs no package for shasum; shasum where it does not.
sha256() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"
    else shasum -a 256 "$@"; fi
}
line=$(grep -- "-$os-$arch\.tar\.gz\$" "$sums")
asset=${line##* }
# Checks the archive in directory $1 against the pinned checksum line.
verified() {
    (cd "$1" && printf '%s\n' "$line" | sha256 -c -)
}
mkdir -p "$dir"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
if [ -f "$dir/$asset" ] && verified "$dir"; then
    echo "$asset is already in $dir"
else
    if [ -f "$dir/$asset" ]; then
        echo "$asset in $dir does not match its pinned checksum; downloading it again" >&2
        rm -f "$dir/$asset"
    fi
    version=${asset#nats-server-v}
    version=${version%%-*}
    # The release host fails a single request now and then; a download that
    # still fails after these retries is a real failure.
    curl -fsSL --retry 5 --retry-all-errors --retry-delay 2 -o "$work/$asset" \
        "https://github.com/nats-io/nats-server/releases/download/v$version/$asset"
    verified "$work"
    mv "$work/$asset" "$dir/$asset"
fi
tar -xzf "$dir/$asset" -C "$work"
mv "$work/${asset%.tar.gz}/nats-server" "$dir/nats-server"
"$dir/nats-server" --version
if [ -n "${GITHUB_PATH:-}" ]; then
    (cd "$dir" && pwd) >> "$GITHUB_PATH"
fi
