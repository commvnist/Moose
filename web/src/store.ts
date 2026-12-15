// This browser's saved account, and the messages it received, encrypted
// at rest.
//
// Everything is sealed with AES-GCM under a key the browser generated as
// non-extractable: page scripts can use it but never export it. The browser
// keeps that key in the same profile, so this guards against scripts
// taking the data away, not against a copy of the profile on disk.

import type { ChatMessage, FileInfo } from "./protocol";
import { matches, terms, words } from "./search";

const DB = "comvoip";
const STORE = "kv";
/// The messages kept, in a database of their own, so the account's
/// database keeps the version every release of the app opens it at.
const HISTORY_DB = "comvoip-history";
/// How many bytes of sealed messages a device keeps before the oldest go.
export const HISTORY_LIMIT = 2 * 1024 ** 3;
/// The search index of the kept messages, in a database of its own: an
/// app from before search still opens the messages' database at the
/// version it knows.
const SEARCH_DB = "comvoip-search";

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

/// A place to search, and the channels of it whose messages may be shown
/// (those still there that this member may view).
export interface SearchPlace extends Place {
  channels: number[];
}

/// A kept message as stored: sealed, under its place, channel and id
/// (`k`), with the server's time for dropping the oldest first (`t`) and
/// its size (`n`).
interface Row extends Sealed {
  k: Key;
  t: number;
  n: number;
}

/// A kept message's key: its place's `where` and `root`, its channel, its id.
type Key = [string, string, number, number];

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

