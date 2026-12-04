#!/bin/sh
# Print the [workspace.package] version of Cargo.toml in the working directory:
# the one parse rule the stable tag gate and the edge release label share.
# Prints nothing when no workspace version is present.
set -eu
awk '/^\[workspace.package\]$/ {section=1; next} /^\[/ {section=0} section && /^version = / {gsub(/"/, "", $3); print $3}' Cargo.toml
