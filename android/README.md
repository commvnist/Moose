# Moose for Android

Moose for Android, built with Capacitor from the web app in `web/`.

## How it works

As in the desktop app (`desktop/README.md`), the app shows the web app from
its own files under the address of the server it talks to, so the page
works exactly as on the website while its code comes from this package,
never from a server. That holds for a release's app (below), and for one
you built from source or got from someone you trust to have done so. A
debug build is one that anyone with the phone and a USB cable can read the
app's data from.
`AppWebViewClient` answers the app's pages and files on those servers; the
API, other servers and the WebSocket go to the network unchanged, but no page is
loaded from there. Web links open in the browser.

On first start the app shows a setup page (shared with the desktop app):
type a server's name to sign in to an account there, paste an invite link, a private server's link or your server's setup link, or
share one to Moose from another app. A `moose://chat.example/invite#…`
(or `…/claim#…`) link from a browser or another app opens the app at
that link too
(`Routes.linkFromAppLink`); over a page of the app, such as a call, it
asks before leaving it, as it does for an invite link in a message. Once you are signed in, the app opens that
server at each start. "Use another server", on a page where nobody is signed in, leads back to the setup page,
as does "Servers and invites" when you long-press the app icon: it opens another
link, switches to another server you have an account on, or takes one off the list, which deletes nothing
(`ServersBridge.java`).

A page's rail lists the other servers somebody is signed in to and opens one in
its place, as in the desktop app. Only a page whose server is on the list is told
of the others. A server has a mark once a push came for it while its page wasn't
looked at, until that page is open again: `PushReceiver` leaves an empty file
beside what it keeps of that server (`PushBook.java`). Without notifications on
there, no push comes and it has no mark.

An account that moves home takes two servers' pages at once, which message each
other as a browser's window and its `opener`. So the account's page asks the app
(`mooseMove`, `web/src/phoneMove.ts`) for one window at one address, `/move` on
the other server, and `MoveWindow` shows it in a second WebView over the first,
from the app's own files too. Only for that does the first WebView open windows
at all; any other link still goes to the browser. The window is no activity, so
no other app can open it. The account's keys go from page to page and never
through the app's own code. Once the account is made there, the window closes,
the app opens the new home, and the old home was told, or is the next time its
page is open (`Moves.java`). Ending the app or going back before "Move here" was
chosen leaves the account where it was; while the account is being made there,
which the page says (`mooseMoving`), neither back nor a link ends the window for
up to a minute. After that the person may, and hears that the account may be
there. The app keeps that server's address until they read it, so it says so at
its next start too, whatever ended it; under which name, that server's own pages
say (`web/src/shared/moveTries.ts`). Where the old home couldn't be told, the app says
so at the new one, and keeps that address too until it was read or the old home
knows. After an update of the WebView or of Capacitor, run
`MoveOnPhoneTest` and move an account on an emulator.

A private server's link has its door first in the path; the app opens it at the
page's own address, as the desktop app does (desktop/README.md).

Android's WebView shows the pages. Below version 103 the app doesn't start,
and a page without a WebView says what to update (`WebViewVersion.java`); the
lowest version it was tried with is 113. That goes by the version of the
packages that count as Chromium does (`CHROMIUM` there). Any other, such as
Huawei's, is let in whatever its age, and the app may then not start: its
Chromium version is known only once it runs in the app.

