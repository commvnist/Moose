#!/bin/sh
# Starts a throwaway PostgreSQL and Valkey for the server's integration
# tests and prints the variables the tests read. Needs Docker.
#
#   eval "$(scripts/test-db.sh)"; cargo test
set -eu
name=comvoip-test-db
if ! docker inspect "$name" >/dev/null 2>&1; then
  docker run -d --rm --name "$name" -p 127.0.0.1:55432:5432 \
    -e POSTGRES_HOST_AUTH_METHOD=trust postgres:18 >/dev/null
  until docker exec "$name" pg_isready -U postgres >/dev/null 2>&1; do sleep 1; done
fi
valkey=comvoip-test-valkey
if ! docker inspect "$valkey" >/dev/null 2>&1; then
  docker run -d --rm --name "$valkey" -p 127.0.0.1:56379:6379 valkey/valkey:9-alpine >/dev/null
  until docker exec "$valkey" valkey-cli ping >/dev/null 2>&1; do sleep 1; done
fi
echo "export COMVOIP_TEST_DATABASE_URL=postgres://postgres@127.0.0.1:55432/postgres"
echo "export COMVOIP_TEST_VALKEY_URL=redis://127.0.0.1:56379"
