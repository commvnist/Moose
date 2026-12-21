// Reading a file its sender padded before sealing, as apps will send them
// from the release after this one: the reader fetches the padded length
// sealed, opens it and cuts it back to the file's size.

import { test, expect } from "@playwright/test";
import { readFileSync } from "node:fs";
import {
  attachment_fetch_len,
  attachment_padme,
  attachment_sealed_len,
  initSync,
} from "../src/wasm/comvoip_wasm.js";
import { cutToSize, openFile, sealFile } from "../src/files";
import { watchConsole } from "./console";

watchConsole();

initSync({ module: readFileSync(new URL("../src/wasm/comvoip_wasm_bg.wasm", import.meta.url)) });

const KEY = Buffer.alloc(32, 7).toString("base64url");

test("a padded file opens to exactly its own bytes", async () => {
  for (const size of [0, 1, 1000, 65_536, 200_001]) {
    const bytes = new Uint8Array(size).map((_, i) => (i * 31) % 251);
    const padded = attachment_padme(size);
    expect(padded).toBeGreaterThanOrEqual(size);
    const sealed = new Uint8Array(
      await (await sealFile(new Blob([bytes, new Uint8Array(padded - size)]), KEY)).arrayBuffer(),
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
