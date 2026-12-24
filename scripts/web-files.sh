#!/bin/sh
# Lists what a server sends of a built web app, so that someone else can check
# a server against a release (docs/releases.md says how to read both lists).
#
#   scripts/web-files.sh <folder with the built app> <folder for the lists>
#
# moose-web.files      each file's SHA-256 and path
# moose-web.headers    for each path, the headers it is sent with
#
# The headers are those of crates/server/src/web.rs behind deploy/Caddyfile:
# change them here too. scripts/install-test.sh compares them with a server.
set -eu
dist="$(cd "${1:?usage: scripts/web-files.sh <built app> <folder>}" && pwd)"
out="$(cd "${2:?usage: scripts/web-files.sh <built app> <folder>}" && pwd)"
[ -f "$dist/index.html" ] || { echo "There's no built app in $dist." >&2; exit 1; }

policy="default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; \
connect-src 'self' wss: https:; img-src 'self' data: blob:; media-src blob:; style-src 'self'; \
font-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"
features="publickey-credentials-create=(self), publickey-credentials-get=(self), \
microphone=(self), camera=(self), geolocation=()"

headers() { # headers <path it is sent at> <the file>
    case "$2" in
        *.html) type=text/html ;;
        *.js) type=text/javascript ;;
        *.css) type=text/css ;;
        *.wasm) type=application/wasm ;;
        *.gz) type=application/gzip ;;
        *.br) type=application/octet-stream ;;
        *.png) type=image/png ;;
        *.svg) type=image/svg+xml ;;
        *.webmanifest) type=application/manifest+json ;;
        *.woff2) type=font/woff2 ;;
        *) echo "$2: add the type this file is sent with to scripts/web-files.sh." >&2; exit 1 ;;
    esac
    case "$1" in
        /assets/*) keep="public, max-age=31536000, immutable" ;;
        /sw.js) keep=no-store ;;
        *) keep=no-cache ;;
    esac
    printf "$1 %s\n" "cache-control: $keep" "content-security-policy: $policy" "content-type: $type" \
        "permissions-policy: $features" "referrer-policy: no-referrer" \
        "strict-transport-security: max-age=31536000" "x-content-type-options: nosniff"
}

cd "$dist"
files="$(find . -type f | sed 's|^\./||' | LC_ALL=C sort)"
# Both lists have a path end at a space or the line.
case "$files" in *[!A-Za-z0-9._/'
'-]*) echo "A file's name in $dist has a character other than letters, digits and . _ - in it." >&2; exit 1 ;; esac
# shellcheck disable=SC2086 # a list of names without spaces
sums="$(sha256sum $files)"
printf '%s\n' "$sums" > "$out/moose-web.files"
{
    headers / index.html
    for file in $files; do headers "/$file" "$file"; done
} > "$out/moose-web.headers.new"
mv "$out/moose-web.headers.new" "$out/moose-web.headers"
