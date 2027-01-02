# Moose

A home for your people, kept private.

Moose is a self-hostable voice and text chat
platform in which every message, file and call is end-to-end encrypted:
the people who run a server can't read or hear what its members say.
Anyone with a Linux machine and a domain name can run a server with one
command, and one account can join any number of servers run by different
people.

It has a web app, a desktop app (Windows, macOS and Linux, built with
Electron) and an Android app (built with Capacitor). The server, `moosed`,
is written in Rust and runs beside PostgreSQL, LiveKit (for calls) and
Caddy (for HTTPS).

## Features

- **An account on each server you use.** An account belongs to the server it
  was made on. An invite of another server makes you one there, and the desktop
  and Android apps list your servers side by side.
- **Communities.** Text and voice channels, forum and library channels,
  categories that group them, roles, per-channel permissions by role and
  member, and a member list grouped by role that shows who is online.
- **Libraries.** A lasting place for releases and documents, with versions.
  A release has a name, notes and up to 100 files, of up to 2,000 MB each;
  a document gets a new number with each upload. Each file shows its SHA-256.
  The server's owner can change both limits.
- **Forums.** Posts can be tagged, pinned, closed and marked solved, sorted
  by latest activity or newest, and their titles changed.
- **Polls.** A question with up to 10 options, in any channel or
  conversation; everyone there sees who voted for what.
- **Messages.** Replies, reactions and edits; formatting (bold, italic,
  spoilers, code, quotes, lists); custom emoji; @mentions of members and
  roles; pinned messages and threads; link previews, if the sender turns them
  on, made by their desktop app, so readers never fetch the link. Search finds messages on
  your own device, from an encrypted index the server never sees.
- **Notifications.** Unread and mention badges, and notifications for
  direct messages, groups and mentions. They also come with the app closed:
  on the website through the browser, in the Android app over its own
  connection to your server. The desktop app shows them only while it runs. The push that wakes
  a device carries no message. The level of each channel, mutes and the threads
  you chose to follow hold with the app closed too.
- **Deleting.** Your own messages go from the server and, as they connect,
  from everyone's devices; what someone kept elsewhere stays theirs.
- **Moderation.** Invite links with an optional expiry and use limit, kick,
  ban, timeout, deleting others' messages, and an audit log. Automod rules
  and slow mode, verification levels for new members, reports to
  moderators, limits on how much one member sends in an hour, and signed
  sending for a channel that is misused, all without the server reading
  messages.
- **Bots.** Bots are members with keys of their own, so they read and post
  encrypted messages only in the channels they are granted; a script or a
  monitoring tool posts through one with `moose-bot post`. See
  [docs/bots.md](docs/bots.md).
- **Friends.** Add a friend by their friend link, or from a community or group
  you are both in, then message them and call them. Group
  conversations hold up to 10 people, who can each rename the group, add
  friends and leave; a friend added can read what was written before.
  Verify a contact by a safety number you both see the same.
