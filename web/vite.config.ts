import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

/// Emits `sw.js`, the service worker (sw/sw.js), with this build's assets
/// to keep and a release name made from their names, so each release that
/// changes any asset installs a new worker (and with it a new cache). A
/// change to the page alone needs none: the worker keeps the server's
/// newest page of its release.
function serviceWorker(): Plugin {
  return {
    name: "moose-service-worker",
    apply: "build",
    generateBundle(_options, bundle) {
      const assets = Object.keys(bundle)
        .filter((name) => name.startsWith("assets/"))
        .sort();
      // What the worker keeps later goes by these names (sw/sw.js, `LATE`).
      for (const late of ["livekit-client", "callWorker", "noiseWorklet"]) {
        if (!assets.some((name) => name.startsWith(`assets/${late}`))) this.error(`no file of the build is called ${late}: sw/sw.js names it`);
      }
      const release = createHash("sha256").update(assets.join("\n")).digest("hex").slice(0, 16);
      const source = readFileSync(new URL("./sw/sw.js", import.meta.url), "utf8")
        .replace("__RELEASE__", JSON.stringify(release))
        .replace("__ASSETS__", JSON.stringify(assets));
      this.emitFile({ type: "asset", fileName: "sw.js", source });
    },
  };
}

// `npm run dev` proxies the API and gateway to a server on port 8080.
export default defineConfig({
  plugins: [react(), serviceWorker()],
  worker: { format: "es" },
  build: { target: "es2022", assetsInlineLimit: 0 },
  server: {
    proxy: {
      "/v1": { target: "http://localhost:8080", ws: true },
    },
  },
});
