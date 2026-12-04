#!/bin/sh
# Print the supported release targets on one line, space-separated: the set
# whose archives must all be present before the stable or edge publisher
# publishes anything. install.sh and build-release.yml keep their own copies:
# the installer runs standalone and the workflow matrix cannot read a script.
set -eu
echo aarch64-apple-darwin x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu
