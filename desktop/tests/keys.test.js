// The system's key store as the page meets it: a wrong answer either takes
// a password built into Chromium for a real store, or tells someone that
// their key is lost while the store is only away.

import { test } from "node:test";
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { keyStore } from "../src/keys.js";

const ORIGIN = "https://chat.example";
const secret = new Uint8Array(randomBytes(32));

/// Electron's safeStorage, sealing under `prefix` and opening only what it
/// sealed itself, with Electron's own words when it can't.
function store(/** @type {string} */ prefix, again = false) {
  /** @type {Map<string, string>} */
  const sealed = new Map();
  return {
    encryptStringAsync: async (/** @type {string} */ text) => {
      const blob = Buffer.concat([Buffer.from(prefix), randomBytes(16)]);
      sealed.set(blob.toString("hex"), text);
      return blob;
    },
    decryptStringAsync: async (/** @type {Buffer} */ blob) => {
      const result = sealed.get(blob.toString("hex"));
      if (result === undefined) {
        throw new Error("Error while decrypting the ciphertext provided to safeStorage.decryptStringAsync.");
      }
      return { result, shouldReEncrypt: again };
    },
  };
}

async function sealedBy(/** @type {ReturnType<typeof keyStore>} */ keys, origin = ORIGIN) {
  const answer = await keys.seal(origin, secret);
  assert.ok("blob" in answer, JSON.stringify(answer));
  return answer.blob;
}

test("a secret sealed by a real store opens for the same origin alone", async () => {
  for (const [platform, prefix, kind] of /** @type {const} */ ([["win32", "v10", "windows"], ["linux", "v11", "keyring"], ["linux", "v12", "keyring"]])) {
    const keys = keyStore(store(prefix), platform);
    assert.equal(await keys.kind(), kind);
    const blob = await sealedBy(keys);
    assert.deepEqual(await keys.open(ORIGIN, blob), { secret, again: false });
    assert.deepEqual(await keys.open("https://other.example", blob), { error: "refused" });
  }
});

test("Linux's built-in password is no store: nothing is sealed or opened with it", async () => {
  const builtIn = store("v10");
  const keys = keyStore(builtIn, "linux");
  assert.equal(await keys.kind(), "none");
  assert.deepEqual(await keys.seal(ORIGIN, secret), { error: "none" });
  const blob = await builtIn.encryptStringAsync(JSON.stringify({ v: 1, origin: ORIGIN, secret: Buffer.from(secret).toString("base64") }));
  assert.deepEqual(await keys.open(ORIGIN, blob), { error: "lost" });
});

test("a keyring that is away in this run isn't told as a lost key", async () => {
  const blob = await sealedBy(keyStore(store("v11"), "linux"));
  assert.deepEqual(await keyStore(store("v10"), "linux").open(ORIGIN, blob), { error: "none" });
  // There, with another key: the key that sealed it is gone.
  assert.deepEqual(await keyStore(store("v11"), "linux").open(ORIGIN, blob), { error: "lost" });
});

test("only the store's own no is told as a lost key", async () => {
  const real = store("v10");
  const blob = await sealedBy(keyStore(real, "win32"));
  for (const words of ["safeStorage.decryptStringAsync is temporarily unavailable. Please try again.", "something new"]) {
    const away = { ...real, decryptStringAsync: async () => Promise.reject(new Error(words)) };
    assert.deepEqual(await keyStore(away, "win32").open(ORIGIN, blob), { error: "later" }, words);
  }
  const broken = { ...real, encryptStringAsync: async () => Promise.reject(new Error("no")) };
  assert.deepEqual(await keyStore(broken, "win32").seal(ORIGIN, secret), { error: "later" });
});

test("a better key is told of, and a system that wasn't tried has no store", async () => {
  const keys = keyStore(store("v11", true), "linux");
  assert.deepEqual(await keys.open(ORIGIN, await sealedBy(keys)), { secret, again: true });
  const mac = keyStore(store("v10"), "darwin");
  assert.equal(await mac.kind(), "none");
  assert.deepEqual(await mac.seal(ORIGIN, secret), { error: "none" });
  assert.deepEqual(await mac.open(ORIGIN, Buffer.from("v10abc")), { error: "none" });
});

test("anything but 32 bytes to seal, or a blob to open, is refused", async () => {
  const keys = keyStore(store("v11"), "linux");
  for (const wrong of [undefined, null, "secret", {}, new Uint8Array(31), new Uint8Array(33), new ArrayBuffer(32), [1]]) {
    assert.deepEqual(await keys.seal(ORIGIN, wrong), { error: "refused" });
  }
  for (const wrong of [undefined, "blob", new Uint8Array(0), new Uint8Array(5000)]) {
    assert.deepEqual(await keys.open(ORIGIN, wrong), { error: "refused" });
  }
});
