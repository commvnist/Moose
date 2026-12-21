// The sounds a call plays as the people in it change, and none for the
// shown roster emptying and filling again while a dropped call is rejoined.

import { test, expect } from "@playwright/test";
import type { CallParticipant, CallState } from "../src/callState";
import { callSounds } from "../src/callSounds";
import { watchConsole } from "./console";

watchConsole();

const me = { device: "d1", me: true, joining: false, leaving: false } as CallParticipant;
const other = { device: "d2", me: false, joining: false, leaving: false } as CallParticipant;
const state = (s: Partial<CallState>) =>
  ({ muted: false, deafened: false, status: "connected", settling: false, participants: [me], ...s }) as CallState;

/// The sounds played over `states`, shown one after another from no call.
function played(states: CallState[]): string[][] {
  let was: CallState | null = null;
  return states.map((now) => {
    const sounds = callSounds(was, now);
    was = now;
    return sounds;
  });
}

test("a rejoin plays no one leaving or joining; real changes still do", () => {
  const inCall = state({ participants: [me, other] });
  expect(
    played([
      state({}),
      inCall,
      // Dropped: the rejoin's first state shows no one yet.
      state({ status: "reconnecting", settling: true, participants: [] }),
      // Rejoined; the other device isn't in the new call's group yet.
      state({ settling: true, participants: [me, { ...other, joining: true }] }),
      // The group's first keys came: the other is back.
      inCall,
      state({}),
    ]),
  ).toEqual([["callJoin"], ["peerJoin"], [], [], [], ["peerLeave"]]);
});
