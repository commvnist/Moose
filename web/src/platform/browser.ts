// The website's platform: no app bridges, and no system key store.

import type { Platform } from "./types";

export function browser(): Platform {
  return {
    name: "browser",
    inApp: false,
    inPhoneApp: false,
    askKeyStore: async () => ({ error: "none" }),
  };
}
