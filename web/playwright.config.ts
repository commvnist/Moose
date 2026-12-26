import { defineConfig } from "@playwright/test";

// Browser tests against a real server on a fresh database, with LiveKit
// for calls. Build first: `npm run build` and `cargo build -p
// moose-server`; set MOOSE_TEST_LIVEKIT to a livekit-server binary.
export const PORT = Number(process.env.E2E_PORT ?? 8091);
/// A second server, for joining a community hosted elsewhere.
export const PORT_B = PORT + 1;
export const DOMAIN_B = "b.localhost";
/// Where the servers reach each other: these two, and those a test starts by
/// itself beside them.
export const originsOf = (servers: { domain: string; port: number }[]) => servers.map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(",");
export const PEERS = originsOf([
  { domain: "localhost", port: PORT },
  ...["b", "c", "e", "m", "f", "h", "v", "g"].map((name, i) => ({ domain: `${name}.localhost`, port: PORT_B + i })),
]);
export const LIVEKIT_PORT = PORT + 100;
/// The stand-in for LiveKit's room service that a test can make hostile
/// (scripts/e2e-livekit-api.mjs).
export const LIVEKIT_API_PORT = LIVEKIT_PORT + 3;

/// The browser the tests drive: another than Chromium with E2E_ENGINE.
export const ENGINE = (process.env.E2E_ENGINE ?? "chromium") as "chromium" | "firefox" | "webkit";
/// Firefox's settings: a fake microphone and camera, allowed without a
/// prompt, sound without a click, and a clipboard a test may read.
export const PREFERENCES = {
  "media.navigator.streams.fake": true,
  "media.navigator.permission.disabled": true,
  "media.autoplay.default": 0,
  "media.autoplay.blocking_policy": 0,
  "dom.events.testing.asyncClipboard": true,
  // A server that a test starts has a certificate of its own, which Firefox
  // takes over TCP alone: a request that it moves to HTTP/3 fails.
  "network.http.http3.enable": false,
};

export default defineConfig({
  testDir: "tests",
  timeout: 300_000,
  workers: 1,
  reporter: "list",
  use: {
    baseURL: `http://localhost:${PORT}`,
    trace: "off",
    // The app's service worker would answer requests before a test's
    // routes see them; the test of opening offline allows it for itself.
    serviceWorkers: "block",
    browserName: ENGINE,
    // A fake microphone and camera, allowed without a prompt; decoded
    // call audio plays without a click.
    launchOptions: {
      firefoxUserPrefs: PREFERENCES,
      args: ENGINE !== "chromium" ? [] : [
        "--use-fake-ui-for-media-stream",
        "--use-fake-device-for-media-stream",
        "--autoplay-policy=no-user-gesture-required",
        // Tests force garbage collection, so what a call must keep alive is
        // seen to be kept.
        "--js-flags=--expose-gc",
        // A test serves a changed copy of a worker's script; Chromium counts
        // such a script as coming from outside this machine and refuses
        // its connections to localhost.
        "--disable-features=LocalNetworkAccessChecks",
      ],
    },
  },
  webServer: [
    {
      command: `E2E_LIVEKIT_PORT=${LIVEKIT_PORT} sh scripts/e2e-livekit.sh`,
      url: `http://127.0.0.1:${LIVEKIT_PORT}/`,
      reuseExistingServer: false,
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: `E2E_LIVEKIT_PORT=${LIVEKIT_PORT} E2E_LIVEKIT_API_PORT=${LIVEKIT_API_PORT} node scripts/e2e-livekit-api.mjs`,
      url: `http://127.0.0.1:${LIVEKIT_API_PORT}/healthz`,
      reuseExistingServer: false,
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: `E2E_LIVEKIT_PORT=${LIVEKIT_PORT} E2E_LIVEKIT_API_PORT=${LIVEKIT_API_PORT} MOOSE_PEER_ORIGINS=${PEERS} sh scripts/e2e-server.sh`,
      url: `http://localhost:${PORT}/healthz`,
      reuseExistingServer: false,
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: `E2E_DOMAIN=${DOMAIN_B} E2E_PORT=${PORT_B} MOOSE_PEER_ORIGINS=${PEERS} E2E_DB=\${E2E_DB:-moose_e2e}_b sh scripts/e2e-server.sh`,
      url: `http://127.0.0.1:${PORT_B}/healthz`,
      reuseExistingServer: false,
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
  ],
});
