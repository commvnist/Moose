// This browser's saved account, and the messages it received, encrypted
// at rest.
//
// Everything is sealed with AES-GCM under a key the browser generated as
// non-extractable: page scripts can use it but never export it. The browser
// keeps that key in the same profile, so this guards against scripts
// taking the data away, not against a copy of the profile on disk.

import type { ChatMessage, FileInfo } from "./protocol";

const DB = "comvoip";
const STORE = "kv";
/// The messages kept, in a database of their own, so the account's
/// database keeps the version every release of the app opens it at.
const HISTORY_DB = "comvoip-history";
/// How many bytes of sealed messages a device keeps before the oldest go.
export const HISTORY_LIMIT = 2 * 1024 ** 3;

/// One server this account is on, as this browser keeps it.
export interface SavedServer {
  /// The engine's last snapshot, base64url; null before the first one.
  snapshot: string | null;
  /// The intent to start a new session with while not yet a member.
  intent: string | null;
  /// A link that invites people, when this device made one.
  inviteLink: string | null;
  /// Epoch keys this browser held before a key change (from
  /// `Session.epoch_keys`), for every session made from `intent`, until
  /// that intent is done with.
  inherit?: string;
  /// The community was founded from this device and its owner hasn't yet
  /// checked that calls reach the server.
  callCheck?: boolean;
  /// The founding intent (`{"found": ...}`, without its spent claim token)
  /// of a community founded from this device, until its log holds the
  /// channels and invite that follow the founding: a session restored
  /// before then is given it again (`Session.resume_setup`).
  setup?: string;
}

/// An entry of the server list every device of the account shares (the
/// vault item `servers`): a server is listed while `addedAt` is later than
/// `removedAt`. Times in milliseconds.
export interface ListEntry {
  server: string;
  addedAt: number;
  removedAt?: number;
  /// The community's root (founding entry's hash), base64url: a device
  /// opening the server takes only that community.
  root?: string;
}

/// A friend, as the vault item `friends` every device of the account
/// shares holds it: listed while `addedAt` is later than `removedAt`.
export interface FriendEntry {
  /// The friend's identity key, base64url.
  identity: string;
  address: string;
  name: string;
  addedAt: number;
  removedAt?: number;
  /// The direct conversation with this friend (a conversation key).
  dm?: string;
  /// The version of the friend's document whose home last confirmed
  /// `address` after a move: an address from an older one is never taken.
  addressVersion?: number;
}

/// A conversation this account belongs to, as the vault item
/// `conversations` holds it, keyed `{host}/{space}`.
export interface ConversationEntry {
  conversation: string;
  host: string;
  /// A 63-bit id, as a decimal string.
  space: string;
  kind: "direct" | "group";
  name: string;
  /// The founding entry's hash, base64url, once known: the only
  /// conversation a device opening this one may take.
  root?: string;
  /// Another conversation took its place (a group started again, a direct
  /// one started again after a move): kept listed, read-only, until removed.
  replaced?: true;
  addedAt: number;
  removedAt?: number;
}

/// A conversation this device is in or joining.
export interface SavedSpace {
  snapshot: string | null;
  intent: string | null;
  /// Invites still to send once the conversation is founded.
  invites: { identity: string; address: string; code: string }[];
  /// As `SavedServer.inherit`.
  inherit?: string;
  /// Where the conversation is hosted now, once its log moved it from the
  /// server and space its key names; its key stays as it was.
  at?: { host: string; space: string };
  /// The replica this account's home keeps of it, while it is hosted on
  /// another server: read from there when that server can't be reached.
  replica?: { host: string; space: string };
}

/// An item waiting to reach another account's home inbox. It is signed
/// afresh at each try, keeping its id, so the inbox stores it once.
export interface OutboxItem {
  id: string;
  address: string;
  /// The recipient's identity key, base64url.
  recipient: string;
  kind: Record<string, unknown>;
  firstAt: number;
  nextAt: number;
  tries: number;
}

