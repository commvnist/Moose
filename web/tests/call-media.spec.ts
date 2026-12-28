// Which members' sound and pictures a device plays in a call: only what
// is marked end-to-end encrypted, from devices the log lets into the call. The browser check of the same rule is in
// onboarding.spec.ts ("a call server's unencrypted track").

import { test, expect } from "@playwright/test";
import { mayPlay } from "../src/callMedia";
import { watchConsole } from "./console";

watchConsole();

const me = "device-me";
const other = "device-other";

const cases: { name: string; device: string; me: string | null; encrypted: boolean; lets: boolean; plays: boolean }[] = [
  { name: "another member's encrypted track from a device the log lets in", device: other, me, encrypted: true, lets: true, plays: true },
  { name: "a track marked unencrypted, which LiveKit plays undecrypted", device: other, me, encrypted: false, lets: true, plays: false },
  { name: "a device the log doesn't let into the call, or doesn't know", device: other, me, encrypted: true, lets: false, plays: false },
  { name: "this device's own camera, shown as its preview", device: me, me, encrypted: false, lets: false, plays: true },
  { name: "any device before this one is in the room", device: other, me: null, encrypted: false, lets: true, plays: false },
];

for (const c of cases) {
  test(`plays ${c.plays ? "" : "nothing from "}${c.name}`, () => {
    expect(mayPlay(c.device, c.me, { encrypted: c.encrypted }, c.lets)).toBe(c.plays);
  });
}
