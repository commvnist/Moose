// @ts-check
// The page's way to the system's key store: Windows' DPAPI, or the keyring
// on Linux, through Electron's safeStorage. It seals a secret of 32 bytes
// for the page's own origin and opens it again; nothing is kept here
// (web/src/shared/store.ts keeps what was sealed). What can't be done is answered
// as { error }:
//   refused  a wrong argument, or sealed for another origin
//   none     no real store in this run of the app
//   later    the store didn't answer properly
//   lost     the store works, and this doesn't open with it
// The Android app answers the same (android/native/.../SystemKey.java).

/** @typedef {{ error: "refused" | "none" | "later" | "lost" }} Refusal */
/** @typedef {Pick<Electron.SafeStorage, "encryptStringAsync" | "decryptStringAsync">} Store */

const SECRET = 32;
const MOST = 4096;

/// How what each system's real store seals begins. On Linux Chromium seals
/// under a password built into itself, "v10", when it finds no keyring, and
/// says nothing of it: neither isAsyncEncryptionAvailable nor
/// getSelectedStorageBackend tells. macOS isn't tried, so it isn't offered.
/** @type {Partial<Record<NodeJS.Platform, { kind: "windows" | "keyring", real: RegExp }>>} */
const STORES = {
  win32: { kind: "windows", real: /^v10/ },
  linux: { kind: "keyring", real: /^v1[12]/ },
};

/**
 * @param {Store} store
 * @param {NodeJS.Platform} platform
 */
export function keyStore(store, platform) {
  const its = STORES[platform];
  const isReal = (/** @type {Uint8Array} */ blob) => !!its?.real.test(Buffer.from(blob.subarray(0, 3)).toString("latin1"));

  /// `text` sealed by a real store, or null where there is none.
  async function sealed(/** @type {string} */ text) {
    if (!its) return null;
    const blob = await store.encryptStringAsync(text);
    return isReal(blob) ? blob : null;
  }

  /** @returns {Promise<"windows" | "keyring" | "none">} */
  async function kind() {
    // Sealing something is the only way to see which key is used.
    return its && (await sealed("?").catch(() => null)) ? its.kind : "none";
  }

  return {
    kind,

    /**
     * @param {string} origin
     * @param {unknown} secret
     * @returns {Promise<{ blob: Uint8Array } | Refusal>}
     */
    async seal(origin, secret) {
      if (!(secret instanceof Uint8Array) || secret.length !== SECRET) return { error: "refused" };
      try {
        const blob = await sealed(JSON.stringify({ v: 1, origin, secret: Buffer.from(secret).toString("base64") }));
        return blob ? { blob: new Uint8Array(blob) } : { error: "none" };
      } catch {
        return { error: "later" };
      }
    },

    /**
     * @param {string} origin
     * @param {unknown} blob
     * @returns {Promise<{ secret: Uint8Array, again: boolean } | Refusal>}
     */
    async open(origin, blob) {
      if (!(blob instanceof Uint8Array) || !blob.length || blob.length > MOST) return { error: "refused" };
      if (!its) return { error: "none" };
      if (!isReal(blob)) return { error: "lost" };
      let opened;
      try {
        opened = await store.decryptStringAsync(Buffer.from(blob));
      } catch (error) {
        // Only this is the store's own no (electron_api_safe_storage.cc).
        if (!/Error while decrypting/.test(String(error))) return { error: "later" };
        // A keyring that is locked or missing in this run says the same.
        return { error: (await kind()) === "none" ? "none" : "lost" };
      }
      const held = parse(opened.result);
      if (!held) return { error: "lost" };
      if (held.origin !== origin) return { error: "refused" };
      return { secret: held.secret, again: opened.shouldReEncrypt };
    },
  };
}

/// What `seal` put in, or null.
/** @returns {{ origin: string, secret: Uint8Array } | null} */
function parse(/** @type {string} */ text) {
  try {
    const { v, origin, secret } = JSON.parse(text);
    if (v !== 1 || typeof origin !== "string" || typeof secret !== "string") return null;
    const bytes = new Uint8Array(Buffer.from(secret, "base64"));
    return bytes.length === SECRET ? { origin, secret: bytes } : null;
  } catch {
    return null;
  }
}