/// What this browser keeps for its account. Servers are named by host:
/// their domain, with a port only where one is needed.
export interface Saved {
  /// The server this account lives on, which serves this app.
  home: string;
  /// The identity's keys as the WebAssembly module made them (JSON).
  identity: string;
  /// The servers this device is on or joining.
  servers: Record<string, SavedServer>;
  /// The shared server list as last merged here.
  list: ListEntry[];
  /// The key that seals vault items, and a session token for the home
  /// server's account API; null for accounts made before the list synced.
  vaultKey: string | null;
  token: string | null;
  /// The recovery key, until the user saves it or it is 7 days old.
  recovery: string | null;
  recoveryMadeAt: number;
  friends: FriendEntry[];
  conversations: ConversationEntry[];
  spaces: Record<string, SavedSpace>;
  /// People this account sent a friend request to, by identity key.
  asked: Record<string, { address: string; name: string; at: number }>;
  outbox: OutboxItem[];
  /// Friends whose direct conversation this side is to start and hasn't.
  dmsToStart: string[];
  /// On a move's new home's device: the old home's host, kept until every
  /// friend may reach this account here and each direct conversation the
  /// old home hosted is started again here.
  movedFrom?: string;
  /// On a move's new home's device: the profile handed over (its picture
  /// base64url), kept until it is stored at the new home.
  profileToMove?: { status: string; about: string; picture: string | null; pictureType: string | null };
  /// Hosts by when a connection there was last lost and none signed in
  /// since: a group whose host stays out of reach a week is shown as gone.
  unreachable?: Record<string, number>;
  /// Whether direct conversations with new friends should be hosted on
  /// this account's server.
  dmsAtHome: boolean;
  /// A key change this device sent its home and hasn't seen land: the new
  /// keys (identity JSON, as `identity`), the rotation statement and the
  /// new vault key, all base64url. Kept from before the finish is sent, so
  /// a lost answer still ends with this device on the new keys.
  keyChange?: KeptKeyChange;
  /// Key changes of others that logs reported, base64url identity keys,
  /// kept until the person's home confirms the new key (or 30 days).
  /// `followed` marks one taken whose old key's contact is still to go.
  follows?: { old: string; next: string; at: number; followed?: boolean }[];
  /// When this device last took new keys of the account's own.
  keysChangedAt?: number;
  /// This account's profile key (base64url), which its texts carry and
  /// the vault item `profile` holds, once one was made.
  profileKey?: string;
  /// Profile keys others' messages carried, by their address.
  profileKeys?: Record<string, string>;
  /// A new recovery key sent to the home and not yet seen there: shown
  /// once the home's document names it, dropped otherwise.
  recoveryChange?: { fresh: string; at: number };
}

/// A key change kept until it is seen to land, with any earlier one still
/// waiting to be seen (one answered 5xx, say): whichever the home turns
/// out to hold is taken.
export interface KeptKeyChange {
  identity: string;
  statement: string;
  vaultKey: string;
  earlier?: KeptKeyChange;
}

/// What accounts saved before friends and conversations lack.
export function socialDefaults() {
  return {
    friends: [] as FriendEntry[],
    conversations: [] as ConversationEntry[],
    spaces: {} as Record<string, SavedSpace>,
    asked: {} as Saved["asked"],
    outbox: [] as OutboxItem[],
    dmsToStart: [] as string[],
    dmsAtHome: false,
  };
}

/// The shape saved before this browser kept several servers.
interface SavedV1 {
  server: string;
  identity: string;
  snapshot: string | null;
  intent: string | null;
  recovery: string | null;
  recoveryMadeAt: number;
  inviteLink: string | null;
}

