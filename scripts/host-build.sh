#!/bin/sh
# Builds moose-host, the operator's program, as one file that needs no library
# of the machine it runs on: linked to a static glibc. That one can't look up
# names of hosts or users, and the program does neither: curl, ssh and docker do.
#
#   scripts/host-build.sh [<where to put it>]     target/host/moose-host without
#
# The flag is for this package alone. With --target it stays away from build
# scripts and macros, which can't be linked so.
set -eu
cd "$(dirname "$0")/.."
target=x86_64-unknown-linux-gnu
to="${1:-target/host/moose-host}"
RUSTFLAGS="-C target-feature=+crt-static" \
    cargo build --release --locked -p moose-host --target "$target" --target-dir target/host/build
built="target/host/build/$target/release/moose-host"
# A file that asks for a loader or a library isn't one.
readelf -h "$built" > /dev/null
if readelf -l "$built" | grep -q INTERP || readelf -d "$built" | grep -q NEEDED; then
    echo "host-build.sh: $built isn't static" >&2
    exit 1
fi
"$built" version
mkdir -p "$(dirname "$to")"
cp "$built" "$to"
