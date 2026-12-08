#!/bin/sh
# CI's macOS check (project/instrukt/policy/testing), run inside the edge
# refresh on a green head of main, by hand, and on every tagged release
# (.github/workflows/macos.yml): workspace clippy, the full workspace suite and
# the doctests. Formatting, document, configuration, coverage, Python and
# shell checks are OS-independent and run on Linux alone.
#   scripts/ci-macos.sh
set -eu
if [ "$#" -ne 0 ]; then
    echo "usage: scripts/ci-macos.sh" >&2
    exit 2
fi

cargo clippy --workspace --all-targets --locked -- -D warnings
cargo nextest run --workspace --locked --profile ci
cargo test --workspace --locked --doc
