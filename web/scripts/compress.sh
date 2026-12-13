#!/bin/sh
# Adds a gzip copy beside each built asset; the server sends it to browsers
# that accept gzip (the engine's 5.5 MB shrinks to about 1.4 MB).
set -eu
cd "$(dirname "$0")/../dist/assets"
for f in *.wasm *.js *.css; do
  if [ -f "$f" ]; then gzip -9 -k -f "$f"; fi
done
