import { defineConfig } from "@playwright/test";

// Browser tests against a real server on a fresh database. Build first:
// `npm run build` and `cargo build -p comvoip-server`.
export const PORT = Number(process.env.E2E_PORT ?? 8091);

export default defineConfig({
  testDir: "tests",
  timeout: 120_000,
  workers: 1,
  reporter: "list",
  use: {
    baseURL: `http://localhost:${PORT}`,
    trace: "off",
  },
  webServer: {
    command: "sh scripts/e2e-server.sh",
    url: `http://localhost:${PORT}/healthz`,
    reuseExistingServer: false,
    stdout: "pipe",
    stderr: "pipe",
    timeout: 60_000,
  },
});
