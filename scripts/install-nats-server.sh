#!/bin/sh
# Install the nats-server release instrukt pins into DIR, checked against the
# same pinned checksums `instrukt install` uses, and put DIR on the GitHub
# Actions PATH when it runs there. Safe to run again: when DIR already holds
# the binary of the pinned release, recorded by the checksum line it was
# verified against, it downloads nothing (.github/actions/pinned-nats-server
# restores DIR from the Actions cache).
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
stamp="$dir/nats-server.sha256"
if [ -x "$dir/nats-server" ] && [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$line" ]; then
    echo "$asset is already installed in $dir"
else
    version=${asset#nats-server-v}
    version=${version%%-*}
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    # The release host fails a single request now and then; a download that
    # still fails after these retries is a real failure.
    curl -fsSL --retry 5 --retry-all-errors --retry-delay 2 -o "$work/$asset" \
        "https://github.com/nats-io/nats-server/releases/download/v$version/$asset"
    (cd "$work" && printf '%s\n' "$line" | sha256 -c -)
    tar -xzf "$work/$asset" -C "$work"
    mkdir -p "$dir"
    mv "$work/${asset%.tar.gz}/nats-server" "$dir/nats-server"
    printf '%s\n' "$line" > "$stamp"
fi
"$dir/nats-server" --version
if [ -n "${GITHUB_PATH:-}" ]; then
    (cd "$dir" && pwd) >> "$GITHUB_PATH"
fi
