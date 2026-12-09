# ComVOIP web app

The browser app: the invite page, one-step sign-up and the chat. The client
engine runs as WebAssembly in a worker that holds the keys; the page asks it
for what to show. `comvoipd` serves the built app from `COMVOIP_WEB_DIR`
(the image puts it at `/usr/share/comvoip/web`).

Needs Node 22, the `wasm32-unknown-unknown` Rust target and
`wasm-bindgen-cli` at the version `Cargo.lock` pins.

```sh
npm ci --ignore-scripts
npm run build                       # engine to WebAssembly, type check, bundle into dist/
cargo build -p comvoip-server       # the server the tests run
COMVOIP_TEST_DATABASE_URL=postgres://… npm test
```

The tests start a server on a fresh database (`scripts/e2e-server.sh`) and
drive Chromium with a virtual passkey authenticator. `E2E_SHOTS=<folder>`
saves screenshots of each screen.

For development, `npm run dev` serves the app with hot reload and passes
`/v1` to a server on port 8080.
