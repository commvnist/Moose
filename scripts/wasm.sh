#!/bin/sh
# Builds the core as WebAssembly and, with "bench N", runs the group-size
# benchmark for N devices in Node; with "bench-replay N", replays the
# log of a 1,000-member community: a year's (4,000 entries), or N entries.
# Needs: rustup target add wasm32-unknown-unknown; cargo install
# wasm-bindgen-cli --version <the wasm-bindgen version in Cargo.lock>.
set -eu
cd "$(dirname "$0")/.."
out="${WASM_OUT:-target/wasm-pkg}"
# The engine names the source files a panic comes from. Without the folders of
# whoever builds it, a commit's engine is the same bytes in the website and in
# the apps, wherever each is built, so that they can be compared.
cargo="${CARGO_HOME:-$HOME/.cargo}"
between="$(printf '\037')"
flags="${CARGO_ENCODED_RUSTFLAGS:-$(printf %s "${RUSTFLAGS:-}" | tr -s ' ' "$between")}"
export CARGO_ENCODED_RUSTFLAGS="${flags:+$flags$between}--remap-path-prefix=$PWD=/moose$between--remap-path-prefix=$cargo=/cargo"
cargo build -p moose-wasm --profile wasm --target wasm32-unknown-unknown
target="${WASM_TARGET:-web}"
case "${1:-}" in bench*) target=nodejs ;; esac
# Without the function names, which only a debugger reads: a sixth off the
# compressed download. (The profile's `strip` would also drop the section
# that tells wasm-bindgen which Wasm features the build uses.)
wasm-bindgen --target "$target" --remove-name-section --out-dir "$out" "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm/moose_wasm.wasm"
if grep -qF -e "$PWD/crates/" -e "$cargo/registry/" "$out/moose_wasm_bg.wasm"; then
  echo "The engine names folders of this machine, so it isn't the same bytes as one built elsewhere." >&2
  exit 1
fi
if [ "${1:-}" = bench ]; then
  node -e "console.log(require(require('path').resolve(process.argv[1], 'moose_wasm.js')).benchmark(Number(process.argv[2])))" "$out" "${2:-100}"
fi
if [ "${1:-}" = bench-replay ]; then
  node -e "console.log(require(require('path').resolve(process.argv[1], 'moose_wasm.js')).benchmark_replay(1000, Number(process.argv[2])))" "$out" "${2:-4000}"
fi
