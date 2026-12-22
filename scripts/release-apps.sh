#!/bin/sh
# Builds a commit's desktop and Android apps, as a release holds them, into
# a directory:
#   moose-windows-x64.exe        the Windows installer
#   moose-linux-x64.AppImage     the Linux app, for any distribution
#   moose-linux-amd64.deb        the Linux app, for Debian and Ubuntu
#   moose-android.apk            the Android app, signed with the kept key
#
#   scripts/release-apps.sh <commit> <dir>
#   scripts/release-apps.sh --check     only whether all it needs is there
#
# Needs what scripts/check.sh needs for the web, desktop and Android apps;
# wine with its 32-bit half, which the Windows installer's own maker runs
# (on Ubuntu, wine and wine32:i386); the Android SDK named by ANDROID_HOME;
# and the Android key (android/README.md, "Release builds"). Only Android's
# file carries a signature of its own: the others are vouched for by the
# release's signed SHA256SUMS. There is no macOS app, which only a Mac can
# build. Unlike release-build.sh, two runs don't make the same bytes.
set -eu
usage="usage: scripts/release-apps.sh <commit> <dir>, or --check"
commit="${1:?$usage}"
if [ "$commit" != --check ]; then
    mkdir -p "${2:?$usage}"
    out="$(cd "$2" && pwd)"
fi
cd "$(dirname "$0")/.."
# Where scripts/check.sh installs wasm-bindgen.
export PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin"

# Only what checks the Android key or signs with it is given it.
key="${MOOSE_ANDROID_KEY:-}"
password="${MOOSE_ANDROID_KEY_PASSWORD:-}"
signing="${MOOSE_ANDROID_SIGNING:-$PWD/android/native/signing.properties}"
unset MOOSE_ANDROID_KEY MOOSE_ANDROID_KEY_PASSWORD MOOSE_ANDROID_OWN_KEY
with_key() {
    MOOSE_ANDROID_KEY="$key" MOOSE_ANDROID_KEY_PASSWORD="$password" MOOSE_ANDROID_SIGNING="$signing" "$@"
}

with_key java android/scripts/ReleaseKey.java android
[ -d "${ANDROID_HOME:-}/platforms" ] || {
    echo "Set ANDROID_HOME to the Android SDK: a release isn't built where local.properties is." >&2
    exit 1
}
# The kind of processor a program in wine's Windows folder is made for.
made_for() { WINEDEBUG=-all wine "C:\\windows\\$1\\cmd.exe" /c 'echo %PROCESSOR_ARCHITECTURE%' 2>/dev/null | tr -d '\r'; }
[ "$(made_for syswow64)" = x86 ] || [ "$(made_for system32)" = x86 ] || {
    echo "The Windows installer needs wine with its 32-bit half (on Ubuntu, wine and wine32:i386)." >&2
    exit 1
}
[ "$commit" != --check ] || exit 0

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# On a signal, sh runs the line above only if it is told to exit.
trap 'exit 1' HUP INT TERM
git archive "$commit" | tar -x -C "$work"

cd "$work/web"
npm ci --ignore-scripts
cd "$work/android"
npm ci --ignore-scripts
npm run web
npx cap sync android
(cd native && with_key ./gradlew --no-daemon assembleRelease)
cp native/app/build/outputs/apk/release/app-release.apk "$out/moose-android.apk"
# Android updates an app only with one of the same key, so a file signed with
# another could never be put right. This looks at the file people will get.
apksigner="$(ls "$ANDROID_HOME"/build-tools/*/apksigner | sort -V | tail -n 1)"
signed="$("$apksigner" verify --print-certs "$out/moose-android.apk" | sed -n 's/^.*certificate SHA-256 digest: //p')"
[ "$signed" = "$(tr -d ':\r\n' < "$work/android/release-certificate" | tr A-F a-f)" ] || {
    rm -f "$out/moose-android.apk"
    echo "The Android app isn't signed with the key in android/release-certificate, but with: ${signed:-none}" >&2
    exit 1
}

cd "$work/desktop"
npm ci --ignore-scripts
npm run dist -- --publish never --x64 --win nsis --linux AppImage deb
cp dist/*.exe "$out/moose-windows-x64.exe"
cp dist/*.AppImage "$out/moose-linux-x64.AppImage"
cp dist/*.deb "$out/moose-linux-amd64.deb"
