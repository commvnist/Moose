// The Android app's platform: its WebView bridges (KeyBridge.java,
// PasskeyBridge.java, FingerBridge.java, MoveWindow.java, PushBridge.java and
// the others) supply the system's key store and the app's own behaviour.

import { finger } from "../finger";
import { phoneMove, moveUsed, sayMaking, sayUsed } from "../phoneMove";
import { phonePasskey } from "../phonePasskey";
import { phonePush } from "../phonePush";
import type { KeyStoreAnswer, KeyStoreCall } from "../shared/keyStore";
import type { Platform, PlatformEnvironment } from "./types";
import { phoneLayout, phonePointer, webBadge } from "./browser";

export interface MooseKeys {
  postMessage(message: string): void;
  onmessage: ((event: { data: string }) => void) | null;
}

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

/// `phone`: the key bridge, absent in an Android build whose browser has no
/// bridge there yet; the port then answers as the website does.
export function android(phone: MooseKeys | undefined, env: PlatformEnvironment): Platform {
  const shell = globalThis as {
    mooseTheme?: { chosen(theme: "system" | "light" | "dark"): void };
    mooseUpdates?: { open(): void };
  };
  return {
    ...env,
    name: "android",
    async askKeyStore(call, bytes) {
      if (!phone) return { error: "none" };
      return askPhone(phone, call, bytes);
    },
    chooseTheme: (theme) => shell.mooseTheme?.chosen(theme),
    globalHotkeys: false,
    onMuteKey: () => null,
    setMuteKey: () => null,
    setUnreadBadge: webBadge,
    systemIdle: async () => null,
    canRestart: false,
    restartable: () => {},
    canPreview: false,
    preview: async () => null,
    canCheckDisk: false,
    freeSpace: async () => null,
    phoneLayout,
    phonePointer,
    updates: shell.mooseUpdates ?? null,
    finger,
    passkey: phonePasskey,
    push: phonePush,
    openMoveWindow: async (url, link, ended) => (phoneMove ? phoneMove.open(url, ended) : window.open(link, "_blank")),
    moveWindowHandled: !!phoneMove,
    moveWindowDone: (told) => phoneMove?.done(told),
    sayMoveMaking: (how) => sayMaking(how),
    sayMoveUsed: () => sayUsed(),
    moveUsed: () => moveUsed(),
  };
}
