// Which sounds a change in the shown call plays. Kept apart from App.tsx
// so the rule can be tested alone.

import type { CallState } from "./callState";
import type { Sound } from "./sounds";

/// The sounds to play, in order, when the shown call goes from `was` to
/// `now` (null: no call).
export function callSounds(was: CallState | null, now: CallState | null): Sound[] {
  // A connection being got back counts as connected: a moment's blip
  // plays no sound.
  const connected = now?.status === "connected" || now?.status === "reconnecting";
  const wasConnected = was?.status === "connected" || was?.status === "reconnecting";
  if (connected && !wasConnected) return ["callJoin"];
  if (!connected && wasConnected) return ["callLeave"];
  if (!now || !was || !connected) return [];
  const sounds: Sound[] = [];
  if (now.muted !== was.muted) sounds.push(now.muted ? "mute" : "unmute");
  if (now.deafened !== was.deafened) sounds.push(now.deafened ? "deafen" : "undeafen");
  // Who is in a rejoined call is still being learnt: the roster emptying
  // and filling again isn't anyone leaving or joining.
  if (now.deafened || was.settling || now.settling) return sounds;
  const others = (c: CallState) => new Set(c.participants.filter((p) => !p.me && !p.joining && !p.leaving).map((p) => p.device));
  const then = others(was);
  const nowIn = others(now);
  if ([...nowIn].some((d) => !then.has(d))) sounds.push("peerJoin");
  else if ([...then].some((d) => !nowIn.has(d))) sounds.push("peerLeave");
  return sounds;
}
