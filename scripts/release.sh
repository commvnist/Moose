#!/bin/sh
# Builds a release's files from the commit checked out, signs their
# checksums and tags the commit, both with the release key.
#
#   scripts/release.sh [--urgent] v0.4.0 [key]
#
# --urgent marks it so in RELEASE: servers that install new versions at night
# then wait 1 day instead of 3 (docs/releases.md says when).
# key is the private half of an SSH key listed in deploy/release-signers
# (default ~/.ssh/moose-release). Needs git, docker with buildx,
# ssh-keygen, and what scripts/check.sh needs: every check passes here, on
# the commit released, before anything is signed; and what
# scripts/release-apps.sh needs. The files go to
# dist/release/<version>/:
#   what scripts/release-build.sh and scripts/release-apps.sh build
#   RELEASE                the version, commit and date, the version before,
#                          and each file's size
#   SHA256SUMS             the SHA-256 of each file above
#   SHA256SUMS.sig         SHA256SUMS signed with the release key
# docs/releases.md says what each is. Anyone can check them with
# scripts/verify-release.sh, and rebuild all but the apps to the same bytes
# with its --rebuild.
set -eu
urgent=""
if [ "${1:-}" = --urgent ]; then urgent=1; shift; fi
version="${1:?usage: scripts/release.sh [--urgent] <version, e.g. v0.4.0> [key]}"
key="${2:-$HOME/.ssh/moose-release}"
cd "$(dirname "$0")/.."
root="$(pwd)"

case "$version" in
    v*[!0-9.]* | *..* | *.*.*.* | *.) echo "A version looks like v0.4.0, not $version." >&2; exit 1 ;;
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "A version looks like v0.4.0, not $version." >&2; exit 1 ;;
esac
[ -f "$key" ] || { echo "No release key at $key." >&2; exit 1; }
# The key must be one deploy/release-signers names, or no one can check it.
public="$(ssh-keygen -y -f "$key" | cut -d' ' -f1,2)"
grep -qF "$public" deploy/release-signers || {
    echo "The key at $key isn't listed in deploy/release-signers." >&2
    exit 1
}
# Servers go by the keys in the install script they have.
keys() { grep '^releases@moose ' "$1"; }
[ "$(keys deploy/install.sh)" = "$(keys deploy/release-signers)" ] || {
    echo "deploy/install.sh and deploy/release-signers list different keys." >&2
    exit 1
}
# What scripts/release-apps.sh needs beyond the checks, looked at here
# rather than after them. Nothing else is given the Android key.
android_key="${MOOSE_ANDROID_KEY:-}"
android_password="${MOOSE_ANDROID_KEY_PASSWORD:-}"
unset MOOSE_ANDROID_KEY MOOSE_ANDROID_KEY_PASSWORD
release_apps() {
    MOOSE_ANDROID_KEY="$android_key" MOOSE_ANDROID_KEY_PASSWORD="$android_password" sh scripts/release-apps.sh "$@"
}
release_apps --check
# Files git doesn't know count too: the checks would see them.
same_as_commit() {
    [ -z "$(git status --porcelain)" ] && [ "$(git rev-parse HEAD)" = "$commit" ] || {
        echo "Commit or set aside the changes first: a release is built from a commit, and checked as it is there." >&2
        exit 1
    }
}
commit="$(git rev-parse HEAD)"
same_as_commit
git fetch -q origin main
git merge-base --is-ancestor "$commit" FETCH_HEAD || {
    echo "$commit isn't on main at origin. A release is a commit of main." >&2
    exit 1
}
says() { # says <file> <the version in it>
    [ "v$2" = "$version" ] || { echo "$1 says ${2:-no version}, not ${version#v}." >&2; exit 1; }
}
says Cargo.toml "$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
for f in desktop/package.json sdk/bot/package.json; do says "$f" "$(sed -n 's/^  "version": "\(.*\)",$/\1/p' "$f")"; done
says deploy/install.sh "$(sed -n 's/^OWN_VERSION=\(.*\)$/\1/p' deploy/install.sh)"
says android/native/app/build.gradle "$(sed -n 's/^ *versionName "\(.*\)"$/\1/p' android/native/app/build.gradle)"
# Android goes by the versionCode, not the version, and refuses a lower one.
code_at() { git show "$1:android/native/app/build.gradle" | sed -n 's/^ *versionCode \([0-9]*\)$/\1/p'; }
git fetch -q --tags origin
previous="$({ git tag --list 'v[0-9]*'; echo "$version"; } | sort -uV | awk -v v="$version" '$0 == v { exit } { p = $0 } END { print p }')"
[ -z "$previous" ] || [ "$(code_at "$commit")" -gt "$(code_at "$previous")" ] || {
    echo "android/native/app/build.gradle needs a versionCode above $previous's, $(code_at "$previous")." >&2
    exit 1
}
date="$(sed -n "s/^## \[$(printf '%s' "${version#v}" | sed 's/\./\\./g')\] - \([0-9]\{4\}-[0-9][0-9]-[0-9][0-9]\)\$/\1/p" CHANGELOG.md)"
[ -n "$date" ] || {
    echo "CHANGELOG.md has no section with a date for ${version#v}." >&2
    exit 1
}

sh scripts/check.sh
same_as_commit
out="$root/dist/release/$version"
rm -rf "$out"
mkdir -p "$out"
sh scripts/release-build.sh "$commit" "$out"
# Nothing else has run the image put together there: it must load, by the
# name servers look for, and be the version it says.
image="moose-release:${version#v}"
docker load -q -i "$out/moose-image-linux-amd64.tar.gz"
said="$(docker run --rm --network none "$image" version)" || said="nothing: it doesn't start"
docker rmi "$image" >/dev/null || :
[ "$said" = "moosed ${version#v}" ] || { echo "The image $image should say it is moosed ${version#v}, and says $said." >&2; exit 1; }
release_apps "$commit" "$out"
# Whatever is in the folder by now is part of the release.
(
    cd "$out"
    sizes="$(stat -c 'size %s %n' -- *)"
    {
        printf 'Moose %s\ncommit %s\ndate %s\n' "$version" "$commit" "$date"
        [ -z "$previous" ] || printf 'previous %s\n' "${previous#v}"
        [ -z "$urgent" ] || printf 'urgent yes\n'
        printf '%s\n' "$sizes"
    } > RELEASE
    sums="$(sha256sum -- *)"
    printf '%s\n' "$sums" > SHA256SUMS
)
ssh-keygen -Y sign -q -f "$key" -n moose-release "$out/SHA256SUMS"
sh scripts/verify-release.sh "$out"

# The tag, signed by the same key; `git tag -v` checks it against
# deploy/release-signers (see docs/releases.md).
git -c gpg.format=ssh -c gpg.ssh.program=ssh-keygen -c user.signingkey="$key" tag -s "$version" -m "Moose $version" "$commit"

echo "Built and signed $version ($commit) in $out:"
cat "$out/SHA256SUMS"
echo "Push the tag with: git push origin $version"
