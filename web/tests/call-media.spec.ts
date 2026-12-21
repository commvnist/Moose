// Which members' sound and pictures a device plays in a call: only what
// is marked end-to-end encrypted, from devices the call's group holds and
// the log still entitles. The browser check of the same rule is in
// onboarding.spec.ts ("a call server's unencrypted track").

import { test, expect } from "@playwright/test";
import { mayPlay } from "../src/callMedia";
import { watchConsole } from "./console";

watchConsole();

const me = "device-me";
const other = "device-other";
const held = { inGroup: true, unentitled: false };

const cases: { name: string; device: string; me: string | null; encrypted: boolean; keys: typeof held; plays: boolean }[] = [
  { name: "another member's encrypted track from a device the group holds", device: other, me, encrypted: true, keys: held, plays: true },
  { name: "a track marked unencrypted, which LiveKit plays undecrypted", device: other, me, encrypted: false, keys: held, plays: false },
  { name: "a device still joining, which the group doesn't hold", device: other, me, encrypted: true, keys: { inGroup: false, unentitled: false }, plays: false },
  { name: "a device the log no longer entitles", device: other, me, encrypted: true, keys: { inGroup: true, unentitled: true }, plays: false },
  { name: "this device's own camera, shown as its preview", device: me, me, encrypted: false, keys: { inGroup: false, unentitled: false }, plays: true },
  { name: "any device before this one is in the room", device: other, me: null, encrypted: false, keys: held, plays: false },
];

for (const c of cases) {
  test(`plays ${c.plays ? "" : "nothing from "}${c.name}`, () => {
    expect(mayPlay(c.device, c.me, { encrypted: c.encrypted }, c.keys)).toBe(c.plays);
  });
}
