#!/bin/sh
# Checks a release's files: that SHA256SUMS is signed by a key in
# deploy/release-signers and that each file matches it. With --rebuild,
# also builds the commit RELEASE names from source and checks the files
# built are the same bytes.
#
#   scripts/verify-release.sh [--rebuild] <dir with the release's files>
#
# Run it from a checkout of the repository (its deploy/release-signers is
# what the signature is checked against). Needs ssh-keygen and sha256sum;
# --rebuild also needs git and docker with buildx.
set -eu
rebuild=no
if [ "${1:-}" = --rebuild ]; then rebuild=yes; shift; fi
dir="$(cd "${1:?usage: scripts/verify-release.sh [--rebuild] <dir>}" && pwd)"
cd "$(dirname "$0")/.."
signers="$(pwd)/deploy/release-signers"

ssh-keygen -Y verify -f "$signers" -I releases@comvoip -n comvoip-release \
    -s "$dir/SHA256SUMS.sig" < "$dir/SHA256SUMS"
(cd "$dir" && sha256sum --strict -c SHA256SUMS)
for f in RELEASE comvoipd-linux-amd64 comvoip-web.tar.gz; do
    grep -q "  $f\$" "$dir/SHA256SUMS" || { echo "SHA256SUMS doesn't list $f." >&2; exit 1; }
done
commit="$(sed -n 's/^commit \([0-9a-f]*\)$/\1/p' "$dir/RELEASE")"
[ -n "$commit" ] || { echo "RELEASE names no commit." >&2; exit 1; }
echo "Signed release of $(head -n 1 "$dir/RELEASE" | cut -d' ' -f2), commit $commit."

if [ "$rebuild" = yes ]; then
    git cat-file -e "$commit^{commit}" 2>/dev/null || git fetch -q origin "$commit"
    work="$(mktemp -d)"
    trap 'rm -rf "$work"' EXIT
    sh scripts/release-build.sh "$commit" "$work"
    for f in comvoipd-linux-amd64 comvoip-web.tar.gz; do
        if cmp -s "$dir/$f" "$work/$f"; then
            echo "$f: rebuilt from source to the same bytes."
        else
            echo "$f: the rebuild differs from the release." >&2
            exit 1
        fi
    done
fi
