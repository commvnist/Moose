#!/bin/sh
# Starts a server for the browser tests on a fresh database, serving the
# built app from web/dist. E2E_DOMAIN, E2E_PORT and E2E_DB name a second
# server (browsers take any *.localhost to be this machine). Needs COMVOIP_TEST_DATABASE_URL (a PostgreSQL
# server the tests may create databases on) and target/debug/comvoipd.
set -eu
cd "$(dirname "$0")/../.."
: "${COMVOIP_TEST_DATABASE_URL:?set it to a PostgreSQL URL the tests may create databases on}"
db="${E2E_DB:-comvoip_e2e}"
psql -q "$COMVOIP_TEST_DATABASE_URL" -c "DROP DATABASE IF EXISTS $db WITH (FORCE)" -c "CREATE DATABASE $db"
base="${COMVOIP_TEST_DATABASE_URL%/*}"
export COMVOIP_DATABASE_URL="$base/$db"
export COMVOIP_DOMAIN="${E2E_DOMAIN:-localhost}"
export COMVOIP_LISTEN="127.0.0.1:${E2E_PORT:-8091}"
export COMVOIP_WEB_ORIGIN="http://$COMVOIP_DOMAIN:${E2E_PORT:-8091}"
export COMVOIP_WEB_DIR=web/dist
exec target/debug/comvoipd serve
