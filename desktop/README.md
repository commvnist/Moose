# Moose desktop app

Moose for Windows, macOS and Linux, built with Electron from the web app
in `web/`.

## How it works

The app shows the web app from its own files, under the address of the
server the account lives on: opening `https://chat.example/invite#…` shows
the app's copy of the invite page at `https://chat.example`. Only the app's
pages and files are answered this way; the API, other servers and the
WebSocket go to the network unchanged. So the app behaves exactly like the
website, while its code comes from this package and never from a server,
which is what lets end-to-end encryption hold even against a compromised
server (docs/adr/0001-technology-stack.md). That holds for a release's app
(below), and for one you built from source or got from someone you trust to
have done so.

On first start the app asks for a server's name, such as `chat.example`, to
sign in to an account there, or for an invite link, a private server's link or
a server's setup link.
Once you are signed in there, the app remembers that server and opens it on
the next start. File › Open a Server or Link… (Ctrl+O, ⌘O) shows the setup
page again, as "Use another server" does on a page where nobody is signed in.
It takes another server or link, and takes a server off the list, which deletes
nothing. File lists every server the app holds an account on, to switch between
them. Web links open in the browser.

A page's own rail lists the other servers somebody is signed in to
(`web/src/shell/ServerRail.tsx`), by their community's name, and opens one in
place of itself. Only a page of the app whose server is on the list is told of
the others, and it sends that to no server. It can have the app open nothing
but the front page of one of them or an invite, which may be to a new one
(`src/setup/routes.js` `serverToOpen`). Each server's data stays under its own
origin. Only the page shown runs, and no push reaches this app. So the mark
beside a server says that something was unread there when its page was last
open, and not what came since. The names and marks are in `state.json`.

Servers' pages show in one window. Only an account that moves home gets a second, for the
two servers' pages to talk (`src/setup/routes.js` `mayMove`).

Links of the form `moose://chat.example/invite#…` (or `…/claim#…`)
open the app at that invite or setup link: the app registers the scheme
with the system when installed, and takes only invite and setup links and
a private server's own that way
(`src/setup/routes.js` `linkFromAppLink`). Over a page of the app, such
as a call, it asks before leaving it.

A private server's links have its door, 32 characters, first in the path:
`https://chat.example/<door>/`, `…/<door>/invite#…`, `…/<door>/claim#…`. The
app opens these at the page's own address with the door at the end of the
part after the `#` (`pageOf`), so no request for the page holds it, and logs
name a link's server alone.

On Windows, closing the window keeps the app running in the tray, so a
call goes on and notifications still come; the tray's menu opens the app,
mutes or unmutes the microphone, and quits. On Linux the tray icon is
there too, but closing quits until the person turns on
File › Keep Running in the Tray When Closed (which turns it off on
Windows), since some desktops show no tray to bring the window back
from. The installed app's File › Open at Login starts it in the tray
when the person logs in (an XDG autostart entry on Linux). On Linux the tray needs a
desktop that shows tray icons (some GNOME setups need an extension);
opening the app again brings its window back. The number of unread
mentions and conversation messages shows on the app's icon on macOS and on Linux docks that
show counts, and in the tray's tooltip on Windows; the page passes it
through `setBadge` (`src/preload.cjs`).

