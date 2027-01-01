// The Android app's way to the passkeys on the phone (PasskeyBridge.java): a
// WebView has none of its own. It takes and gives what the browser's calls
// do, as JSON. Null elsewhere, before Android 14, and in builds that aren't
// releases.

import { passkeyBridge } from "./platform/androidBridges";

export interface MoosePasskey {
  postMessage(message: string): void;
  onmessage: ((event: { data: string }) => void) | null;
}

const phone = passkeyBridge();
const asked = new Map<string, (answer: Record<string, unknown>) => void>();

/// No time ends it, as the person may take long over it; Android ends its
/// own question.
function ask(to: MoosePasskey, call: string, value?: object): Promise<Record<string, unknown>> {
  const id = crypto.randomUUID();
  return new Promise((resolve) => {
    asked.set(id, resolve);
    to.onmessage = ({ data }) => {
      const answer = JSON.parse(data) as Record<string, unknown>;
      asked.get(String(answer.id))?.(answer);
      asked.delete(String(answer.id));
    };
    const text = value && btoa(String.fromCharCode(...new TextEncoder().encode(JSON.stringify(value))));
    to.postMessage([id, call, ...(text ? [text] : [])].join(" "));
  });
}

/// What a passkey app answers, in the form the Web Authentication standard
/// gives it as JSON. All base64url.
export interface PasskeyJson {
  id: string;
  rawId: string;
  type: string;
  response: {
    attestationObject?: string;
    authenticatorData?: string;
    clientDataJSON: string;
    signature?: string;
    userHandle?: string | null;
    transports?: string[];
  };
  clientExtensionResults?: { prf?: { enabled?: boolean; results?: { first?: string } } };
}

/// The error a browser's own call would end with.
function failed(why: unknown): Error {
  if (why === "cancelled") return new DOMException("the person said no", "NotAllowedError");
  if (why === "none") return new Error("Your phone has no passkey for this server. Sign in with your password.");
  return new Error("Your phone couldn't use a passkey here. Use your password.");
}

async function through(call: "make" | "use", options: object): Promise<PasskeyJson> {
  const { result, error } = await ask(phone!, call, options);
  if (typeof result !== "string") throw failed(error);
  return JSON.parse(result) as PasskeyJson;
}

/// Passkey apps read this from the server, and take no passkey for one that
/// doesn't send it: a private one, which shows itself to nobody without its
/// link. So it is asked for as they do. What stands before a server may answer
/// with a page of its own.
const named = async () => {
  const response = await fetch("/.well-known/assetlinks.json", { credentials: "omit", cache: "no-store" }).catch(() => null);
  return response?.ok === true && (response.headers.get("content-type") ?? "").startsWith("application/json");
};

export interface PhonePasskey {
  likely(): Promise<boolean>;
  make(options: object): Promise<PasskeyJson>;
  use(options: object): Promise<PasskeyJson>;
}

export const phonePasskey: PhonePasskey | null = phone
  ? {
      likely: async () => (await ask(phone, "state")).can === true && (await named()),
      make: (options: object) => through("make", { ...options, rp: { ...(options as { rp?: object }).rp, id: location.hostname } }),
      use: (options: object) => through("use", { ...options, rpId: location.hostname }),
    }
  : null;
