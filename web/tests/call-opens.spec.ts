// Whose frames come and don't open, as callOpens.ts notices it in LiveKit's
// worker: with the messages LiveKit's page code sends stood in for, and a clock
// the test moves. That LiveKit's own worker is watched so, onboarding.spec.ts
// shows in real calls.

import { test, expect } from "@playwright/test";
import { Openings, UNOPENED_MS, type Opens } from "../src/shared/callOpens";
import { watchConsole } from "./console";

watchConsole();

type Frame = RTCEncodedAudioFrame;
const frame = (...bytes: number[]) => ({ data: new Uint8Array(bytes).buffer }) as unknown as Frame;
const SEALED = [1, 2, 3, 4, 5, 6];
const TRAILER = [9, 9, 9];

function setUp() {
  const said: Opens[] = [];
  const clock = { now: 0 };
  const opens = new Openings((word) => said.push(word), () => clock.now);
  opens.message({ kind: "setSifTrailer", data: { trailer: new Uint8Array(TRAILER) } });
  /// A track of `device`: what comes by it is counted once it was read.
  const track = (trackId: string, device: string) => {
    const { readable, writable } = new TransformStream<Frame, Frame>();
    const data = { trackId, participantIdentity: device, readableStream: readable };
    opens.message({ kind: "decode", data });
    const [into, outOf] = [writable.getWriter(), data.readableStream.getReader()];
    return async (bytes: number[], isOpened: boolean) => {
      const sent = frame(...bytes);
      const [, { value }] = await Promise.all([into.write(sent), outOf.read()]);
      expect(value).toBe(sent);
      if (isOpened) opens.opened(sent);
    };
  };
  /// Every 20 ms for `ms`.
  const go = async (comes: ReturnType<typeof track>, ms: number, isOpened: boolean, bytes = SEALED) => {
    for (const end = clock.now + ms; clock.now < end; clock.now += 20) await comes(bytes, isOpened);
  };
  return { said, clock, opens, track, go };
}

const closed = { kind: "opens", device: "a", opens: false };
const open = { kind: "opens", device: "a", opens: true };

test("frames that don't open for a second are told each second, until one opens", async () => {
  const { said, track, go } = setUp();
  const a = track("t", "a");
  await go(a, 5_000, true);
  await go(a, UNOPENED_MS, false);
  expect(said).toEqual([]);
  // The next one would be told of once more, and opens.
  await go(a, 3 * UNOPENED_MS - 20, false);
  expect(said).toEqual([closed, closed, closed]);
  await go(a, 2_000, true);
  expect(said.slice(3)).toEqual([open]);
});

test("a pause, silence and what the call server plays itself aren't frames that don't open", async () => {
  const { said, clock, track, go } = setUp();
  const a = track("t", "a");
  for (let i = 0; i < 10; i++) {
    await go(a, UNOPENED_MS / 2, false);
    clock.now += 2 * UNOPENED_MS;
  }
  await go(a, 5_000, false, []);
  await go(a, 5_000, false, [7, ...TRAILER]);
  expect(said).toEqual([]);
});

test("a picture that opens shows that the key is right, though the sound doesn't open", async () => {
  const { said, track, clock } = setUp();
  const [sound, picture] = [track("s", "a"), track("p", "a")];
  for (; clock.now < 4_000; clock.now += 20) {
    await sound(SEALED, false);
    if (clock.now % 100 === 0) await picture(SEALED, true);
  }
  expect(said).toEqual([]);
});

test("a track that is somebody else's from now on counts for them", async () => {
  const { said, opens, track, go } = setUp();
  const came = track("t", "b");
  await go(came, 500, true);
  opens.message({ kind: "updateCodec", data: { trackId: "u", previousTrackId: "t", participantIdentity: "a" } });
  await go(came, 2 * UNOPENED_MS, false);
  expect(said).toEqual([closed]);
});
