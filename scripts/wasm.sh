#!/bin/sh
# Builds the core as WebAssembly and, with "bench N", runs the group-size
# benchmark for N devices in Node; with "bench-replay", replays a year's
# log of a 1,000-member community (4,000 entries).
# Needs: rustup target add wasm32-unknown-unknown; cargo install
# wasm-bindgen-cli --version <the wasm-bindgen version in Cargo.lock>.
set -eu
cd "$(dirname "$0")/.."
out="${WASM_OUT:-target/wasm-pkg}"
cargo build -p comvoip-wasm --profile wasm --target wasm32-unknown-unknown
target="${WASM_TARGET:-web}"
case "${1:-}" in bench*) target=nodejs ;; esac
# Without the function names, which only a debugger reads: a sixth off the
# compressed download. (The profile's `strip` would also drop the section
# that tells wasm-bindgen which Wasm features the build uses.)
wasm-bindgen --target "$target" --remove-name-section --out-dir "$out" "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm/comvoip_wasm.wasm"
if [ "${1:-}" = bench ]; then
  node -e "console.log(require(require('path').resolve(process.argv[1], 'comvoip_wasm.js')).benchmark(Number(process.argv[2])))" "$out" "${2:-100}"
fi
if [ "${1:-}" = bench-replay ]; then
  node -e "console.log(require(require('path').resolve(process.argv[1], 'comvoip_wasm.js')).benchmark_replay(1000, 4000))" "$out"
fi
