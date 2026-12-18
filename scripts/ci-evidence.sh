#!/bin/sh
# Read-only GitHub Actions evidence checks with bounded API request budgets
# (project/instrukt/policy/testing, project/instrukt/spec/domain/distribution).
# Delegates to scripts/ci-evidence.py so ruff and mypy --strict gate the logic.
#   scripts/ci-evidence.sh --pr-eligible
#   scripts/ci-evidence.sh --push-proof
#   scripts/ci-evidence.sh --edge-select <main-sha> [<tag-sha>]
#   scripts/ci-evidence.sh --edge-confirm <sha>
#   scripts/ci-evidence.sh --parse-edge-releases <page-json> <matches-out>
set -eu
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
exec python3 "$script_dir/ci-evidence.py" "$@"
