#!/bin/sh
# Adds a Brotli and a gzip copy beside each built asset; the server sends a
# browser the smallest it accepts (the engine's 4.8 MB shrink to about 1.0 MB
# and 1.4 MB). A rebuild with the same Node makes the same bytes: no name or
# time goes in the gzip header (-n), and Brotli has none. Each copy is
# unpacked and compared, since browsers keep what they are sent for a year.
#
#   web/scripts/compress.sh [<folder of the assets>]
set -eu
cd "${1:-$(dirname "$0")/../dist/assets}"
for f in *.wasm *.js *.css; do
  if [ -f "$f" ]; then gzip -9 -n -k -f "$f"; fi
done
node -e '
const { readdirSync, readFileSync, writeFileSync } = require("node:fs");
const { brotliCompressSync, brotliDecompressSync, gunzipSync, constants: c } = require("node:zlib");
for (const f of readdirSync(".").filter((f) => /\.(wasm|js|css)$/.test(f))) {
  const whole = readFileSync(f);
  const params = { [c.BROTLI_PARAM_QUALITY]: 11, [c.BROTLI_PARAM_LGWIN]: 24, [c.BROTLI_PARAM_SIZE_HINT]: whole.length };
  writeFileSync(`${f}.br`, brotliCompressSync(whole, { params }));
  for (const [copy, unpack] of [[`${f}.br`, brotliDecompressSync], [`${f}.gz`, gunzipSync]])
    if (!unpack(readFileSync(copy)).equals(whole)) throw new Error(`${copy} does not unpack to ${f}`);
}'
