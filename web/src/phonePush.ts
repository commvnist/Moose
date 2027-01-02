// The Android app's way to notifications (PushBridge.java): its WebView has
// neither the browser's notifications nor its pushes. The app shows them
// itself, and pushes reach it over its own line to the server (PushLine.java)
// or through an app the person chose for that (UnifiedPush), also while this
// page doesn't run. So it is told what the
// tags are of that a push can name.

import { pushBridge } from "./platform/androidBridges";
import { mayOpen } from "./shared/disk";

export interface MoosePush {
  postMessage(message: string): void;
  onmessage: ((event: { data: string }) => void) | null;
}

/// `ask`: Android may ask the person. `by`: the app that brings the pushes,
/// `endpoint`: where they are sent for it, both null while there is none.
/// `waits`: that app said its server is down.
export interface PhoneState {
  allowed: "yes" | "ask" | "no";
  by: string | null;
  endpoint: string | null;
  waits?: boolean;
  /// `own`: they come over the app's own line. `others`: an
  /// app on the phone could bring them too. `awake`: Android lets the app use
  /// the network while the phone sleeps.
  own: boolean;
  others: boolean;
  awake: boolean;
}

/// How pushes are to reach the phone: "" leaves it as it is, and is the app's
/// own line where nothing was chosen yet.
export type PushWay = "" | "own" | "other";
/// What an address of the app's own line begins with.
const LINE = "moose-line:";

/// What the home is to send pushes to, or why there is nothing:
///   none    no app on the phone delivers them
///   choose  several do, and the person hasn't chosen
///   action  the one that was chosen wants something of the person first
///   wait    its server is down, and it says when it is back
///   insecure  its server has no HTTPS, so no home can send to it
///   failed  it gave no address
export type PhoneSubscription =
  | { endpoint: string; p256dh: string; auth: string; by: string; error?: undefined }
  | { error: string; by?: string | null };

/// What a push names, as the service worker's table has it (`PushTag`,
/// shared/store/account.ts).
interface NamedPlace {
  id: string;
  name?: string | null;
  place?: string;
  conversation?: boolean;
  until?: number | null;
}

/// What the app takes at most (PushBridge.java, MOST_PLACES).
const MOST_NAMED = 5_000;

const bridge = pushBridge();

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

export interface PhonePush {
  state(): Promise<PhoneState>;
  allow(): Promise<PhoneState>;
  battery(): Promise<PhoneState>;
  register(vapid: string, choosing: boolean, way: PushWay): Promise<PhoneSubscription>;
  taken(endpoint: string): Promise<void>;
  names(): Promise<unknown>;
  show(n: { place: string; conversation: boolean; title: string; body: string }): void;
  close(place: string): void;
  off(): Promise<unknown>;
  settings(): void;
}

/// How long an answer may take: as system.ts, and where the person is
/// asked something first. One can be lost, as when Android makes the app's
/// window anew.
const WAIT_MS = 30_000;
const PERSON_WAIT_MS = 300_000;

/// Asks the app.
const ask = (to: MoosePush, call: string, ...values: string[]) => askFor(WAIT_MS, to, call, ...values);

function askFor(ms: number, to: MoosePush, call: string, ...values: string[]): Promise<Record<string, unknown>> {
  const id = crypto.randomUUID();
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      asked.delete(id);
      reject(new Error("the app didn't answer"));
    }, ms);
    asked.set(id, (answer) => {
      clearTimeout(timer);
      resolve(answer);
    });
    to.onmessage = heard;
    to.postMessage([id, call, ...values.map(b64)].join(" "));
  });
}

/// Asks the app for what nothing waits for.
function tell(to: MoosePush, call: string, ...values: string[]) {
  ask(to, call, ...values).catch((error: unknown) => console.warn(`moose: ${call}:`, error));
}

const flag = (on: boolean) => (on ? "1" : "0");

/// What the service worker's table holds. Opened as store.ts opens it.
async function namedPlaces(): Promise<NamedPlace[]> {
  await mayOpen();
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

function over(to: MoosePush): PhonePush {
  let last: Promise<unknown> = Promise.resolve();
  let waits = false;
  /// Gives the app all of it as it is now, one time after the other.
  function names(): Promise<unknown> {
    if (waits) return last;
    waits = true;
    return (last = last
      .then(() => {
        waits = false;
        return namedPlaces();
      })
      .then((all) =>
        // Those of no place say how all are shown, so they are never left out.
        ask(to, "names", ...[...all.filter((p) => !p.place), ...all.filter((p) => p.place)].slice(0, MOST_NAMED).flatMap((p) => [p.id, p.name ?? "", p.place ?? "", flag(p.conversation === true), p.until == null ? "" : String(p.until)])),
      )
      .catch((error: unknown) => console.error("moose: the app wasn't given the names for notifications:", error)));
  }
  return {
    state: () => ask(to, "state") as unknown as Promise<PhoneState>,
    /// Has Android ask the person, where it may.
    allow: () => askFor(PERSON_WAIT_MS, to, "allow") as unknown as Promise<PhoneState>,
    /// Has Android ask whether the app may stay connected while the phone sleeps.
    battery: () => askFor(PERSON_WAIT_MS, to, "battery") as unknown as Promise<PhoneState>,
    /// `choosing`: the person is there to choose an app, if there are several.
    async register(vapid: string, choosing: boolean, way: PushWay): Promise<PhoneSubscription> {
      const answer = (await askFor(choosing ? PERSON_WAIT_MS : WAIT_MS, to, "register", vapid, flag(choosing), way)) as unknown as PhoneSubscription;
      if (!answer.error) await names();
      return answer;
    },
    /// The home took `endpoint`: the app's own line opens, if it is that.
    async taken(endpoint: string) {
      if (endpoint.startsWith(LINE)) await ask(to, "listens");
    },
    names,
    show: (n: { place: string; conversation: boolean; title: string; body: string }) => tell(to, "show", n.place, flag(n.conversation), n.title, n.body),
    close: (place: string) => tell(to, "close", place),
    /// Ends the pushes, and leaves nothing of them on the phone.
    off: () => ask(to, "off"),
    settings: () => tell(to, "settings"),
  };
}

/// Null on the website, in the desktop app, and in an Android app whose
/// WebView is too old for it.
export const phonePush: PhonePush | null = bridge ? over(bridge) : null;
