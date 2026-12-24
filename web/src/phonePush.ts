// The Android app's way to notifications (PushBridge.java): its WebView has
// neither the browser's notifications nor its pushes. The app shows them
// itself, and pushes reach it through an app the person chose for that
// (UnifiedPush), also while this page doesn't run. So it is told what the
// places are called that a push can name.

interface MoosePush {
  postMessage(message: string): void;
  onmessage: ((event: { data: string }) => void) | null;
}

/// `ask`: Android may ask the person. `by`: the app that brings the pushes,
/// `endpoint`: where they are sent for it, both null while there is none.
export interface PhoneState {
  allowed: "yes" | "ask" | "no";
  by: string | null;
  endpoint: string | null;
}

/// What the home is to send pushes to, or why there is nothing:
///   none    no app on the phone delivers them
///   choose  several do, and the person hasn't chosen
///   action  the one that was chosen wants something of the person first
///   failed  it gave no address
export type PhoneSubscription =
  | { endpoint: string; p256dh: string; auth: string; by: string; error?: undefined }
  | { error: string; by?: string | null };

/// A place as the service worker's table has it (worker.ts, `nameToken`).
interface NamedPlace {
  id: string;
  name?: string | null;
  place?: string;
  conversation?: boolean;
  until?: number | null;
}

const bridge = (globalThis as { moosePush?: MoosePush }).moosePush;

const asked = new Map<string, (answer: Record<string, unknown>) => void>();

function heard({ data }: { data: string }) {
  let answer: Record<string, unknown>;
  try {
    answer = JSON.parse(data) as typeof answer;
  } catch {
    return;
  }
  const id = String(answer.id);
  asked.get(id)?.(answer);
  asked.delete(id);
}

const b64 = (text: string) => btoa(String.fromCharCode(...new TextEncoder().encode(text)));

/// Asks the app. The person may be asked something meanwhile, so no time
/// ends it.
function ask(to: MoosePush, call: string, ...values: string[]): Promise<Record<string, unknown>> {
  const id = crypto.randomUUID();
  return new Promise((resolve) => {
    asked.set(id, resolve);
    to.onmessage = heard;
    to.postMessage([id, call, ...values.map(b64)].join(" "));
  });
}

const flag = (on: boolean) => (on ? "1" : "0");

/// The places in the service worker's table. Opened as store.ts opens it.
function namedPlaces(): Promise<NamedPlace[]> {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open("moose-push", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("names", { keyPath: "id" });
    open.onerror = () => reject(open.error ?? new Error("the names can't be opened"));
    open.onsuccess = () => {
      const db = open.result;
      const tx = db.transaction("names");
      const all = tx.objectStore("names").getAll();
      tx.oncomplete = () => (db.close(), resolve(all.result as NamedPlace[]));
      tx.onabort = () => (db.close(), reject(tx.error ?? new Error("the names can't be read")));
    };
  });
}

function over(to: MoosePush) {
  let last: Promise<unknown> = Promise.resolve();
  let waits = false;
  /// Gives the app the places as they are now, one time after the other.
  function names(): Promise<unknown> {
    if (waits) return last;
    waits = true;
    return (last = last
      .then(() => {
        waits = false;
        return namedPlaces();
      })
      .then((all) =>
        ask(to, "names", ...all.flatMap((p) => [p.id, p.name ?? "", p.place ?? "", flag(p.conversation === true), p.until == null ? "" : String(p.until)])),
      )
      .catch((error: unknown) => console.error("moose: the app wasn't given the names for notifications:", error)));
  }
  return {
    state: () => ask(to, "state") as unknown as Promise<PhoneState>,
    /// Has Android ask the person, where it may.
    allow: () => ask(to, "allow") as unknown as Promise<PhoneState>,
    /// `choosing`: the person is there to choose an app, if there are several.
    async register(vapid: string, choosing: boolean): Promise<PhoneSubscription> {
      const answer = (await ask(to, "register", vapid, flag(choosing))) as unknown as PhoneSubscription;
      if (!answer.error) await names();
      return answer;
    },
    names,
    show: (n: { place: string; conversation: boolean; title: string; body: string }) => void ask(to, "show", n.place, flag(n.conversation), n.title, n.body),
    close: (place: string) => void ask(to, "close", place),
    /// Ends the pushes, and leaves nothing of them on the phone.
    off: () => ask(to, "off"),
    settings: () => void ask(to, "settings"),
  };
}

/// Null on the website, in the desktop app, and in an Android app whose
/// WebView is too old for it.
export const phonePush = bridge ? over(bridge) : null;
