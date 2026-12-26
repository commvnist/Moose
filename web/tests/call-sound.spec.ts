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

test("packets leave at a steady beat, whenever within it they came, and none waits more than 20 ms", async () => {
  // The clock, turned by hand.
  const { setInterval: real } = globalThis;
  let tick = () => {};
  (globalThis as any).setInterval = (go: () => void, ms: number) => {
    expect(ms).toBe(5);
    tick = go;
    return 0;
  };
  try {
    const { readable, writable } = evenPackets();
    const writer = writable.getWriter();
    const reader = readable.getReader();
    let now = 0;
    const left: number[] = [];
    void (async () => {
      while (!(await reader.read()).done) left.push(now);
    })();
    const settle = () => new Promise((done) => setTimeout(done, 1));
    // One each 20 ms, which is 4 ticks, but for some that come early or late.
    const came = [0, 4, 9, 11, 16, 22, 24, 27, 32];
    for (; now < 40; now++) {
      if (now) tick();
      await settle();
      if (came.includes(now)) void writer.write({ data: new Uint8Array([0xf8, 1, 2]).buffer } as RTCEncodedAudioFrame);
      await settle();
    }
    expect(left).toEqual(came.map((_, i) => 3 + i * 4));
    // After a pause, or where two clocks drift apart, it finds its step anew.
    void writer.write({ data: new Uint8Array([0xf8, 1, 2]).buffer } as RTCEncodedAudioFrame);
    await settle();
    for (let i = 0; i < 4; i++) {
      now++;
      tick();
      await settle();
    }
    expect(left).toHaveLength(came.length + 1);
  } finally {
    globalThis.setInterval = real;
  }
});
