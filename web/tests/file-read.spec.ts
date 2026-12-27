// What a reader keeps of the files messages carry, and how much of a
// file's answer it reads.

import { test, expect } from "@playwright/test";
import { FileSecrets, FileTooLarge, WrongLength, fetchSealed, readSealed, type FileSecret } from "../src/fileRead";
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

/// A server that has `whole`, breaks off each answer after `most` bytes, and
/// counts what it sent and was asked for.
function breaking(whole: Uint8Array, most: number, takesRanges = true) {
  const told = { asked: [] as (string | null)[], sent: 0 };
  const ask = async (from: number) => {
    const range = from > 0 ? `bytes=${from}-` : null;
    told.asked.push(range);
    const start = takesRanges ? from : 0;
    const rest = whole.subarray(start);
    const part = rest.subarray(0, most);
    let given = false;
    const body = new ReadableStream<Uint8Array>({
      pull(controller) {
        if (given) return part.length < rest.length ? controller.error(new TypeError("network error")) : controller.close();
        given = true;
        told.sent += part.length;
        controller.enqueue(part);
      },
    });
    const headers: Record<string, string> = { "content-length": String(rest.length) };
    if (start > 0) headers["content-range"] = `bytes ${start}-${whole.length - 1}/${whole.length}`;
    return new Response(body, { status: start > 0 ? 206 : 200, headers });
  };
  return { ask, told };
}
const whole = new Uint8Array(1_000_000).map((_, i) => (i * 7) % 251);
const noWait = async () => undefined;

test("a file whose download breaks off goes on where it stopped", async () => {
  const { ask, told } = breaking(whole, 300_000);
  expect(await fetchSealed(ask, whole.length, noWait)).toEqual(whole);
  expect(told).toEqual({ asked: [null, "bytes=300000-", "bytes=600000-", "bytes=900000-"], sent: whole.length });
});

test("a download is made whole by a server that gives no parts, and given up where nothing more comes", async () => {
  let most = 300_000;
  const whole_ = breaking(whole, 300_000, false);
  const { told } = whole_;
  const better = (from: number) => {
    const { ask } = breaking(whole, (most += 400_000), false);
    told.asked.push(String(from));
    return ask(from);
  };
  expect(await fetchSealed(better, whole.length, noWait)).toEqual(whole);
  const stuck = { asked: 0 };
  const dead = async (from: number) => {
    stuck.asked++;
    if (from > 0) throw new TypeError("offline");
    return breaking(whole, 1000).ask(0);
  };
  await expect(fetchSealed(dead, whole.length, noWait)).rejects.toThrow();
  expect(stuck.asked).toBeGreaterThan(2);
  expect(stuck.asked).toBeLessThan(12);
  // One that never began is said at once.
  let asked = 0;
  await expect(fetchSealed(async () => (asked++, Promise.reject(new TypeError("offline"))), 10, noWait)).rejects.toThrow("offline");
  expect(asked).toBe(1);
});

test("no room is made for a file larger than the one its server has", async () => {
  const { ask } = breaking(whole, whole.length);
  await expect(fetchSealed(ask, 2 ** 50, noWait)).rejects.toBeInstanceOf(WrongLength);
  await expect(fetchSealed(async () => new Response("gone", { status: 404 }), 2 ** 50, noWait)).rejects.toMatchObject({ message: "answered 404" });
});

test("a file this device has no room for is said at once, and no answer is left open", async () => {
  const ended: string[] = [];
  const answer = (name: string, status: number, headers: Record<string, string>) =>
    new Response(new ReadableStream({ cancel: () => void ended.push(name) }), { status, headers });
  let asked = 0;
  const huge = async () => (asked++, answer("huge", 200, { "content-length": String(2 ** 50) }));
  await expect(fetchSealed(huge, 2 ** 50, noWait)).rejects.toBeInstanceOf(FileTooLarge);
  expect([asked, ended]).toEqual([1, ["huge"]]);

  // Its server starts again meanwhile.
  const { ask } = breaking(whole, 300_000);
  let down = 2;
  const back = async (from: number) => (from > 0 && down-- > 0 ? answer(`down ${down}`, 503, {}) : ask(from));
  expect(await fetchSealed(back, whole.length, noWait)).toEqual(whole);
  expect(ended).toEqual(["huge", "down 1", "down 0"]);
});

test("a part that isn't the one asked for is refused", async () => {
  const { ask } = breaking(whole, 300_000);
  const wrong = async (from: number) => {
    const answer = await ask(from);
    if (from === 0) return answer;
    const headers = new Headers(answer.headers);
    headers.set("content-range", `bytes ${from - 1}-${whole.length - 1}/${whole.length}`);
    return new Response(answer.body, { status: 206, headers });
  };
  await expect(fetchSealed(wrong, whole.length, noWait)).rejects.toBeInstanceOf(WrongLength);
});
