#!/bin/sh
# Checks a release's files: that SHA256SUMS is signed by as many of the keys in
# deploy/release-signers as it says there, that each file matches it, and that
# its list of releases goes together with RELEASES here. With --rebuild, also
# builds the commit RELEASE names from source and checks the files
# built are the same bytes, Android's app without its signature. With
# --rebuild-server it leaves out the apps, which need more tools.
#
#   scripts/verify-release.sh [--rebuild | --rebuild-server] <dir with the release's files>
#
# Run it from a checkout of the repository (its deploy/release-signers is
# what the signature is checked against). Needs ssh-keygen and sha256sum;
# --rebuild-server also needs git and docker with buildx, and --rebuild what
# scripts/release-apps.sh needs on top, but no key.
set -eu
rebuild=no
case "${1:-}" in
    --rebuild) rebuild=yes; shift ;;
    --rebuild-server) rebuild=server; shift ;;
esac
dir="$(cd "${1:?usage: scripts/verify-release.sh [--rebuild | --rebuild-server] <dir>}" && pwd)"
cd "$(dirname "$0")/.."
. scripts/release-lib.sh
signatures="$(signature_files)"

is_signed "$dir"
(cd "$dir" && sha256sum --strict -c SHA256SUMS)
built="moosed-linux-amd64 moose-host-linux-amd64 moose-bot-linux-amd64 moose-web.tar.gz moose-image-linux-amd64.tar.gz moose-age.tar.gz moose-web.files moose-web.headers install.sh compose.yaml Caddyfile livekit.yaml"
listed() { [ -n "$(listed_sum "$dir" "$1")" ]; }
must_list() { listed "$1" || { echo "SHA256SUMS doesn't list $1." >&2; exit 1; }; }
must_list RELEASE
sed -n 1p "$dir/RELEASE" | grep -qx 'Moose v[0-9]*\.[0-9]*\.[0-9]*' || { echo "RELEASE names no version." >&2; exit 1; }
for f in $built; do must_list "$f"; done
# Nor may a file that nobody signed pass for one of the release's.
for f in "$dir"/*; do
    case " SHA256SUMS $signatures " in *" ${f##*/} "*) continue ;; esac
    listed "${f##*/}" || { echo "${f##*/} isn't in SHA256SUMS, so it isn't part of the signed release." >&2; exit 1; }
done
commit="$(sed -n 's/^commit \([0-9a-f]*\)$/\1/p' "$dir/RELEASE")"
[ -n "$commit" ] || { echo "RELEASE names no commit." >&2; exit 1; }
if listed RELEASES; then
    line="$(own_line "$dir")"
    list_end RELEASES > /dev/null
    with_it="$(mktemp)"
    { cat "$dir/RELEASES"; printf '%s\n' "$line"; } > "$with_it"
    is_one_list "$with_it" RELEASES || { rm -f "$with_it"; echo "This release's list of releases isn't the one in RELEASES here: one of the two hides a release. Don't install it." >&2; exit 1; }
    rm -f "$with_it"
    echo "It is release number ${line%% *}, and names all before it."
else
    # Only one from before there was a list has none.
    first="$(sed -n 2p RELEASES | cut -d ' ' -f 2)"
    version="$(sed -n '1s/^Moose v//p' "$dir/RELEASE")"
    [ -z "$first" ] || { [ "$version" != "$first" ] && [ "$(printf '%s\n' "$first" "$version" | sort -V | head -n 1)" = "$version" ]; } \
        || { echo "This release doesn't say which ones came before it, and every one since $first does. Don't install it." >&2; exit 1; }
    echo "It is from before releases named the ones before them."
fi
echo "Signed release of $(head -n 1 "$dir/RELEASE" | cut -d' ' -f2), commit $commit."

if [ "$rebuild" != no ]; then
    git cat-file -e "$commit^{commit}" 2>/dev/null || git fetch -q origin "$commit"
    work="$(mktemp -d)"
    trap 'rm -rf "$work"' EXIT
    ! listed RELEASES || git show "$commit:RELEASES" | cmp -s - "$dir/RELEASES" || { echo "RELEASES isn't the commit's." >&2; exit 1; }
    sh scripts/release-build.sh "$commit" "$work"
    for f in $built; do
        if cmp -s "$dir/$f" "$work/$f"; then
            echo "$f: rebuilt from source to the same bytes."
        else
            echo "$f: the rebuild differs from the release." >&2
            exit 1
        fi
    done
    if [ "$rebuild" = server ]; then
        echo "The apps weren't rebuilt or compared. --rebuild does that too."
        exit 0
    fi
    if ! listed moose-apps.tools; then
        echo "The apps weren't compared: this release is from before they could be rebuilt to the same bytes." >&2
        exit 1
    fi
    mkdir "$work/apps"
    sh scripts/release-apps.sh --to-compare "$commit" "$work/apps" || { echo "The apps couldn't be built here, so they weren't compared. Everything above is the same." >&2; exit 1; }
    node scripts/same-apps.mjs "$dir" "$work/apps"
fi
