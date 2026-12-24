// The name typed at a server's invite or sign-in, in the Android app. Short
// of room, that app ends a while after the person leaves it (RoomWatch.java),
// and the page opens again with its fields empty. The name is kept until its
// field goes: once they are in, or went back. A password never is.

import { useEffect, useRef, useState } from "react";
import { inPhoneApp } from "./system";

const at = () => new Promise<IDBDatabase>((done, failed) => {
  const opening = indexedDB.open("moose-typed", 1);
  opening.onupgradeneeded = () => void opening.result.createObjectStore("names");
  opening.onsuccess = () => done(opening.result);
  opening.onerror = () => failed(opening.error);
});

async function names(mode: IDBTransactionMode, use: (names: IDBObjectStore) => IDBRequest): Promise<unknown> {
  const db = await at();
  try {
    return await new Promise<unknown>((done, failed) => {
      const tx = db.transaction("names", mode);
      const asked = use(tx.objectStore("names"));
      tx.oncomplete = () => done(asked.result);
      tx.onabort = () => failed(tx.error);
    });
  } finally {
    db.close();
  }
}

/// The state of a name's field, `field` its own among those of this server;
/// null: one that isn't kept.
export function useTypedName(field: string | null, first = ""): [string, (name: string) => void] {
  const [name, setName] = useState(first);
  const typed = useRef(false);
  useEffect(() => {
    if (!inPhoneApp || field === null) return;
    names("readonly", (kept) => kept.get(field)).then(
      (kept) => {
        if (typeof kept === "string" && kept && !typed.current) setName(kept);
      },
      () => undefined,
    );
    return () => void names("readwrite", (kept) => kept.delete(field)).catch(() => undefined);
  }, [field]);
  return [
    name,
    (next) => {
      typed.current = true;
      setName(next);
      if (inPhoneApp && field !== null) names("readwrite", (kept) => (next ? kept.put(next, field) : kept.delete(field))).catch(() => undefined);
    },
  ];
}
