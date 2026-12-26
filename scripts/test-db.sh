#!/bin/sh
# Starts a throwaway PostgreSQL and Valkey for the server's integration
# tests and prints the variables the tests read. Needs Docker.
#
#   eval "$(scripts/test-db.sh)"; cargo test
set -eu
name=moose-test-db
# Each test runs servers of its own, and each server up to 20 connections:
# many at once pass the usual limit of 100, and then wait until they fail.
# Each also leaves a database behind, and what PostgreSQL counts for all of
# them passes the 64 MB of shared memory a container has by default. Nothing
# in it is to outlast the machine, so it needn't wait for the disk.
if ! docker inspect "$name" >/dev/null 2>&1; then
  docker run -d --rm --name "$name" --shm-size 1g -p 127.0.0.1:55432:5432 \
    -e POSTGRES_HOST_AUTH_METHOD=trust postgres:18 -c max_connections=1000 \
    -c fsync=off -c synchronous_commit=off -c full_page_writes=off >/dev/null
  until docker exec "$name" pg_isready -U postgres >/dev/null 2>&1; do sleep 1; done
fi
valkey=moose-test-valkey
if ! docker inspect "$valkey" >/dev/null 2>&1; then
  docker run -d --rm --name "$valkey" -p 127.0.0.1:56379:6379 valkey/valkey:9-alpine >/dev/null
  until docker exec "$valkey" valkey-cli ping >/dev/null 2>&1; do sleep 1; done
fi
echo "export MOOSE_TEST_DATABASE_URL=postgres://postgres@127.0.0.1:55432/postgres"
echo "export MOOSE_TEST_VALKEY_URL=redis://127.0.0.1:56379"
