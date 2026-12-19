# ComVOIP desktop app

ComVOIP for Windows, macOS and Linux, built with Electron from the web app
in `web/`.

## How it works

The app shows the web app from its own files, under the address of the
server the account lives on: opening `https://chat.example/invite#…` shows
the app's copy of the invite page at `https://chat.example`. Only the app's
pages and files are answered this way; the API, other servers and the
WebSocket go to the network unchanged. So the app behaves exactly like the
website, while its code comes from this signed package and never from a
server, which is what lets end-to-end encryption hold even against a
compromised server (docs/adr/0001-technology-stack.md).

On first start the app asks for an invite link or a server's setup link.
Once a link has done its job, the app remembers that server and opens it on
the next start. File › Open Invite Link… (Ctrl+O, ⌘O) opens another link,
and File lists every server the app holds an account on, to switch between
them. Web links open in the browser.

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
no `<webview>`, the server's own content security
policy on every app page, all permissions refused except writing to the
clipboard and, on the app's own pages only, the microphone, camera and
screen for calls (`src/permissions.js`), and Electron fuses that stop the program from running as plain
Node, taking Node options or an inspector from its environment, or loading
the app from anywhere but its archive, which on Windows and macOS is also
checked against a hash built into the program (electron-builder embeds no
such hash on Linux). Spell checking is off on Linux and Windows, where
its dictionaries can download from Google.

### Saved data

The app keeps its saved account as the website does: encrypted under a
key kept in the app's own profile folder. Until the person locks the
device (Settings › Lock this device), that key is one the app generated
as non-extractable, which stops page scripts from taking it but not
someone who copies that folder. Once locked, the key is kept only
wrapped under a PIN or passphrase (record 0007), the same code as the
website's, so a copied folder opens nothing without it.

### Passkeys

The app signs in with a password (OPAQUE: the server never learns it). It
is built with `VITE_COMVOIP_PACKAGED=1`, which keeps the web app from
offering passkeys. On macOS, system passkeys need each server's domain
named in the signed app (Apple's associated domains), which a self-hosted
server can't be; on Linux Electron has no passkey support; on Windows,
Windows Hello may work and is untested.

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

The app icons in `build/` are drawn from the web app's logo,
`web/public/favicon.svg`: after changing the logo, `npm run icons`
renders them again with Playwright's Chromium.

## Tests

```sh
cargo build -p comvoip-server
COMVOIP_TEST_DATABASE_URL=postgres://… npm test
```

`npm test` checks which addresses run as the app, then drives the app with
Playwright against a real server on a fresh database. Chromium won't run
its sandbox as root; run the tests as an ordinary user (on Linux without a
display, under `xvfb-run`).
