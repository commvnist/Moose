// The page's way to the system's key store: the desktop app's bridge
// (desktop/src/preload.cjs) or the Android app's (KeyBridge.java). Neither
// can be reached from the worker, which asks through the page (client.ts).
// The website has none.

import { useSyncExternalStore } from "react";
import { desktop } from "./desktop";
import type { KeyStoreAnswer, KeyStoreCall } from "./keyStore";

interface MooseKeys {
  postMessage(message: string): void;
  onmessage: ((event: { data: string }) => void) | null;
}

const phone = (globalThis as { mooseKeys?: MooseKeys }).mooseKeys;

/// Whether this is one of the apps, not the website.
export const inApp = import.meta.env.VITE_MOOSE_PACKAGED === "1" || !!desktop || !!phone;

/// Whether this is the Android app, whose worker is handed its files (given.ts).
export const inPhoneApp = !!phone || (import.meta.env.VITE_MOOSE_PACKAGED === "1" && !desktop);

/// An answer of the Android app's may never come, as while its page is left.
const PHONE_WAIT_MS = 30_000;

function askPhone(keys: MooseKeys, call: KeyStoreCall, bytes?: Uint8Array): Promise<KeyStoreAnswer> {
  const id = crypto.randomUUID();
  return new Promise((resolve) => {
    const end = (answer: KeyStoreAnswer) => {
      asked.delete(id);
      clearTimeout(timer);
      resolve(answer);
    };
    const timer = setTimeout(() => end({ error: "later" }), PHONE_WAIT_MS);
    asked.set(id, end);
    keys.onmessage = heard;
    keys.postMessage(`${id} ${call}${bytes ? ` ${btoa(String.fromCharCode(...bytes))}` : ""}`);
  });
}

/// The Android app's answers come by the id of their call, in any order.
const asked = new Map<string, (answer: KeyStoreAnswer) => void>();

function heard({ data }: { data: string }) {
  let answer: { id?: unknown; blob?: unknown; secret?: unknown } & Omit<KeyStoreAnswer, "blob" | "secret">;
  try {
    answer = JSON.parse(data) as typeof answer;
  } catch {
    return;
  }
  const { id, blob, secret, ...rest } = answer;
  const bytes = (text: unknown) => (typeof text === "string" ? Uint8Array.from(atob(text), (c) => c.charCodeAt(0)) : undefined);
  asked.get(String(id))?.({ ...rest, blob: bytes(blob), secret: bytes(secret) });
}

async function answerOf(call: KeyStoreCall, bytes?: Uint8Array): Promise<KeyStoreAnswer> {
  if (phone) return askPhone(phone, call, bytes);
  if (call === "freeSpace") return desktop?.freeSpace ? inTime(desktop.freeSpace()) : { error: "none" };
  // Desktop apps up to 0.9.2 have no such calls.
  if (!desktop?.keyStore || !desktop.sealKey || !desktop.openKey) return { error: "none" };
  if (call === "keyStore") return desktop.keyStore();
  return call === "sealKey" ? desktop.sealKey(bytes!) : desktop.openKey(bytes!);
}

/// `answer`, or none where it doesn't come as soon as the phone's would:
/// nobody is asked for anything meanwhile.
const inTime = (answer: Promise<KeyStoreAnswer>) =>
  Promise.race([answer, new Promise<KeyStoreAnswer>((resolve) => setTimeout(resolve, PHONE_WAIT_MS, { error: "later" }))]);

/// The calls that haven't been answered for a while: the system may be asking
/// the person for a password, so no time ends them.
let slow = 0;
const listeners = new Set<() => void>();
const SLOW_MS = 1_500;

/// Asks the system. Never throws.
export async function askKeyStore(call: KeyStoreCall, bytes?: Uint8Array): Promise<KeyStoreAnswer> {
  let counted = false;
  const count = (by: number) => {
    counted = by > 0;
    slow += by;
    for (const listener of listeners) listener();
  };
  const timer = call === "freeSpace" ? undefined : setTimeout(() => count(1), SLOW_MS);
  try {
    return await answerOf(call, bytes);
  } catch (error) {
    console.error("moose: the system's key store failed:", error);
    return { error: "later" };
  } finally {
    clearTimeout(timer);
    if (counted) count(-1);
  }
}

/// Whether the app waits for the system's key store.
export function useKeyStoreSlow(): boolean {
  return useSyncExternalStore(
    (changed) => {
      listeners.add(changed);
      return () => listeners.delete(changed);
    },
    () => slow > 0,
  );
}
