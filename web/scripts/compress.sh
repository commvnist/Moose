#!/bin/sh
# Adds a gzip copy beside each built asset; the server sends it to browsers
# that accept gzip (the engine's 5.5 MB shrinks to about 1.4 MB). No name
# or time goes in the gzip header (-n), so a rebuild makes the same bytes.
set -eu
cd "$(dirname "$0")/../dist/assets"
for f in *.wasm *.js *.css; do
  if [ -f "$f" ]; then gzip -9 -n -k -f "$f"; fi
done
