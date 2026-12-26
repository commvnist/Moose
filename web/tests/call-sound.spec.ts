// A call's sound is sent so that its packets don't tell who speaks when: the
// connection is asked for even sound, and each packet is made one size.

import { test, expect } from "@playwright/test";
import { withoutStun } from "../src/callAddresses";
import { evenly, evenMessage, evenPackets, evenTransformer, hush, padded, silent, take } from "../src/callSound";

const ANSWER = [
  "v=0",
  "m=audio 9 UDP/TLS/RTP/SAVPF 111 63",
  "a=extmap:1 urn:ietf:params:rtp-hdrext:ssrc-audio-level",
  "a=extmap:4 urn:ietf:params:rtp-hdrext:sdes:mid",
  "a=rtpmap:111 opus/48000/2",
  "a=fmtp:111 minptime=10;useinbandfec=1;usedtx=1;maxaveragebitrate=96000",
  "a=rtpmap:63 red/48000/2",
  "a=fmtp:63 111/111",
  "m=video 9 UDP/TLS/RTP/SAVPF 96",
  "a=rtpmap:96 VP8/90000",
  "a=fmtp:96 max-fs=12288",
  "",
].join("\r\n");

test("a call asks no server for this device's address, and keeps its relays", () => {
  const relay = { username: "u", credential: "c" };
  const given = {
    iceTransportPolicy: "all" as const,
    iceServers: [
      { urls: ["stun:stun.l.google.com:19302", "stun:global.stun.twilio.com:3478"] },
      { urls: "stuns:stun.example:5349" },
      { urls: ["stun:own.example:3478", "turns:own.example:443?transport=tcp"], ...relay },
    ],
  };
  expect(withoutStun(given)).toEqual({
    iceTransportPolicy: "all",
    iceServers: [{ urls: ["turns:own.example:443?transport=tcp"], ...relay }],
  });
  expect(withoutStun(undefined)).toBeUndefined();
  expect(withoutStun({})).toEqual({});
});

test("the connection is asked for a constant bitrate, silence sent as sound is, and no loudness", () => {
  const lines = evenly(ANSWER).split("\r\n");
  expect(lines).toEqual(
    ANSWER.split("\r\n")
      .filter((l) => !l.includes("ssrc-audio-level"))
      .map((l) => (l.startsWith("a=fmtp:111") ? "a=fmtp:111 minptime=10;maxaveragebitrate=96000;useinbandfec=0;usedtx=0;cbr=1" : l)),
  );
  expect(evenly(evenly(ANSWER)), "asked again").toBe(evenly(ANSWER));
  const slower = evenly(ANSWER.replace("a=rtpmap:63", "a=ptime:20\r\na=maxptime:20\r\na=rtpmap:63"), 40).split("\r\n");
  expect(slower.filter((l) => /ptime:/.test(l))).toEqual(["a=ptime:40"]);
  expect(slower.filter((l) => !/ptime:/.test(l))).toEqual(lines);
  const bare = ANSWER.replace(/a=fmtp:111 .*\r\n/, "");
  expect(evenly(bare)).toContain("a=rtpmap:111 opus/48000/2\r\na=fmtp:111 useinbandfec=0;usedtx=0;cbr=1\r\n");
});

