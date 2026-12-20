// The policy the app's pages ship under, for a page Vite serves as it is
// written.

import { readFileSync } from "node:fs";

/// As the server sends it (crates/server/src/web.rs), but that Vite puts
/// scripts and styles in the page.
export function shippedPolicy(): string {
  const source = readFileSync(new URL("../../../crates/server/src/web.rs", import.meta.url), "utf8");
  const written = /let policy = format!\(\s*"([^"]+)"/.exec(source)?.[1];
  if (!written) throw new Error("the policy isn't where the tests look for it");
  return written
    .replace(/\\\n\s*/g, "")
    .replace("{connect}", "ws: wss: http: https:")
    .replace(/(script-src|style-src) [^;]+/g, "$& 'unsafe-inline' 'unsafe-eval'");
}
