// This browser's databases: their names, the connection to one, and what
// can fail there (store.ts).

import { mayDelete, mayOpen, mayWrite, mended, saysFull, tore } from "../disk";
import { ONE_AT_A_TIME, turnOn } from "../turns";

export const DB = "moose";
export const STORE = "kv";
/// The messages kept, in a database of their own, so the account's
/// database keeps the version every release of the app opens it at.
export const HISTORY_DB = "moose-history";
/// The places push notifications name, for the service worker (sw/sw.js).
export const PUSH_DB = "moose-push";
/// The search index of the kept messages, in a database of its own.
export const SEARCH_DB = "moose-search";

/// Another tab replaced the storage key or the account's keys, or signed
/// this device out: this one must reload.
export class StaleKey extends Error {
  constructor() {
    super("This device's lock, keys or account changed in another tab.");
  }
}

/// Whether a write failed as there is no room for it.
export const isFull = (error: unknown) => error instanceof DOMException && error.name === "QuotaExceededError";

/// The browser closed this device's storage, and it didn't open again yet;
/// `gone`: what it held was deleted, so it won't.
export class StorageClosed extends Error {
  constructor(readonly gone = false) {
    super(gone ? "What the app stored on this device was deleted." : "This device's storage was closed. Quit the app and open it again.");
  }
}

/// The browser doesn't answer for this device's storage at all.
export class StorageStuck extends StorageClosed {
  constructor(message = `This device's storage doesn't open. ${QUIT} Nothing stored here was deleted.`) {
    super();
    this.message = message;
  }
}
/// What helps where the browser's own storage hangs: in Safari a reload or
/// another tab doesn't (turns.ts), and closing its window doesn't quit it.
const QUIT =
  "Reloading may not help: quit the browser, or the app, and open it again. On an iPhone or iPad, swipe it away in the app switcher; on a Mac, choose Quit in its menu. If that doesn't help, restart the device.";
/// Once it is open. What was being stored may not have been.
const UNANSWERED = `This device's storage doesn't answer, so what is new here may not be stored. ${QUIT}`;

export const HELD = "What is stored on this device isn't deleted yet, as the app is open elsewhere. Close the app everywhere else on this device, then try again." + (ONE_AT_A_TIME ? " If that doesn't help, quit the browser and open it again." : "");
/// Whether something else has open what is to be deleted.
export const isHeld = (error: unknown) => error instanceof StorageStuck;

/// The account is deleted, but not yet all that it left beside its database, as
/// `why` says. `marked`: the next start deletes that by itself.
export class Leftover extends Error {
  constructor(
    readonly why: unknown,
    readonly marked: boolean,
  ) {
    super(why instanceof Error ? why.message : String(why));
  }
}

/// What browsers say where their databases fail, by the disk, the quota or
/// a connection they closed, and not what was asked of them.
const STORAGE_FAILS = ["QuotaExceededError", "UnknownError", "NotReadableError", "InvalidStateError", "TransactionInactiveError"];
export const storageFailed = (error: unknown) =>
  error instanceof StorageClosed ||
  (error instanceof DOMException && (STORAGE_FAILS.includes(error.name) || (error.name === "DataError" && NOT_WRITTEN.test(error.message))));
/// Chromium says "DataError" of what was asked, and also of a value it writes
/// as a file of its own that found no room.
const NOT_WRITTEN = /failed to write blobs/i;
/// What they say where what a database holds is damaged. Some say the same
/// of a full disk or a wrong question, so it is looked into (`damageIn`).
const DAMAGE = ["UnknownError", "NotReadableError", "DataError", "EncodingError", "NotFoundError", "InvalidAccessError"];
export const saysDamage = (error: unknown) => error instanceof DOMException && DAMAGE.includes(error.name);
/// What a record that is there but reads as nothing is called.
export const READS_EMPTY = "It reads as nothing";
/// What one is called that was read whole and that its key doesn't open.
export const OPENS_NOT = "It doesn't open";
/// What is wrong with the kept messages: their database doesn't open, or it
/// opens and some of it can't be read or written.
export type Damage = "shut" | "torn";
/// Whether a transaction was ended before it was done: as its connection
/// closed, which the next one finds, or by an error in what it ran.
export const wasAborted = (error: unknown) => error instanceof DOMException && error.name === "AbortError";

/// There isn't room to seal everything again.
export class NoRoom extends Error {}

/// How long a database that was closed may take to open again before what
/// asked for it fails; it may still open then, for what asks next.
const OPEN_AGAIN_MS = 5_000;
/// How long a database may take to open at first, and to be deleted: a
/// browser whose storage hangs never says so, and one that another tab holds
/// open waits for that one, which may sleep.
export const OPEN_MS = 20_000;
export const DELETE_MS = 10_000;
/// How long after one was closed it is opened again by itself, to learn
/// whether it was deleted.
const CLOSED_WAIT_MS = 500;
/// How long after that what ran on it may still say why it failed.
const CUT_WAIT_MS = 100;

