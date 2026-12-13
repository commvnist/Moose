// This browser's saved account, encrypted at rest.
//
// Everything is sealed with AES-GCM under a key the browser generated as
// non-extractable: page scripts can use it but never export it. The browser
// keeps that key in the same profile, so this guards against scripts
// taking the data away, not against a copy of the profile on disk.

const DB = "comvoip";
const STORE = "kv";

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

  /// Deletes everything kept for the account: this device was removed.
  async forget(): Promise<void> {
    await call(this.db, "readwrite", (s) => s.delete("account"));
    await call(this.db, "readwrite", (s) => s.delete("signing-in"));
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

  private async read<T>(name: string): Promise<T | null> {
    const sealed = await call<{ iv: Uint8Array; data: ArrayBuffer } | undefined>(this.db, "readonly", (s) =>
      s.get(name),
    );
    if (!sealed) return null;
    const plain = await crypto.subtle.decrypt({ name: "AES-GCM", iv: sealed.iv as BufferSource }, this.key, sealed.data);
    return JSON.parse(new TextDecoder().decode(plain)) as T;
  }

  private async write(name: string, value: unknown): Promise<void> {
    const iv = crypto.getRandomValues(new Uint8Array(12));
    const data = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv },
      this.key,
      new TextEncoder().encode(JSON.stringify(value)),
    );
    await call(this.db, "readwrite", (s) => s.put({ iv, data }, name));
  }
}
