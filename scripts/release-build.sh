#!/bin/sh
# Builds a commit's release files into a directory, the same bytes from
# any machine: the server, the bot program, the web app and what a server sends of it, the
# server image, age for backups, and the files of deploy/ that a server is
# installed with.
#
#   scripts/release-build.sh <commit> <dir>
#
# The build sees only the commit's files (git archive), never local
# changes or untracked files, and takes its times from the commit.
# Behind a TLS-intercepting proxy set MOOSE_CACERT to its CA bundle.
set -eu
commit="${1:?usage: scripts/release-build.sh <commit> <dir>}"
out="${2:?usage: scripts/release-build.sh <commit> <dir>}"
cd "$(dirname "$0")/.."

epoch="$(git log -1 --format=%ct "$commit")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
git archive "$commit" | tar -x -C "$work"
mkdir -p "$out"
set -- --build-arg SOURCE_DATE_EPOCH="$epoch"
if [ -n "${MOOSE_CACERT:-}" ]; then set -- "$@" --secret id=cacert,src="$MOOSE_CACERT"; fi
docker buildx build "$@" --platform linux/amd64 -f "$work/deploy/Dockerfile" \
    --target artifacts --output type=local,dest="$out" "$work"
for f in install.sh compose.yaml Caddyfile livekit.yaml after-restore.sql; do cp "$work/deploy/$f" "$out/$f"; done
