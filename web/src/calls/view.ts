// How the pictures of the call are arranged on this device: which one is
// large, and whether they are hidden or fill the window. Kept while the
// app moves from place to place, and forgotten with the call.

import { useSyncExternalStore } from "react";
import { same } from "../callState";
import { calls } from "./live";

interface View {
  /// The picture made large; "equal" where none may be; null: a shared
  /// screen is made large by itself.
  large: string | null;
  hidden: boolean;
  /// The call fills the window.
  whole: boolean;
}

const START: View = { large: null, hidden: false, whole: false };
let view = START;
const listeners = new Set<() => void>();

export function setView(change: Partial<View>) {
  const next = { ...view, ...change };
  if (same(view, next)) return;
  view = next;
  for (const listener of listeners) listener();
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

export const useView = (): View => useSyncExternalStore(subscribe, () => view);

/// The shared screens, the one shared last at the end.
let screens: readonly string[] = [];
export const newestScreens = () => screens;

function follow() {
  const { call } = calls.snapshot();
  const now = call?.participants.filter((p) => p.screen).map((p) => p.device) ?? [];
  if (now.length !== screens.length || now.some((d) => !screens.includes(d))) {
    const come = now.some((d) => !screens.includes(d));
    screens = [...screens.filter((d) => now.includes(d)), ...now.filter((d) => !screens.includes(d))];
    // "Equal" was said of the screens there were.
    if (view.large === "equal" && (come || now.length === 0)) setView({ large: null });
  }
  if (!call) setView(START);
  else if (view.whole && !call.participants.some((p) => p.video || p.screen)) setView({ whole: false });
}
calls.subscribe(follow);
follow();
