#!/bin/sh
# Builds a release's files from the commit checked out, signs their
# checksums and tags the commit, both with the release key.
#
#   scripts/release.sh [--urgent] v0.4.0 [key]
#   scripts/release.sh --second v0.4.0 [key]
#
# Where deploy/release-signers says that two keys are needed, the first stops
# after the first signature. Once the second is there, as SHA256SUMS.sig2, the
# other one checks both and makes the tag.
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
#   RELEASES               the list of all releases before this one
#   RELEASE                the version, commit and date, the version before,
#                          the oldest version it can go back to, the end of
#                          RELEASES, and each file's size
#   SHA256SUMS             the SHA-256 of each file above
#   SHA256SUMS.sig         SHA256SUMS signed with the release key
# docs/releases.md says what each is. Anyone can check them with
# scripts/verify-release.sh, and rebuild them to the same bytes with its
# --rebuild.
set -eu
urgent="" second=""
case "${1:-}" in
    --urgent) urgent=1; shift ;;
    --second) second=1; shift ;;
esac
version="${1:?usage: scripts/release.sh [--urgent] <version, e.g. v0.4.0> [key]}"
key="${2:-$HOME/.ssh/moose-release}"
cd "$(dirname "$0")/.."
root="$(pwd)"
. scripts/release-lib.sh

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
keys() { grep -e '^releases@moose ' -e '^# Needed: ' "$1"; }
[ "$(keys deploy/install.sh)" = "$(keys deploy/release-signers)" ] || {
    echo "deploy/install.sh and deploy/release-signers list different keys." >&2
    exit 1
}
signatures="$(signature_files)"
out="$root/dist/release/$version"
# Both steps end so: the tag, signed by the same key; `git tag -v` checks it
# against deploy/release-signers (see docs/releases.md).
finish() {
    sh scripts/verify-release.sh "$out"
    git -c gpg.format=ssh -c gpg.ssh.program=ssh-keygen -c user.signingkey="$key" tag -s "$version" -m "Moose $version" "$commit"
    echo "Built and signed $version ($commit) in $out:"
    cat "$out/SHA256SUMS"
    echo "Push the tag with: git push origin $version"
    echo "Once it is published, on main: scripts/release-log.sh $out, and commit RELEASES"
}
if [ "$signatures" != SHA256SUMS.sig ]; then
    # Who missed the release that brought the second key knows only the first.
    [ "$(sed -n 's/^releases@moose [^ ]* //p' deploy/release-signers | head -n 1 | cut -d' ' -f1,2)" = "$public" ] || {
        echo "The first signature is by the first key in deploy/release-signers, and $key is another." >&2
        exit 1
    }
fi
if [ -n "$second" ]; then
    [ "$signatures" != SHA256SUMS.sig ] || { echo "deploy/release-signers says that one key is enough." >&2; exit 1; }
    [ -f "$out/SHA256SUMS.sig2" ] || { echo "There is no $out/SHA256SUMS.sig2 yet." >&2; exit 1; }
    [ "$(sed -n 1p "$out/RELEASE")" = "Moose $version" ] || { echo "The files in $out aren't $version's." >&2; exit 1; }
    commit="$(sed -n 's/^commit //p' "$out/RELEASE")"
    finish
    exit 0
fi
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
back_to="$(grep -Ex '[0-9]+\.[0-9]+\.[0-9]+' deploy/back-to)" || back_to=""
[ "$(printf '%s\n' "$back_to" | grep -c .)" = 1 ] && [ "$(printf '%s\n' "$back_to" "${version#v}" | sort -V | head -n 1)" = "$back_to" ] || {
    echo "deploy/back-to has to name one version, and none above ${version#v}." >&2
    exit 1
}
date="$(sed -n "s/^## \[$(printf '%s' "${version#v}" | sed 's/\./\\./g')\] - \([0-9]\{4\}-[0-9][0-9]-[0-9][0-9]\)\$/\1/p" CHANGELOG.md)"
[ -n "$date" ] || {
    echo "CHANGELOG.md has no section with a date for ${version#v}." >&2
    exit 1
}

# Every release names all before it, and whoever saw one refuses a next one
# that doesn't: so a wrong line would shut out all who have that release.
end="$(list_end RELEASES)"
add_it="Get its SHA256SUMS, signatures, RELEASE and RELEASES as they were published, run scripts/release-log.sh on them, and commit RELEASES."
if [ -n "$previous" ] && git cat-file -e "$previous:RELEASES" 2>/dev/null; then
    brought="$(mktemp)"
    git show "$previous:RELEASES" > "$brought"
    is_one_list "$brought" RELEASES && [ "$(wc -c < "$brought")" -lt "$(wc -c < RELEASES)" ] && kept=1 || kept=""
    rm -f "$brought"
    line="$(tail -n 1 RELEASES)"
    last="${line#* }" last="${last%% *}"
    [ -n "$kept" ] && [ "v$last" = "$previous" ] || {
        echo "RELEASES has to be the list that $previous brought, and $previous's own line. $add_it" >&2
        exit 1
    }
    # By what people have, not by what was built here.
    shown="$(mktemp)"
    code="$(curl -sSL --retry 3 -o "$shown" -w '%{http_code}' "https://github.com/commvnist/Moose/releases/download/$previous/SHA256SUMS")" || code=none
    shown_sum="$(hash_of "$shown")"
    rm -f "$shown"
    case "$code" in
        200) case "$line" in *" $shown_sum "*) ;; *) echo "RELEASES has another $previous than the one that was published. $add_it" >&2; exit 1 ;; esac ;;
        404) echo "$previous isn't published, so its line in RELEASES wasn't compared." ;;
        *) echo "The releases page didn't answer ($code), so $previous's line in RELEASES couldn't be compared with it. Try again." >&2; exit 1 ;;
    esac
elif [ "${end%% *}" != 0 ]; then
    echo "RELEASES has lines already, and $previous brought no such list." >&2
    exit 1
fi

sh scripts/check.sh
same_as_commit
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
cp RELEASES "$out"
# Whatever is in the folder by now is part of the release.
(
    cd "$out"
    sizes="$(stat -c 'size %s %n' -- *)"
    {
        printf 'Moose %s\ncommit %s\ndate %s\n' "$version" "$commit" "$date"
        [ -z "$previous" ] || printf 'previous %s\n' "${previous#v}"
        printf 'back-to %s\n' "$back_to"
        printf 'log %s\n' "$end"
        [ -z "$urgent" ] || printf 'urgent yes\n'
        printf '%s\n' "$sizes"
    } > RELEASE
    sums="$(sha256sum -- *)"
    printf '%s\n' "$sums" > SHA256SUMS
)
ssh-keygen -Y sign -q -f "$key" -n moose-release "$out/SHA256SUMS"
if [ "$signatures" != SHA256SUMS.sig ]; then
    echo "Built, and signed by one key of two, so it isn't a release yet: $out"
    echo "Take SHA256SUMS to where the second key is, and sign it there:"
    echo "  ssh-keygen -Y sign -f <second key> -n moose-release SHA256SUMS"
    echo "Put the SHA256SUMS.sig it writes here as $out/SHA256SUMS.sig2, and then:"
    echo "  scripts/release.sh --second $version $key"
    exit 0
fi
finish
