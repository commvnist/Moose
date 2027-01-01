// The page's way to the fingerprint or face the Android app's phone knows
// (FingerBridge.java), for this device's lock: the phone seals 32 random
// bytes, and gives them back only for a finger or face shown there and then.
// Null on the website, in the desktop app and with an older WebView.

import { NoFinger } from "./fingerError";
import { fingerBridge } from "./platform/androidBridges";

export interface MooseFinger {
  postMessage(message: string): void;
  onmessage: ((event: { data: string }) => void) | null;
}

interface Answer {
  id?: unknown;
  /// Whether the phone can: "enrol" while it knows no finger or face.
  state?: "yes" | "enrol" | "no";
  opened?: string;
  sealed?: string;
  error?: string;
}

export interface FingerBridge {
  state(): Promise<"yes" | "enrol" | "no">;
  /// 32 new bytes and what seals them (base64), once a finger was shown.
  make(): Promise<{ opened: string; sealed: string }>;
  /// The bytes `sealed` holds (base64url, as the lock has it).
  open(sealed: string): Promise<string>;
  off(): Promise<void>;
}

const phone = fingerBridge();
const asked = new Map<string, (answer: Answer) => void>();

/// No time ends it: the person may take long, and Android ends its question
/// itself. A page that is left takes no answer.
function ask(to: MooseFinger, call: string, value?: string): Promise<Answer> {
  const id = crypto.randomUUID();
  return new Promise((resolve) => {
    asked.set(id, resolve);
    to.onmessage = ({ data }) => {
      const answer = JSON.parse(data) as Answer;
      asked.get(String(answer.id))?.(answer);
      asked.delete(String(answer.id));
    };
    to.postMessage([id, call, ...(value === undefined ? [] : [value])].join(" "));
  });
}

function given(answer: Answer): Answer & { opened: string } {
  if (!answer.opened) throw new NoFinger(answer.error);
  return { ...answer, opened: answer.opened };
}

const over = (to: MooseFinger): FingerBridge => ({
  state: async () => (await ask(to, "state")).state ?? "no",
  /// 32 new bytes and what seals them (base64), once a finger was shown.
  async make(): Promise<{ opened: string; sealed: string }> {
    const { opened, sealed } = given(await ask(to, "make"));
    return { opened, sealed: sealed ?? "" };
  },
  /// The bytes `sealed` holds (base64url, as the lock has it).
  open: async (sealed: string) => given(await ask(to, "open", sealed.replace(/-/g, "+").replace(/_/g, "/"))).opened,
  off: async () => void (await ask(to, "off")),
});

export const finger: FingerBridge | null = phone ? over(phone) : null;
