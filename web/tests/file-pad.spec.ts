// A file is padded before it is sealed: the reader fetches the padded length
// sealed, opens it and cuts it back to the file's size.

import { test, expect } from "@playwright/test";
import { readFileSync } from "node:fs";
import {
  attachment_fetch_len,
  attachment_padme,
  attachment_sealed_len,
  initSync,
} from "../src/wasm/moose_wasm.js";
import { cutToSize, openFile, padFile, sealFile } from "../src/files";
import { watchConsole } from "./console";

watchConsole();

initSync({ module: readFileSync(new URL("../src/wasm/moose_wasm_bg.wasm", import.meta.url)) });

const KEY = Buffer.alloc(32, 7).toString("base64url");

test("a padded file opens to exactly its own bytes", async () => {
  for (const size of [0, 1, 1000, 65_536, 200_001]) {
    const bytes = new Uint8Array(size).map((_, i) => (i * 31) % 251);
    const padded = attachment_padme(size);
    expect(padded).toBeGreaterThanOrEqual(size);
    const sealed = new Uint8Array(
      await (await sealFile(padFile(new Blob([bytes]), padded), KEY)).arrayBuffer(),
    );
    // What the reader fetches is exactly what the sender sealed.
    expect(sealed.length).toBe(attachment_fetch_len(size, padded));
    const opened = cutToSize(openFile(sealed, KEY, "image/png"), size, "image/png");
    expect(opened.size).toBe(size);
    expect(opened.type).toBe("image/png");
    expect(new Uint8Array(await opened.arrayBuffer())).toEqual(bytes);
  }
});

test("a padded size that isn't the size padded is refused, and none means unpadded", () => {
  expect(attachment_fetch_len(1000, 0)).toBe(attachment_sealed_len(1000));
  expect(() => attachment_fetch_len(1000, 1025)).toThrow();
  expect(() => attachment_fetch_len(1000, 1000)).toThrow();
});

test("a file sealed and opened in several groups of chunks keeps every byte in its place", async () => {
  // Past two groups of eight megabytes, and one that ends on a group's edge.
  for (const size of [128 * 65_536, 2 * 128 * 65_536 + 70_001]) {
    const bytes = Buffer.alloc(size);
    for (let at = 0; at < size; at += 4096) bytes.writeUInt32LE(at, Math.min(at, size - 4));
    const sealed = new Uint8Array(await (await sealFile(new Blob([bytes]), KEY)).arrayBuffer());
    expect(sealed.length).toBe(attachment_sealed_len(size));
    const opened = openFile(sealed, KEY, "video/mp4");
    expect(opened.type).toBe("video/mp4");
    expect(bytes.equals(Buffer.from(await opened.arrayBuffer()))).toBe(true);
  }
});

test("an upload whose answer never ends is broken off as lost", async () => {
  const { putSealed } = await import("../src/files");
  const real = (globalThis as any).XMLHttpRequest;
  let sent: any;
  (globalThis as any).XMLHttpRequest = class {
    upload = {};
    constructor() {
      sent = this;
    }
    open() {}
    setRequestHeader() {}
    send() {}
    aborted = false;
    abort(this: any) {
      this.aborted = true;
      this.onabort();
      this.onloadend();
    }
  };
  try {
    const { done } = putSealed("https://own.example/v1/media/00", "token", new Blob(["file"]), () => {});
    const failed = done.then(() => null, (error: Error) => error.message);
    sent.onprogress({ loaded: 1_000 });
    expect(sent.aborted).toBe(false);
    sent.onprogress({ loaded: 2 * 1024 * 1024 });
    expect(sent.aborted).toBe(true);
    expect(await failed).toContain("Can't reach the server.");
  } finally {
    (globalThis as any).XMLHttpRequest = real;
  }
});
