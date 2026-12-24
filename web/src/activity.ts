// Whether this device is in use, which the account's home asks of all of its
// devices: with none in use, the account shows as away (statuses.ts).

import type { Client } from "./client";
import { desktop } from "./desktop";

/// Unused for so long, a computer is idle.
const COMPUTER_IDLE_MS = 10 * 60_000;
/// A phone is, once the app is off its screen for this long: it locks itself.
const PHONE_IDLE_MS = 60_000;
/// How often this looks: a system says only how long ago it was used.
const LOOK_MS = 20_000;
const USED = ["pointerdown", "pointermove", "keydown", "wheel", "touchstart"] as const;

export interface Use {
  phone: boolean;
  visible: boolean;
  inCall: boolean;
  /// Since the app was last used, or last on screen (ms).
  since: number;
  /// Since the whole computer was, where its system tells (seconds).
  system: number | null;
}

export function isIdle({ phone, visible, inCall, since, system }: Use): boolean {
  if (inCall) return false;
  if (phone) return !visible && since >= PHONE_IDLE_MS;
  return (system === null ? since : system * 1000) >= COMPUTER_IDLE_MS;
}

/// Tells the worker each time this device comes into use or is left. Returns
/// the function that stops it.
export function watchUse(client: Client, inCall: () => boolean): () => void {
  const phone = !desktop && matchMedia("(pointer: coarse) and (hover: none)").matches;
  let last = Date.now();
  let told = false;
  const look = async () => {
    const visible = document.visibilityState === "visible";
    if (phone && visible) last = Date.now();
    const system = (await desktop?.systemIdle?.().catch(() => null)) ?? null;
    const idle = isIdle({ phone, visible, inCall: inCall(), since: Date.now() - last, system });
    if (idle === told) return;
    told = idle;
    void client.request({ op: "idle", idle }).catch(() => (told = !idle));
  };
  const used = () => {
    last = Date.now();
    // Back at once, not at the next look.
    if (told) void look();
  };
  const seen = () => {
    if (phone) last = Date.now();
    void look();
  };
  for (const event of USED) addEventListener(event, used, { passive: true, capture: true });
  document.addEventListener("visibilitychange", seen);
  const timer = setInterval(() => void look(), LOOK_MS);
  return () => {
    for (const event of USED) removeEventListener(event, used, true);
    document.removeEventListener("visibilitychange", seen);
    clearInterval(timer);
  };
}

/// Tells the worker whether the page is hidden.
export function watchHidden(client: Client) {
  const say = () => void client.request({ op: "hidden", hidden: document.visibilityState === "hidden" }).catch(() => {});
  say();
  document.addEventListener("visibilitychange", say);
}
