// A person's voice above 100% plays through Web Audio, past its muted
// element: the call's play gate (callMedia.ts) and deafen must still
// silence it there.

import { test, expect } from "@playwright/test";
import { Playback } from "../src/callVolume";
import { watchConsole } from "./console";

watchConsole();

test("a boosted voice is silent while it may not play, and at its volume once it may", () => {
  (globalThis as { MediaStream?: unknown }).MediaStream ??= class {
    constructor(readonly tracks: unknown[]) {}
  };
  const gain = { gain: { value: -1 }, connect: (n: unknown) => n, disconnect() {} };
  const context = {
    state: "running",
    destination: {},
    createGain: () => gain,
    createMediaStreamSource: () => ({ connect: (n: unknown) => n, disconnect() {} }),
  } as unknown as AudioContext;
  const element = { muted: false, volume: 1, remove() {} } as HTMLMediaElement;
  const playback = new Playback(element, {} as MediaStreamTrack, () => context);
  playback.set(false, 1.5);
  expect(element.muted).toBe(true);
  expect(gain.gain.value).toBe(0);
  playback.set(true, 1.5);
  expect(element.muted).toBe(true);
  expect(gain.gain.value).toBe(1.5);
  playback.set(false, 1.5);
  expect(gain.gain.value).toBe(0);
});
