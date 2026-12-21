// Which call endings the app rejoins after by itself, by LiveKit's own
// disconnect reasons.

import { test, expect } from "@playwright/test";
import { DisconnectReason } from "@livekit/protocol";
import { REJOIN_DELAYS_MS, RejoinTries, rejoins, STEADY_MS, waitToRejoin } from "../src/callReconnect";
import { watchConsole } from "./console";

watchConsole();

test("a dropped call is rejoined, one that someone ended on purpose is not", () => {
  const rejoined = (reason: DisconnectReason | undefined) => rejoins(reason, DisconnectReason);
  // LiveKit gives no reason when its own reconnecting gives up.
  expect(rejoined(undefined)).toBe(true);
  for (const dropped of [
    DisconnectReason.UNKNOWN_REASON,
    DisconnectReason.SIGNAL_CLOSE,
    DisconnectReason.CONNECTION_TIMEOUT,
    DisconnectReason.MEDIA_FAILURE,
    DisconnectReason.SERVER_SHUTDOWN,
    DisconnectReason.MIGRATION,
    DisconnectReason.STATE_MISMATCH,
  ])
    expect(rejoined(dropped), DisconnectReason[dropped]).toBe(true);
  for (const meant of [
    DisconnectReason.CLIENT_INITIATED,
    DisconnectReason.PARTICIPANT_REMOVED,
    DisconnectReason.ROOM_DELETED,
    DisconnectReason.ROOM_CLOSED,
    DisconnectReason.DUPLICATE_IDENTITY,
  ])
    expect(rejoined(meant), DisconnectReason[meant]).toBe(false);
});

test("a rejoin waits offline for the network, and gives up once the limit passes without it", async () => {
  const target = new EventTarget();
  const page = globalThis as unknown as Record<string, unknown>;
  const saved = { navigator: page.navigator, addEventListener: page.addEventListener, removeEventListener: page.removeEventListener };
  const network = { onLine: false };
  Object.defineProperty(globalThis, "navigator", { value: network, configurable: true });
  page.addEventListener = target.addEventListener.bind(target);
  page.removeEventListener = target.removeEventListener.bind(target);
  try {
    // Back online before the limit: the try goes ahead at once.
    const back = waitToRejoin(10, 500);
    setTimeout(() => target.dispatchEvent(new Event("online")), 50);
    expect(await back).toBe(true);
    // Offline past the limit: no try.
    expect(await waitToRejoin(10, 100)).toBe(false);
    // Online: after the wait.
    network.onLine = true;
    expect(await waitToRejoin(10, 100)).toBe(true);
  } finally {
    Object.defineProperty(globalThis, "navigator", { value: saved.navigator, configurable: true });
    page.addEventListener = saved.addEventListener;
    page.removeEventListener = saved.removeEventListener;
  }
});

test("rejoin tries carry on until a call stays connected half a minute", () => {
  let now = 0;
  const clock = () => now;
  // Joined by hand: the first drop is the first try.
  expect(new RejoinTries(0, clock).next()).toBe(1);
  // A rejoin that never connected: the next try, until none is left.
  expect(new RejoinTries(REJOIN_DELAYS_MS.length - 1, clock).next()).toBe(REJOIN_DELAYS_MS.length);
  expect(new RejoinTries(REJOIN_DELAYS_MS.length, clock).next()).toBe(null);
  // A rejoin that connected and dropped just before staying steady carries
  // its count on; one that stayed connected long enough starts afresh.
  const tries = new RejoinTries(REJOIN_DELAYS_MS.length, clock);
  now = 1_000;
  tries.connected();
  now = 1_000 + STEADY_MS - 1;
  expect(tries.next()).toBe(null);
  now = 1_000 + STEADY_MS;
  expect(tries.next()).toBe(1);
});
