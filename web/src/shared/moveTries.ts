// The tries to make a moving account on this server that got no clear answer:
// no answer came, or this device failed after a yes. The account may be here
// all the same, under a name only this device was told. So each try is kept
// before the server is asked, for whichever page of this server comes next,
// also once this one or its app was ended: the name, what signs in, and when,
// with the account code that a password was made with, which nobody has seen.
// Never a password.
//
// A try goes once the server refuses it, an account's once it is signed in
// here, and all of them once somebody says to forget them, or takes an account
// of this server off this device. Signing out at the old home can't reach them: another site's.

import { mayOpen, mayStore, saysFull, tore } from "./disk";
import { begun, turnOn } from "./turns";

/// How long a try is told of. By then the person has signed in, or knows from
/// the old home, which asks about a move it hears of and names the account.
const KEPT_MS = 30 * 24 * 60 * 60 * 1000;

export interface MoveTry {
  id: string;
  /// Whose it is: a hash of the identity key of the account that moves. More
  /// than one person may move from the same browser.
  of: string;
  name: string;
  /// What signs in. "unknown": the server said that the account is here, and
  /// nothing on this device says how that came; `name` is the one wanted now.
  by: "password" | "passkey" | "unknown";
  /// The account code that goes with that password.
  code?: string;
  at: number;
}

const DB = "moose-move-tries";
const STORE = "tries";

/// What the browser refused to keep, for as long as this page is open.
let unkept: MoveTry[] = [];

/// Runs `use` on the table. Not `make`: null where there is none, which
/// looking doesn't make.
async function table<T>(make: boolean, mode: IDBTransactionMode, use: (tries: IDBObjectStore) => IDBRequest<T>): Promise<T | null> {
  await (mode === "readonly" ? mayOpen() : mayStore());
  const db = await new Promise<IDBDatabase | null>((done, failed) => {
    const opening = indexedDB.open(DB, 1);
    let none = false;
    opening.onupgradeneeded = () => {
      if (make) opening.result.createObjectStore(STORE, { keyPath: "id" });
      else {
        none = true;
        opening.transaction!.abort();
      }
    };
    opening.onsuccess = () => done(opening.result);
    opening.onerror = () => (none ? done(null) : failed(opening.error));
  });
  if (!db) return null;
  try {
    const turn = await turnOn(DB);
    return await new Promise<T>((done, failed) => {
      const tx = begun(turn, () => db.transaction(STORE, mode, { durability: "strict" }), failed);
      const asked = use(tx.objectStore(STORE));
      tx.oncomplete = () => done(asked.result);
      tx.onabort = () => {
        if (saysFull(tx.error)) tore();
        failed(tx.error);
      };
    });
  } finally {
    db.close();
  }
}

/// Keeps a try that starts now. Resolves what `dropTry` takes.
export async function noteTry(of: string, name: string, by: MoveTry["by"], code?: string): Promise<string> {
  const made: MoveTry = { id: crypto.randomUUID(), of, name, by, ...(code ? { code } : {}), at: Date.now() };
  await table(true, "readwrite", (tries) => tries.put(made)).catch((error: unknown) => {
    console.warn("moose: a try to move here isn't kept:", error);
    unkept.push(made);
  });
  return made.id;
}

/// The server refused that one.
export async function dropTry(id: string): Promise<void> {
  unkept = unkept.filter((t) => t.id !== id);
  await table(false, "readwrite", (tries) => tries.delete(id)).catch((error: unknown) => console.warn("moose: a refused try to move here is still kept:", error));
}

/// Those kept, the last one first: all, or an account's alone.
export async function moveTries(of?: string): Promise<MoveTry[]> {
  const kept = await table(false, "readonly", (tries) => tries.getAll() as IDBRequest<MoveTry[]>).catch((error: unknown) => {
    console.warn("moose: the tries to move here can't be read:", error);
    return null;
  });
  const lasts = ({ at }: MoveTry) => Date.now() - at < KEPT_MS;
  for (const old of (kept ?? []).filter((t) => !lasts(t))) await dropTry(old.id);
  return [...(kept ?? []), ...unkept].filter((t) => lasts(t) && (of === undefined || t.of === of)).sort((a, b) => b.at - a.at);
}

const FORGET_MS = 3_000;
/// All, or an account's alone.
export async function forgetMoveTries(of?: string): Promise<void> {
  if (of !== undefined) {
    const all = await moveTries();
    if (all.some((t) => t.of !== of)) {
      for (const t of all) if (t.of === of) await dropTry(t.id);
      return;
    }
  }
  unkept = [];
  const deleted = mayOpen().then(() => new Promise<void>((done, failed) => {
    const deleting = indexedDB.deleteDatabase(DB);
    deleting.onsuccess = deleting.onblocked = () => done();
    deleting.onerror = () => failed(deleting.error);
  }));
  // Nobody is to wait for good for what holds it: it goes once that lets go.
  const late = new Promise<never>((_, failed) => setTimeout(() => failed(new Error("It takes too long.")), FORGET_MS));
  await Promise.race([deleted, late]).catch((error: unknown) => console.warn("moose: the tries to move here are still kept:", error));
}
