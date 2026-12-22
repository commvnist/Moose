# Releases: checking and rebuilding them

**No signed release is published yet.** Until one is, build the server from
source ([self-hosting.md](self-hosting.md#install)). This page says what a
release will hold and how to check it.

Each release is signed, and anyone can rebuild it from its source to the same
bytes. That lets you check that a release's files are the published source
code and nothing else, and that the server and web app in your image are the
release's.

## What a release holds

A release `vX.Y.Z` is a git tag and these files, attached to the GitHub
release of that tag and made by `scripts/release.sh`:

| File | What it is |
| --- | --- |
| `RELEASE` | the version, the commit, the date, and the size of each file below |
| `SHA256SUMS` | the SHA-256 of `RELEASE` and of each file below |
| `SHA256SUMS.sig` | `SHA256SUMS` signed with the release key |
| `moose-image-linux-amd64.tar.gz` | the server image, for `docker load`: what a server downloads |
| `install.sh`, `compose.yaml`, `Caddyfile`, `livekit.yaml`, `after-restore.sql` | what installs a server and runs it, from `deploy/` |
| `moosed-linux-amd64` | the server alone, as it is in the image |
| `moose-web.tar.gz` | the web app alone, as it is in the image |

A release may hold more files, such as apps. Each has its line in
`SHA256SUMS` and `RELEASE`, and a file without one isn't part of the release.

The release key is an Ed25519 SSH key. Its public half is in
[`deploy/release-signers`](../deploy/release-signers), which is how
`ssh-keygen` and git know it. The tag is signed with the same key.

### The format of `RELEASE`

`RELEASE` is the one place that says which version a release is. For a
program that looks for a newer one, the newest is always at
`https://github.com/commvnist/Moose/releases/latest/download/RELEASE`, and
`SHA256SUMS` and `SHA256SUMS.sig` beside it. A file of a release that is
known by its version is at
`https://github.com/commvnist/Moose/releases/download/vX.Y.Z/<file>`.

```
Moose v0.9.0
commit 5f0c…64 hexadecimal digits…
date 2026-12-28
size 48112345 moose-image-linux-amd64.tar.gz
size 98765 install.sh
```

It is UTF-8 text whose lines end in a line feed. The first is `Moose v` and
the version: three numbers with dots between, compared number by number.
Each other line is a word, a space and the rest: `commit`; `date`, the day
of the release as in the changelog; and one `size` for each file, in bytes,
then the file's name, which has no space in it. Skip a line whose first word
you don't know: later releases may add some. `date` and `size` are there
since 0.9.0.

Before using any of it, check in this order, and use nothing if one fails:

1. `SHA256SUMS.sig` is a signature of `SHA256SUMS`, byte for byte, by a key
   you trust. It is what `ssh-keygen -Y sign` makes (the format is OpenSSH's
   PROTOCOL.sshsig), with the namespace `moose-release`. The key comes from
   what you have already, never from the release.
2. The SHA-256 of `RELEASE` is the one `SHA256SUMS` gives. Its lines are the
   hash in 64 hexadecimal digits, two spaces, and the file's name.
3. The version is newer than yours. An old release is signed too, so whoever
   controls the page can offer it again.
4. The SHA-256 of each file you take is the one `SHA256SUMS` gives.

## Checking a release

From a checkout of the repository, with the release's files in a folder:

```sh
scripts/verify-release.sh path/to/release-files
```

It checks the signature on `SHA256SUMS` against `deploy/release-signers`
and each file against `SHA256SUMS`, and says which commit the release was
built from. It needs all of the release's files in the folder and no others.
For a release before 0.9.0, use the script of that release's tag. To check
the tag:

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
the server, the web app and the server image come out as the same bytes,
and that the files from `deploy/` are the commit's. The build takes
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
3. Publish every file in that folder on the tag's GitHub release, with the
   changelog's section as its notes, and mark it as the latest release.
   Never publish other files under a version that was published: make a new
   version.
4. Rebuild on a second machine with `scripts/verify-release.sh --rebuild`
   before announcing it, so a release that doesn't reproduce is caught by
   its maker.

The image is put together from the `release` stage of `deploy/Dockerfile`,
the one `docker build` makes by default. Its `moosed` and web files are the
ones released beside it.

To replace the release key, list the new key in `deploy/release-signers`
and publish one last release signed by the old key that carries the
change, so people who trust the old key learn the new one from it. If the
old key was exposed, say so in the release notes instead, since a release
it signs proves nothing.
