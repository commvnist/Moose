#!/bin/sh
# Builds a commit's desktop and Android apps, as a release holds them, into
# a directory:
#   moose-windows-x64.exe        the Windows installer
#   moose-linux-x64.AppImage     the Linux app, for any distribution
#   moose-linux-amd64.deb        the Linux app, for Debian and Ubuntu
#   moose-android.apk            the Android app, signed with the kept key
#
#   moose-apps.tools             which versions of the tools made them
#
#   scripts/release-apps.sh <commit> <dir>
#   scripts/release-apps.sh --check     only whether all it needs is there
#   scripts/release-apps.sh --to-compare <commit> <dir>
#
# With --to-compare it needs no key: Android's file is signed with one made for
# this and thrown away. scripts/same-apps.mjs compares such files with others.
#
# Needs what scripts/check.sh needs for the web, desktop and Android apps;
# wine with its 32-bit half, which the Windows installer's own maker runs
# (on Ubuntu, wine and wine32:i386); the Android SDK named by ANDROID_HOME;
# and the Android key (android/README.md, "Release builds"). Only Android's
# file carries a signature of its own: the others are vouched for by the
# release's signed SHA256SUMS. There is no macOS app, which only a Mac can
# build.
#
# The same commit gives the same files wherever and whenever it is built with
# the same tools, but for Android's signature: every time is the commit's, and
# nothing goes in of the folder, the language or the settings of whoever builds.
set -eu
usage="usage: scripts/release-apps.sh [--to-compare] <commit> <dir>, or --check"
compare=""
if [ "${1:-}" = --to-compare ]; then compare=1; shift; fi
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

[ -n "$compare" ] || with_key java android/scripts/ReleaseKey.java android
[ -d "${ANDROID_HOME:-}/platforms" ] || {
    echo "Set ANDROID_HOME to the Android SDK: a release isn't built where local.properties is." >&2
    exit 1
}
if [ "$commit" != --check ]; then
    made="$(mktemp -d)"
    # Gradle and wine may still be writing there as they end.
    trap 'rm -rf "$made" || { sleep 5; rm -rf "$made"; }' EXIT
    # On a signal, sh runs the line above only if it is told to exit.
    trap 'exit 1' HUP INT TERM
fi
# Some versions of wine crash where this is set.
unset TMPDIR
# The kind of processor a program in wine's Windows folder is made for.
made_for() { WINEDEBUG=-all wine "C:\\windows\\$1\\cmd.exe" /c 'echo %PROCESSOR_ARCHITECTURE%' 2>/dev/null | tr -d '\r'; }
[ "$(made_for syswow64)" = x86 ] || [ "$(made_for system32)" = x86 ] || {
    echo "The Windows installer needs wine with its 32-bit half (on Ubuntu, wine and wine32:i386)." >&2
    exit 1
}
[ "$commit" != --check ] || exit 0

work="$made/source"
umask 022
SOURCE_DATE_EPOCH="$(git log -1 --format=%ct "$commit")"
export SOURCE_DATE_EPOCH TZ=UTC LC_ALL=C.UTF-8
# One thread, as newer versions of xz cut the file up for several.
export XZ_DEFAULTS=-T1
# electron-builder puts the number of a CI's run into the program's version.
unset BUILD_NUMBER TRAVIS_BUILD_NUMBER APPVEYOR_BUILD_NUMBER CIRCLE_BUILD_NUM BUILD_BUILDNUMBER CI_PIPELINE_IID
mkdir "$work"
git archive "$commit" | tar -x --no-same-permissions -C "$work"
if [ -n "$compare" ]; then
    key="$made/key.p12" password=throwaway
    keytool -genkeypair -keystore "$key" -storetype PKCS12 -alias moose -keyalg RSA -validity 1 \
        -dname CN=compare -storepass "$password"
    export MOOSE_ANDROID_OWN_KEY=1
fi
# In the order they come into play. Another version may make other bytes.
platform="$(sed -n 's/^ *compileSdkVersion = //p' "$work/android/native/variables.gradle")"
{
    echo "rustc $(rustc --version | cut -d' ' -f2)"
    echo "wasm-bindgen $(wasm-bindgen --version | cut -d' ' -f2)"
    echo "node $(node --version)"
    echo "java $(java -XshowSettings:properties -version 2>&1 | sed -n 's/^ *java\.runtime\.version = //p')"
    echo "android-platform $platform revision $(sed -n 's/^Pkg\.Revision=//p' "$ANDROID_HOME/platforms/android-$platform"*/source.properties | sort -V | tail -n 1)"
    echo "tar $(tar --version | sed -n '1s/.* //p')"
    echo "xz $(xz --version | sed -n '1s/.* //p')"
    echo "ar $(ar --version | sed -n '1s/.* //p')"
    echo "wine $(wine --version | cut -d' ' -f1)"
} > "$out/moose-apps.tools"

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
[ -n "$compare" ] || [ "$signed" = "$(tr -d ':\r\n' < "$work/android/release-certificate" | tr A-F a-f)" ] || {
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
