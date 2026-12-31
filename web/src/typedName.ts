// The name typed at a server's invite or sign-in, in the Android app. Short
// of room, that app ends a while after the person leaves it (RoomWatch.java),
// and the page opens again with its fields empty. The name is kept until its
// field goes, once they are in or went back, and a day at most. It shows again
// only at the invite it was typed at. A password never is kept.

import { useEffect, useRef, useState } from "react";
import { mayStore, saysFull, tore } from "./shared/disk";
import { platform } from "./platform";

const at = () => new Promise<IDBDatabase>((done, failed) => {
  const opening = indexedDB.open("moose-typed", 1);
  opening.onupgradeneeded = () => void opening.result.createObjectStore("names");
  opening.onsuccess = () => done(opening.result);
  opening.onerror = () => failed(opening.error);
});

async function names(mode: IDBTransactionMode, use: (names: IDBObjectStore) => IDBRequest): Promise<unknown> {
  await mayStore();
  const db = await at();
  try {
    return await new Promise<unknown>((done, failed) => {
      const tx = db.transaction("names", mode);
      const asked = use(tx.objectStore("names"));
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

const KEPT_MS = 24 * 60 * 60 * 1000;

interface Kept {
  name: string;
  at: number;
}

/// The key `field` is kept under: not the invite itself, which lets people in.
async function keyOf(field: string): Promise<string> {
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(field));
  return Array.from(new Uint8Array(hash).slice(0, 16), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/// Forgets every name typed more than a day ago.
function lapse(kept: IDBObjectStore): IDBRequest {
  const rows = kept.openCursor();
  rows.onsuccess = () => {
    const row = rows.result;
    if (!row) return;
    const age = Date.now() - (row.value as Kept).at;
    if (!(age >= 0 && age < KEPT_MS)) row.delete();
    row.continue();
  };
  return rows;
}

/// At each start of the app: a name stays no longer than that, wherever it
/// opens next.
export function forgetOldNames() {
  if (platform.inPhoneApp) names("readwrite", lapse).catch(() => undefined);
}

/// The state of a name's field, `field` its own among those of this server,
/// with the invite it is for; null: one that isn't kept.
export function useTypedName(field: string | null, first = ""): [string, (name: string) => void] {
  const [name, setName] = useState(first);
  const typed = useRef(false);
  useEffect(() => {
    if (!platform.inPhoneApp || field === null) return;
    let gone = false;
    void (async () => {
      const key = await keyOf(field);
      await names("readwrite", lapse);
      const kept = (await names("readonly", (all) => all.get(key))) as Kept | undefined;
      if (kept && !typed.current && !gone) setName(kept.name);
    })().catch(() => undefined);
    return () => {
      gone = true;
      void keyOf(field).then((key) => names("readwrite", (kept) => kept.delete(key))).catch(() => undefined);
    };
  }, [field]);
  return [
    name,
    (next) => {
      typed.current = true;
      setName(next);
      if (!platform.inPhoneApp || field === null) return;
      void keyOf(field)
        .then((key) => names("readwrite", (kept) => (next ? kept.put({ name: next, at: Date.now() } satisfies Kept, key) : kept.delete(key))))
        .catch(() => undefined);
    },
  ];
}
