#!/bin/sh
# Starts a server for the browser tests on a fresh database, serving a
# copy of the built app in web/dist. E2E_DOMAIN, E2E_PORT and E2E_DB name a second
# server (browsers take any *.localhost to be this machine). Needs MOOSE_TEST_DATABASE_URL (a PostgreSQL
# server the tests may create databases on) and target/debug/comvoipd.
set -eu
cd "$(dirname "$0")/../.."
: "${MOOSE_TEST_DATABASE_URL:?set it to a PostgreSQL URL the tests may create databases on}"
db="${E2E_DB:-comvoip_e2e}"
psql -q "$MOOSE_TEST_DATABASE_URL" -c "DROP DATABASE IF EXISTS $db WITH (FORCE)" -c "CREATE DATABASE $db"
base="${MOOSE_TEST_DATABASE_URL%/*}"
export MOOSE_DATABASE_URL="$base/$db"
export MOOSE_DOMAIN="${E2E_DOMAIN:-localhost}"
export MOOSE_LISTEN="127.0.0.1:${E2E_PORT:-8091}"
export MOOSE_WEB_ORIGIN="http://$MOOSE_DOMAIN:${E2E_PORT:-8091}"
# The built app and files, each in a fresh folder per server: a test that
# changes the app's files on disk, as a release does, changes only its own
# server's copy, never web/dist that other runs serve.
export MOOSE_WEB_DIR="${TMPDIR:-/tmp}/comvoip_e2e_web_$db"
rm -rf "$MOOSE_WEB_DIR" && cp -R web/dist "$MOOSE_WEB_DIR"
export MOOSE_MEDIA_DIR="${TMPDIR:-/tmp}/comvoip_e2e_media_$db"
rm -rf "$MOOSE_MEDIA_DIR" && mkdir -p "$MOOSE_MEDIA_DIR"
if [ -n "${E2E_LIVEKIT_PORT:-}" ]; then
  # Calls through the LiveKit that scripts/e2e-livekit.sh starts.
  export MOOSE_LIVEKIT_URL="ws://127.0.0.1:$E2E_LIVEKIT_PORT"
  export MOOSE_LIVEKIT_API_URL="http://127.0.0.1:${E2E_LIVEKIT_API_PORT:-$E2E_LIVEKIT_PORT}"
  export MOOSE_LIVEKIT_API_KEY=comvoip
  export MOOSE_LIVEKIT_API_SECRET=e2e-livekit-secret-of-at-least-32-characters
fi
exec target/debug/comvoipd serve
