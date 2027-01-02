# Releases: checking and rebuilding them

Each release is signed, and anyone can rebuild its server, its web app and
its apps from their source to the same bytes. That lets you check that those
files are the published source code and nothing else, and that the server and
web app in your image are the release's. `install.sh` and `moose update` check
the signature by themselves
([self-hosting.md](self-hosting.md#checking-what-you-run)).

## What a release holds

A release `vX.Y.Z` is a git tag and these files, attached to the GitHub
release of that tag and made by `scripts/release.sh`:

| File | What it is |
| --- | --- |
| `RELEASE` | the version, the commit, the date, and the size of each file below |
| `SHA256SUMS` | the SHA-256 of `RELEASE` and of each file below |
| `SHA256SUMS.sig` | `SHA256SUMS` signed with the release key |
| `RELEASES` | all releases before this one ([below](#the-list-of-all-releases)) |
| `moose-image-linux-amd64.tar.gz` | the server image, for `docker load`: what a server downloads |
| `install.sh`, `compose.yaml`, `Caddyfile`, `livekit.yaml` | what installs a server and runs it, from `deploy/` |
| `moose-host-linux-amd64` | the program that `install.sh` starts: it installs, updates and looks after a server |
| `moose-age.tar.gz` | [age](https://age-encryption.org) 1.4.0, which encrypts backups and opens them, as it is in the image ([below](#the-copy-of-age)) |
| `moosed-linux-amd64` | the server alone, as it is in the image |
| `moose-bot-linux-amd64` | the program that runs a [bot](bots.md), for Linux on x86-64 |
| `moose-web.tar.gz` | the web app alone, as it is in the image |
| `moose-web.files`, `moose-web.headers` | what a server of this release sends of the web app ([below](#what-a-server-sends-of-the-web-app)) |
| `moose-windows-x64.exe` | the desktop app's installer for Windows |
| `moose-linux-x64.AppImage`, `moose-linux-amd64.deb` | the desktop app for Linux: for any distribution, and for Debian and Ubuntu |
| `moose-android.apk` | the Android app, signed with its own key as well |
| `moose-apps.tools` | which versions of the tools made the four apps ([below](#rebuilding-the-apps)) |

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
Moose v0.17.2
commit 5f0c…64 hexadecimal digits…
date 2026-12-28
previous 0.17.1
back-to 0.17.0
size 48112345 moose-image-linux-amd64.tar.gz
size 98765 install.sh
```

It is UTF-8 text whose lines end in a line feed. The first is `Moose v` and
the version: three numbers with dots between, compared number by number.
Each other line is a word, a space and the rest: `commit`; `date`, the day
of the release as in the changelog; `previous`, the version of the release
before it; `back-to`, the lowest version that can use the database as this one
leaves it ([below](#what-a-server-can-go-back-to)); `log`, the number and the SHA-256 of the last line in `RELEASES`;
`urgent yes` in one that servers should have sooner
([below](#an-urgent-release-and-one-taken-back)); and one `size` for each file,
in bytes, then the file's name, which has no space in it. Skip a line whose first word
you don't know: later releases may add some.

Before using any of it, check in this order, and use nothing if one fails:

1. `SHA256SUMS.sig` is a signature of `SHA256SUMS`, byte for byte, by a key
   you trust. It is what `ssh-keygen -Y sign` makes (the format is OpenSSH's
   PROTOCOL.sshsig), with the namespace `moose-release`. The key comes from
   what you have already, never from the release.
2. The SHA-256 of `RELEASE` is the one `SHA256SUMS` gives. Its lines are the
   hash in 64 hexadecimal digits, two spaces, and the file's name.
3. The version is newer than yours. An old release is signed too, so whoever
   controls the page can offer it again.
4. It goes on from the releases you saw
   ([the list of all releases](#the-list-of-all-releases)).
5. The SHA-256 of each file you take is the one `SHA256SUMS` gives.

### What a server can go back to

`sudo moose rollback` runs the version before on today's database. It does so
only if that version is not below what `back-to` says in the release that runs
now. Else it says so, and only `rollback --with-data` is left, which puts a backup
of the version before back and loses what was written since. A release without
that line can be gone back from to any version.

The number is in [`deploy/back-to`](../deploy/back-to). Whoever adds a migration
that the version before can't work with, such as one that takes away a column it
reads, sets it to the version being made, in the same commit. `release.sh` puts it
into `RELEASE`, and stops if the file doesn't name one version or names one above
the release.

### The list of all releases

Whoever holds the release key could sign a second release and give it to one
server or one person alone. So each release names all before it, in
`RELEASES`, which is also at the root of the repository:

```
Moose releases, oldest first: number, version, date, SHA-256 of its SHA256SUMS, SHA-256 of the line before
1 1.2.0 2027-01-20 3f5a…64 hexadecimal digits… 6939…64 hexadecimal digits…
2 1.2.1 2027-01-27 90be…64 hexadecimal digits… c41d…64 hexadecimal digits…
```

It is UTF-8 text, one line for each release, with one space between its words
and a line feed at its end. The first line says what it is, and counts as
number 0. The SHA-256 of a line is that of its bytes with the line feed:
`tail -n 1 RELEASES | sha256sum`.

A release can't name its own sum, so its list ends with the release before
it, and its `RELEASE` says `log`, then the number and the SHA-256 of that last
line. Its own line follows from that: the next number, its version, its date,
the SHA-256 of its `SHA256SUMS`, and the SHA-256 that `log` gives. The next release
brings it. So a changed line changes all after it, and every release signs the
whole list before it.

Servers run by `moose-host`, the desktop app and the Android app remember the
last 20 lines they saw, and take a release only if its list goes on from those,
or it is one of them: then the newest was taken back. Any other hides one that
they saw. They also look whether the version they run is in the newest release's
list, and say so if it is missing there for a week. `install.sh` doesn't look at the
list.

**Keep a copy of `RELEASES`, and compare it with other people's.** Of two
copies, one has to be the beginning of the other. If they part, a release was made for
someone alone: tell the others, and report it as
[SECURITY.md](../SECURITY.md) says. On a server that `moose-host` runs,
`sudo moose releases` prints the number and the
SHA-256 of the newest line it saw, for the same purpose.

### What a server sends of the web app

For a program that checks whether a server sends a release's web app, and
nothing else. Both files are UTF-8 text.

`moose-web.files` has a line for each file: its SHA-256 in 64 hexadecimal
digits, two spaces, and its path, without a slash in front. A server sends
`assets/x.js` at `/assets/x.js`, and `index.html`, the page, at `/` and at
every path that is neither another file's, nor under `/assets/`, nor the
server's own, `/invite` for one. A file under `/assets/` may have compressed
copies beside it, which end in `.br` and `.gz`. A program that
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
and each file against `SHA256SUMS`, compares its list of releases with
`RELEASES` in your checkout, and says which commit the release was
built from. It needs all of the release's files in the folder and no others.
To check the tag:

```sh
git -c gpg.ssh.allowedSignersFile=deploy/release-signers tag -v vX.Y.Z
```

Take `deploy/release-signers` from a copy you trust (say, the tag you
checked before) rather than only from the release you are checking: a
release that changes the key is signed by the new key.

## Checking an app you downloaded

The desktop installers carry no signature of their own, so Windows warns that
their maker is unknown. `SHA256SUMS`, which the release key signs, vouches for
them, for the Android app and for the bot program. With the file, `SHA256SUMS`,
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
([record 0019](adr/0019-updates-that-install-themselves.md)).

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

This also builds the commit `RELEASE` names and checks that the server, the
web app, the server image and the apps come out as the same bytes, and that
the files from `deploy/` are the commit's. It says so of each file, and ends
with an error if one differs or wasn't compared. `--rebuild-server` leaves out
the apps, which need more than Docker, and says that it did.

The server's build takes only the commit's files (`git archive`), pins every
base image by digest (`deploy/Dockerfile`), installs locked dependencies, and
takes every timestamp from the commit, so any machine makes the same files. It
needs Docker with buildx, about 10 GB of disk and, on four cores, about half
an hour.

### Rebuilding the apps

| File | What is compared |
| --- | --- |
| `moose-linux-x64.AppImage`, `moose-linux-amd64.deb`, `moose-windows-x64.exe` | the whole file |
| `moose-android.apk` | all but its signature, which only whoever has the Android key can make. That block is taken out of both files, and the rest has to be the same byte for byte. If the block holds anything besides signatures, the app doesn't count as the same |

The apps aren't built in a container with fixed tools, as the server is, but
with those of your machine: on Ubuntu 24.04, what `scripts/check.sh` needs for
the apps, the Android SDK, and `wine` with `wine32:i386`. You need no key.
Another version of a tool may make other bytes of the same source. So each release says in
`moose-apps.tools` what made it, and the check names the tools in which your
machine differs. If a file differs and the tools do too, install those versions
and try again before you think ill of the release.

It was tried on one machine: builds in folders of other names, one after
another, with other numbers of processors, languages, time zones, home
folders and users, gave the same files. Another machine is still to show it.

To build and compare by hand:

```sh
scripts/release-apps.sh --to-compare vX.Y.Z my-build
node scripts/same-apps.mjs path/to/release-files my-build
```

Releases up to 0.19.0 can't be compared so: their apps hold the time they were
built, and the Android app a list of its libraries that only Google can read.

### Checking a running server

To check a running server against a release, compare the files inside
its image:

```sh
image=$(sudo docker inspect -f '{{.Image}}' moose-moosed-1)
id=$(sudo docker create "$image")
sudo docker cp "$id:/usr/local/bin/moosed" - | tar -xO | sha256sum
sudo docker rm "$id"
```

The hash must equal `moosed-linux-amd64`'s in `SHA256SUMS`. To check
the web app the image serves against the release's:

```sh
mkdir web-release web-image
tar -xzf moose-web.tar.gz -C web-release
id=$(sudo docker create "$image")
sudo docker cp "$id:/usr/share/moose/web/." web-image
sudo docker rm "$id"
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
   `deploy/install.sh`) and dates the changelog's section. Below 1.0 the
   second number rises when a release brings something new, or when apps or
   servers of the one before can't follow all of it; else the third.
   Look at the migrations since the last release: if the version before can't work
   with one of them, [`deploy/back-to`](#what-a-server-can-go-back-to) names this
   version.
   The fuzz targets' lock file follows the new `Cargo.lock`:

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
   `sudo MOOSE_SOURCE=<folder> sh <folder>/install.sh <name>`. Open the link
   it prints and send a message. Don't publish a release that wasn't
   installed once.
4. Open what people will get. Install `moose-android.apk` on a phone, over
   the last release if there is one, and `moose-windows-x64.exe` on Windows. In
   each, open the app, sign in and send a message. No check does this: they run
   the desktop app on Linux only, and build the Android app without opening it.
5. Publish every file in that folder on the tag's GitHub release, with the
   changelog's section as its notes, and mark it as the latest release.
   Never publish other files under a version that was published: make a new
   version. Apps and servers that may do so install it three days after they
   first see it. Until then it can be
   [taken back](#an-urgent-release-and-one-taken-back).
6. Once it is published, add its line to `RELEASES` on `main`, from the files
   that were published:

   ```sh
   scripts/release-log.sh dist/release/vX.Y.Z
   git commit -m "chore(release): list vX.Y.Z" RELEASES
   ```

   `release.sh` makes no other release before that. A version that was
   tagged gets its line also where it was never published or was taken back,
   and no line is ever changed or taken out: everybody who saw it would refuse
   all later releases.
7. Rebuild on a second machine with `scripts/verify-release.sh --rebuild`,
   with the tools `moose-apps.tools` names, before announcing it, so a
   release that doesn't reproduce is caught by its maker.

### An urgent release, and one taken back

Servers that install new versions at night, and apps that get their own updates,
wait 3 days from when they first see one, so that a fault can still be mended.
For a weakness that is being used, or will be once it is known, make the release
with `scripts/release.sh --urgent vX.Y.Z`: they then wait 1 day. A server may see only the newest release of a
day, so mark any release within 3 days after an urgent one as well.

To take one back, delete the release and its files from the page. Publishing a
newer one isn't enough: each version waits for itself, and is installed when
its time comes. A server asks for it each night at its own address, and lets
it go once the page answers that it isn't there. Publish a newer version soon
all the same: one that was installed already stays, and files somebody kept can
be offered again.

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
  take nothing it signed,** and replace `moose-host` by hand
  ([below](#replacing-the-release-key-maintainers)). If it was replaced in
  good order, update first to the release that brought the new key, which the
  old one signed, with its version in place of 0.17.2:
  `sudo moose set MOOSE_SOURCE=https://github.com/commvnist/Moose/releases/download/v0.17.2`,
  then `sudo moose update`.
  If it is refused too, don't go around it with an install script or a key
  from the same page.
- **The release hides another.** Its list of all releases doesn't go on from
  what was seen here. Don't install it. The message names the number of the line
  that differs and both SHA-256 sums. Compare them with other people's copies
  of `RELEASES`: what most have is the true one. If that is the one you saw first, a
  false release is on the page now. If not, you were given a false one before:
  on a server that `moose-host` runs, look into what it did, then run `sudo moose releases forget`, and
  it goes by what it sees next. In an app, install the true version by hand.
- **The version that runs isn't among the releases.** It was missing in the
  newest release's list for a week. Either it was taken back, and a newer
  version mends that, or it was made for you alone: compare as above.
- **The release is older than one that has run here.** The page was changed,
  or a release was withdrawn. After a rollback that counts too: wait for a
  release newer than the one you went back from.

Your server runs on as it was. If something on the page was changed, report
it as [SECURITY.md](../SECURITY.md) says.

## Asking for a second signature (maintainers)

All that checks releases can ask for the signatures of two keys, so that one
stolen key signs nothing. It is off: `# Needed: 1` in `deploy/release-signers`.
`release.sh`, `verify-release.sh`, `install.sh`, `moose-host` and the apps
each read that line, or the same one in `SIGNERS`, and take nothing without it.

To switch it on, make one commit before a release:

1. Add the second key's line below the first one's, in `deploy/release-signers`
   and in `SIGNERS` in `deploy/install.sh`. The first line stays the key that
   has signed until now.
2. Change `# Needed: 1` to `# Needed: 2` in both.

The release made from that commit is the first with two signatures. Who has the
one before it checks `SHA256SUMS.sig` alone, by the first key; what it brings
checks both. From then on a release is made in two steps:

```sh
scripts/release.sh vX.Y.Z path/to/first-key
```

builds it, signs it as `SHA256SUMS.sig` and stops. Take `SHA256SUMS` to where
the second key is and sign it there:

```sh
ssh-keygen -Y sign -f path/to/second-key -n moose-release SHA256SUMS
```

Put the `SHA256SUMS.sig` this writes into `dist/release/vX.Y.Z/` as
`SHA256SUMS.sig2`. Then

```sh
scripts/release.sh --second vX.Y.Z path/to/first-key
```

checks both and makes the tag. Publish both signatures. To check a file by
hand, check each signature, and that the two name different keys.

A release from before has one signature. `moose-host` still goes back to one that it
knows from the list of all releases. `install.sh` takes
none that is older than itself.

## Replacing the release key (maintainers)

Servers trust the keys in the `moose-host` they have, so a new key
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
to replace `moose-host` by hand: download the new `moose-host-linux-amd64`, check it
against the new key's fingerprint from that announcement
([how](self-hosting.md#checking-what-you-run)), and run
`sudo install -m 0755 moose-host-linux-amd64 /opt/moose/bin/moose-host`, then
`sudo moose update`. Name the SHA-256 of that file in the announcement too. An exposed key can be used against servers until
their owners have done that. A server that a rollback holds at its version
stays on it until `sudo moose update --newest`.

**What the old key signed** is refused once a server no longer trusts it. That
matters where `rollback --with-data` has to fetch such a release again: it stops,
with the message about the key, though nobody changed anything. The server runs
on as it was. The version right before is still on the machine, so a plain
`rollback` needs nothing from the page.
