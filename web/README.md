# Moose web app

The browser app: the invite page, one-step sign-up, the chat and calls. The client
engine runs as WebAssembly in a worker that holds the keys; the page asks it
for what to show. `moosed` serves the built app from `MOOSE_WEB_DIR`
(the image puts it at `/usr/share/moose/web`).

Needs Node 22, the `wasm32-unknown-unknown` Rust target and
`wasm-bindgen-cli` at the version `Cargo.lock` pins.

```sh
npm ci --ignore-scripts
npm run build                       # engine to WebAssembly, type check, bundle into dist/
cargo build -p moose-server       # the server the tests run
MOOSE_TEST_DATABASE_URL=postgres://… MOOSE_TEST_LIVEKIT=/path/to/livekit-server MOOSE_TEST_CADDY=/path/to/caddy npm test
```

`tests/doors.spec.ts` runs that Caddy, of the version `deploy/compose.yaml`
names, on port 443 of 127.0.0.1 and 127.0.0.2, so whoever runs the tests has
to be allowed to use that port.

The tests start two servers on fresh databases (`scripts/e2e-server.sh`)
and a LiveKit server for calls (`scripts/e2e-livekit.sh`; the binary at the
version `deploy/compose.yaml` names, copied from its image), with the first
server reaching LiveKit's room service through `scripts/e2e-livekit-api.mjs`,
which a test can make hostile. The test of choosing a call's server starts
two more servers with a LiveKit each (ports `E2E_PORT`+6 and +7, and the
first LiveKit's port +10 and +20). The tests drive Chromium with a virtual passkey authenticator and a fake microphone. Each main screen is checked
against WCAG 2.2 A and AA with axe (`@axe-core/playwright`); `E2E_SHOTS=<folder>`
saves screenshots of those screens.

The app keeps the messages a device receives in IndexedDB
(`moose-history`), sealed under the same storage key as the account
(kept wrapped under a passkey, a PIN or passphrase, or both, once the device is locked;
docs/design/0003-device-lock.md), so a conversation whose server is gone can still be read.
Message search runs over those kept messages, on the device: servers
never see what is searched for. Its index is a database of its own
(`moose-search`), so an app from before search still opens the
messages' database. Per channel it holds chunks of a few hundred
messages, each a list of the words they hold, sealed under the same key
and bound to its place; at rest it shows the place, channel and message
ids the messages' own keys show, and each chunk's sealed size, never a
word. A device whose index is missing or broken makes it again from the
kept messages, a batch at a time, and so does a device locked for the
first time, once what it keeps is sealed under the new key. Building with
`VITE_MOOSE_LOCAL_HISTORY=0` turns keeping off, and with it search;
the app then erases what it kept, the index included, when it starts.

For development, `npm run dev` serves the app with hot reload and passes
`/v1` to a server on port 8080.