/// The frames of an Opus packet, as RFC 6716 section 3.2 has a decoder take
/// them apart.
function frames(packet: Uint8Array): number[][] {
  const lengthAt = (at: number): [length: number, after: number] =>
    packet[at]! < 252 ? [packet[at]!, at + 1] : [packet[at + 1]! * 4 + packet[at]!, at + 2];
  const cut = (from: number, end: number, count: number) => {
    const each = (end - from) / count;
    expect(Number.isInteger(each)).toBe(true);
    return Array.from({ length: count }, (_, i) => [...packet.subarray(from + i * each, from + (i + 1) * each)]);
  };
  const code = packet[0]! & 3;
  if (code === 0) return cut(1, packet.length, 1);
  if (code === 1) return cut(1, packet.length, 2);
  if (code === 2) {
    const [first, at] = lengthAt(1);
    return [[...packet.subarray(at, at + first)], [...packet.subarray(at + first)]];
  }
  const count = packet[1]! & 63;
  let at = 2;
  let end = packet.length;
  if (packet[1]! & 64) {
    let byte: number;
    do {
      byte = packet[at++]!;
      end -= byte === 255 ? 254 : byte;
    } while (byte === 255);
  }
  if (!(packet[1]! & 128)) return cut(at, end, count);
  const lengths: number[] = [];
  for (let i = 0; i < count - 1; i++) {
    const [length, after] = lengthAt(at);
    lengths.push(length);
    at = after;
  }
  const out: number[][] = [];
  for (const length of lengths) {
    out.push([...packet.subarray(at, at + length)]);
    at += length;
  }
  return [...out, [...packet.subarray(at, end)]];
}

const sound = (length: number, from = 1) => Array.from({ length }, (_, i) => (from + i * 7) % 256);

test("a packet of any form is padded to any size, and decodes to the same frames", () => {
  const FULL = 0xf8;
  const packets = [
    [FULL],
    [FULL, ...sound(80)],
    [FULL | 1, ...sound(80)],
    [FULL | 2, 30, ...sound(30), ...sound(41, 9)],
    [FULL | 2, 252, 1, ...sound(256), ...sound(41, 9)],
    [FULL | 3, 3, ...sound(90)],
    [FULL | 3, 2 | 128, 10, ...sound(10), ...sound(33, 5)],
    [FULL | 3, 2 | 64, 5, ...sound(60), 0, 0, 0, 0, 0],
    [FULL | 3, 2 | 64, 255, 3, ...sound(60), ...new Array(257).fill(0)],
  ].map((p) => new Uint8Array(p));
  for (const packet of packets) {
    const least = padded(packet, 0)!;
    expect(frames(least)).toEqual(frames(packet));
    for (let size = least.length; size < least.length + 800; size += size < least.length + 270 ? 1 : 53) {
      const even = padded(packet, size)!;
      expect(even.length).toBe(size);
      expect(even[0]! & 0xfc, "coded the same way").toBe(packet[0]! & 0xfc);
      expect(frames(even)).toEqual(frames(packet));
    }
  }
  expect(padded(new Uint8Array(), 100)).toBeNull();
  expect(padded(new Uint8Array([FULL | 3]), 100)).toBeNull();
  expect(padded(new Uint8Array([FULL | 3, 1 | 64, 255]), 100)).toBeNull();
});

/// What comes out for `packets` of the track `track` sent through the worker.
async function sent(packets: Uint8Array[], track: string, script: boolean) {
  const readable = new ReadableStream({
    start(controller) {
      for (const p of packets) controller.enqueue({ data: p.slice().buffer });
      controller.close();
    },
  });
  const writable = new WritableStream();
  let even: ReadableStream;
  if (script) even = evenTransformer({ readable, writable, options: { kind: "encode", trackId: track } }).readable;
  else {
    const message = { kind: "encode", data: { readableStream: readable, writableStream: writable, trackId: track } };
    evenMessage(message);
    even = message.data.readableStream;
  }
  const out: Uint8Array[] = [];
  for await (const frame of even as unknown as AsyncIterable<{ data: ArrayBuffer }>) out.push(new Uint8Array(frame.data));
  return out;
}

