# Releases: checking and rebuilding them

**No signed release is published yet.** Until one is, build the server from
source ([self-hosting.md](self-hosting.md#install)). This page says what a
release will hold and how to check it.

Each release is signed, and anyone can rebuild it from its source to the same
bytes. That lets you check that a release's files are the published source
code and nothing else, and that the server and web app in your image are the
release's.

## What a release holds

A release `vX.Y.Z` is a git tag and these files (attached to the GitHub
release, or made by `scripts/release.sh`):

| File | What it is |
| --- | --- |
| `moosed-linux-amd64` | the server, as the image runs it |
| `moose-web.tar.gz` | the web app the server serves |
| `RELEASE` | the version and the commit the files were built from |
| `SHA256SUMS` | the SHA-256 of the three files above |
| `SHA256SUMS.sig` | `SHA256SUMS` signed with the release key |

The release key is an Ed25519 SSH key. Its public half is in
[`deploy/release-signers`](../deploy/release-signers), which is how
`ssh-keygen` and git know it. The tag is signed with the same key.

## Checking a release

From a checkout of the repository, with the release's files in a folder:

```sh
scripts/verify-release.sh path/to/release-files
```

It checks the signature on `SHA256SUMS` against `deploy/release-signers`
and each file against `SHA256SUMS`, and says which commit the release was
built from. To check the tag:

```sh
git -c gpg.ssh.allowedSignersFile=deploy/release-signers tag -v vX.Y.Z
```

Take `deploy/release-signers` from a copy you trust (say, the tag you
checked before) rather than only from the release you are checking: a
release that changes the key is signed by the new key.

## Rebuilding a release

```sh
scripts/verify-release.sh --rebuild path/to/release-files
```

This also builds the commit `RELEASE` names, with Docker, and checks that
the server and the web app come out as the same bytes. The build takes
only the commit's files (`git archive`), pins every base image by digest
(`deploy/Dockerfile`), installs locked dependencies, and takes every
timestamp from the commit, so any machine makes the same files. It needs
Docker with buildx, about 10 GB of disk and, on four cores, about half an
hour.

To check a running server against a release, compare the files inside
its image:

```sh
id=$(docker create "$MOOSE_IMAGE")
docker cp "$id:/usr/local/bin/moosed" - | tar -xO | sha256sum
docker rm "$id"
```

The hash must equal `moosed-linux-amd64`'s in `SHA256SUMS`. To check
the web app the image serves against the release's:

```sh
mkdir web-release web-image
tar -xzf moose-web.tar.gz -C web-release
id=$(docker create "$MOOSE_IMAGE")
docker cp "$id:/usr/share/moose/web/." web-image
docker rm "$id"
diff -r web-release web-image && echo "The same web app."
```

## Making a release (maintainers)

1. On `main`, a release commit sets the version (Cargo.toml, desktop,
   Android, `sdk/bot`) and dates the changelog's section. Push it.
2. On the machine holding the private half of the key in
   `deploy/release-signers`, which needs what `scripts/check.sh` needs and
   no Moose server on it:

   ```sh
   git switch --detach <release commit>
   scripts/release.sh vX.Y.Z path/to/key
   git push origin vX.Y.Z
   ```

   Without a path, the script looks for the key at `~/.ssh/moose-release`.
   It stops unless the commit is on `main` at GitHub, the versions agree,
   the changelog has a dated section for it, and every check passes
   (`scripts/check.sh`). Then it builds the files into
   `dist/release/vX.Y.Z/`, signs `SHA256SUMS` and makes the signed tag.
3. Publish the five files on the tag's GitHub release, with the
   changelog's section as its notes.
4. Rebuild on a second machine with `scripts/verify-release.sh --rebuild`
   before announcing it, so a release that doesn't reproduce is caught by
   its maker.

The server image is built from the same commit (`docker build -f
deploy/Dockerfile --target release`); its `moosed` and web files are
the ones the `artifacts` stage writes.

To replace the release key, list the new key in `deploy/release-signers`
and publish one last release signed by the old key that carries the
change, so people who trust the old key learn the new one from it. If the
old key was exposed, say so in the release notes instead, since a release
it signs proves nothing.