- **Calls.** Voice and camera calls in voice channels and in conversations,
  with a ring for people not yet in the call. Share your screen, with its
  sound where the system allows, from the website and the desktop app.
  Noise suppression (the browser's own, or RNNoise run on your device);
  voice activity or push to talk; a mute key, which works with the desktop
  app in the background; your own volume for each person, up to 200%, or
  mute them for you alone; your choice of microphone, speaker and camera,
  with a microphone test; voice sent at 96 or 128 kbps, or at 24 to save data; screens shared
  at up to 1080p and 60 frames a second, or at their own size. Each person
  shows when they're muted and how good their connection is, and a call
  that drops reconnects by itself.
- **Files.** Attach files of up to 100 MB (the server's owner can change the
  limit); images show in the message. For photos, videos and recordings a box,
  ticked unless you untick it, removes hidden data such as the place and time;
  a file it can't be removed from can go as it is without unticking the box for
  the others. Large files are uploaded piece by piece and saved straight to
  the disk. Files in a library are published as they are. Songs (MP3, FLAC)
  keep their title, artist, album, track number and cover.
- **Sign-up in one step.** A new user opens an invite link, types a display
  name and chooses a password. A server's owner can also let anyone sign up
  without an invite.
- **Profiles and statuses.** A picture and a description, end-to-end
  encrypted: only people who read your messages can see them. Be online,
  away, not to be disturbed or offline on all your devices at once, with a
  message that clears by itself. The name you
  go by can change too; the server can't read it.
- **Devices and recovery.** Sign in on another device with your
  password and account code, or link one by QR code from a signed-in device.
  Take a lost device off with your password or your recovery key: your account
  gets new keys, and what that device holds opens nothing of what comes after.
  Change the password and replace the recovery key. The app asks now and then whether you still have your recovery key.
- **One page for privacy and security.** Its first line says that you're
  protected, or names the one thing to do. "Make this stricter" there lists
  what people at higher risk can hold tighter, each choice with its cost.
- **Device lock.** Lock what a device keeps with a PIN or a password, and on
  Android open it with your fingerprint or face.
  With remote wipe on, the device also needs your server to unlock,
  so removing it from your account, or 10 wrong tries, leaves its data
  unopenable.
- **Offline start.** The web app opens with no network from its saved state.

## Install a server

You need a Linux server with systemd, Docker 25 or later (with the Compose
plugin) and `curl`, and a domain name whose DNS record points at the server. Ports 80 and 443
must be open, and TCP 7881 and UDP 7882 for calls.

```sh
curl -fLO https://github.com/commvnist/Moose/releases/latest/download/install.sh
sudo sh install.sh chat.example.org
```

This downloads about 260 MB: the newest release and the programs it runs
beside. Releases are signed, and the script uses only what is. To check the
script itself first, see
[Checking what you run](docs/self-hosting.md#checking-what-you-run); to run
your own build instead, see
[Building it yourself](docs/self-hosting.md#building-it-yourself).

It checks that `chat.example.org` reaches this machine and that the
ports are free, and shows you the key that opens the server's backups. Save that
key somewhere else, and paste it back. Then it starts the server with an
HTTPS certificate, and prints a link. Open that link to become the server's
owner. If something is missing (Docker, DNS, a free port), it says what and
stops before starting anything.

The server backs itself up each hour, encrypted. To update:
`sudo moose update` ([Updating](docs/self-hosting.md#updating)).

The [hosting guide](docs/self-hosting.md) goes by task: what you need before
you start, day to day, backups and a new machine, what to do when something
is wrong, and every setting.

## Use the apps

- **Web.** Every server serves the web app at its own address, such as
  `https://chat.example.org`.
  - As the server's owner, open the link the install printed, then name
    your community and yourself. **Invite people** gives you a link that
    works for 7 days; **Options** has others, also one that doesn't expire.
  - As a new user, open an invite link, type what people should call you,
    and choose a password. Your account is on that server. On a server whose owner turned on open sign-up,
    **Create an account** on its front page does the same with no invite.
  - **Settings** (the gear beside your name, or your picture at the top on a
    phone) edits your profile. **Privacy and security** there shows where
    you're signed in and how you get back in.
  - Have an account on another server? It doesn't count here: make one of its
    own, with a password of its own.
  - Rather use the desktop or Android app? The invite page offers the one for
    your system, from this project's releases, and opens the invite in it.
  - Add a friend by their friend link under **Home**. Both of you need an account on
    the same server. **Add a server** takes an invite; one of another server
    opens that server's page, where you make an account.
- **Desktop.** On first start, type your server's name (`chat.example`) to
  sign in to an account you have, or paste an invite link or your server's
  setup link. **File › Open a Server or Link…** adds another or takes one off
  the list, and the **File** menu and the list
  at the left switch between servers. See
  [desktop/README.md](desktop/README.md).
- **Android.** On first start, type your server's name to sign in to an
  account you have, paste an invite link or your server's setup link, or
  share an invite link to Moose from another app. Long-press the
  app icon for **Servers and invites**, where you also take a server off the
  list. See [android/README.md](android/README.md).

On Android, on Windows and as an AppImage the app can get its own updates, if
you let it
([record 0019](docs/adr/0019-updates-that-install-themselves.md)). Each release
has both, except for macOS; their READMEs say how to install them, and how to
build them from source.

## What Moose can't do

What to know before you choose Moose, and while you use it. What only matters
to whoever runs a server is in the [hosting guide](docs/self-hosting.md).

**Your account**

- **Nobody else can make you a recovery key,** whoever runs your server
  included. You can: with your old one it counts at once, with your password
  alone after 7 days, and until then all your devices tell you so. If you forgot your password or didn't keep its account code, have
  no signed-in device and no recovery key, the account is lost.
  Keep the password, its account code and the recovery key outside your
  devices. The account code changes with each new password or recovery key and
  each removal of a device: keep the new one.
- **A sign-in lasts while you use it.** A device you don't open for 180 days
  is signed out. One that was removed is signed out at once.
- **Removing a device needs your password or your recovery key.** Without
  either, nobody can take a lost one off.
- **A removed device keeps what it had,** if it never connects again: the
  messages on it, and the lists your account had until then.
- **An account can't move.** If its server is gone for good, so is the account:
  make a new one on another server and add your friends there again.
- **People on two servers don't reach each other.** Who wants to write with
  somebody, or join their community, needs an account on that server.

**Messages**

- **What others received, they can keep:** with a screenshot, a saved file or
  a changed app. Deleting and disappearing messages can't reach that, nor
  backups of the server.
- **Hidden data stays in some files,** such as who wrote a PDF or Office file,
  or where a raw camera file was made. It goes to everyone in the chat, though
  not to the server; Moose notes it by such a file before you send it. It
  removes it from photos (JPEG, PNG, WebP, GIF, HEIC, AVIF, TIFF, JPEG XL),
  videos (MP4, MOV, WebM, MKV) and sound (MP3, M4A, AAC, WAV, FLAC, and Ogg
  with Opus, Vorbis or Theora), but not from files inside a ZIP file, nor what
  can be seen or heard in them. An MP3 or FLAC that has both a title and an
  artist in its tag (ID3 or Vorbis comments), and doesn't look like a recording
  somebody made, keeps those, its album, track number, cover (JPEG or PNG of up
  to 10 MB) and file name; "Remove hidden data from songs too" takes them as well.
- **Some older messages may not open** where Read Message History is off:
  those written while your device was away, if meanwhile people joined or a
  channel's access was changed, or if the app was closed before it had used
  the keys it was sent. Turning Read Message History on lets other members'
  devices give those keys back. What was written while devices were apart in the
  encryption comes back by itself for those who were there, once
  somebody who has the key opens the app.
- **Link previews** are made only in the desktop app, once you turn them on.

**Being reached**

- **The Android app stays connected to notify you while it is closed.** Android
  shows a notification for that, which you can hide. It uses some battery, and
  your server sees the phone's network address all day, and so roughly where it
  is. Some phones end such connections to save power: Moose asks to be left alone
  there. You can have an app such as ntfy deliver them instead. A notification
  stays there until you open Moose, also if you read the message on another
  device.
- **"Appear offline" hides your status, not what you do.** Who sees you write,
  react or join a call knows that you are there. The servers know it too.
- **A phone with Android 15 or newer shows you as offline** a few seconds
  after you leave the app, unless you are in a call.
- **"Away" goes by your use of Moose alone** on the website, and in the desktop
  app under Linux with Wayland. Elsewhere the desktop app goes by the whole
  computer.
- **Some networks still block calls.** Where only web pages get out (port 443),
  as in some hotels and offices, calls work if the server
  [lets them use that port](docs/self-hosting.md#calls-on-restricted-networks),
  which new servers do. They don't where everything goes through a web proxy,
  or where the network looks into port 443. Messages do.
- **Push to talk** works only while Moose is the window in front.

**The website**

- **A browser can delete what Moose stored,** your messages included, when the
  device's disk is nearly full. Safari does so after 7 days without a visit,
  unless Moose is on the Home Screen or in the Dock. A page can't see how much
  room the device has. The desktop app warns you, and the Android app stops in
  time. Settings › Privacy and security says what helps.
- **After you lock a device,** traces of the old key can stay in the browser's
  files for a while. That is so in the Android app too; the desktop app clears
  them after its next two starts.

**Servers**

- **Whoever runs a server sees who is there and when,** though not what is
  said ([Security model](#security-model)). They can keep the encrypted
  messages, hold them back or switch the server off. What they keep can't be
  used to guess your password, as your account code goes into it too.
- **A server's name can't change.** Accounts and invites carry it.
- **A ban doesn't keep a person out for good:** a new account costs them
  little.

**Not there yet**

- **iPhones** have no app; use the website there.
- **macOS** has no ready app; build it from source.
- **Servers with an ARM processor,** such as a Raspberry Pi, aren't supported.

## Build and test from source

The repository uses SHA-256 object names; Git 2.29 or later clones it:

```sh
git clone https://github.com/commvnist/Moose
cd Moose
```

The names inside the protocol, and those of what is stored and signed,
can't change without breaking what was made under them.
`web/scripts/kept.mjs` lists those and fails the web app's check when one
changes.

You need Rust 1.97 with `rustfmt`, `clippy` and the
`wasm32-unknown-unknown` target, `wasm-bindgen-cli` at the version
`Cargo.lock` pins (0.2.130), and Node 22 (Node 24 for the Android app).
The browser and desktop tests also need `psql` (PostgreSQL's client).

`scripts/check.sh` runs every check, the ones a release must pass. It starts
the databases and fetches the call server with Docker. Name one to run it
alone:

```sh
scripts/check.sh rust        # or fuzz, web, desktop, android, install, advisories
```

[docs/testing.md](docs/testing.md) says what to run while you work, and before a
merge.

`fuzz` feeds what reads other people's data with changed input, about 20
seconds a reader (`MOOSE_FUZZ_SECONDS` for another time) and fails on a panic
or a broken promise, keeping the input in `target/fuzz/found`. A server's
readers are fed up to where they ask the database. Not fed is what only runs
in a browser, what needs two servers or a second loss of a group in a row, or
a member's app that puts devices out of a group they belong in. It needs Linux
and a C++ compiler, installs `cargo-fuzz`, and builds for about four minutes
on four cores.
`install` installs a server on
the machine and removes it again, and stops if there is one already.
`advisories` looks for known vulnerabilities in the dependencies
([deny.toml](deny.toml), `scripts/npm-audit.mjs`), for which it asks npm and
downloads the RustSec database. The parts by hand:

### Rust workspace

```sh
rustup target add wasm32-unknown-unknown
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy -p moose-wasm --target wasm32-unknown-unknown --locked -- -D warnings
node scripts/rust-tests.mjs    # or cargo test --workspace --locked, which takes far longer
```

The server's tests need a PostgreSQL that may create databases
and the `livekit-server` binary at the version
[deploy/compose.yaml](deploy/compose.yaml) names. With Docker,
`scripts/test-db.sh` starts a throwaway PostgreSQL container and
prints the variable for it, and the LiveKit binary can be copied out of
its image:

```sh
eval "$(scripts/test-db.sh)"
image="livekit/livekit-server:$(sed -n 's|^ *image: livekit/livekit-server:||p' deploy/compose.yaml)"
docker pull -q "$image"
id="$(docker create "$image")" && docker cp "$id:/livekit-server" /tmp/livekit-server && docker rm "$id"
export MOOSE_TEST_LIVEKIT=/tmp/livekit-server
node scripts/rust-tests.mjs             # all of them, many at once
node scripts/rust-tests.mjs gateway::   # those whose name holds this
```

### Web app

```sh
cargo install --locked wasm-bindgen-cli --version 0.2.130
cargo build --locked -p moose-server
cd web
npm ci --ignore-scripts
npx playwright install --with-deps chromium
npm run build
caddy="$(sed -n 's|^ *image: *\(caddy:.*\)$|\1|p' ../deploy/compose.yaml)"
docker pull -q "$caddy"
id="$(docker create "$caddy")" && docker cp "$id:/usr/bin/caddy" /tmp/caddy && docker rm "$id"
MOOSE_TEST_DATABASE_URL=postgres://… MOOSE_TEST_LIVEKIT=/tmp/livekit-server MOOSE_TEST_CADDY=/tmp/caddy npm test
```

See [web/README.md](web/README.md) for what the browser tests start and
for `npm run dev`.

### Desktop and Android apps

Build the web app's packages first (`cd web && npm ci --ignore-scripts`),
then follow [desktop/README.md](desktop/README.md) and
[android/README.md](android/README.md). Their checks are:

```sh
# desktop/, after building the server and the web app
npm ci --ignore-scripts && node node_modules/electron/install.js
npm run web && npx tsc -p . && npm run test:xvfb

# android/ (Node 24, Java 21, the Android SDK)
npm ci --ignore-scripts && npm run web && npx cap sync android
cd native && ./gradlew --no-daemon testDebugUnitTest assembleDebug
# and assembleRelease, with a throwaway key (scripts/check.sh)
```

### Server image and install test

```sh
docker build -f deploy/Dockerfile -t moose .
cargo build --release --locked -p moose-server
sudo env "PATH=$PATH" "HOME=$HOME" sh scripts/install-test.sh
```

`scripts/install-test.sh` installs servers on this machine as a self-hoster
would, from this checkout, and removes them again. It needs root, systemd,
Rust, and free ports 80, 443, 7881 and UDP 7882. **Run it on a machine that
never had a Moose server:** it uses a real server's names and deletes what is
under them at its end. Where it finds a server, or something left of one, it
stops before changing anything. Its parts are an install, an update and one
that fails, lost power in the middle of an update, backups, a move to another
machine, and a full disk; with their names it runs only those
(`sh scripts/install-test.sh update backup`).

## Security model

- **Messages and files** are encrypted on the device with MLS (RFC 9420,
  OpenMLS, with the hybrid post-quantum X-Wing ciphersuite). Files are
  sealed with a key of their own that travels inside the encrypted message.
  Servers store and forward ciphertext only. Each device keeps the
  messages it received, sealed under a key the browser won't export, so
  it still shows them when their server is gone. Leaving a community
  or a group, removing a replaced conversation, or a group that is gone
  or that you aren't in, from the list, deletes them. So does removing
  the device, unless it was on the account before the one that removes
  it: then it is only signed out.
- **Who can read** is decided by a log of community changes that members
  sign, which the server and every app replay with the same code. A server
  can't make itself or anyone else a reader. Apps find out that a server
  hides changes from them as soon as a message or a device of somebody who
  knows of the change reaches them. If it hides those too, a removed member
  may still read what is written in groups and private channels: after a week
  without anybody in charge you are asked before you send, and after each
  further week again. Members allowed to read history get it from
  other members' devices, not from the server.
- **Calls** go through LiveKit, which forwards frames it can't decrypt: each
  device in a call makes its own key and gives it to each other one directly.
- **Accounts** sign in with an OPAQUE password, so the server never
  learns it. Keys live only on your devices and in a vault
  encrypted under them; each removal of a device gives the account a new key to that vault.
- **App code.** A browser runs the code its server serves, so you trust
  your server's web app. The desktop and Android apps carry their own
  copy of the app and never load code from a server. They ask GitHub, not
  your server, whether a newer version is out, and install one only if it is
  signed and you let them; see
  [desktop/README.md](desktop/README.md#when-a-newer-version-is-out).
- **What servers see.** A server sees membership, timing, the rough sizes of
  messages and files, and the IP addresses of the devices that connect to it. It also
  sees which messages share a thread and how many replies each has, and
  when a pin list changes and who sent it. It doesn't see which messages a
  list pins, though a device fetching a pinned message older than the page
  it loaded shows the server that message's id. Where notifications with the
  app closed are on, a community's server is also told which channels a
  device chose a level for or muted, and which threads it follows or turned
  off by choice. Of threads followed only because you wrote in them, and of
  library items you made or published in, it is told nothing. Turned off, nothing
  of it is sent, and the server forgets what it had. LiveKit sees who is in which call.
- **Libraries, forums and polls.** Everything people write in them is sealed:
  names, notes, reasons, tags, options and hashes, as the files are. The
  server of a library learns when something is published there, which files form
  one release, how many they are and their sizes sealed, and keeps that as
  long as the files. It isn't told who published, and doesn't keep it; while
  someone uploads, whoever runs it can often guess. It learns which messages change how a post or item is
  listed (a new version, a new title or tags, a post closed or solved), not
  what they change. A poll and each vote are sealed messages: to the server a
  vote looks like a reaction.
- **When you speak in a call.** Neither the call server nor anyone watching
  the network can tell from your voice's packets when you speak, how loudly
  or what: your app sends as many of one size in silence as in speech, and
  with push to talk also while the key isn't held. That takes about 60 MB
  an hour for each person you hear, and the same for what you send; 19 MB
  for whoever chose "Less data". Both can tell who chose it, as their
  packets are smaller. They can tell whether you are muted, and when your
  camera or screen is on; the size of a picture follows how much moves in it.
- **Who wrote a message.** In a community's channels the app sends
  messages without telling the server who wrote them, and so with files
  and messages that mention someone. The server isn't told whom a message
  names. It sees which devices with the app closed a message wakes, by numbers
  that they left, and how large its files are, roughly. It is told the sender
  in a channel with slow mode, when an app
  asks for a channel's keys or a part of the member list's log or passes them
  on (which it keeps no record of), and where it gives the app no way to
  send without and you say that it may be told. By the time and the
  network address, whoever runs a server can often tell the sender of the
  others too.

  The app sends a text signed in where slow mode is on, and when the server
  gives it no other way and you agreed to it. The server then
  sees who sent it as it arrives, and doesn't keep it: it is stored as any
  other, and backups don't say who wrote it. In
  slow mode the server notes until when somebody can't write again in that
  channel, under a hash, and deletes that once the time is over. The app says
  so where slow mode is on. Where it is off the app asks you first, also for a
  file and for a deletion, and you can have it wait. Every app asks for what it
  sends with in the same amounts at the same kind of moments, so that doesn't
  tell who is about to write. What bots post keeps its
  sender. Who pins or reports a message, and whose profiles an app fetches, goes
  to the server without a name too.

  In direct and group conversations the server sees who sends each
  message as it arrives, and uses that to check that they may. It doesn't
  keep it: the stored message and new backups don't say who wrote it. Someone who controls the server while
  you write can still see it.
  So that nobody fills the server's space for files alone, it remembers, in
  memory only, how many megabytes of files each person sent in the last 30
  to 60 days.

The design and its threat model are in
[docs/design/0001-architecture-services-and-ux.md](docs/design/0001-architecture-services-and-ux.md),
and the decisions behind it in [docs/adr](docs/adr).

To report a vulnerability, see [SECURITY.md](SECURITY.md): reports go
privately to the maintainers, not to public issues.

## Changes

See [CHANGELOG.md](CHANGELOG.md).

## License

Moose is free software, licensed under the GNU Affero General Public
License, version 3 or (at your option) any later version
(`AGPL-3.0-or-later`). If you run a modified version for others over a
network, you must offer them its source. See [LICENSE](LICENSE).
