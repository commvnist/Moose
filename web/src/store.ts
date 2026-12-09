// This browser's saved account, encrypted at rest.
//
// Everything is sealed with AES-GCM under a key the browser generated as
// non-extractable: page scripts can use it but never export it. The browser
// keeps that key in the same profile, so this guards against scripts
// taking the data away, not against a copy of the profile on disk.

const DB = "comvoip";
const STORE = "kv";

/// What this browser keeps for its account.
export interface Saved {
  /// The server this account lives on (its domain).
  server: string;
  /// The identity's keys as the WebAssembly module made them (JSON).
  identity: string;
  /// The engine's last snapshot, base64url; null before the first one.
  snapshot: string | null;
  /// The intent to start a new session with while not yet a member.
  intent: string | null;
  /// The recovery key, until the user saves it or it is 7 days old.
  recovery: string | null;
  recoveryMadeAt: number;
  /// A link that invites people, when this device made one.
  inviteLink: string | null;
}

function open(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(DB, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

function call<T>(db: IDBDatabase, mode: IDBTransactionMode, run: (s: IDBObjectStore) => IDBRequest): Promise<T> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, mode);
    const request = run(tx.objectStore(STORE));
    tx.oncomplete = () => resolve(request.result as T);
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error ?? new Error("storage write aborted"));
  });
}

export class Store {
  private constructor(
    private db: IDBDatabase,
    private key: CryptoKey,
  ) {}

  static async open(): Promise<Store> {
    const db = await open();
    let key = await call<CryptoKey | undefined>(db, "readonly", (s) => s.get("key"));
    if (!key) {
      key = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
      await call(db, "readwrite", (s) => s.put(key, "key"));
    }
    return new Store(db, key);
  }

  async load(): Promise<Saved | null> {
    const sealed = await call<{ iv: Uint8Array; data: ArrayBuffer } | undefined>(this.db, "readonly", (s) =>
      s.get("account"),
    );
    if (!sealed) return null;
    const plain = await crypto.subtle.decrypt({ name: "AES-GCM", iv: sealed.iv as BufferSource }, this.key, sealed.data);
    return JSON.parse(new TextDecoder().decode(plain)) as Saved;
  }

  async save(saved: Saved): Promise<void> {
    const iv = crypto.getRandomValues(new Uint8Array(12));
    const data = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv },
      this.key,
      new TextEncoder().encode(JSON.stringify(saved)),
    );
    await call(this.db, "readwrite", (s) => s.put({ iv, data }, "account"));
  }
}
