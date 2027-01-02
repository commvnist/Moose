#!/bin/sh
# Adds a release's line to RELEASES, the list of all releases, which the next
# one brings (docs/releases.md). For every version that was signed, also one
# that was taken back or never published.
#
#   scripts/release-log.sh <folder with SHA256SUMS, its signatures, RELEASE and RELEASES>
#
# They have to be the published ones: whoever saw the release goes by them.
# Needs ssh-keygen and sha256sum. Commit RELEASES to main after it.
set -eu
dir="$(cd "${1:?usage: scripts/release-log.sh <folder with the release's files>}" && pwd)"
cd "$(dirname "$0")/.."
. scripts/release-lib.sh

is_signed "$dir"
for f in RELEASE RELEASES; do
    [ "$(hash_of "$dir/$f")" = "$(listed_sum "$dir" "$f")" ] || { echo "$f in $dir isn't the file that was signed." >&2; exit 1; }
done
line="$(own_line "$dir")"
list_end RELEASES > /dev/null
if grep -qxF "$line" RELEASES; then echo "RELEASES has it already."; exit 0; fi
cmp -s "$dir/RELEASES" RELEASES || { echo "RELEASES here isn't the list that this release brought, so its line doesn't go at the end of it." >&2; exit 1; }
printf '%s\n' "$line" >> RELEASES
echo "Added: $line"