test("speech, silence and a talk key not held leave in packets that look the same", async () => {
  const packets = [240, 3, 180, 240, 1, 97].map((n, i) => new Uint8Array([0xf8, ...sound(n, i)]));
  for (const script of [false, true]) {
    const heard = await sent(packets, "a", script);
    expect(new Set(heard.map((p) => p.length))).toEqual(new Set([256]));
    expect(heard.map(frames)).toEqual(packets.map(frames));

    expect(hush({ kind: "hush", track: "b", on: true })).toBe(true);
    const hushed = await sent(packets, "b", script);
    expect(hushed.map((p) => [p.length, p[0]])).toEqual(heard.map((p) => [p.length, p[0]]));
    expect(new Set(hushed.map((p) => JSON.stringify(frames(p))))).toEqual(new Set([JSON.stringify(frames(silent(packets[0]!)))]));
    hush({ kind: "hush", track: "b", on: false });
    expect((await sent(packets, "b", script)).map(frames)).toEqual(packets.map(frames));
  }
  expect(hush({ kind: "encode" })).toBe(false);
});

/// What comes out for `packets` a member sent, on the way to the decoder.
async function received(packets: Uint8Array[], script: boolean) {
  const out: Uint8Array[] = [];
  const writable = new WritableStream({ write: (frame: { data: ArrayBuffer }) => void out.push(new Uint8Array(frame.data)) });
  const readable = new ReadableStream();
  let into: WritableStream;
  if (script) into = evenTransformer({ readable, writable, options: { kind: "decode" } }).writable;
  else {
    const message = { kind: "decode", data: { readableStream: readable, writableStream: writable } };
    evenMessage(message);
    into = message.data.writableStream;
  }
  const writer = into.getWriter();
  for (const p of packets) await writer.write({ data: p.slice().buffer });
  await writer.close();
  await expect.poll(() => out.length).toBe(packets.length);
  return out;
}

// Each way Opus has at a low bitrate, 40 ms a packet: speech, speech with
// high tones, and everything else in two frames, mono and stereo.
const WAYS = [0x50, 0x68 | 1, 0x78 | 1, 0xd8 | 1, 0xf8 | 1, 0xfc | 1];

test("sealed packets are all alike to the call server, and the others get what was in them", async () => {
  const packets = WAYS.map((toc, i) => new Uint8Array([toc, ...sound(100, i)]));
  take({ kind: "form", sealed: true, strict: false });
  try {
    for (const script of [false, true]) {
      const seen = await sent(packets, "s", script);
      // The second byte says that no frame follows, so that an app that
      // can't open the packet plays nothing.
      expect(new Set(seen.map((p) => `${p.length} ${p[0]} ${p[1]}`))).toEqual(new Set(["128 251 0"]));
      expect((await received(seen, script)).map((p) => [p[0]! & 0xfc, frames(p)])).toEqual(packets.map((p) => [p[0]! & 0xfc, frames(p)]));
      // What isn't sealed passes as it is.
      expect(await received(packets, script)).toEqual(packets);
    }
  } finally {
    take({ kind: "form", sealed: false, strict: false });
  }
});

test("while a higher bitrate takes hold, what would tell by its first byte is sent as silence of the same length", async () => {
  const low = WAYS.slice(0, 4).map((toc, i) => new Uint8Array([toc, ...sound(100, i)]));
  const high = [0, 1].map((i) => new Uint8Array([0xf9, ...sound(480, i)]));
  const stereo = [0, 1].map((i) => new Uint8Array([0xfd, ...sound(480, i)]));
  expect(take({ kind: "form", sealed: false, strict: true })).toBe(true);
  try {
    for (const script of [false, true]) {
      const seen = await sent([...low, ...high, ...low], "t", script);
      expect(new Set(seen.map((p) => p[0]))).toEqual(new Set([0xfb]));
      const none = [[0xff, 0xfe], [0xff, 0xfe]];
      expect(seen.map(frames)).toEqual([...low.map(() => none), ...high.map(frames), ...low.map(() => none)]);
      expect(new Set((await sent([...stereo, ...low], "u", script)).map((p) => p[0])), "in stereo too").toEqual(new Set([0xff]));
    }
  } finally {
    take({ kind: "form", sealed: false, strict: false });
  }
  expect(take({ kind: "hush" })).toBe(false);
});