/// `raw` in the current shape. Before several servers, the one server was
/// the home, which serves this app at `home`.
export function upgrade(raw: Saved | SavedV1, home: string): Saved {
  if ("servers" in raw) return { ...socialDefaults(), ...raw };
  return {
    ...socialDefaults(),
    home,
    identity: raw.identity,
    servers: { [home]: { snapshot: raw.snapshot, intent: raw.intent, inviteLink: raw.inviteLink } },
    list: [{ server: home, addedAt: 0 }],
    vaultKey: null,
    token: null,
    recovery: raw.recovery,
    recoveryMadeAt: raw.recoveryMadeAt,
  };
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

  async load(): Promise<Saved | SavedV1 | null> {
    return this.read<Saved | SavedV1>("account");
  }

  async save(saved: Saved): Promise<void> {
    await this.write("account", saved);
  }

  /// Deletes everything kept for the account, the messages it received
  /// included: this device was removed.
  async forget(): Promise<void> {
    await call(this.db, "readwrite", (s) => s.delete("account"));
    await call(this.db, "readwrite", (s) => s.delete("signing-in"));
    await History.erase();
  }

  /// The device a sign-in in progress made, kept until one succeeds so a
  /// reload between attempts doesn't make another.
  async loadSigningIn<T>(): Promise<T | null> {
    return this.read<T>("signing-in");
  }

  async saveSigningIn(value: unknown | null): Promise<void> {
    if (value === null) {
      await call(this.db, "readwrite", (s) => s.delete("signing-in"));
    } else {
      await this.write("signing-in", value);
    }
  }

  /// The messages this browser keeps, sealed under the same key.
  openHistory(limit = HISTORY_LIMIT): Promise<History> {
    return History.open(this.key, limit);
  }

  private async read<T>(name: string): Promise<T | null> {
    const sealed = await call<Sealed | undefined>(this.db, "readonly", (s) => s.get(name));
    return sealed ? unseal<T>(this.key, sealed) : null;
  }

  private async write(name: string, value: unknown): Promise<void> {
    const sealed = await seal(this.key, value);
    await call(this.db, "readwrite", (s) => s.put(sealed, name));
  }
}

interface Sealed {
  iv: Uint8Array;
  data: ArrayBuffer;
}

/// Seals `value`, bound to `place` when given (what it is stored under),
/// so a sealed value moved to another place no longer opens.
async function seal(key: CryptoKey, value: unknown, place?: unknown): Promise<Sealed> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, ...bound(place) },
    key,
    new TextEncoder().encode(JSON.stringify(value)),
  );
  return { iv, data };
}

async function unseal<T>(key: CryptoKey, sealed: Sealed, place?: unknown): Promise<T> {
  const plain = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: sealed.iv as BufferSource, ...bound(place) },
    key,
    sealed.data,
  );
  return JSON.parse(new TextDecoder().decode(plain)) as T;
}

function bound(place: unknown): { additionalData?: BufferSource } {
  return place === undefined ? {} : { additionalData: new TextEncoder().encode(JSON.stringify(place)) };
}

/// A message as this device received it: what it showed, and what opens
/// its files.
export type KeptMessage = Omit<ChatMessage, "attachments"> & {
  attachments: (FileInfo & { readSecret: string; key: string })[];
};

/// Where kept messages belong: a community's host, or a conversation's
/// key (`{host}/{space}`), and the root of the log they were read under,
/// so a server reset to another community never shows the old one's.
export interface Place {
  where: string;
  root: string;
}

/// A kept message as stored: sealed, under its place, channel and id
/// (`k`), with the server's time for dropping the oldest first (`t`) and
/// its size (`n`).
interface Row extends Sealed {
  k: [string, string, number, number];
  t: number;
  n: number;
}

const MESSAGES = "messages";
const META = "meta";
/// The bytes all rows take, in `META`.
const BYTES = "bytes";

function request<T>(r: IDBRequest): Promise<T> {
  return new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result as T);
    r.onerror = () => reject(r.error);
  });
}

/// Runs `body` in one transaction over both stores, resolving once it
/// commits. `body` awaits only requests of that transaction, which keeps
/// it open.
function transaction<T>(db: IDBDatabase, mode: IDBTransactionMode, body: (tx: IDBTransaction) => Promise<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction([MESSAGES, META], mode);
    let result: T;
    body(tx).then(
      (value) => (result = value),
      (error) => {
        tx.abort();
        reject(error);
      },
    );
    tx.oncomplete = () => resolve(result);
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error ?? new Error("history write aborted"));
  });
}

