#!/bin/sh
# Builds a release's files from the commit checked out, signs their
# checksums and tags the commit, both with the release key.
#
#   scripts/release.sh v0.4.0 [key]
#
# key is the private half of an SSH key listed in deploy/release-signers
# (default ~/.ssh/comvoip-release). Needs git, docker with buildx, and
# ssh-keygen. The files go to dist/release/<version>/:
#   comvoipd-linux-amd64   the server
#   comvoip-web.tar.gz     the web app the server serves
#   RELEASE                the version and the commit they were built from
#   SHA256SUMS             the three files' SHA-256
#   SHA256SUMS.sig         SHA256SUMS signed with the release key
# Anyone can check them with scripts/verify-release.sh, and rebuild them
# to the same bytes with its --rebuild.
set -eu
version="${1:?usage: scripts/release.sh <version, e.g. v0.4.0> [key]}"
key="${2:-$HOME/.ssh/comvoip-release}"
cd "$(dirname "$0")/.."
root="$(pwd)"

case "$version" in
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
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    echo "Commit or set aside the changes first: a release is built from a commit." >&2
    exit 1
fi
cargo_version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
[ "v$cargo_version" = "$version" ] || {
    echo "Cargo.toml says $cargo_version, not ${version#v}." >&2
    exit 1
}

commit="$(git rev-parse HEAD)"
out="$root/dist/release/$version"
rm -rf "$out"
mkdir -p "$out"
sh scripts/release-build.sh "$commit" "$out"
printf 'ComVOIP %s\ncommit %s\n' "$version" "$commit" > "$out/RELEASE"
(cd "$out" && sha256sum RELEASE comvoipd-linux-amd64 comvoip-web.tar.gz > SHA256SUMS)
ssh-keygen -Y sign -q -f "$key" -n comvoip-release "$out/SHA256SUMS"

# The tag, signed by the same key; `git tag -v` checks it against
# deploy/release-signers (see docs/releases.md).
git -c gpg.format=ssh -c gpg.ssh.program=ssh-keygen -c user.signingkey="$key" tag -s "$version" -m "ComVOIP $version" "$commit"

echo "Built and signed $version ($commit) in $out:"
cat "$out/SHA256SUMS"
echo "Push the tag with: git push origin $version"