test("a talk key not held sends silence as long as the packets it stands for", async () => {
  hush({ kind: "hush", track: "w", on: true });
  const packets = WAYS.map((toc, i) => new Uint8Array([toc, ...sound(100, i)]));
  const seen = await sent(packets, "w", false);
  expect(seen.map((p) => p[0]! & 0xfc)).toEqual(WAYS.map((toc) => toc & 0xfc));
  expect(seen.map((p) => frames(p).length)).toEqual(WAYS.map((toc) => (toc & 3) + 1));
  hush({ kind: "hush", track: "w", on: false });
});

/// `evenPackets` on a clock of the test's own, in ms: when each of the packets
/// of 20 ms that `came` at those times left, with a timer that comes every
/// `timer` ms, but not while `busy`.
async function left(came: number[], { timer = 5, busy = [0, 0] } = {}): Promise<number[]> {
  const { setInterval: every, clearInterval: never } = globalThis;
  const now = Object.getOwnPropertyDescriptor(performance, "now");
  let at = 0;
  let tick: (() => void) | null = null;
  let due = 0;
  Object.assign(globalThis, {
    setInterval: (go: () => void) => { tick = go; due = at + timer; return 1; },
    clearInterval: () => { tick = null; },
  });
  Object.defineProperty(performance, "now", { value: () => at, configurable: true });
  try {
    const { readable, writable } = evenPackets();
    const writer = writable.getWriter();
    const reader = readable.getReader();
    const times: number[] = [];
    const order: number[] = [];
    const reading = (async () => {
      for (let r = await reader.read(); !r.done; r = await reader.read()) {
        times.push(at);
        order.push((r.value as unknown as { n: number }).n);
      }
    })();
    const settle = () => new Promise((done) => setImmediate(done));
    let next = 0;
    for (const end = came.at(-1)! + 100; at < end; at++) {
      if (at >= busy[0]! && at < busy[1]!) continue;
      for (; next < came.length && came[next]! <= at; next++) void writer.write({ data: new Uint8Array([0xf8, 1, 2]).buffer, n: next } as never);
      await settle();
      if (tick && at >= due) {
        (tick as () => void)();
        due = Math.max(due + timer, at + 1);
      }
      await settle();
    }
    await writer.close();
    await reading;
    expect(order, "all of them, in order").toEqual(came.map((_, i) => i));
    return times;
  } finally {
    Object.assign(globalThis, { setInterval: every, clearInterval: never });
    if (now) Object.defineProperty(performance, "now", now);
    else delete (performance as { now?: unknown }).now;
  }
}

const each20 = (count: number) => Array.from({ length: count }, (_, i) => i * 20);

test("packets leave at a steady beat, however unevenly they come", async () => {
  const uneven = each20(60).map((t, i) => t + [0, 3, 1, 4, 2][(i * 7) % 5]!);
  const times = await left(uneven);
  expect(new Set(times.slice(1).map((t, i) => t - times[i]!))).toEqual(new Set([20]));
  for (const [i, t] of times.entries()) expect(t - uneven[i]!).toBeLessThanOrEqual(20);
});

test("after the computer was busy, or with a timer that comes seldom, packets wait no longer than before", async () => {
  const came = each20(200);
  const waits = (times: number[]) => times.map((t, i) => t - came[i]!);
  for (const ms of [60, 300, 2_000]) {
    const times = await left(came, { busy: [300, 300 + ms] });
    const after = came.findIndex((t) => t >= 300 + ms * 1.5 + 50);
    expect(Math.max(...waits(times).slice(after)), `${ms} ms`).toBeLessThanOrEqual(20);
    // What waited leaves one by one.
    expect(Math.min(...times.slice(1).map((t, i) => t - times[i]!)), `${ms} ms`).toBeGreaterThanOrEqual(4);
  }
  for (const timer of [7, 8, 16, 1_000]) expect(Math.max(...waits(await left(came, { timer }))), `each ${timer} ms`).toBeLessThanOrEqual(timer > 20 ? 45 : 20 + timer);
});
