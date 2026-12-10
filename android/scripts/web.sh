#!/bin/sh
# Builds what the app ships into www/: the setup page (shared with the
# desktop app) at its root, and the web app's packaged build under app/.
set -eu
here="$(cd "$(dirname "$0")/.." && pwd)"
rm -rf "$here/www"
mkdir -p "$here/www"
cp "$here/../desktop/src/setup/"* "$here/www/"
cd "$here/../web"
npm run wasm
VITE_COMVOIP_PACKAGED=1 npx --no-install vite build --outDir "$here/www/app" --emptyOutDir