/// A connection to a database, made again where the browser closed it (its
/// disk was full, say). Not where another tab erases the database, nor once
/// the app is done with it.
export class Connection {
  private over = false;
  private opening: Promise<IDBDatabase> | null = null;
  /// Over once the last write may begin, or not.
  private asking: Promise<void> | null = null;
  /// What ends each transaction that runs on a connection: one begun as the
  /// browser closes it hears neither that it is done nor that it failed.
  private going = new Map<IDBDatabase, Set<() => void>>();

  private constructor(
    private readonly name: string,
    private now: IDBDatabase | null,
  ) {
    this.hold(now!);
  }

  /// Opens database `name` at version 1, making its stores with `make` when
  /// new.
  static async open(name: string, make: (db: IDBDatabase) => void): Promise<Connection> {
    await mayOpen();
    return new Promise((resolve, reject) => {
      const opening = indexedDB.open(name, 1);
      let given = false;
      const late = setTimeout(() => {
        given = true;
        reject(new StorageStuck());
      }, OPEN_MS);
      opening.onupgradeneeded = () => make(opening.result);
      opening.onsuccess = () => {
        clearTimeout(late);
        if (given) opening.result.close();
        else resolve(new Connection(name, opening.result));
      };
      opening.onerror = () => {
        clearTimeout(late);
        if (saysFull(opening.error)) tore();
        reject(opening.error);
      };
    });
  }

  /// Runs `run` with a transaction over `stores`, or all there are. A
  /// connection found closed as it begins is made again first.
  async begin<T>(stores: string | null, mode: IDBTransactionMode, run: (tx: IDBTransaction) => Promise<T>, durability?: "strict"): Promise<T> {
    // What is read after a write was asked for finds it.
    const asked = mode === "readwrite" ? mayWrite() : this.asking;
    if (mode === "readwrite") this.asking = asked && asked.catch(() => undefined);
    if (asked) await asked;
    const unanswered = () => new StorageStuck(UNANSWERED);
    const turn = await turnOn(this.name).catch(() => Promise.reject(unanswered()));
    let tx: IDBTransaction;
    try {
      tx = this.started(this.now, stores, mode, durability) ?? this.started(await this.again(), stores, mode, durability, true)!;
    } catch (error) {
      turn?.over();
      throw error;
    }
    const going = this.going.get(tx.db);
    return new Promise((resolve, reject) => {
      const cut = () => {
        turn?.over();
        reject(new StorageClosed());
      };
      going?.add(cut);
      turn?.with(tx, () => {
        going?.delete(cut);
        reject(unanswered());
      });
      run(tx)
        .then(resolve, (error: unknown) => {
          if (saysFull(error)) tore();
          reject(error);
        })
        .finally(() => going?.delete(cut));
    });
  }

  /// Ends what still runs on `db`, which is closed: a while later, as what
  /// does hear of it says why.
  private cutOff(db: IDBDatabase) {
    const going = this.going.get(db);
    if (!going) return;
    this.going.delete(db);
    setTimeout(() => going.forEach((cut) => cut()), CUT_WAIT_MS);
  }

  close() {
    this.over = true;
    this.now?.close();
  }

  isOver(): boolean {
    return this.over;
  }

  /// Whether it has the stores `names`.
  has(...names: string[]): boolean {
    return names.every((name) => this.now?.objectStoreNames.contains(name));
  }

  private started(db: IDBDatabase | null, stores: string | null, mode: IDBTransactionMode, durability?: "strict", last = false): IDBTransaction | null {
    try {
      return db && db.transaction(stores ?? [...db.objectStoreNames], mode, durability && { durability });
    } catch (error) {
      if (this.over || !(error instanceof DOMException && error.name === "InvalidStateError")) throw error;
      if (this.now === db) this.now = null;
      // Its `close` is still to come.
      if (db) tore();
      if (db) this.cutOff(db);
      if (last) throw new StorageClosed();
      return null;
    }
  }

  private hold(db: IDBDatabase) {
    this.now = db;
    this.going.set(db, new Set());
    db.onversionchange = () => this.close();
    db.onclose = () => {
      tore();
      this.cutOff(db);
      if (this.now !== db) return;
      this.now = null;
      void this.lost();
    };
  }

  /// Hears that the browser closed it and it doesn't open again.
  onClosed: (error: unknown) => void = () => {};

  /// The browser closed it: it deletes what it held right after, or goes on.
  private async lost() {
    await new Promise((resolve) => setTimeout(resolve, CLOSED_WAIT_MS));
    if (this.over || this.now) return;
    await this.again().catch((error: unknown) => {
      if (!this.over) this.onClosed(error);
    });
  }