/// Every message this device received, kept so it can be read with no
/// server reachable. Calls run one after another, in the order made.
export class History {
  private work: Promise<unknown> = Promise.resolve();
  private waiting: { row: Omit<Row, "iv" | "data" | "n">; message: KeptMessage }[] = [];

  private constructor(
    private db: IDBDatabase,
    private key: CryptoKey,
    private limit: number,
  ) {}

  static open(key: CryptoKey, limit: number): Promise<History> {
    return new Promise((resolve, reject) => {
      const opening = indexedDB.open(HISTORY_DB, 1);
      opening.onupgradeneeded = () => {
        const db = opening.result;
        db.createObjectStore(MESSAGES, { keyPath: "k" }).createIndex("t", "t");
        db.createObjectStore(META);
      };
      opening.onsuccess = () => {
        const db = opening.result;
        // Another tab erasing what is kept closes this one's connection.
        db.onversionchange = () => db.close();
        resolve(new History(db, key, limit));
      };
      opening.onerror = () => reject(opening.error);
    });
  }

  /// Deletes every kept message, of every account this browser had.
  static erase(): Promise<void> {
    return new Promise((resolve, reject) => {
      const deleting = indexedDB.deleteDatabase(HISTORY_DB);
      deleting.onsuccess = () => resolve();
      deleting.onerror = () => reject(deleting.error);
    });
  }

  /// Keeps `message` (replacing any kept under its id), with the others
  /// kept in the same task, in one write.
  keep(place: Place, message: KeptMessage) {
    const row = { k: [place.where, place.root, message.channel, message.id] as Row["k"], t: message.serverTime };
    if (this.waiting.push({ row, message }) > 1) return;
    void this.run("keep messages", async () => {
      const batch = this.waiting.splice(0);
      const rows: Row[] = await Promise.all(
        batch.map(async ({ row, message }) => {
          const sealed = await seal(this.key, message, row.k);
          // The sealed text, and about what its key and fields take.
          return { ...row, ...sealed, n: sealed.data.byteLength + 64 };
        }),
      );
      await this.write(rows);
    });
  }

  /// Drops the kept message `id` of `channel`: one deleted for everyone.
  drop(place: Place, channel: number, id: number) {
    void this.run("drop a message", () =>
      this.remove(IDBKeyRange.only([place.where, place.root, channel, id])),
    );
  }

  /// Drops every message kept for `where`, under any root.
  forget(where: string) {
    void this.run("forget messages", () => this.remove(IDBKeyRange.bound([where], [where, []])));
  }

  /// The newest `count` messages of each channel kept at `place`, and the
  /// channels that keep more before them.
  newest(place: Place, count: number): Promise<{ messages: KeptMessage[]; earlier: number[] }> {
    return this.run("read messages", async () => {
      const range = IDBKeyRange.bound([place.where, place.root], [place.where, place.root, []]);
      const rows: Row[] = [];
      const earlier: number[] = [];
      await transaction(this.db, "readonly", async (tx) => {
        const store = tx.objectStore(MESSAGES);
        let cursor = await request<IDBCursorWithValue | null>(store.openCursor(range, "prev"));
        let channel: number | null = null;
        let taken = 0;
        while (cursor) {
          const row = cursor.value as Row;
          const at = row.k[2];
          if (at !== channel) {
            channel = at;
            taken = 0;
          }
          if (taken === count) {
            // More are kept here: skip to the channel before.
            earlier.push(at);
            cursor.continue([place.where, place.root, at, -Infinity]);
          } else {
            rows.push(row);
            taken += 1;
            cursor.continue();
          }
          cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
        }
      });
      return { messages: await this.open(rows), earlier };
    });
  }

