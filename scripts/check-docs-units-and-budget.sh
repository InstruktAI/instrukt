#!/bin/sh
# Check that every in-scope compressed unit is current and every capped global
# runtime entrypoint fits within its declared byte cap, with isolated native
# roots so no live state is read or written
# (project/instrukt/spec/feature/publication/compressed-units). It runs the
# instrukt INSTRUKT_CHECK_BIN names; without it, it builds this checkout's
# instrukt and runs that, so CI checks with the binary of the commit under
# check.
#
# On GitHub Actions `pull_request` runs whose head branch is a pre-fold todo
# work branch (`<slug>/work`, where `<slug>` matches the ASCII TodoSlug
# grammar), both checks run with `--target <slug>` so pending documentation
# owned by that todo is evaluated as delivered. On `push`, release,
# `integrate`, non-todo, malformed, or local runs, both checks evaluate the
# current contract without `--target`.
#
#   scripts/check-docs-units-and-budget.sh           run units and budget checks
#   scripts/check-docs-units-and-budget.sh --scope   print canonical or pre-fold
set -eu

todo_target=""
if [ "${GITHUB_EVENT_NAME:-}" = "pull_request" ]; then
    case "${GITHUB_HEAD_REF:-}" in
    */work)
        candidate="${GITHUB_HEAD_REF%/work}"
        case "$candidate" in
        "" | */* | [!abcdefghijklmnopqrstuvwxyz0123456789]* | *[!abcdefghijklmnopqrstuvwxyz0123456789._-]*) ;;
        *) todo_target="$candidate" ;;
        esac
        ;;
    esac
fi

case "${1:-}" in
--scope)
    [ "$#" -eq 1 ] || { echo "usage: scripts/check-docs-units-and-budget.sh [--scope]" >&2; exit 2; }
    if [ -n "$todo_target" ]; then
        printf '%s\n' pre-fold
    else
        printf '%s\n' canonical
    fi
    exit 0
    ;;
'')
    ;;
*)
    echo "usage: scripts/check-docs-units-and-budget.sh [--scope]" >&2
    exit 2
    ;;
esac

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
if [ -n "$todo_target" ]; then
    python3 scripts/with-runtime-homes.py "$instrukt" docs units --target "$todo_target"
    exec python3 scripts/with-runtime-homes.py "$instrukt" docs budget --target "$todo_target"
fi
python3 scripts/with-runtime-homes.py "$instrukt" docs units
exec python3 scripts/with-runtime-homes.py "$instrukt" docs budget
