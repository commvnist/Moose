#!/bin/sh
# Builds a commit's apps twice and compares them: in folders whose names differ
# in length, one after the other, and the second time with fewer processors and
# other settings of the person's. So what a build takes from any of those shows.
#
#   scripts/apps-twice.sh <commit> [<folder to keep both in>]
#
# Needs what scripts/release-apps.sh needs, but no Android key. Takes some ten
# minutes and several gigabytes.
set -eu
commit="${1:?usage: scripts/apps-twice.sh <commit> [<folder>]}"
cd "$(dirname "$0")/.."
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM
both="${2:-$work}"
mkdir -p "$both/first" "$both/second" "$work/a" "$work/another-folder-with-a-longer-name"
TMPDIR="$work/a" sh scripts/release-apps.sh --to-compare "$commit" "$both/first"
(
    umask 077
    TMPDIR="$work/another-folder-with-a-longer-name" TZ=Asia/Tokyo LC_ALL=C BUILD_NUMBER=7 \
        taskset -c 0,1 sh scripts/release-apps.sh --to-compare "$commit" "$both/second"
)
node scripts/same-apps.mjs "$both/first" "$both/second"
