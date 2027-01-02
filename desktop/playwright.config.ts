import { defineConfig } from "@playwright/test";

// The desktop app against a real server on a fresh database. Build first:
// `npm run web` and `cargo build -p moose-server`.
export const PORT = Number(process.env.E2E_PORT ?? 8093);
/// A second server, for an account on another server.
export const PORT_B = PORT + 1;
export const DOMAIN_B = "b.localhost";

/// Every server of these tests is started with it: tests start some by themselves.
process.env.MOOSE_MARKS_KEY ??= "ab".repeat(32);

export default defineConfig({
  testDir: "tests",
  testMatch: "*.spec.ts",
  timeout: 120_000,
  // move.spec.ts: a test at a time on each of its disks.
  workers: (process.env.MOOSE_SMALL_DISK ?? "").split(":").length,
  reporter: "list",
  webServer: [
    {
      command: `E2E_PORT=${PORT} E2E_DB=\${E2E_DB:-moose_desktop} sh ../web/scripts/e2e-server.sh`,
      url: `http://localhost:${PORT}/healthz`,
      reuseExistingServer: false,
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: `E2E_DOMAIN=${DOMAIN_B} E2E_PORT=${PORT_B} E2E_DB=\${E2E_DB:-moose_desktop}_b sh ../web/scripts/e2e-server.sh`,
      url: `http://127.0.0.1:${PORT_B}/healthz`,
      reuseExistingServer: false,
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
  ],
});
