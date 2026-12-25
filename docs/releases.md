# Releases: checking and rebuilding them

Each release is signed, and anyone can rebuild its server and web app from
their source to the same bytes. That lets you check that those files are the
published source code and nothing else, and that the server and web app in
your image are the release's. `install.sh` and `moose update` check the
signature by themselves
([self-hosting.md](self-hosting.md#checking-what-you-run)). They install
releases from 0.9.0 on.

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
| `moose-age.tar.gz` | [age](https://age-encryption.org) 1.4.0, which encrypts backups and opens them, as it is in the image ([below](#the-copy-of-age)) |
| `moosed-linux-amd64` | the server alone, as it is in the image |
| `moose-web.tar.gz` | the web app alone, as it is in the image |
| `moose-web.files`, `moose-web.headers` | what a server of this release sends of the web app ([below](#what-a-server-sends-of-the-web-app)) |
| `moose-windows-x64.exe` | the desktop app's installer for Windows |
| `moose-linux-x64.AppImage`, `moose-linux-amd64.deb` | the desktop app for Linux: for any distribution, and for Debian and Ubuntu |
| `moose-android.apk` | the Android app, signed with its own key as well |

A release may hold more files. Each has its line in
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
of the release as in the changelog; `previous`, the version of the release
before it; `urgent yes` in one that servers should have sooner
([below](#an-urgent-release-and-one-taken-back)); and one `size` for each file,
in bytes, then the file's name, which has no space in it. Skip a line whose first word
you don't know: later releases may add some. `date` and `size` are there
since 0.9.0, `previous` since 0.10.0, `urgent` since 0.16.0.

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

### What a server sends of the web app

For a program that checks whether a server sends a release's web app, and
nothing else. Both files are UTF-8 text, there since 0.10.0.

`moose-web.files` has a line for each file: its SHA-256 in 64 hexadecimal
digits, two spaces, and its path, without a slash in front. A server sends
`assets/x.js` at `/assets/x.js`, and `index.html`, the page, at `/` and at
every path that is neither another file's, nor under `/assets/`, nor the
server's own, `/invite` for one. A file under `/assets/` may have compressed
copies beside it, which end in `.br` (since 0.11.0) and `.gz`. A program that
asks for the file and accepts Brotli (`br`) is sent the bytes of the first,
one that accepts only `gzip` those of the second, and any other the file's
own: look at each. Caddy compresses the rest on the way, so compare those once
unpacked.

`moose-web.headers` has a line for each header of each path, the page's
under `/`:

```
/ content-type: text/html
/assets/index-3f2a.js cache-control: public, max-age=31536000, immutable
```

It is the path, a space, the header's name in small letters, a colon, a space
and its value. A server of that release, installed as it comes, sends each of
them exactly so over HTTPS. In [private mode](self-hosting.md#private-mode)
it does so only for who came by its link. It sends others too, which say how
and when it was sent (`date`, `content-length`, `content-encoding`, `etag`, `vary` and the
like). None of those makes a browser load or open anything, as `refresh`,
`link`, `location`, `content-location` or a second `content-security-policy`
could: a server that sends one of these with a file isn't as it was released.

## Checking a release

From a checkout of the repository, with the release's files in a folder:

```sh
scripts/verify-release.sh path/to/release-files
```

It checks the signature on `SHA256SUMS` against `deploy/release-signers`
and each file against `SHA256SUMS`, and says which commit the release was
built from. It needs all of the release's files in the folder and no others.
A release before 0.10.0 has no
`moose-web.files`, `moose-web.headers` and `moose-age.tar.gz`, and the script
doesn't ask for them there. For a release before 0.9.0, use the script of
that release's tag. To check the tag:

```sh
git -c gpg.ssh.allowedSignersFile=deploy/release-signers tag -v vX.Y.Z
```

Take `deploy/release-signers` from a copy you trust (say, the tag you
checked before) rather than only from the release you are checking: a
release that changes the key is signed by the new key.

## Checking an app you downloaded

The desktop installers carry no signature of their own, so Windows warns that
their maker is unknown. `SHA256SUMS`, which the release key signs, vouches for
them and for the Android app. With the app's file, `SHA256SUMS`,
`SHA256SUMS.sig` and `deploy/release-signers` (from a copy you trust, as above)
in one folder, on Linux:

```sh
ssh-keygen -Y verify -f release-signers -I releases@moose -n moose-release -s SHA256SUMS.sig < SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
```

On Windows, in Command Prompt, the first command is the same; then compare
what this prints with the installer's line in `SHA256SUMS`:

```bat
certutil -hashfile moose-windows-x64.exe SHA256
```

The apps make these checks themselves before they install an update of their own
([record 0019](adr/0019-updates-that-install-themselves.md)): the desktop app
always, the Android app the signature from Android 13 on.

Google plans to let phones that have its services install only apps whose
developer registered with it. Moose isn't registered. Where a phone refuses the
app for that, Moose says so, and the version you have goes on
working.

Android checks by itself that an update is signed by the same key as the app
it replaces ([android/README.md](../android/README.md#install-and-update)).

## Rebuilding a release

```sh
scripts/verify-release.sh --rebuild path/to/release-files
```

This also builds the commit `RELEASE` names, with Docker, and checks that
the server, the web app and the server image come out as the same bytes,
and that the files from `deploy/` are the commit's. The apps aren't rebuilt:
their files differ from one build to the next. The build takes
only the commit's files (`git archive`), pins every base image by digest
(`deploy/Dockerfile`), installs locked dependencies, and takes every
timestamp from the commit, so any machine makes the same files. It needs
Docker with buildx, about 10 GB of disk and, on four cores, about half an
hour.

To check a running server against a release, compare the files inside
its image:

```sh
MOOSE_IMAGE=$(sudo docker inspect -f '{{.Image}}' moose-moosed-1)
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

## The copy of age

`moose-age.tar.gz` holds the two programs `age` and `age-keygen` and their
licence (BSD-3-Clause), byte for byte as in the archive their maker published.
`deploy/Dockerfile` takes that archive by its SHA-256. The one for 1.4.0 was
checked on 22 December 2026, for amd64 and arm64: the hashes are those its
release page gives, and its [Sigsum](https://www.sigsum.org) proofs are valid,
so its maker signed these files and that is on public record. To check again,
with Go installed:

```sh
u=https://github.com/FiloSottile/age/releases/download/v1.4.0/age-v1.4.0-linux-amd64.tar.gz
curl -fLO "$u" && curl -fLO "$u.proof"
printf '%s\n' \
  'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIM1WpnEswJLPzvXJDiswowy48U+G+G1kmgwUE2eaRHZG' \
  'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAz2WM5CyPLqiNjk7CLl4roDXwKhQ0QExXLebukZEZFS' > age-keys
go run sigsum.org/sigsum-go/cmd/sigsum-verify@v0.13.1 -k age-keys -P sigsum-generic-2025-1 \
  "${u##*/}.proof" < "${u##*/}" && sha256sum "${u##*/}"
```

The keys are those in age's own
[SIGSUM.md](https://github.com/FiloSottile/age/blob/v1.4.0/SIGSUM.md). Whoever
moves the Dockerfile to another version does this first, for both archives,
and changes the version and date here.

## Making a release (maintainers)

Before that, where the release takes a new Electron, or Android's WebView has a
new major version: read again when Chromium deletes what pages stored as a disk
fills up. The Android app goes by that rule (`Room.java`, and
[android/README.md](../android/README.md) under "Room on the phone"). Run
`RoomOnPhoneTest` on an emulator, and change both if the rule did.

1. On `main`, a release commit sets the version (Cargo.toml, desktop,
   Android with a higher `versionCode`, `sdk/bot`, `OWN_VERSION` in
   `deploy/install.sh`) and dates the changelog's section. The fuzz targets'
   lock file follows the new `Cargo.lock`:

   ```sh
   cp Cargo.lock fuzz/Cargo.lock
   cargo metadata --manifest-path fuzz/Cargo.toml --format-version 1 >/dev/null
   ```

   Push it.
2. On the machine holding the private half of the key in
   `deploy/release-signers`, which needs what `scripts/check.sh` needs and
   no Moose server on it. The apps also need wine (on Ubuntu,
   `dpkg --add-architecture i386`, then the packages `wine` and
   `wine32:i386`) and the Android key set
   ([android/README.md](../android/README.md#release-builds)):

   ```sh
   git switch --detach <release commit>
   scripts/release.sh vX.Y.Z path/to/key
   git push origin vX.Y.Z
   ```

   Without a path, the script looks for the key at `~/.ssh/moose-release`.
   It stops unless the commit is on `main` at GitHub, the versions agree,
   Android's `versionCode` is above the last release's, what the apps need
   is there (`scripts/release-apps.sh --check`; the Android key has to be
   the kept one), the changelog has a dated section for it, and every check
   passes (`scripts/check.sh`). Then it builds the files into
   `dist/release/vX.Y.Z/`, checks that the image starts, signs `SHA256SUMS`
   and makes the signed tag.
3. Try it on a machine without a server, as a new owner would, with a name
   that points at that machine: copy the folder there and run
   `sudo MOOSE_RELEASE=<folder> sh <folder>/install.sh <name>`. Open the link
   it prints and send a message. Don't publish a release that wasn't
   installed once.
4. Open what people will get. Install `moose-android.apk` on a phone, over
   the last release if there is one, and `moose-windows-x64.exe` on Windows. In
   each, open the app, sign in and send a message. No check does this: they run
   the desktop app on Linux only, and build the Android app without opening it.
5. From 0.16 on, apps and servers install this by themselves, three days after
   they first see it; on Windows the app downloads it then and asks. To stop a release, delete it and its files from the page
   within that time: a newer one alone doesn't stop it.
   Files somebody kept can still be offered again: publish a newer version soon.
   Publish every file in that folder on the tag's GitHub release, with the
   changelog's section as its notes, and mark it as the latest release.
   Never publish other files under a version that was published: make a new
   version.
6. Rebuild on a second machine with `scripts/verify-release.sh --rebuild`
   before announcing it, so a release that doesn't reproduce is caught by
   its maker.

### An urgent release, and one taken back

Servers that install new versions at night wait 3 days from when they first see
one, so that a fault can still be mended. For a weakness that is being used, or
will be once it is known, make the release with `scripts/release.sh --urgent
vX.Y.Z`: they then wait 1 day. A server may see only the newest release of a
day, so mark any release within 3 days after an urgent one as well.

To take one back, delete the release and its files from the page. Publishing a
newer one isn't enough: each version waits for itself, and is installed when
its time comes. A server asks for it each night at its own address, and lets
it go once the page answers that it isn't there. One that was installed
already stays; for those, publish a newer version.

The image is put together from the `release` stage of `deploy/Dockerfile`,
the one `docker build` makes by default. Its `moosed` and web files are the
ones released beside it.

## If a release is refused

`moose update` stops, with nothing changed, when what the page offers isn't
what it should be:

- **A file isn't the one that was signed.** It differs, or it is longer than
  the release says. A download can go wrong: run the update again. If it stays
  so, the file on the page was changed.
- **The release isn't signed with a key this server trusts.** It was changed,
  or the release key was replaced while your server missed the releases in
  between. First ask people you know who run a server, or the maintainers by a
  way that isn't the repository, whether the key was replaced and why: whoever
  changed the release may have changed this file too. **If the old key leaked,
  take nothing it signed,** and replace the script by hand
  ([below](#replacing-the-release-key-maintainers)). If it was replaced in
  good order, update first to the release that brought the new key, which the
  old one signed, with its version in place of 0.9.5:
  `sudo MOOSE_RELEASE=https://github.com/commvnist/Moose/releases/download/v0.9.5 moose update`.
  If it is refused too, don't go around it with an install script or a key
  from the same page.
- **The release is older than one that has run here.** The page was changed,
  or a release was withdrawn. After a rollback that counts too: wait for a
  release newer than the one you went back from.

Your server runs on as it was. If something on the page was changed, report
it as [SECURITY.md](../SECURITY.md) says.

## Replacing the release key (maintainers)

Servers trust the keys named in the install script they have, so a new key
has to reach them under the old one:

1. Add the new key's line beside the old one, in `deploy/release-signers` and
   in `SIGNERS` in `deploy/install.sh`. `release.sh` stops if the two differ.
2. Release that, signed with the old key. Servers that update now trust both
   keys. Name this release in the changelog as the one that brings the new
   key, and keep its files published for good: servers that missed it have
   to go through it.
3. Go on signing with the old key for a few months, so that few servers miss
   it. Then sign with the new one, and take the old line out of both files in
   the first release signed so.

**If the old key is lost,** nothing can be signed that installed servers
take, and **if someone else may have it,** a release it signs proves nothing.
In both cases, put only the new key in both files, release, and announce
through every channel you have, not only the repository, that each owner has
to replace the script by hand: download the new `install.sh`, check it
against the new key's fingerprint from that announcement
([how](self-hosting.md#checking-what-you-run)), and run
`sudo sh install.sh update`. An exposed key can be used against servers until
their owners have done that. A server that a rollback holds at its version
stays on it, and still gets the new script. To see which keys a server
trusts: `grep '^releases@moose' /opt/moose/install.sh`.

**What the old key signed** is refused once a server no longer trusts it. That
matters where a `rollback`, or a restore on a new machine, needs the image of
such a release and it's no longer there: it stops, with the message about the
key, though nobody changed anything. The server runs on as it was, and a
restore works with `--releases`, which takes the newest release.
