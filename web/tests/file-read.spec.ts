// What a reader keeps of the files messages carry, and how much of a
// file's answer it reads.

import { test, expect } from "@playwright/test";
import { FileSecrets, WrongLength, readSealed, type FileSecret } from "../src/fileRead";
import { watchConsole } from "./console";

watchConsole();

/// An answer streaming `total` bytes in pieces of `piece`, counting what
/// was pulled from it.
function answer(total: number, piece: number, length: number | null) {
  const pulled = { bytes: 0 };
  let sent = 0;
  const body = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (sent >= total) return controller.close();
      const n = Math.min(piece, total - sent);
      controller.enqueue(new Uint8Array(n).fill(sent % 251));
      sent += n;
      pulled.bytes = sent;
    },
  });
  const headers = length === null ? undefined : { "content-length": String(length) };
  return { response: new Response(body, { headers }), pulled };
}

test("an answer of exactly the expected length is read whole", async () => {
  const { response } = answer(200_064, 65_552, 200_064);
  expect((await readSealed(response, 200_064)).length).toBe(200_064);
  const unstated = answer(200_064, 65_552, null);
  expect((await readSealed(unstated.response, 200_064)).length).toBe(200_064);
});

test("an answer stating another length is refused before any of it is read", async () => {
  for (const stated of [200_063, 200_065, 100_000_064]) {
    const { response, pulled } = answer(stated, 65_552, stated);
    await expect(readSealed(response, 200_064)).rejects.toBeInstanceOf(WrongLength);
    // The stream's first pull may have run when the body was made.
    expect(pulled.bytes).toBeLessThanOrEqual(65_552);
  }
});

test("an answer running past the expected length is cut off there", async () => {
  const { response, pulled } = answer(100_000_000, 65_552, null);
  await expect(readSealed(response, 200_064)).rejects.toBeInstanceOf(WrongLength);
  expect(pulled.bytes).toBeLessThan(200_064 + 3 * 65_552);
  // Also when the expected length ends on a piece's edge.
  const aligned = answer(100_000_000, 65_552, null);
  await expect(readSealed(aligned.response, 3 * 65_552)).rejects.toBeInstanceOf(WrongLength);
});

test("an answer ending short is refused", async () => {
  const { response } = answer(200_000, 65_552, null);
  await expect(readSealed(response, 200_064)).rejects.toBeInstanceOf(WrongLength);
});

test("a message naming another message's file with other secrets changes nothing of the first", () => {
  const secrets = new FileSecrets();
  const honest: FileSecret = { blob: "b", readSecret: "r1", key: "k1", type: "image/png", size: 10 };
  const forged: FileSecret = { ...honest, readSecret: "r2", key: "k2" };
  secrets.set("chat.example", 5, 100, 0, honest);
  secrets.set("chat.example", 5, 101, 0, forged);
  expect(secrets.get("chat.example", 5, 100, 0)).toEqual(honest);
  expect(secrets.get("chat.example", 5, 101, 0)).toEqual(forged);
  // Places differ by where, channel and index too.
  expect(secrets.get("other.example", 5, 100, 0)).toBeUndefined();
  expect(secrets.get("chat.example", 6, 100, 0)).toBeUndefined();
  expect(secrets.get("chat.example", 5, 100, 1)).toBeUndefined();
});
