import { defineConfig } from "@playwright/test";

// Browser tests against a real server on a fresh database. Build first:
// `npm run build` and `cargo build -p comvoip-server`.
export const PORT = Number(process.env.E2E_PORT ?? 8091);
/// A second server, for joining a community hosted elsewhere.
export const PORT_B = PORT + 1;
export const DOMAIN_B = "b.localhost";

export default defineConfig({
  testDir: "tests",
  timeout: 120_000,
  workers: 1,
  reporter: "list",
  use: {
    baseURL: `http://localhost:${PORT}`,
    trace: "off",
  },
  webServer: [
    {
      command: "sh scripts/e2e-server.sh",
      url: `http://localhost:${PORT}/healthz`,
      reuseExistingServer: false,
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: `E2E_DOMAIN=${DOMAIN_B} E2E_PORT=${PORT_B} E2E_DB=\${E2E_DB:-comvoip_e2e}_b sh scripts/e2e-server.sh`,
      url: `http://127.0.0.1:${PORT_B}/healthz`,
      reuseExistingServer: false,
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
  ],
});