/// Runs `body` in one transaction over every store of `db`, resolving
/// once it commits. `body` awaits only requests of that transaction, which
/// keeps it open.
function transaction<T>(db: IDBDatabase, mode: IDBTransactionMode, body: (tx: IDBTransaction) => Promise<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction([...db.objectStoreNames], mode);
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
    private index: SearchIndex,
  ) {}

  static async open(key: CryptoKey, limit: number): Promise<History> {
    const db = await openDatabase(HISTORY_DB, (db) => {
      db.createObjectStore(MESSAGES, { keyPath: "k" }).createIndex("t", "t");
      db.createObjectStore(META);
    });
    const index = new SearchIndex(
      await openDatabase(SEARCH_DB, (db) => {
        db.createObjectStore(CHUNKS, { keyPath: "k" });
        db.createObjectStore(STATE);
      }),
      db,
      key,
    );
    index.catchUp();
    return new History(db, key, limit, index);
  }

  /// Deletes every kept message, of every account this browser had, and
  /// their search index.
  static async erase(): Promise<void> {
    for (const name of [HISTORY_DB, SEARCH_DB]) {
      await new Promise<void>((resolve, reject) => {
        const deleting = indexedDB.deleteDatabase(name);
        deleting.onsuccess = () => resolve();
        deleting.onerror = () => reject(deleting.error);
      });
    }
  }

  /// The kept messages of `places` that hold every word of `query`, as
  /// `SearchIndex.search` says.
  search(places: SearchPlace[], query: string, limit: number): Promise<SearchResult> {
    return this.index.search(places, query, limit);
  }

  /// Keeps `message` (replacing any kept under its id), with the others
  /// kept in the same task, in one write.
  keep(place: Place, message: KeptMessage) {
    const row = { k: [place.where, place.root, message.channel, message.id] as Key, t: message.serverTime };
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
      const { replaced, dropped } = await this.write(rows);
      await this.index.added(batch.map(({ row, message }) => ({ k: row.k, message, replaced: replaced.has(JSON.stringify(row.k)) })));
      await this.index.removed(dropped);
    });
  }

  /// Drops the kept message `id` of `channel`: one deleted for everyone.
  drop(place: Place, channel: number, id: number) {
    const k: Key = [place.where, place.root, channel, id];
    void this.run("drop a message", async () => {
      await this.remove(IDBKeyRange.only(k));
      await this.index.removed([k]);
    });
  }

  /// Drops every message kept for `where`, under any root.
  forget(where: string) {
    void this.run("forget messages", async () => {
      await this.remove(IDBKeyRange.bound([where], [where, []]));
      await this.index.forget(where);
    });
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

  /// The messages of `channel` kept at `place` from message `from` to
  /// before message `before`, oldest first, when there are at most
  /// `count` of them; null when there are more.
  between(place: Place, channel: number, from: number, before: number, count: number): Promise<KeptMessage[] | null> {
    return this.run("read messages", async () => {
      const range = IDBKeyRange.bound([place.where, place.root, channel, from], [place.where, place.root, channel, before], false, true);
      const rows = await readAll<Row>(this.db, MESSAGES, range, count + 1);
      return rows.length > count ? null : this.open(rows);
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
    return (await openRows(this.key, rows)).sort((a, b) => a.id - b.id);
  }

  /// Puts `rows`, then drops the oldest while more than the limit is kept.
  /// Where the browser's own quota is reached first, the oldest tenth goes
  /// and the write is tried once more. Answers the rows that replaced one
  /// kept under their key (as JSON) and the keys of those dropped.
  private async write(rows: Row[], retried = false): Promise<{ replaced: Set<string>; dropped: Key[] }> {
    const replaced = new Set<string>();
    const dropped: Key[] = [];
    try {
      await transaction(this.db, "readwrite", async (tx) => {
        const store = tx.objectStore(MESSAGES);
        const meta = tx.objectStore(META);
        let bytes = (await request<number | undefined>(meta.get(BYTES))) ?? 0;
        for (const row of rows) {
          const old = await request<Row | undefined>(store.get(row.k));
          if (old) replaced.add(JSON.stringify(row.k));
          bytes += row.n - (old?.n ?? 0);
          store.put(row);
        }
        bytes = await this.dropOldest(store, bytes, this.limit, dropped);
        meta.put(bytes, BYTES);
      });
      return { replaced, dropped };
    } catch (error) {
      if (retried || !(error instanceof DOMException && error.name === "QuotaExceededError")) throw error;
      const freed: Key[] = [];
      await transaction(this.db, "readwrite", async (tx) => {
        const meta = tx.objectStore(META);
        const bytes = (await request<number | undefined>(meta.get(BYTES))) ?? 0;
        meta.put(await this.dropOldest(tx.objectStore(MESSAGES), bytes, Math.floor(bytes * 0.9), freed), BYTES);
      });
      const again = await this.write(rows, true);
      return { replaced: again.replaced, dropped: [...freed, ...again.dropped] };
    }
  }

  /// Deletes the rows with the oldest server times until `bytes` is at
  /// most `limit`, adding their keys to `dropped`; answers the bytes left.
  private async dropOldest(store: IDBObjectStore, bytes: number, limit: number, dropped: Key[]): Promise<number> {
    if (bytes <= limit) return bytes;
    let cursor = await request<IDBCursorWithValue | null>(store.index("t").openCursor());
    while (cursor && bytes > limit) {
      const row = cursor.value as Row;
      bytes -= row.n;
      dropped.push(row.k);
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

/// Opens database `name` at version 1, making its stores with `make` when
/// new. Another tab erasing it closes this connection.
function openDatabase(name: string, make: (db: IDBDatabase) => void): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const opening = indexedDB.open(name, 1);
    opening.onupgradeneeded = () => make(opening.result);
    opening.onsuccess = () => {
      const db = opening.result;
      db.onversionchange = () => db.close();
      resolve(db);
    };
    opening.onerror = () => reject(opening.error);
  });
}

/// Opens `rows`, leaving out and reporting any that don't open under
/// their key (altered, or moved from another).
async function openRows(key: CryptoKey, rows: Row[]): Promise<KeptMessage[]> {
  return (await openKeyed(key, rows)).map((r) => r.message);
}

/// As `openRows`, each message with its key.
async function openKeyed(key: CryptoKey, rows: Row[]): Promise<{ k: Key; message: KeptMessage }[]> {
  const opened = await Promise.all(
    rows.map((row) =>
      unseal<KeptMessage>(key, row, row.k).then(
        (message) => ({ k: row.k, message }),
        () => null,
      ),
    ),
  );
  const messages = opened.filter((m) => m !== null);
  if (messages.length < rows.length) {
    console.warn(`comvoip: ${rows.length - messages.length} kept messages didn't open and aren't shown`);
  }
  return messages;
}

/// Reads the rows of `store` in `range`, in key order.
async function readAll<T>(db: IDBDatabase, store: string, range: IDBKeyRange, count?: number): Promise<T[]> {
  return transaction(db, "readonly", (tx) => request<T[]>(tx.objectStore(store).getAll(range, count)));
}

/// A kept message that matched a search: what the results list shows.
export interface SearchHit {
  where: string;
  channel: number;
  id: number;
  sender: string;
  serverTime: number;
  text: string;
  /// The names of the files it carries.
  files: string[];
}

export interface SearchResult {
  /// The newest matches first, at most the limit asked for.
  hits: SearchHit[];
  /// As many matched as the limit: older ones may be left out.
  capped: boolean;
  /// Messages kept before the index was made are still being added to
  /// it, so some of them may be missing.
  partial: boolean;
}

const CHUNKS = "chunks";
const STATE = "state";
/// In `STATE`: how far the index covers the kept messages.
const PROGRESS = "progress";
/// In `STATE`: the bytes the kept messages took (`BYTES`) when the index
/// last took a change of them. Any other figure at the start means a
/// change the index missed: the app closed between the two writes, or an
/// app from before search ran.
const SEEN = "seen";
/// The messages a chunk of the index is made of when it is rebuilt; one
/// added to grows to twice this before it is rebuilt in pieces.
const CHUNK = 256;
/// Kept messages added to a new index per step while catching up.
const CATCH_UP_BATCH = 500;
/// Held, across this browser's tabs, while the index is read and changed.
const SEARCH_LOCK = "comvoip-search-index";

/// A chunk's key: its messages' place and channel, and the first id it
/// covers. It covers every kept message of that channel from that id to
/// the next chunk's first id.
type ChunkKey = Key;

/// A chunk as stored, sealed (`Chunk`) under the same key as the messages,
/// bound to its key.
interface ChunkRow extends Sealed {
  k: ChunkKey;
}

/// The words of the messages a chunk covers, the number of them and the
/// latest server time among them. A chunk may hold
/// words of messages since edited or dropped until it is next rebuilt;
/// every candidate message is matched again once opened.
interface Chunk {
  words: string[];
  count: number;
  last: number;
}

/// How far the index covers the kept messages: every one up to `after`
/// (by key; null for none), or all of them once `done`.
interface Progress {
  after: Key | null;
  done: boolean;
}

/// The words a kept message is found by: its text's and its files' names'.
function messageWords(m: KeptMessage): string[] {
  return [...new Set([m.text, ...m.attachments.map((a) => a.name)].flatMap(words))];
}

/// The search index of the kept messages: per channel, chunks of a few
/// hundred messages, each a sealed list of the words they hold. A search
/// opens every chunk of the places searched, then only the messages of
/// chunks holding every word. At rest the index shows what the kept
/// messages' own keys show (place, channel, ids) and the size of each
/// chunk's sealed words, never a word.
///
/// Changes are made under a lock every tab of this browser takes, with
/// the messages they follow already written: a change that fails leaves
/// the index to be made again from the kept messages at the next start.
class SearchIndex {
  constructor(
    private db: IDBDatabase,
    private history: IDBDatabase,
    private key: CryptoKey,
  ) {}

  /// Messages kept or kept again under `k`; `replaced` where one was kept
  /// there before (edited or marked since).
  added(items: { k: Key; message: KeptMessage; replaced: boolean }[]): Promise<void> {
    return this.change("index messages", async (progress) => {
      await this.insert(items.filter((i) => covers(progress, i.k)), progress, null);
    });
  }

  /// Messages no longer kept: the chunks that covered them are made again
  /// from what is left, so their words go with them.
  removed(keys: Key[]): Promise<void> {
    if (keys.length === 0) return Promise.resolve();
    return this.change("unindex messages", async (progress) => {
      const ops: Ops = { put: [], drop: [] };
      const done = new Set<string>();
      for (const k of keys.filter((k) => covers(progress, k))) {
        const chunks = await this.chunkKeys(k);
        const at = chunks.findLastIndex((c) => c[3] <= k[3]);
        if (at < 0 || done.has(JSON.stringify(chunks[at]))) continue;
        done.add(JSON.stringify(chunks[at]));
        await this.rebuild(chunks[at], chunks[at][3], chunks[at + 1]?.[3] ?? null, progress, ops, [chunks[at]]);
      }
      await this.apply(ops, null);
    });
  }

  /// Drops the index of every message kept for `where`.
  forget(where: string): Promise<void> {
    return this.change("forget indexed messages", (_) =>
      this.apply({ put: [], drop: [IDBKeyRange.bound([where], [where, []])] }, null),
    );
  }

  /// Adds the messages kept before the index covered them, a batch at a
  /// time, until it covers them all. A new index starts empty, and so does
  /// one that missed a change (`SEEN`) when the app starts.
  catchUp(starting = true) {
    void navigator.locks
      .request(SEARCH_LOCK, async () => {
        let progress = await this.progress();
        if (progress && starting && (await this.seen()) !== (await this.bytes())) progress = undefined;
        if (!progress) {
          progress = { after: null, done: false };
          await this.apply({ put: [], drop: [IDBKeyRange.lowerBound([])] }, progress);
          await this.see();
        }
        if (progress.done) return true;
        const from = progress.after
          ? IDBKeyRange.lowerBound(progress.after, true)
          : IDBKeyRange.lowerBound([]);
        const rows = await readAll<Row>(this.history, MESSAGES, from, CATCH_UP_BATCH);
        const next: Progress = {
          after: rows.length > 0 ? rows[rows.length - 1].k : progress.after,
          done: rows.length < CATCH_UP_BATCH,
        };
        const keyed = (await openKeyed(this.key, rows)).map((r) => ({ ...r, replaced: false }));
        await this.insert(keyed, next, next);
        if (next.done) await this.see();
        return next.done;
      })
      .then(
        (done) => {
          if (!done) setTimeout(() => this.catchUp(false), 0);
        },
        (error: unknown) => console.error("comvoip: couldn't index the messages kept on this device:", error),
      );
  }

  /// The kept messages of `places`' channels holding a word that begins
  /// with each word of `query`, newest first, at most `limit`. Messages
  /// kept of other channels (deleted, or no longer viewable) are never
  /// opened.
  async search(places: SearchPlace[], query: string, limit: number): Promise<SearchResult> {
    const wanted = terms(query);
    const progress = await this.progress();
    const partial = !progress?.done;
    if (wanted.length === 0) return { hits: [], capped: false, partial };
    const candidates: { k: ChunkKey; next: number | null; last: number }[] = [];
    for (const place of places) {
      const rows = await readAll<ChunkRow>(this.db, CHUNKS, IDBKeyRange.bound([place.where, place.root], [place.where, place.root, []]));
      const chunks = await Promise.all(rows.map((row) => unseal<Chunk>(this.key, row, chunkPlace(row.k)).catch(() => null)));
      chunks.forEach((chunk, i) => {
        const k = rows[i].k;
        if (!chunk || !place.channels.includes(k[2]) || !matches(wanted, chunk.words)) return;
        const after = rows[i + 1]?.k;
        candidates.push({ k, next: after && after[2] === k[2] ? after[3] : null, last: chunk.last });
      });
      if (chunks.includes(null)) console.warn("comvoip: some of the search index didn't open; searching without it");
    }
    candidates.sort((a, b) => b.last - a.last);
    const hits: SearchHit[] = [];
    for (const c of candidates) {
      if (hits.length >= limit && c.last < hits[limit - 1].serverTime) break;
      const [where, root, channel, start] = c.k;
      const range = IDBKeyRange.bound([where, root, channel, start], [where, root, channel, c.next ?? Infinity], false, c.next !== null);
      for (const m of await openRows(this.key, await readAll<Row>(this.history, MESSAGES, range))) {
        if (!matches(wanted, messageWords(m))) continue;
        hits.push({
          where,
          channel: m.channel,
          id: m.id,
          sender: m.sender,
          serverTime: m.serverTime,
          text: m.text,
          files: m.attachments.map((a) => a.name),
        });
      }
      hits.sort((a, b) => b.serverTime - a.serverTime || b.id - a.id);
    }
    return { hits: hits.slice(0, limit), capped: hits.length >= limit, partial };
  }

  /// Runs `job` under the lock with the index's progress. A failure is
  /// reported, and the index is made again from the kept messages at the
  /// next start.
  private change(what: string, job: (progress: Progress) => Promise<void>): Promise<void> {
    return navigator.locks
      .request(SEARCH_LOCK, async () => {
        const progress = await this.progress();
        // Not yet begun (or failed): the next start makes it from scratch.
        if (!progress) return;
        await job(progress);
        await this.see();
      })
      .catch(async (error: unknown) => {
        console.error(`comvoip: couldn't ${what} for search; the index is made again at the next start:`, error);
        await transaction(this.db, "readwrite", async (tx) => tx.objectStore(STATE).delete(PROGRESS)).catch(() => {});
      });
  }

  /// The bytes the kept messages take now.
  private async bytes(): Promise<number> {
    return (await transaction(this.history, "readonly", (tx) => request<number | undefined>(tx.objectStore(META).get(BYTES)))) ?? 0;
  }

  private seen(): Promise<number | undefined> {
    return transaction(this.db, "readonly", (tx) => request<number | undefined>(tx.objectStore(STATE).get(SEEN)));
  }

  /// Records that the index took every change of the kept messages so far.
  private async see() {
    const bytes = await this.bytes();
    await transaction(this.db, "readwrite", async (tx) => tx.objectStore(STATE).put(bytes, SEEN));
  }

  private progress(): Promise<Progress | undefined> {
    return transaction(this.db, "readonly", (tx) => request<Progress | undefined>(tx.objectStore(STATE).get(PROGRESS)));
  }

  /// The keys of the chunks of `k`'s channel, in order.
  private chunkKeys(k: Key): Promise<ChunkKey[]> {
    const [where, root, channel] = k;
    return transaction(this.db, "readonly", (tx) =>
      request<ChunkKey[]>(tx.objectStore(CHUNKS).getAllKeys(IDBKeyRange.bound([where, root, channel], [where, root, channel, []]))),
    );
  }

  /// Adds `items` to the chunks covering them, then stores `progress` when
  /// given, in one write. A chunk grown past twice `CHUNK`, or holding a
  /// message kept again, is made again from the kept messages.
  private async insert(items: { k: Key; message: KeptMessage; replaced: boolean }[], progress: Progress, store: Progress | null) {
    const ops: Ops = { put: [], drop: [] };
    const channels = new Map<string, typeof items>();
    for (const item of items) {
      const channel = JSON.stringify(item.k.slice(0, 3));
      channels.set(channel, [...(channels.get(channel) ?? []), item]);
    }
    for (const group of channels.values()) {
      group.sort((a, b) => a.k[3] - b.k[3]);
      const chunks = await this.chunkKeys(group[0].k);
      if (chunks.length === 0) {
        for (let i = 0; i < group.length; i += CHUNK) {
          const piece = group.slice(i, i + CHUNK);
          ops.put.push([piece[0].k, chunkOf(piece.map((p) => p.message))]);
        }
        continue;
      }
      // Each item goes to the last chunk starting at or before it, else
      // the first.
      const into = new Map<number, typeof items>();
      for (const item of group) {
        const at = Math.max(0, chunks.findLastIndex((c) => c[3] <= item.k[3]));
        into.set(at, [...(into.get(at) ?? []), item]);
      }
      for (const [at, added] of into) {
        const k = chunks[at];
        const next = chunks[at + 1]?.[3] ?? null;
        const lowest = Math.min(k[3], added[0].k[3]);
        const row = (await readAll<ChunkRow>(this.db, CHUNKS, IDBKeyRange.only(k)))[0];
        const old = row ? await unseal<Chunk>(this.key, row, chunkPlace(k)).catch(() => null) : null;
        if (!old || added.some((a) => a.replaced) || old.count + added.length > 2 * CHUNK) {
          await this.rebuild(k, lowest, next, progress, ops, [k]);
          continue;
        }
        const merged = chunkOf(added.map((a) => a.message));
        const chunk: Chunk = {
          words: [...new Set([...old.words, ...merged.words])],
          count: old.count + merged.count,
          last: Math.max(old.last, merged.last),
        };
        if (lowest !== k[3]) ops.drop.push(IDBKeyRange.only(k));
        ops.put.push([[k[0], k[1], k[2], lowest], chunk]);
      }
    }
    await this.apply(ops, store);
  }

  /// Makes the chunks of `k`'s channel from id `from` to `to` (exclusive;
  /// null for all after) again from the kept messages the index covers,
  /// in place of the chunks `old`.
  private async rebuild(k: Key, from: number, to: number | null, progress: Progress, ops: Ops, old: ChunkKey[]) {
    const [where, root, channel] = k;
    const range = IDBKeyRange.bound([where, root, channel, from], [where, root, channel, to ?? Infinity], false, to !== null);
    const rows = (await readAll<Row>(this.history, MESSAGES, range)).filter((r) => covers(progress, r.k));
    const messages = (await openRows(this.key, rows)).sort((a, b) => a.id - b.id);
    for (const c of old) ops.drop.push(IDBKeyRange.only(c));
    for (let i = 0; i < messages.length; i += CHUNK) {
      const piece = messages.slice(i, i + CHUNK);
      // The first piece keeps the start it had, so it still covers ids
      // below its first message that a later one may take.
      ops.put.push([[where, root, channel, i === 0 ? from : piece[0].id], chunkOf(piece)]);
    }
  }

  /// Seals and writes `ops.put` after deleting `ops.drop`, with `progress`
  /// when given, in one transaction.
  private async apply(ops: Ops, progress: Progress | null) {
    const sealed = await Promise.all(
      ops.put.map(async ([k, chunk]) => ({ k, ...(await seal(this.key, chunk, chunkPlace(k))) }) as ChunkRow),
    );
    await transaction(this.db, "readwrite", async (tx) => {
      const chunks = tx.objectStore(CHUNKS);
      for (const range of ops.drop) chunks.delete(range);
      for (const row of sealed) chunks.put(row);
      if (progress) tx.objectStore(STATE).put(progress, PROGRESS);
    });
  }
}

interface Ops {
  put: [ChunkKey, Chunk][];
  drop: IDBKeyRange[];
}

/// What a chunk is sealed under: its key, marked as a chunk's, so a chunk
/// and a message never open in each other's place.
function chunkPlace(k: ChunkKey) {
  return ["search", ...k];
}

function chunkOf(messages: KeptMessage[]): Chunk {
  return {
    words: [...new Set(messages.flatMap(messageWords))],
    count: messages.length,
    last: Math.max(...messages.map((m) => m.serverTime)),
  };
}

/// Whether the index covers the message kept under `k`.
function covers(progress: Progress, k: Key): boolean {
  return progress.done || (progress.after !== null && indexedDB.cmp(k, progress.after) <= 0);
}
