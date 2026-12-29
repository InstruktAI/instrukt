#!/bin/sh
# The Rust half of CI's Linux build job (project/instrukt/policy/testing):
# clippy over all targets and applicable doctests for the selected packages
# (or the full workspace when no valid selection is supplied). With
# CI_LANE=development, where no shard runs, it also runs their colocated unit
# tests. The nextest
# archive of selected test binaries that the shard jobs run
# (scripts/ci-ubuntu-shard.sh) is built by the workflow's archive job so shards
# do not wait for these checks. Document, configuration, and coverage validation
# stay in the workflow's own steps so a change selecting no Rust never enters
# this script.
#   scripts/ci-ubuntu-build.sh
set -eu
if [ "$#" -ne 0 ]; then
    echo "usage: scripts/ci-ubuntu-build.sh" >&2
    exit 2
fi
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
"$script_dir/ci-packages.sh" clippy
"$script_dir/ci-packages.sh" doctest
if [ "${CI_LANE:-}" = development ]; then
    "$script_dir/ci-packages.sh" unit-tests
fi
