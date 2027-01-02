---
status: accepted
date: 2026-12-25
decision-makers: project owner
---

# Apps that install their own updates

## Context and Problem Statement

The desktop and Android apps told of a new version once and opened the download page. Fetching and installing it was left to the person, so apps fell behind their server and kept faults that were fixed long ago. An app that installs its own updates is also the shortest way onto everybody's devices for whoever could put a false one there.

## Decision Drivers

1. Whoever holds the download page, the network or a Moose server must not be able to install anything.
2. A release that shouldn't have been must be stoppable before it is on most devices.
3. No new library with a trust of its own, no store, no certificate that must be bought.
4. Never in the middle of a call or of anything the person is at.

## Considered Options

1. The apps check the project's own release signature and wait three days.
2. Electron's updater, or `electron-updater`, and a store for Android.
3. Updates from the person's own server.
4. Only telling, as before.

## Decision Outcome

Chosen option: 1, off until the person says yes.

- **Which.** The newest release that this device has seen on the project's page for three days, with the same `SHA256SUMS` at each look. One marked urgent in the signed `RELEASE` waits one day. A release taken back goes, one whose files changed starts anew, and a newer one starts no wait anew. Never the same or an older version. The person can have the newest at once with **Install Version … Now**, on Android **Install now**. Servers use the same rule at night.
- **Trust, desktop.** `SHA256SUMS.sig` by a key in `deploy/release-signers`, which the app carries; `RELEASE` names the version; the file has the listed hash, looked at again right before use. Windows and the AppImage only: a .deb needs root, and the macOS app isn't signed for it.
- **No release for one person alone.** Each release names all before it in `RELEASES`, chained by their SHA-256 sums ([docs/releases.md](../releases.md#the-list-of-all-releases)). The apps and `moose-host` remember the last 20 lines they saw and refuse a release that doesn't go on from them, and one without the list. They say so once, with both sums. They also say once if the version that runs is missing in the newest release's list for a week; a page that doesn't answer counts for nothing. A release that was taken back keeps its line, so the one before it is still known. Installing a version by hand makes an app begin anew: else one that saw a false release first would refuse the true ones for good. All three programs are tested with one file of examples, `crates/host/src/release/kept/reader-cases.tsv`.
- **One signature, or two.** `deploy/release-signers` says how many keys have to sign, each in a file of its own. It is one for now.
- **Trust, Android.** The file is this app, of that version, newer, and signed by the certificate in `android/release-certificate` alone. Android checks that again, so whoever had the release key alone would still get no app of theirs onto a phone. `SHA256SUMS.sig` is checked as on the desktop, by the app's own code (`Ed25519.java`): Android 13 to 15 know Ed25519 only for keys made in the phone's own key store, and older ones not at all.
- **When.** AppImage: as the app starts, before its window; after ten minutes with no window open, where no call, no message on its way and no lock would notice; or from the menu. Windows: the app downloads by itself and asks once for each version, "Install Now" or "At the Next Start"; the installer then runs in sight, with the person there. Android: on Wi-Fi, while the app is out of sight and in no call. Just before, the desktop app asks once more whether the version is still offered.
- **Who decides.** The question and the buttons are the app's own windows and menus. A server's page can only open Android's window about it.
- **An AppImage is started once before it takes the old one's place** (since 0.17.2; `desktop/src/trial.js`). The checked file is copied beside the one that runs and started from there with `--try=` and an empty folder: unseen, apart from the account, the settings and the system's key store, and asking no address for anything. It writes its version into that folder once its first page is ready to show, and ends. Only then is it renamed over the old one, in one step. If it ends with a fault, or says nothing for a minute, it is removed, the person is told that it doesn't start on this computer, and it isn't tried again by itself; the next version is. So nothing ever has to be put back: until the rename the old file is where it was, also after a power cut or for somebody who opens the app meanwhile, and no saved data has met the new version. If the app ends meanwhile, the copy is given up; a disk that no longer answers holds the end up for 10 seconds at most, and what is left of the copy goes at the next start. Every later version must know `--try=`, and end with 0 only after it wrote that.
- **A trial that says nothing about the version isn't held against it.** It stays ready. While the app itself starts, nothing is on the screen, so the new version has 15 seconds there and not a minute; out of time, it is put off. One that ends as if all were well but wrote nothing, or was ended from outside, was no fair try: something else took the start over. AppImageLauncher does that with every AppImage, so the trial asks it not to (`APPIMAGELAUNCHER_DISABLE=1`). That is put off too. So is one that was cut short, by a power cut or a disk that hung: `trying` is still in `updates.json` then, and the file in the app's place still the old one. After the second start at which a version was put off it isn't tried at a start any more: once the window is open, the person is asked once for that version, with **Restart to Update**, and it stays in the menu. Tried from there, or after ten minutes with no window open, it has its minute, and one that says nothing in that time has failed. One that is cut short once more after its two starts may be what takes the computer down, and is tried only at the person's word. The count is in `updates.json` (`late`) and begins anew with each version; 0.17.1 passes over it.
- A version that failed isn't tried again by itself. Nothing that goes wrong with updates keeps the app from opening.
- **Unseen on Windows only once it was seen to work.** The installer has a mode without a window, and the app could start it as it replaces an AppImage. It was never watched on a real Windows, with its virus scanner and a full disk, and an install that ends half-way there leaves no app. The code is behind one constant, `SILENT_ON_WINDOWS` in `desktop/src/selfUpdate.js`, which is off.

### Consequences

- Good: faults are gone from most devices days after a release.
- Good: a release taken back within three days reaches only those who pressed **Install now**.
- Bad: whoever holds the release key and the page can reach every desktop app that said yes after three days, unless somebody notices. On Android they need the app's own key too.
- Bad: the list shows a release made for one person only to who sees another one too. Whoever is given false ones alone, and compares with nobody, doesn't notice.
- Bad: a wrong line in `RELEASES` would shut out everybody who saw the right one. `release.sh` compares the last line with what was published, and stops if they differ.
- Bad: a release taken back stays rightly signed. Whoever holds the page can offer it again, and it is installed after a fresh wait by apps that are older than it. A newer release ends that for everybody who took it.
- Bad: the trial has none of the person's data. A version that starts with an empty folder and fails with theirs is put in place all the same. Going back by itself would then be no help, as an older version may not read what the newer one changed.
- Bad: a version that hangs, or needs longer, costs two starts of the app 15 seconds each. On a computer that slow, updates come in only with the person's word, or while no window is open.
- Bad: where something else takes over every start of an AppImage, no version gets in by itself, nor by the button; the person is told so when they press it, and has to put the new file in place by hand.
- Bad: on Windows a person still has to answer once for each version.
- Bad: GitHub sees each app's address once a day, also while the Android app is closed.
- Bad: Android asks each person once to allow it, and before Android 12 for each update. Google plans to let phones with its services install only apps whose developer it knows; where that holds, the app says that the phone didn't allow it.

### Confirmation

One table of releases and clocks run against both apps; every file changed in turn; an update from one signed build to the next on emulators, and of a packaged AppImage. For the trial: packaged AppImages that run, end at once, hang and start slowly, a cut in the middle, and a start by hand meanwhile. How AppImageLauncher takes a start over was read in its source, not watched. The Windows installer started by the app wasn't tried on Windows.

## Pros and Cons of the Options

- Instead of the trial, keeping the old AppImage and putting it back if the new one says nothing: the one who waits and puts back would itself have to survive a power cut and a logout, both files must be told apart afterwards, and the new version may have changed saved data by then.
- Option 2: the updater trusts whoever holds the page unless each file has a bought certificate, and a store decides what people may install.
- Option 3: a server could then put its own program on its members' devices.
- Option 4: driver 2 holds, but devices stay behind.