  /// Up to `count` messages of `channel` kept at `place` before message
  /// `before`, and whether more are kept before those.
  earlier(place: Place, channel: number, before: number, count: number): Promise<{ messages: KeptMessage[]; more: boolean }> {
    return this.run("read messages", async () => {
      const range = IDBKeyRange.bound([place.where, place.root, channel], [place.where, place.root, channel, before], false, true);
      const rows: Row[] = [];
      await transaction(this.db, "readonly", async (tx) => {
        let cursor = await request<IDBCursorWithValue | null>(tx.objectStore(MESSAGES).openCursor(range, "prev"));
        while (cursor && rows.length <= count) {
          rows.push(cursor.value as Row);
          cursor.continue();
          cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
        }
      });
      return { messages: await this.open(rows.slice(0, count)), more: rows.length > count };
    });
  }

  private run<T>(what: string, job: () => Promise<T>): Promise<T> {
    const done = this.work.then(job);
    this.work = done.catch((error: unknown) => console.error(`comvoip: couldn't ${what} kept on this device:`, error));
    return done;
  }

  /// Opens `rows`, oldest first. A row that doesn't open under its place
  /// (altered, or moved from another) is left out and reported.
  private async open(rows: Row[]): Promise<KeptMessage[]> {
    const opened = await Promise.all(
      rows.map((row) => unseal<KeptMessage>(this.key, row, row.k).catch(() => null)),
    );
    const messages = opened.filter((m) => m !== null);
    if (messages.length < rows.length) {
      console.warn(`comvoip: ${rows.length - messages.length} kept messages didn't open and aren't shown`);
    }
    return messages.sort((a, b) => a.id - b.id);
  }

  /// Puts `rows`, then drops the oldest while more than the limit is kept.
  /// Where the browser's own quota is reached first, the oldest tenth goes
  /// and the write is tried once more.
  private async write(rows: Row[], retried = false): Promise<void> {
    try {
      await transaction(this.db, "readwrite", async (tx) => {
        const store = tx.objectStore(MESSAGES);
        const meta = tx.objectStore(META);
        let bytes = (await request<number | undefined>(meta.get(BYTES))) ?? 0;
        for (const row of rows) {
          const old = await request<Row | undefined>(store.get(row.k));
          bytes += row.n - (old?.n ?? 0);
          store.put(row);
        }
        bytes = await this.dropOldest(store, bytes, this.limit);
        meta.put(bytes, BYTES);
      });
    } catch (error) {
      if (retried || !(error instanceof DOMException && error.name === "QuotaExceededError")) throw error;
      await transaction(this.db, "readwrite", async (tx) => {
        const meta = tx.objectStore(META);
        const bytes = (await request<number | undefined>(meta.get(BYTES))) ?? 0;
        meta.put(await this.dropOldest(tx.objectStore(MESSAGES), bytes, Math.floor(bytes * 0.9)), BYTES);
      });
      await this.write(rows, true);
    }
  }

  /// Deletes the rows with the oldest server times until `bytes` is at
  /// most `limit`; answers the bytes left.
  private async dropOldest(store: IDBObjectStore, bytes: number, limit: number): Promise<number> {
    if (bytes <= limit) return bytes;
    let cursor = await request<IDBCursorWithValue | null>(store.index("t").openCursor());
    while (cursor && bytes > limit) {
      bytes -= (cursor.value as Row).n;
      cursor.delete();
      cursor.continue();
      cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
    }
    return bytes;
  }

  private async remove(range: IDBKeyRange): Promise<void> {
    await transaction(this.db, "readwrite", async (tx) => {
      const meta = tx.objectStore(META);
      let bytes = (await request<number | undefined>(meta.get(BYTES))) ?? 0;
      let cursor = await request<IDBCursorWithValue | null>(tx.objectStore(MESSAGES).openCursor(range));
      while (cursor) {
        bytes -= (cursor.value as Row).n;
        cursor.delete();
        cursor.continue();
        cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
      }
      meta.put(Math.max(0, bytes), BYTES);
    });
  }
}
