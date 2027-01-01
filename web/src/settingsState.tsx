// The settings' shared state: where they are open, the run helper for their
// buttons, and the event that says this device's lock changed. The settings
// pages and the screens that open them read these without knowing each other.

import { useState, useSyncExternalStore } from "react";

export { LOCK_CHANGED } from "./lockChanged";

/// The parts of the page Privacy and security, for `openSettings` to lead to.
export type Part = "keys" | "device" | "devices" | "reach" | "others" | "stricter";

type Name = "profile" | "account" | "privacy" | "appearance" | "notifications" | "voice" | "emoji" | "shortcuts" | "server";
/// A section, or a part of the page Privacy and security.
export type Place = Name | Part;
export const PARTS: Record<Part, true> = { keys: true, device: true, devices: true, reach: true, others: true, stricter: true };

/// Where the settings are open: at a section, at none yet (null), or not.
let openAt: Place | null | undefined;
const listeners = new Set<() => void>();
const put = (next: typeof openAt) => {
  openAt = next;
  for (const listener of listeners) listener();
};

/// Opens your settings, from wherever this is called, at `section` or a part
/// of the page Privacy and security if named.
export function openSettings(section: Place | null = null) {
  put(section);
}

/// Shown while `openSettings` has them open: the place, and how to close.
export function useSettingsOpen(): [Place | null | undefined, () => void] {
  const at = useSyncExternalStore(
    (changed) => {
      listeners.add(changed);
      return () => {
        listeners.delete(changed);
      };
    },
    () => openAt,
  );
  return [at, () => put(undefined)];
}

/// Runs what a button asks for, one at a time, and keeps what went wrong.
export function useRun() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function run(action: () => Promise<unknown>) {
    setError(null);
    setBusy(true);
    try {
      await action();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }
  return { busy, error, run };
}
