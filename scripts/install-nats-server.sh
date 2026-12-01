#!/bin/sh
# Install the nats-server release instrukt pins into DIR, checked against the
# same pinned checksums `instrukt install` uses, and put DIR on the GitHub
# Actions PATH when it runs there.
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
line=$(grep -- "-$os-$arch\.tar\.gz\$" "$sums")
asset=${line##* }
version=${asset#nats-server-v}
version=${version%%-*}
if [ -x "$dir/nats-server" ] && "$dir/nats-server" --version | grep -q "v$version\$"; then
    # The pinned release is already here, kept from an earlier run.
    if [ -n "${GITHUB_PATH:-}" ]; then
        (cd "$dir" && pwd) >> "$GITHUB_PATH"
    fi
    exit 0
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# The release host fails a single request now and then; a download that
# still fails after these retries is a real failure.
curl -fsSL --retry 5 --retry-all-errors --retry-delay 2 -o "$work/$asset" \
    "https://github.com/nats-io/nats-server/releases/download/v$version/$asset"
(cd "$work" && printf '%s\n' "$line" | shasum -a 256 -c -)
tar -xzf "$work/$asset" -C "$work"
mkdir -p "$dir"
mv "$work/${asset%.tar.gz}/nats-server" "$dir/nats-server"
"$dir/nats-server" --version
if [ -n "${GITHUB_PATH:-}" ]; then
    (cd "$dir" && pwd) >> "$GITHUB_PATH"
fi
