// The page's way to the fingerprint or face the Android app's phone knows
// (FingerBridge.java), for this device's lock: the phone seals 32 random
// bytes, and gives them back only for a finger or face shown there and then.
// Null on the website, in the desktop app and with an older WebView.

interface MooseFinger {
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

const phone = (globalThis as { mooseFinger?: MooseFinger }).mooseFinger;
const asked = new Map<string, (answer: Answer) => void>();

/// Why the phone gave nothing, in words for the person. `changed`: what it
/// sealed never opens again.
export class NoFinger extends Error {
  readonly changed: boolean;
  readonly cancelled: boolean;
  constructor(why: string | undefined) {
    super(
      why === "changed"
        ? "Your fingerprints changed. Use your PIN or password."
        : why === "locked"
          ? "Too many tries. Use your PIN or password."
          : why === "cancelled"
            ? "Nothing was changed."
            : "Your phone couldn't check your finger or face. Use your PIN or password.",
    );
    this.changed = why === "changed";
    this.cancelled = why === "cancelled";
  }
}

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

const over = (to: MooseFinger) => ({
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

export const finger = phone ? over(phone) : null;
