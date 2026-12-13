#!/bin/sh
# Builds the ComVOIP core and client engine to WebAssembly for the app's
# worker, into src/wasm (not committed), with the repository's own build.
set -eu
cd "$(dirname "$0")/../.."
WASM_OUT=web/src/wasm WASM_TARGET=web sh scripts/wasm.sh
