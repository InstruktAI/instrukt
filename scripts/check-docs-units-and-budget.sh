#!/bin/sh
# Check that every in-scope compressed unit is current and every capped global
# runtime entrypoint fits within its declared byte cap, with isolated native
# roots so no live state is read or written
# (project/instrukt/spec/feature/publication/compressed-units). It runs the
# instrukt INSTRUKT_CHECK_BIN names; without it, it builds this checkout's
# instrukt and runs that, so CI checks with the binary of the commit under
# check.
set -eu
instrukt="${INSTRUKT_CHECK_BIN:-}"
if [ -z "$instrukt" ]; then
    cargo build --locked --quiet --bin instrukt
    target="${CARGO_TARGET_DIR:-target}"
    case "$target" in
    /*) ;;
    *) target="$(pwd)/$target" ;;
    esac
    instrukt="$target/debug/instrukt"
fi
python3 scripts/with-runtime-homes.py "$instrukt" docs units
exec python3 scripts/with-runtime-homes.py "$instrukt" docs budget