The app signs in with a password (OPAQUE: the server never learns it), or from
Android 14 on with a passkey that the person's passkey app keeps
(`PasskeyBridge.java`, over Android's own calls). Such an app gives one only
where the server names Moose in `/.well-known/assetlinks.json`, as servers do:
this app, and the certificate releases are signed with. So a debug build offers
none, and neither does the app with a private server, whose file nobody can
read without its link. A page can ask for its own server's passkeys only.
Whether a passkey needs the finger or takes the phone's PIN is up to the
passkey app. Where the app offers none, "Use your passkey in the browser" signs
it in with one there.

Room on the phone: the WebView deletes what its pages stored when the phone
has less free than 2 GB, or a tenth of a smaller disk, unless little is stored
for what is missing. It does so while the app runs, also in the background.
So the app looks before it starts the WebView and every 10 seconds after
(`Room.java` has the rule and where it comes from, `RoomWatch.java` the looks).
With less than 500 MB to spare it has Android clear other apps' caches, and
warns if that isn't enough; with less than 100 MB it ends, and a page without
a WebView says how much to free and opens the app again once there is room.
Android may stop an app that is out of sight as it stands, and when it goes on
the WebView looks first. So with less than 4 GB to spare the app ends 5 seconds
after it is out of sight, a file on its way or not. With more, a process
beside it looks about every 15 minutes. It stays in a call, which Android
doesn't stop, and looks itself; while a file is picked or an account is moved,
with that process looking each minute; and before it has a server. An invite
the person was at is opened again.
`RoomOnPhoneTest` finds on an emulator whether a WebView still keeps to that
rule; it fills the disk, so it runs only when asked for, as the file says.
A disk that fills up all at once may cut off what the WebView is just writing,
and the WebView deletes such databases when it opens them the second time
after. So the app mends their files before it makes its first WebView
(`Mend.java`), as the desktop app does: both are tested on `mend-cases.txt` and
`mend-lives.txt` in `desktop/tests`. It ends each log after its last whole
write, and the page says so where more went than a write that failed. Unlike the
desktop app it keeps no copy, as nobody could open one on a phone. So it cuts
only what two whole readings found alike. The second finds what is written
meanwhile, not what the disk gave wrong once, as Android keeps what it has read
and gives the same again. It notes what is to be said before the cut, and opens
as it is what it doesn't understand. A read that fails or comes short is no
damage: then nothing opens, unless the person wants it to. The page opens no
database before `mendStart` is answered, however long that takes (`mayOpen` in
`web/src/shared/disk.ts`). `MendOnPhoneTest` shows on an emulator that a WebView opens
and keeps what was mended; it takes three runs, as the file says.

A name typed at a server's invite or sign-in is there again then
(`web/src/typedName.ts`); a password is never kept.

Microphone and camera: Capacitor gives them only to pages at its own address,
and the app's pages have a server's, so `AppChromeClient` asks Android itself
(`Captures.java` has who gets them). After an update of Capacitor or of the
Android tools, make a call from an emulator to a browser.
The camera also reads another device's code under Settings › Privacy and security › "Link a
device", and a person's in "Verify". The WebView's own reader
(`BarcodeDetector`) needs a Google library in the app and ends an app without
one, so the app brings a reader (`web/src/ui/Scanner.tsx`), which runs apart
from the account.

A call goes on while the person is in another app or the screen is locked:
the page tells the app of it (`mooseCall`, `web/src/phoneCall.ts`), and
`CallService` runs until it ends, with a notification that leads back and can
leave the call. It says only that there is a call, as a locked screen shows it.

If the page doesn't leave the call when asked to there, it is loaded anew
after 3 seconds; one that gives no sign for 5 seconds is ended with the app's
process, so that it can't keep the microphone (`Leave.java`).

Light or dark: the page tells the app what was chosen under Settings ›
Appearance (`mooseTheme`, `web/src/appearance.ts`), and the app sets its own
night mode by it (`Themes.java`). So the strips behind the system's bars, their
icons and the app's own windows look as the page does.
Android 15's own launcher colours the three navigation buttons by the phone's
setting whatever an app asks for; later versions don't. There the app gives the
buttons a ground they can be seen on (`Buttons.java`). Where such a phone goes
dark by the hour, Android isn't told the app's own theme, as the app would then
never hear how the phone looks: the picture at its start looks as the phone
does.

Android may end the process that draws the page to take its memory back. The
app then starts again where it was, or, out of sight, waits to be opened
(`RoomWatch.java` `pageEnded`). If that happens twice within a minute, it ends.
A page that no longer answers is asked about, from Android 10 on: the person
opens the app again or waits (`Hung.java`).

Notifications: while the app runs, its page hands them to the phone
(`moosePush`, `web/src/phonePush.ts`). With the app closed they come over the
app's own line to the server (`PushLine.java`, kept open by `LineService.java`;
record 0018), or by [UnifiedPush](https://unifiedpush.org), as the person
chooses: an app such as ntfy then holds the connection, and the server pushes
to the address that app gave. The line looks how long its network lets a quiet
connection live, between one and four minutes, and opens again by itself after
a restart, an update or a change of network. Android asks for a notification
while it is open; tapping it leads to where it can be hidden. No Google service and no library is used, and nothing is asked for
until somebody turns notifications on. `PushBridge.java`
registers and keeps what a push needs in the app's private files: its keys
(RFC 8291, `WebPush.java`), and for each place a random token, its name, and
whether it is muted. No name is kept where the device is locked and message
text in notifications is off. Before the first registration the app opens the
distributor's `unifiedpush://link` page for a moment, as Android lets an app
that nobody opened, such as ntfy, start its connection only then; nothing is
registered there before that page was up. Settings say that pushes come only
once the distributor answered the registration at hand, not for an address it
gave earlier.
A push never starts the WebView, which may not run while the phone is short of
room (above): `PushReceiver` runs in the process that has none and shows the
notification itself. It says that there is a message or a mention, and where,
never what. Any app can send it such an intent, so one counts only with a
token of this app's, which only the app that was chosen was given. From Android
14 on, one that Android says comes from another app is refused as well; that
never acts with ntfy, which doesn't let Android name it. A push shows something
only if it opens with the phone's own keys. One for a place not known here shows
as "New message", without a name.
Tapped, a notification opens its place in the page that runs, so a call goes on.

Servers in the person's own network: from Android 17 on they don't answer an
app without a permission. The app asks for it when such a server is opened,
and never otherwise (`HomeNetwork.java`).

Saved data: the account is kept as the website keeps it, encrypted in the
app's private storage, and excluded from backups and device transfers.
The Android Keystore keeps its key, once the app has seen that the account's
password opens the data too (below). Once the person locks the device
(Settings › Privacy and security), it is kept only wrapped under a PIN or passphrase (record 0007), the same
code as the website's.

With a PIN set, a finger or face can open the app too (`FingerBridge.java`). It
opens a secret that is sealed under a key of the Android Keystore; the key wants
a finger or face of Android's strong class for each use, never the phone's own
PIN, and is void once a finger is added or removed. The page asks for the PIN then.

The page can have the phone seal a secret of 32 bytes and open it again
(`SystemKey.java`), under a key in the Android Keystore that never leaves it,
in the phone's security chip where there is one. What was sealed opens only on
this phone, and only for the page of the server it was sealed on; the app
keeps none of it. The page reaches this through a message listener
(`KeyBridge.java`), which answers the app's own page and no frame within it.
A WebView too old for such a listener has no key store and no notifications.
The key goes when the app is uninstalled or its data is cleared.
Before Android 12 a Keystore that fails can't be told from one without the key,
so the app remembers that it made one, and makes no other. A key that failed in
5 runs in a row is told as lost, and kept.
The same listener tells the page how much room the phone has for the app's
data, which it asks before it writes that anew under another key.

## Install and update

Each [release](https://github.com/commvnist/Moose/releases/latest)
has the app as `moose-android.apk`. All of them are signed with one key, so a
newer one installs over an older one and keeps your account. The SHA-256 of
that key's certificate, to compare with what `apksigner verify --print-certs
moose-android.apk` prints (it is in the Android SDK's build tools, and
writes it in small letters without the colons):

```
05:E6:6B:DC:8F:62:86:64:7A:D4:01:27:87:7A:80:CB:1A:45:35:CB:F4:17:4D:C3:03:1B:4B:01:55:5F:C2:0D
```

**Coming from a debug build, or one you built yourself:** Android refuses to
install a release over it, since another key signed it. It has to be
uninstalled first, and **uninstalling deletes the app's data: your account's
keys and the messages kept on the phone.** So before you uninstall it:

1. Link a second device, such as a computer: open Moose there, choose **Use a
   signed-in device**, and on the phone use Settings › Privacy and security › **Link a
   device**. Check that your messages show there. It can sign the new app in.
2. If you have no second device, have your password and your recovery key at
   hand. A recovery key you haven't saved yet is only on the phone, under
   Settings › Privacy and security. You sign in again with the password; messages that no
   other device keeps are gone.

An app that closes as soon as it opens can't link a device or show the recovery
key any more: you need your password, or another device that is still signed
in.

Then uninstall the old app, install the release, sign in, and remove the
phone's old entry under Settings › Privacy and security.

### When a newer version is out

The app says so once for each version, and can install it: in the window
**Updates**, which opens from that notice, from Settings, and by a long press on
the app's icon. There you choose whether new versions install by themselves. It
is off until you turn it on. Android asks once whether Moose may install
apps; before Android 12 it asks for each update.

By itself a version is installed once this phone has seen it on the releases
page, unchanged, for three days (one day if the release is marked urgent), on
Wi-Fi, and while you aren't using Moose. **Install now** skips only the wait.
The app takes only a file that is the release's by its signed list of hashes
(`Releases.java`) and by the certificate above
(`AppUpdate.java`); Android checks the certificate again. One that failed isn't
tried again by itself, and the window says why, also when there is no room for it. Why it is done this way:
[record 0019](../docs/adr/0019-updates-that-install-themselves.md).

To know, it asks `github.com` once a day which release is the newest, also
while the app is closed (`UpdateJob.java`). GitHub learns what it learns from the desktop app
([desktop/README.md](../desktop/README.md#when-a-newer-version-is-out)): your
IP address, and that someone there uses Moose. Only a release asks: a debug
build, or one signed with a key of your own, couldn't be updated by a release.
Capacitor's cookie plugin is off (`capacitor.config.json`) so that no cookie
of GitHub's is kept (`Updates.java`).

## Build

Needs Node 24 (the Capacitor command line), Java 21, the Android SDK, and
what the web app needs to build (see `web/README.md`).

```sh
(cd ../web && npm ci --ignore-scripts)
npm ci --ignore-scripts
npm run apk      # builds the web app, copies it in, and builds native/app/build/outputs/apk/debug/
```

Or open `native/` in Android Studio after `npm run web && npx cap sync android`.

`native/app/src/test` holds unit tests for which addresses run as the app and
who reaches the key store (`./gradlew testDebugUnitTest`).
`native/app/src/androidTest` tries the real key store, the real WebView and the
two pages of a move (`MoveOnPhoneTest`), on an emulator or a phone without an
account in the app. Run it twice: the second run opens what the first one
sealed. `./gradlew connectedAndroidTest` would uninstall the app in between, so:

```sh
./gradlew installDebug installDebugAndroidTest
adb shell am instrument -w io.github.commvnist.moose.test/androidx.test.runner.AndroidJUnitRunner
```

## Release builds

A release is signed with one kept key. Android installs an update only if
the same key signed it, so a lost key means that everyone has to uninstall
the app, with its data, to get the next version; and whoever has the key and
its password can sign an app that phones take for an update of this one.
`release-certificate` holds the SHA-256 of its certificate, and a release build
with any other key stops. It was made with this, in a folder outside the
repository:

```sh
keytool -genkeypair -keystore moose-android.p12 -storetype PKCS12 -alias moose \
  -keyalg RSA -keysize 4096 -validity 18250 -dname "CN=Moose"
```

`keytool` comes with Java. On a machine with Docker and no Java, put
`docker run --rm -it -v "$PWD:/key" -w /key eclipse-temurin:21-jdk` before
`keytool`, here and below. It asks for a password, which protects the file:
use a long, random one. Keep a copy of the file and of the password offline,
apart from each other, and check that the copy opens (this shows the key's
SHA-256 fingerprint, which is no secret):

```sh
keytool -list -v -keystore moose-android.p12 -alias moose
```

A release build takes the key from two variables, the file by its full path:

```sh
export MOOSE_ANDROID_KEY=/path/to/moose-android.p12
read -rs MOOSE_ANDROID_KEY_PASSWORD && export MOOSE_ANDROID_KEY_PASSWORD   # in bash: type it, then Enter
npm run release   # makes native/app/build/outputs/apk/release/app-release.apk
```

or, where they aren't set, from the file `native/signing.properties`, which
git ignores (in it, write a path with `/`, also on Windows, and a `\` in the
password twice):

```properties
key=/path/to/moose-android.p12
password=…
```

Without a key, or with one that doesn't open or isn't the kept one, a release
build stops before it builds anything. Debug builds don't look at it.

To make a release build of your own, make a key of your own with the command
above, and set `MOOSE_ANDROID_OWN_KEY=1` beside the two variables. It doesn't
install over a release, nor a release over it ("Install and update").

Raise `versionCode` in `native/app/build.gradle` with every release, which
`scripts/release.sh` checks: Android refuses to go back to a lower one.