Sharing a screen in a call opens the app's own picker of screens and
windows (macOS 15 and later use the system's picker instead). On Windows
the system's sound can go with it (a box, off by default, since it carries
the call's own voices too); other systems share the picture only. The mute key set in Settings works across the whole
computer while a call is on, the app in the background too: the main
process holds it as a global shortcut, and only a letter or digit with
Ctrl or the Windows/⌘ key (not Ctrl+Alt, which is AltGr), or a function
key, is accepted, so it never takes what someone types. The push-to-talk
key works only while the app is in front: a global shortcut reports a
key's press but not its release.

Hardening: context isolation, the Chromium sandbox for every page, no Node
in pages, a preload (`src/preload.cjs`) that gives pages only the mute key,
link previews, the unread count, how long the computer wasn't used
(`src/idle.js`) and the system's key store (below), takes the theme chosen in
Settings › Appearance for the title bar and menus, each
answered only for the app's own pages,
no `<webview>`, the server's own content security
policy on every app page, all permissions refused except writing to the
clipboard and, on the app's own pages only, the microphone, camera and
screen for calls, notifications, full screen and writing a file the person
picked (`src/permissions.js`), and Electron fuses that stop the program from
running as plain
Node, taking Node options or an inspector from its environment, or loading
the app from anywhere but its archive, which on Windows and macOS is also
checked against a hash built into the program (electron-builder embeds no
such hash on Linux). Spell checking is off on Linux and Windows, where
its dictionaries can download from Google.

### Saved data

The app keeps its saved account as the website does: encrypted under a
key kept in the app's own profile folder. On Linux the desktop's keyring
keeps that key, once the app has seen that the account's password opens the
data too ([below](#the-systems-key-store)). Elsewhere, until the person locks
the device (Settings › Privacy and security), it is one the app generated
as non-extractable, which stops page scripts from taking it but not
someone who copies that folder. Once locked, the key is kept only
wrapped under a PIN or passphrase (record 0007), the same code as the
website's. A copied folder then can't be opened without it, once traces of
the old key are gone from the files, which can take a while after the change.

### The system's key store

The page can have the system seal a secret of 32 bytes and open it again
(`src/keys.js`, through Electron's `safeStorage`): on Windows with DPAPI, on
Linux with the desktop's keyring. What was sealed opens only for the same
person on the same system, and only for the page of the server it was sealed
on. The app keeps none of it. The page starts to use it by itself or offers
it on Linux; on Windows it only opens a device that already uses it.

It is answered to the app's own page in the window alone, never to a frame,
the setup page, or anything a server sent (`src/permissions.js`
`pageOrigin`). Where Linux has no keyring, Chromium seals with a password
built into it, which protects nothing: the app takes that for no store. It
settles which keyring it uses once, so one that was locked when the app
started is used only after the app was quit and opened again.

Before the page writes its data anew under another key, it asks how much room
the disk with the app's data has (`src/space.js`), answered to the same page
alone.

### Checking a server's website

Someone who uses Moose in a browser runs the code their server sends them.
File › Check a Server's Website… compares that code with a release's
(`src/webcheck.js`): it asks the server for the page at each address the app
has and for every web file, compressed and not, and compares them, and the
headers that keep the page to its own code, with the lists the project
signed. The newest release is asked for at `github.com`, then up to 10 before
it. The keys that may sign are packed in the app (`deploy/release-signers`).
What the server sends comes to the app's main process alone: no page gets it,
and nothing of it is run. For a private server, give its link with the door.

It asks as Chrome does for a first visit, header for header
(`src/visitor.js`; a test compares it with a page Chromium loads itself).
A server can still recognise it: it runs nothing, so it never goes on to sign
in or connect, and it asks for more than a visitor does. So this shows what
the server sent to this computer, just now. A server can answer the check
differently, or send something else to someone else, or later.

What differs is said whatever else goes wrong. A page the server answers with
an error of its own (while it starts, say) is told as that, and an answer that
breaks off as "couldn't be checked"; a server can cause both on purpose. A
service that stands between the server and its visitors and rewrites pages
shows as a change. A server older than those releases, or one its owner
built, can't be told from a changed one, and the app says so. The server sees your IP
address, as when you open its website; `github.com` isn't told which server
you check. No other address is told anything: a server's headers can ask a
browser to report how requests went (`NEL`, `Report-To`), which Electron can't
turn off for the check alone, so the app has it off everywhere.

Of what the server sends, only sizes and hashes are kept. An answer over 20 MB
differs from any release's. After 200 MB in all, or a quarter of an hour, no
more is asked for, and what differed until then is said.

`node scripts/webcheck.mjs` makes the same check from a terminal, against a
release in a folder.

### Passkeys

The app signs in with a password (OPAQUE: the server never learns it). It
is built with `VITE_MOOSE_PACKAGED=1`, which keeps the web app from
offering passkeys. "Use your passkey in the browser" opens the server's page
in the person's browser, which signs the app in with one once the code the app
shows is typed there. On macOS, system passkeys need each server's domain
named in the signed app (Apple's associated domains), which a self-hosted
server can't be; on Linux Electron has no passkey support; on Windows,
Windows Hello may work and is untested.

## Install and update

Each [release](https://github.com/commvnist/Moose/releases/latest)
has the app for Windows (`moose-windows-x64.exe`) and Linux
(`moose-linux-x64.AppImage` for any distribution, `moose-linux-amd64.deb` for
Debian and Ubuntu). Installing a newer one over an older one, or putting the
new AppImage in the old one's place, keeps your account. For macOS, build it
from source.

On Debian and Ubuntu, take the deb. Ubuntu from 24.04 on refuses an AppImage
the user namespaces that Chromium's sandbox needs, and the app then runs
without that sandbox; the deb installs an AppArmor profile that allows them.

The Windows installer has no certificate, so Windows says that its maker is
unknown. [docs/releases.md](../docs/releases.md#checking-an-app-you-downloaded)
says how to check that a file is the release's.

### When a newer version is out

On Windows, and as an AppImage, the app asks once whether it should get
updates by itself. The File menu and the tray's menu have the choice too, and
an entry that installs the newest version at once. By itself the app takes a
version once this computer has seen it on the releases page, unchanged, for
three days (one day if the release is marked urgent).

- **An AppImage** replaces itself as it starts, before the window opens, or
  after ten minutes with no window open, unless there is a call, something still
  being sent, or a PIN to type after it. The new one is first started once,
  unseen and without your data; one that doesn't start here never takes the old
  one's place, and the app tells you. That holds the app's start back for some
  seconds; after two starts at which the new one needed longer, or was kept from
  starting, the app asks you instead when to try it.
- **On Windows** the app downloads the version and asks once whether to install
  it now or at the next start. The installer shows a window of its own while it
  works.

It never asks during a call. It takes only files that `SHA256SUMS` lists, signed
by a key the app carries (`src/install.js`), and asks again right before whether
the version is still offered. Without room on the disk it says so and changes
nothing. One that failed isn't tried again by itself, and the version you have
goes on working. Why it is done this way:
[record 0019](../docs/adr/0019-updates-that-install-themselves.md).

If you chose to be told only, the app says once for each version, over the
window, that it is out.

The .deb and the macOS app install nothing: they say once for each version,
over the window, that it is out, and offer to open the releases page in the
browser. Without a network the app says nothing and asks again later.

To know, it asks `github.com` once a day while it runs, and at each start,
which release is the newest. So GitHub sees your IP address and that someone
there uses Moose; it isn't told your account, your server, the app's version
or your system, and gets no cookies back. No server of yours or anyone's is
asked. From the answer the app takes only a version number, and it opens and
fetches from only the one address written in it (`src/update.js`), so neither a server nor a
release can send you elsewhere.

Where the app only tells, its menus keep an entry that opens the page until you
have the new version. An app run from source (`npm start`) doesn't ask. One you
packaged yourself (`npm run dist`) does, and what the page offers is the
project's release, which replaces yours and keeps your account.

## Build and run

Needs Node 22, plus what the web app needs to build (see `web/README.md`).

```sh
npm ci --ignore-scripts
node node_modules/electron/install.js   # fetches the Electron program
npm run web                             # builds the web app into web/
npm start
```

`npm run dist` builds the web app and makes the installer for this system into `dist/` (NSIS on
Windows, DMG on macOS, AppImage and deb on Linux).

The icons in `build/` are made from the mark, `web/mark.svg`: after
changing it, `npm run mark` in `web` makes them again with Playwright's
Chromium.

Electron names the folder with people's data, and the keychain entry, after
`productName` in `package.json`, so it must not change; what people read comes from
`src/name.js` and `electron-builder.yml`.

## Tests

```sh
cargo build -p moose-server
MOOSE_TEST_DATABASE_URL=postgres://… npm test
```

`npm test` checks which addresses run as the app, then drives the app with
Playwright against a real server on a fresh database. Chromium won't run
its sandbox as root; run the tests as an ordinary user. On Linux without a
display, `npm run test:xvfb` runs them on a virtual one, which mustn't start
anew each time the last app closes: the next one would find none for a moment.
The test of a real keyring needs `gnome-keyring`
and `dbus-daemon`, and is skipped without them. `move.spec.ts`,
which moves a device under the key store on a disk that is short of room, runs
only when `MOOSE_SMALL_DISK` names one to empty and fill; the file says how. The website check's tests
need `ssh-keygen` and `openssl`.
