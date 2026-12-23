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

ssh-keygen -Y verify -f "$signers" -I releases@moose -n moose-release \
    -s "$dir/SHA256SUMS.sig" < "$dir/SHA256SUMS"
(cd "$dir" && sha256sum --strict -c SHA256SUMS)
built="moosed-linux-amd64 moose-web.tar.gz moose-image-linux-amd64.tar.gz install.sh compose.yaml Caddyfile livekit.yaml after-restore.sql"
# As install.sh looks for it.
listed() { awk -v f="$1" 'substr($0, 65) == "  " f { n = 1 } END { exit !n }' "$dir/SHA256SUMS"; }
must_list() { listed "$1" || { echo "SHA256SUMS doesn't list $1." >&2; exit 1; }; }
must_list RELEASE
version="$(sed -n '1s/^Moose v\([0-9]*\.[0-9]*\.[0-9]*\)$/\1/p' "$dir/RELEASE")"
case "$version" in
    '') echo "RELEASE names no version." >&2; exit 1 ;;
    0.[0-9].*) ;;
    *) built="$built moose-web.files moose-web.headers moose-age.tar.gz" ;; # since 0.10.0
esac
for f in $built; do must_list "$f"; done
# Nor may a file that nobody signed pass for one of the release's.
for f in "$dir"/*; do
    case "${f##*/}" in SHA256SUMS | SHA256SUMS.sig) continue ;; esac
    listed "${f##*/}" || { echo "${f##*/} isn't in SHA256SUMS, so it isn't part of the signed release." >&2; exit 1; }
done
commit="$(sed -n 's/^commit \([0-9a-f]*\)$/\1/p' "$dir/RELEASE")"
[ -n "$commit" ] || { echo "RELEASE names no commit." >&2; exit 1; }
echo "Signed release of $(head -n 1 "$dir/RELEASE" | cut -d' ' -f2), commit $commit."

if [ "$rebuild" = yes ]; then
    git cat-file -e "$commit^{commit}" 2>/dev/null || git fetch -q origin "$commit"
    work="$(mktemp -d)"
    trap 'rm -rf "$work"' EXIT
    sh scripts/release-build.sh "$commit" "$work"
    for f in $built; do
        if cmp -s "$dir/$f" "$work/$f"; then
            echo "$f: rebuilt from source to the same bytes."
        else
            echo "$f: the rebuild differs from the release." >&2
            exit 1
        fi
    done
fi