  private again(): Promise<IDBDatabase> {
    if (this.over) return Promise.reject(new StorageClosed());
    this.opening ??= mended().then(() => this.reopened()).finally(() => {
      this.opening = null;
    });
    // One nobody waits for any more fails unheard.
    this.opening.catch(() => undefined);
    const opening = this.opening;
    return new Promise((resolve, reject) => {
      const late = setTimeout(() => reject(new StorageClosed()), OPEN_AGAIN_MS);
      opening.then(resolve, reject).finally(() => clearTimeout(late));
    });
  }

  private reopened(): Promise<IDBDatabase> {
    return new Promise((resolve, reject) => {
      const opening = indexedDB.open(this.name, 1);
      let gone = false;
      // Not made anew: what it held is gone, and nothing here would open.
      opening.onupgradeneeded = () => {
        gone = true;
        opening.transaction!.abort();
      };
      opening.onsuccess = () => {
        if (this.over) {
          opening.result.close();
          return reject(new StorageClosed());
        }
        this.hold(opening.result);
        resolve(opening.result);
      };
      opening.onerror = () => {
        console.warn(`moose: ${this.name} doesn't open again:`, opening.error);
        if (saysFull(opening.error)) tore();
        reject(isFull(opening.error) ? opening.error : new StorageClosed(gone));
      };
    });
  }
}

/// Deletes the database `name`. Where another tab holds it, that is said
/// after a while; it is still deleted once that one lets go.
export async function dropDatabase(name: string): Promise<void> {
  await mayDelete();
  return new Promise((resolve, reject) => {
    const deleting = indexedDB.deleteDatabase(name);
    const late = setTimeout(
      () => reject(new StorageStuck(HELD)),
      DELETE_MS,
    );
    deleting.onsuccess = () => {
      clearTimeout(late);
      resolve();
    };
    deleting.onerror = () => {
      clearTimeout(late);
      reject(deleting.error);
    };
  });
}

/// Waits for all of `jobs`, and throws what the first that failed did.
export async function everyOne(jobs: Promise<void>[]): Promise<void> {
  const failed = (await Promise.allSettled(jobs)).find((job) => job.status === "rejected");
  if (failed) throw failed.reason;
}

export function call<T>(db: Connection, mode: IDBTransactionMode, run: (s: IDBObjectStore) => IDBRequest): Promise<T> {
  return db.begin(
    STORE,
    mode,
    (tx) =>
      new Promise((resolve, reject) => {
        const request = run(tx.objectStore(STORE));
        tx.oncomplete = () => resolve(request.result as T);
        tx.onabort = () => reject(tx.error ?? new StorageClosed());
      }),
  );
}
/// The sign-in whose data this is, at random: made as an account comes to
/// this device, and anew as it goes. None where there never was one. A
/// change of the account's keys keeps it. In the messages' database too
/// (`META`). A tab writes and deletes only under the one it opened with.
export const SIGN_IN = "signIn";
/// How long deleting them may take before the app goes on without kept
/// messages: another tab may never let go of them.
export const FORGET_WAIT_MS = 5000;

/// `promise`, or a failure, `late`, when it takes longer than `ms`.
export function inTime<T>(promise: Promise<T>, ms = FORGET_WAIT_MS, late = new Error("It takes too long.")): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(late), ms);
    promise.then(resolve, reject).finally(() => clearTimeout(timer));
  });
}

/// Runs `body` in one write transaction of `STORE` in `db`.
export function inKv<T>(db: Connection, body: (s: IDBObjectStore) => Promise<T>): Promise<T> {
  return transaction(db, "readwrite", (tx) => body(tx.objectStore(STORE)));
}

export function request<T>(r: IDBRequest): Promise<T> {
  return new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result as T);
    r.onerror = () => reject(r.error);
  });
}

/// Runs `body` in one transaction over every store of `db`, resolving
/// once it commits. `body` awaits only requests of that transaction, which
/// keeps it open.
export function transaction<T>(db: Connection, mode: IDBTransactionMode, body: (tx: IDBTransaction) => Promise<T>, durability?: "strict"): Promise<T> {
  return db.begin(
    null,
    mode,
    (tx) =>
      new Promise((resolve, reject) => {
        let result: T;
        body(tx).then(
          (value) => (result = value),
          (error) => {
            // Over already where the browser closed the connection.
            try {
              tx.abort();
            } catch {}
            reject(error);
          },
        );
        tx.oncomplete = () => resolve(result);
        tx.onabort = () => reject(tx.error ?? new StorageClosed());
      }),
    durability,
  );
}

/// Reads the rows of `store` in `range`, in key order.
export async function readAll<T>(db: Connection, store: string, range: IDBKeyRange, count?: number): Promise<T[]> {
  return transaction(db, "readonly", (tx) => request<T[]>(tx.objectStore(store).getAll(range, count)));
}
