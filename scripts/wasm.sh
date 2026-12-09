#!/bin/sh
# Builds the core as WebAssembly and, with "bench N", runs the group-size
# benchmark for N devices in Node.
# Needs: rustup target add wasm32-unknown-unknown; cargo install
# wasm-bindgen-cli --version <the wasm-bindgen version in Cargo.lock>.
set -eu
cd "$(dirname "$0")/.."
out="${WASM_OUT:-target/wasm-pkg}"
cargo build -p comvoip-wasm --release --target wasm32-unknown-unknown
target="${WASM_TARGET:-web}"
[ "${1:-}" = bench ] && target=nodejs
wasm-bindgen --target "$target" --out-dir "$out" "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/comvoip_wasm.wasm"
if [ "${1:-}" = bench ]; then
  node -e "console.log(require(require('path').resolve(process.argv[1], 'comvoip_wasm.js')).benchmark(Number(process.argv[2])))" "$out" "${2:-100}"
fi
