# Moose for Android

Moose for Android, built with Capacitor from the web app in `web/`.

## How it works

As in the desktop app (`desktop/README.md`), the app shows the web app from
its own files under the address of the server it talks to, so the page
works exactly as on the website while its code comes from this package,
never from a server. No signed builds are published yet (see the main
README): that holds for an app you built from source, as below, or got
from someone you trust to have done so; the `moose-android-debug` APK
that CI builds is a debug build, which anyone with the phone and a USB
cable can read the app's data from. `AppWebViewClient` answers the app's pages
and files on those servers; the API, other servers and the WebSocket go to
the network unchanged. Web links open in the browser.

On first start the app shows a setup page (shared with the desktop app):
paste an invite link or your server's setup link, or share an invite
link to Moose from another app. A `moose://chat.example/invite#…`
(or `…/claim#…`) link from a browser or another app opens the app at
that link too
(`Routes.linkFromAppLink`); over a page of the app, such as a call, it
asks before leaving it, as it does for an invite link in a message. Once a link has done its job, the app opens that
server at each start. Long-press the app icon for "Servers and invites"
to open another link or switch to another server you have an account on.

The app signs in with a password (OPAQUE: the server never learns it).
Passkeys in an Android app need each server to publish a Digital Asset
Links file naming the app and the server to accept the app's origin, so
the packaged build (`VITE_MOOSE_PACKAGED=1`) doesn't offer them yet.

Saved data: the account is kept as the website keeps it, encrypted in the
app's private storage, and excluded from backups and device transfers.
Once the person locks the device (Settings › Lock this device), its key
is kept only wrapped under a PIN or passphrase (record 0007), the same
code as the website's.

## Build

Needs Node 24 (the Capacitor command line), Java 21, the Android SDK, and
what the web app needs to build (see `web/README.md`).

```sh
(cd ../web && npm ci --ignore-scripts)
npm ci --ignore-scripts
npm run apk      # builds the web app, copies it in, and builds native/app/build/outputs/apk/debug/
```

Or open `native/` in Android Studio after `npm run web && npx cap sync android`.
No APK is published yet. Each push and pull request that changes the
app builds a debug one in GitHub Actions (the `apps` workflow's
`moose-android-debug` artifact), which takes a GitHub account to download.

`native/app/src/test` holds unit tests for which addresses run as the app
(`./gradlew testDebugUnitTest`).
