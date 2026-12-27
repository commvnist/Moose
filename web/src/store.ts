// This browser's saved account, and the messages it received, encrypted
// at rest.
//
// Everything is sealed with AES-GCM under one storage key. Until the
// person locks this device, that key is one the browser generated as
// non-extractable and keeps in the same profile: page scripts can use it
// but never export it, which guards against scripts taking the data away,
// not against a copy of the profile on disk. Once locked, the storage key
// is kept only wrapped, under a key a PIN or password gives (through
// Argon2id), so a copy opens nothing without it (docs/design/0003). In the
// apps it can also be wrapped under a secret that the system's key store
// seals, and under one in the account's vault.

import type { KeptCopies, RecoveryCopy } from "./recoveryCopy";
import type { HeldKey, KeyDoubt } from "./keyChecks";
import type { PlaceEntry } from "./levels";
import type { ChatMessage, Draft, FileInfo, PendingMessage, Remembered, Request } from "./protocol";
import { disappeared, emptied } from "./deletions";
import { changes, dueAt, isDue, strays, sweep } from "./expiry";
import { plain } from "./markdown";
import type { QueuedText } from "./saver";
import type { SignInKept } from "./signins";
import type { StatusEntry } from "./status";
import type { HelperEntry } from "./helpers";
import type { StrictEntry } from "./strict";
import { editsMessage } from "./rich";
import { matches, terms, words } from "./search";
import type { VaultSeen } from "./vault";
import type { KeptWay } from "./ways";

const DB = "moose";
const STORE = "kv";
/// The messages kept, in a database of their own, so the account's
/// database keeps the version every release of the app opens it at.
const HISTORY_DB = "moose-history";
/// The places push notifications name, for the service worker (sw/sw.js).
const PUSH_DB = "moose-push";
/// How many bytes of sealed messages a device keeps before the oldest go.
export const HISTORY_LIMIT = 2 * 1024 ** 3;
/// The search index of the kept messages, in a database of its own: an
/// app from before search still opens the messages' database at the
/// version it knows.
const SEARCH_DB = "moose-search";

/// One server this account is on, as this browser keeps it.
export interface SavedServer {
  /// The engine's last snapshot, base64url; null before the first one.
  snapshot: string | null;
  /// The intent to start a new session with while not yet a member.
  intent: string | null;
  /// A link that invites people, when this device made one.
  inviteLink: string | null;
  /// The other links this device made, by their invite's id, while they
  /// work: the log holds no link itself.
  links?: Record<string, string>;
  /// Epoch keys this browser held before a key change (from
  /// `Session.epoch_keys`), for every session made from `intent`, until
  /// that intent is done with.
  inherit?: string;
  /// The same for the keys its names are sealed with (`Session.names_keys`).
  inheritNames?: string;
  /// While joining again a community this account left or was removed
  /// from: what was kept of it before, put back if the join is refused.
  /// `at` is there where the join went on at another server (null: it was
  /// at its own).
  before?: { snapshot: string | null; intent: string | null; at?: { host: string; space: string } | null };
  /// The server refused this account as banned from the community, and it
  /// hasn't been in it since.
  banned?: boolean;
  /// The community was founded from this device and its owner hasn't yet
  /// checked that calls reach the server.
  callCheck?: boolean;
  /// The founding intent (`{"found": ...}`, without its spent claim token)
  /// of a community founded from this device, until its log holds the
  /// channels and invite that follow the founding: a session restored
  /// before then is given it again (`Session.resume_setup`).
  setup?: string;
  /// Where the community is hosted now, once its log moved it from the
  /// server its key names (space 0 there), or where it was joined, for a
  /// key naming a hub and space (`{host}!{space}`): opened there by a
  /// connection that only signs in, as a conversation hosted elsewhere is.
  at?: { host: string; space: string };
}

/// The time (Unix seconds) a message is filed under, by which the oldest go
/// where room is short: its server's, but never one that is yet to come.
const filedAt = (serverTime: number) => Math.min(serverTime, Math.floor(Date.now() / 1000) + 300);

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
  /// The account left this community, its home server's, which stays
  /// listed: its other devices, not told why they are out, can say so.
  left?: boolean;
  /// Whether the account takes part there under a member key: a device that
  /// hasn't got it yet waits for it. Apps up to 0.9.x don't say.
  member?: boolean;
  /// The server's door, where one is known, for the account's new devices.
  door?: string;
}

/// A member key the account takes part in one community under (decision
/// record 0006), as the vault item `members` every device of the account
/// shares holds it, by the community's root.
export interface MemberEntry {
  /// The community's root (founding entry's hash), base64url.
  root: string;
  /// The member key's seed, base64url.
  seed: string;
  /// The member recovery key's public half (encoded), base64url.
  recovery: string;
  /// The member recovery key's seed, sealed to the identity's recovery key.
  sealedRecovery: string;
  /// The recovery key it is sealed to (its public signing key), which apps
  /// up to 0.6.2 don't say: an account whose document names another can't
  /// replace this member key.
  sealedTo?: string;
  addedAt: number;
  removedAt?: number;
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
  /// The servers that were their home before this one, as this account saw
  /// them move: what they invite to takes the place of a direct conversation
  /// hosted there.
  homes?: string[];
  /// The direct conversation this account's own move started again, which
  /// theirs may cross.
  again?: string;
  /// When the friend sent the invite to a direct conversation taken last,
  /// by their clock: an older one that waited longer changes nothing.
  invitedAt?: number;
  /// The door of the friend's home, where that is private, and which server
  /// it is of: never tried at another, where the friend may have moved.
  door?: { host: string; door: string };
  /// The door of this account's home that the friend was told last.
  toldDoor?: string;
  /// Their key with the recovery key their document named, by which their
  /// honest key changes are told from another's key (decision record 0016).
  held?: HeldKey;
}

/// A person whose safety number this account checked, as the vault item
/// `verified` every device of the account shares holds it: verified while
/// `addedAt` (when they were marked) is later than `removedAt`. An entry
/// removed or not, once there, shows the person was verified at some time.
export interface VerifiedEntry {
  /// Their identity key, base64url.
  identity: string;
  addedAt: number;
  removedAt?: number;
  /// Set when a log moved this key to another: the key it moved to. The
  /// mark no longer counts, but every device of the account learns from it
  /// that the change was a verified person's, whichever device saw it first.
  changedTo?: string | null;
}

/// Someone this account blocked, as the vault item `blocked` every device
/// of the account shares holds it: blocked while `addedAt` is later than
/// `removedAt`.
export interface BlockedEntry {
  /// The key they were blocked under, hex: their identity, or the key of a
  /// community they are in where only that was known.
  identity: string;
  name: string;
  address?: string;
  /// The other keys they are known by, hex, as learnt since.
  also?: string[];
  addedAt: number;
  removedAt?: number;
}

/// A friend's or a verified person's identity key that a log moved to
/// another key, shown until the person acknowledges it. Keys base64url.
export interface KeyNotice {
  old: string;
  next: string;
  name: string;
  at: number;
  /// They had been verified: sending in their direct conversation waits
  /// until the notice is acknowledged.
  hold: boolean;
  /// Acknowledged: kept a while, hidden, so the same change reported by
  /// another log isn't shown again.
  seen?: boolean;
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
  /// People this device added to the group after it began, by hex
  /// identity: how far its log went then, so an earlier join of theirs
  /// isn't taken for the one this invite waits for.
  added?: Record<string, number>;
  /// Who was ever seen in it, by hex identity, by their last name and
  /// address (none where only its log named them): the messages of those
  /// no longer in it go on showing who wrote them.
  people?: Record<string, { name: string; address?: string }>;
  /// As in `SavedServer`.
  inherit?: string;
  inheritNames?: string;
  /// Where the conversation is hosted now, once its log moved it from the
  /// server and space its key names; its key stays as it was.
  at?: { host: string; space: string };
  /// The replica this account's home keeps of it, while it is hosted on
  /// another server: read from there when that server can't be reached.
  replica?: { host: string; space: string };
  /// How long its messages are to stay, in seconds, where this account wants
  /// every new direct conversation to have a timer: until one is set in it.
  timer?: number;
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
  /// Sent by the app on its own: nobody is told if it can't be delivered.
  unasked?: true;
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
  /// When that was given, and when the person last signed in here.
  signIn?: SignInKept;
  /// The home server's own key (base64url), as read when this device was
  /// last signed in to the account there. Another one later: the server was
  /// set up anew. Absent until read, as in what apps up to 0.9.0 kept.
  homeKey?: string;
  /// The recovery key, until the user saves it or it is 30 days old.
  recovery: string | null;
  recoveryMadeAt: number;
  /// False until the person writes their first message; absent since, and in
  /// what apps up to 0.15 kept.
  wrote?: false;
  friends: FriendEntry[];
  verified: VerifiedEntry[];
  blocked: BlockedEntry[];
  /// What each place notifies of.
  places: PlaceEntry[];
  /// The account's status, absent until one was chosen.
  status?: StatusEntry[];
  /// What the person chose under "Make this stricter", absent until then.
  strict?: StrictEntry[];
  /// Who can give the account back, and whom it helps (helpers.ts).
  helpers?: HelperEntry[];
  /// This device was signed in to the account, and nothing has shown it yet
  /// that this is the one the recovery key was made for: until the key's own
  /// word does, or the person says that they compared safety numbers, the
  /// key doesn't say so from here. A device that made the account, or was
  /// signed in by an app up to 0.17.1, has no such mark. It is kept here
  /// alone, as a home could take it out of the vault.
  accountUnsure?: true;
  /// The recovery key that friends gave back to this device, until the keys
  /// of the account it came with, `identity`, are replaced.
  cameBack?: { recovery: string; identity: string };
  /// The threads this account wrote in, as `threadPlace`, newest last.
  inThreads?: string[];
  /// Key changes of friends and verified people, shown until
  /// acknowledged and kept a while after, so each is noted once.
  keyNotices: KeyNotice[];
  /// Two sources that named different keys for one address, as far as this
  /// device found out.
  keyDoubts?: KeyDoubt[];
  conversations: ConversationEntry[];
  spaces: Record<string, SavedSpace>;
  /// People this account sent a friend request to, by identity key.
  asked: Record<string, { address: string; name: string; at: number; toldDoor?: string }>;
  outbox: OutboxItem[];
  /// Friends whose direct conversation this side is to start and hasn't.
  dmsToStart: string[];
  /// On a move's new home's device: the old home's host, kept until every
  /// friend may reach this account here and each direct conversation the
  /// old home hosted is started again here.
  movedFrom?: string;
  /// The same home and the account's name there, for good: a sign-in there
  /// makes it the account's home again.
  cameFrom?: { host: string; name: string };
  /// A document of this identity that names another address or leaves this
  /// device out, while the home has no word of a signed-in device doing so:
  /// followed only once it has, or the person says it was them.
  heardMove?: string;
  /// Once the account moved away: the name it has at this device's home,
  /// the document it had there last, and whether the person said on this
  /// device that they moved it.
  nameHere?: string;
  documentHere?: string;
  moveMine?: boolean;
  /// A log says the account's keys were changed, and no home does: the
  /// person is asked.
  heardKeys?: boolean;
  /// Devices this one saw leave the account, by their names, until the home
  /// says that the person removed them.
  signedOut?: { device: string; label: string }[];
  /// On a move's new home's device: the name the account had, where it was
  /// taken there, until the person has read that.
  renamedFrom?: string;
  /// On the device a new account was made on: the user name it was to have,
  /// which was taken, until the person has read which it got.
  nameTaken?: string;
  /// What is known of the recovery key whose public half is `of`: "gone" as
  /// its time here was up unsaved, "held" once the person said that they
  /// saved it, or typed it where this device couldn't show it, "typed" where
  /// it could.
  recoverySaid?: { of: string; is: "gone" | "held" | "typed" };
  /// The last copy of the recovery key whose public half is `of` came to its
  /// end here, and whether the person was told.
  copyEnded?: { of: string; told: boolean };
  /// On a move's new home's device: the profile handed over (its picture
  /// base64url), kept until it is stored at the new home.
  profileToMove?: { status: string; about: string; picture: string | null; pictureType: string | null };
  /// Hosts by when a connection there was last lost and none signed in
  /// since: a group whose host stays out of reach a week is shown as gone.
  unreachable?: Record<string, number>;
  /// The doors of other servers this device was told of, by host (ways.ts).
  doors?: Record<string, KeptWay>;
  /// The emoji last used on this device, the newest first.
  emoji?: string[];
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
  /// Messages this device doesn't show again (`deletionKey`), oldest
  /// first: deleted by their senders, and removed from this device alone.
  deleted?: string[];
  hidden?: string[];
  /// Deletions whose messages this device has not seen (`deletionKey`).
  unmatched?: string[];
  /// Profile keys others' messages carried, by their address.
  profileKeys?: Record<string, string>;
  /// A new recovery key sent to the home and not yet seen there: shown
  /// once the home's document names it, dropped otherwise.
  recoveryChange?: {
    fresh: string;
    at: number;
    /// Each member recovery key's seed sealed to the new key, by its public
    /// half, for the member keys to take once the home holds the change.
    members?: Record<string, string>;
  };
  /// Member keys, as the vault item `members` last merged here.
  members?: MemberEntry[];
  /// The highest counters this device saw in the vault (vault.ts).
  vaultSeen?: VaultSeen;
  /// When the home last gave this device an older copy of the lists;
  /// `back`: the newer ones were put back; `kept`: no other device is left
  /// that could have them, so this one's stand; `done`: the person has read
  /// so; `device`: it was another device's sign-in, by the name it gave
  /// itself.
  olderLists?: { at: number; back: boolean; kept?: true; done?: true; device?: string };
  /// The devices given older lists as they signed in that this one told of.
  olderStarts?: string[];
  /// The account's other devices of which it was looked at whether they were
  /// (starts.ts).
  startsJudged?: string[];
  /// The person signed in though the home left some of the lists out: nothing
  /// waits for those, until they are here.
  listsAnyway?: true;
  /// When the lists this device signed in with last changed, until the person
  /// has read so.
  listsFrom?: number;
  /// Notices of the account's that the person answered here, until the home
  /// has the answer. `at`: the notice's own time, as a home started over from
  /// a backup may give its number to another.
  answered?: { id: number; at: number }[];
  /// This device asked for a PIN or a passkey at the home the account moved
  /// from, until the person locked it here or has read that it isn't.
  lockLeft?: true;
  /// The system's key store is to keep this device's key: the person proved
  /// here that they have the account's password, or a password of the
  /// device's own, which open it where the store is lost.
  keyStore?: true;
  /// The vault item of the secret that opened this device, until it is
  /// emptied: the device goes on without the system's key store.
  keyToEmpty?: string;
  /// What this device has read, by server host or conversation key.
  read?: Record<string, ReadMarks>;
  notify?: SavedNotify;
}

/// This device's notification settings, and the wake tokens it gave each
/// server or conversation (base64url), by host or conversation key.
/// `levels` are those chosen before the account kept them (`places`), and
/// count where it holds none.
export interface SavedNotify {
  on: boolean;
  text: boolean;
  levels: Record<string, "all" | "mentions" | "none">;
  /// The home holds this device's push subscription, or why it doesn't.
  push: { on: true } | { on: false; problem: string } | null;
  tokens: Record<string, string>;
}

/// What this device has read of a community or conversation: in each
/// channel shown, up to and including a message id; in a channel never
/// shown, what the server stored up to `since` (Unix seconds), when this
/// device first counted the place, so a new place opens read.
export interface ReadMarks {
  since: number;
  channels: Record<number, number>;
}

/// A key change kept until it is seen to land, with any earlier one still
/// waiting to be seen (one answered 5xx, say): whichever the home turns
/// out to hold is taken.
export interface KeptKeyChange {
  identity: string;
  statement: string;
  vaultKey: string;
  /// The member keys after the change, and for each community whose member
  /// key it replaces, the statement moving the membership, by root.
  members?: MemberEntry[];
  memberStatements?: Record<string, string>;
  /// The copy of an unsaved recovery key, which the new sign-in opens: for
  /// the new keys, as the old ones' goes with them.
  copy?: RecoveryCopy;
  earlier?: KeptKeyChange;
}

/// What accounts saved before friends and conversations lack.
export function socialDefaults() {
  return {
    friends: [] as FriendEntry[],
    verified: [] as VerifiedEntry[],
    blocked: [] as BlockedEntry[],
    places: [] as PlaceEntry[],
    keyNotices: [] as KeyNotice[],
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

/// How a locked device unlocks, as kept in the clear under `lock`.
export interface PinWay {
  kind: "pin";
  /// Argon2id's salt and cost.
  salt: Uint8Array<ArrayBuffer>;
  m: number;
  t: number;
  p: number;
  /// Digits only, so the unlock screen shows a number pad.
  digits: boolean;
  wrap: Sealed;
  /// With remote wipe on: the wrap's data is sealed again under the
  /// home's share, with this IV.
  shared?: Uint8Array<ArrayBuffer>;
}

/// A lock that was turned off: the storage key is wrapped under a key
/// the browser keeps beside it, as before any lock, so it opens with no
/// prompt and is never sealed again when a lock is set once more.
export interface DeviceWay {
  kind: "device";
  key: CryptoKey;
  wrap: Sealed;
}

/// A passkey's PRF output, for a salt of this lock's own (never the
/// vault's), is the way's secret.
export interface PasskeyWay {
  kind: "passkey";
  /// The credential's id, base64url, so the prompt offers only it.
  credentialId: string;
  salt: Uint8Array<ArrayBuffer>;
  wrap: Sealed;
  /// As `PinWay.shared`.
  shared?: Uint8Array<ArrayBuffer>;
}

/// The secret that the system's key store seals (`Lock.system`) opens the
/// device with nothing asked.
export interface SystemWay {
  kind: "system";
  wrap: Sealed;
}

/// A PIN joined with that secret (`systemPinSecret`): from a copy of the
/// data alone, a PIN can't be tried.
export interface SystemPinWay {
  kind: "system-pin";
  /// As in `PinWay`; digits only.
  salt: Uint8Array<ArrayBuffer>;
  m: number;
  t: number;
  p: number;
  wrap: Sealed;
  shared?: Uint8Array<ArrayBuffer>;
}

/// 32 bytes the phone gives back only for a finger or face it knows, joined
/// with `salt` (`fingerSecret`). Only ever beside a PIN or password that is
/// asked for: the phone forgets them when its fingers or faces change.
export interface FingerWay {
  kind: "finger";
  /// What the phone made of them (finger.ts).
  sealed: Uint8Array<ArrayBuffer>;
  salt: Uint8Array<ArrayBuffer>;
  wrap: Sealed;
  shared?: Uint8Array<ArrayBuffer>;
}

/// A secret in the account's vault, which signing in gives where the other
/// ways are lost.
export interface AccountWay {
  kind: "account";
  /// The vault item that holds it.
  item: string;
  wrap: Sealed;
  shared?: Uint8Array<ArrayBuffer>;
}

export type Way = PinWay | PasskeyWay | DeviceWay | SystemWay | SystemPinWay | FingerWay | AccountWay;
type Kind = Exclude<Way["kind"], "device">;
type Bare<W> = W extends Way ? Omit<W, "wrap" | "shared"> : never;

/// A way to set, with its 32-byte secret.
export type NewWay = { secret: Uint8Array<ArrayBuffer>; way: Bare<Exclude<Way, DeviceWay>> };

/// The secret of a way set now, proving the person may change the lock.
export type Proof = { kind: Kind; secret: Uint8Array<ArrayBuffer> };

/// Each way as a change leaves it: set anew, kept as it is, or dropped
/// (null, or left out).
export type NextWays = Partial<Record<Kind, NewWay | "keep" | null>>;

/// A secret sealed by the system's key store, with its SHA-256, which tells
/// it from another the store may answer. It is random, so the hash gives
/// nothing away.
export interface SystemSeal {
  blob: Uint8Array<ArrayBuffer>;
  hash: Uint8Array<ArrayBuffer>;
  /// Sealed anew as the store asked, in this run of the app: it takes the
  /// first one's place once it opened in another.
  next?: { blob: Uint8Array<ArrayBuffer>; run: string };
}

/// What was made to have the system's key store open this device, until it
/// is seen to open in another run of the app.
export interface Trial {
  system: SystemSeal;
  /// The vault item, with the SHA-256 of its secret; none for an account
  /// without a password.
  account: { item: string; hash: Uint8Array<ArrayBuffer> } | null;
  /// The run of the app that made it.
  run: string;
}

/// The home's side of remote wipe, as the worker reaches it. `open` throws
/// `RemoteWrong` for a wrong proof and `LockGone` once the share is gone.
export interface Remote {
  open(id: string, auth: Uint8Array<ArrayBuffer>): Promise<{ share: Uint8Array<ArrayBuffer>; failures: number }>;
  put(id: string, share: Uint8Array<ArrayBuffer>, auths: Uint8Array<ArrayBuffer>[], keep: string | null): Promise<void>;
  remove(id: string): Promise<void>;
}

/// The home counted a wrong proof: `triesLeft` remain.
export class RemoteWrong extends Error {
  /// `triesLeft` is the home's count, or null when its answer gave none.
  constructor(public triesLeft: number | null) {
    super("That isn't right.");
  }
}

/// The home holds no share for this device any more: it was removed from
/// the account, too many wrong proofs were tried, or the home was put back to
/// before this lock was set.
export class LockGone extends Error {
  constructor() {
    super("This device's data can't be opened. It was removed from your account, too many wrong PINs were tried, or your server was put back to an older backup.");
  }
}

/// A change with remote wipe on needs the proof of a way this device
/// hasn't been unlocked with since the lock was set.
export class AuthMissing extends Error {}

/// The lock record, kept in the clear: what unlocking needs.
interface Lock {
  v: 1;
  /// Changes only when the storage key does (at the first lock), so a tab
  /// opened before then writes nothing the new key can't open.
  generation: string;
  ways: Way[];
  /// Minutes without input after which the app locks again; null: only
  /// when it closes. Absent: `IDLE_MINUTES`.
  idle?: number | null;
  /// The old storage key while the data is sealed again under the new
  /// one, which reads try first.
  rekeying?: CryptoKey;
  /// The same while a device whose data was already under the second names
  /// gets a new storage key (`renewWith`). A field of its own: under
  /// `rekeying`, an app that doesn't know it would look at the first names,
  /// find nothing there and drop the old key.
  renewing?: CryptoKey;
  /// With remote wipe on: the share's id at this site's home.
  server?: { id: string };
  /// Shares the home may still hold that this lock no longer uses, to be
  /// deleted there.
  stale?: string[];
  /// The secret `system` and `system-pin` need. Kept without either too, as
  /// it is known to open: it opens nothing by itself then.
  system?: SystemSeal;
  /// The bytes the databases took as `rekeying` or `renewing` began, where
  /// they were known: what is left to write follows from what they take now.
  took?: number;
}

/// What the unlock screen needs to know.
export interface LockInfo {
  remote?: boolean;
  pin?: { digits: boolean };
  passkey?: { credentialId: string; salt: Uint8Array<ArrayBuffer> };
  /// The phone's fingerprint or face, by what it sealed.
  finger?: { sealed: Uint8Array<ArrayBuffer> };
  /// The system's key store opens it with nothing asked.
  system?: boolean;
  /// The account can.
  account?: boolean;
  /// The lock was made with the system's key store.
  kept?: boolean;
}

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
class StorageStuck extends StorageClosed {
  constructor(message = "This device's storage doesn't open. Close the app everywhere on this device, or restart the device, then open the app again. Nothing stored here was deleted.") {
    super();
    this.message = message;
  }
}

/// What browsers say where their databases fail, by the disk, the quota or
/// a connection they closed, and not what was asked of them.
const STORAGE_FAILS = ["QuotaExceededError", "UnknownError", "NotReadableError", "InvalidStateError", "TransactionInactiveError"];
export const storageFailed = (error: unknown) =>
  error instanceof StorageClosed || (error instanceof DOMException && STORAGE_FAILS.includes(error.name));
/// What they say where what a database holds is damaged. Some say the same
/// of a full disk or a wrong question, so it is looked into (`damageIn`).
const DAMAGE = ["UnknownError", "NotReadableError", "DataError", "EncodingError", "NotFoundError", "InvalidAccessError"];
const saysDamage = (error: unknown) => error instanceof DOMException && DAMAGE.includes(error.name);
/// What is wrong with the kept messages: their database doesn't open, or it
/// opens and some of it can't be read or written.
export type Damage = "shut" | "torn";
/// Whether a transaction was ended before it was done: as its connection
/// closed, which the next one finds, or by an error in what it ran.
export const wasAborted = (error: unknown) => error instanceof DOMException && error.name === "AbortError";

/// There isn't room to seal everything again.
export class NoRoom extends Error {}

/// The PIN or password doesn't open the lock.
export class WrongUnlock extends Error {}

/// How long a locked device stays open without input, unless changed.
export const IDLE_MINUTES = 60;

const KEK_INFO = new TextEncoder().encode("moose.v1 device-lock kek");
const AUTH_INFO = new TextEncoder().encode("moose.v1 device-lock auth");
const SHARE_PLACE = "moose.v1 device-lock share";
/// Each way's `auth`, sealed under the storage key, so a change made
/// after unlocking with one way can store them all with a new share.
const AUTHS = "lock-auths@2";
/// Each way's proof for the home, with the salt of the way it proves (a
/// proof kept for a way since replaced is never sent), and the wrong
/// tries the home had counted for its share when this device last opened.
type KeptAuth = { salt: number[]; auth: number[] };
type Auths = Partial<Record<Salted["kind"], KeptAuth>> & { seen?: { id: string; failures: number } };
/// The ways with a salt. The account's proof isn't kept beside theirs: its
/// secret is (`RECOVERY`).
type Salted = PinWay | PasskeyWay | SystemPinWay | FingerWay;
const SALTED = ["pin", "passkey", "system-pin", "finger"] as const;
type NewAuths = Partial<Record<Kind, Uint8Array<ArrayBuffer>>>;

/// Whether `kept` was noted for `way`, by its salt.
function keptFor(kept: KeptAuth | undefined, way: Salted): kept is KeptAuth {
  return !!kept && kept.salt.length === way.salt.length && kept.salt.every((b, i) => b === way.salt[i]);
}

/// This device's own copy of the secret its vault item holds, sealed under
/// the storage key: what the vault lost is put back from it.
const RECOVERY = "lock-recovery@2";
/// The copies of an unsaved recovery key (recoveryCopy.ts), as they are:
/// sealed under this device's own key, which lies behind the lock. Under
/// the storage key, a lock set by an app that doesn't know them would lose
/// them.
const RECOVERY_COPY = "recovery-copy";
export interface DeviceKey {
  item: string;
  secret: Uint8Array<ArrayBuffer>;
}
/// The `Trial`, in the clear: it holds no secret.
const TRIAL = "lock-try";
const WRAP_PLACE = "moose.v1 device-lock wrap";
/// Kept messages sealed again per transaction while re-keying.
const REKEY_BATCH = 500;

/// The key that wraps the storage key, from a way's 32-byte secret.
async function kekOf(secret: Uint8Array<ArrayBuffer>): Promise<CryptoKey> {
  const base = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveKey"]);
  return crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info: KEK_INFO },
    base,
    { name: "AES-GCM", length: 256 },
    false,
    ["wrapKey", "unwrapKey"],
  );
}

/// What the home stores (as SHA-256) to give the share for a way, from
/// its 32-byte secret.
async function authOf(secret: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>> {
  const base = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveBits"]);
  const bits = await crypto.subtle.deriveBits(
    { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info: AUTH_INFO },
    base,
    256,
  );
  return new Uint8Array(bits);
}

/// The secret of a `system-pin` way, from the PIN's (Argon2id) and the one
/// the system's key store seals.
export async function systemPinSecret(
  pin: Uint8Array<ArrayBuffer>,
  system: Uint8Array<ArrayBuffer>,
): Promise<Uint8Array<ArrayBuffer>> {
  return joined(pin, system, "moose.v1 device-lock system-pin");
}

/// The secret of a `finger` way, from the bytes the phone opened.
export const fingerSecret = (opened: Uint8Array<ArrayBuffer>, salt: Uint8Array<ArrayBuffer>) =>
  joined(opened, salt, "moose.v1 device-lock finger");

async function joined(one: Uint8Array<ArrayBuffer>, other: Uint8Array<ArrayBuffer>, what: string): Promise<Uint8Array<ArrayBuffer>> {
  const base = await crypto.subtle.importKey("raw", new Uint8Array([...one, ...other]), "HKDF", false, ["deriveBits"]);
  const info = new TextEncoder().encode(what);
  const bits = await crypto.subtle.deriveBits({ name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info }, base, 256);
  return new Uint8Array(bits);
}

export async function sha256(bytes: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>> {
  return new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
}

async function shareKey(share: Uint8Array<ArrayBuffer>): Promise<CryptoKey> {
  return crypto.subtle.importKey("raw", share, "AES-GCM", false, ["encrypt", "decrypt"]);
}

/// `way` with its wrap sealed again under `share` (null: as it is).
async function shareWay(way: Way, share: Uint8Array<ArrayBuffer> | null): Promise<Way> {
  if (!share || way.kind === "device" || way.kind === "system") return way;
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv, ...bound(SHARE_PLACE) }, await shareKey(share), way.wrap.data);
  return { ...way, wrap: { iv: way.wrap.iv, data }, shared: iv };
}

/// `way` with its wrap as only its own key seals it, opening the home's
/// layer with `share`.
async function unshareWay(way: Way, share: Uint8Array<ArrayBuffer> | null): Promise<Way> {
  if (way.kind === "device" || way.kind === "system" || !way.shared) return way;
  if (!share) throw new Error("The home's share is needed.");
  const data = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: way.shared, ...bound(SHARE_PLACE) },
    await shareKey(share),
    way.wrap.data,
  );
  const plain = { ...way, wrap: { iv: way.wrap.iv, data } };
  delete plain.shared;
  return plain;
}

async function wrapUnder(kek: CryptoKey, key: CryptoKey): Promise<Sealed> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const data = await crypto.subtle.wrapKey("raw", key, kek, { name: "AES-GCM", iv, ...bound(WRAP_PLACE) });
  return { iv, data };
}

async function unwrapUnder(kek: CryptoKey, wrap: Sealed, extractable = false): Promise<CryptoKey> {
  return crypto.subtle.unwrapKey(
    "raw",
    wrap.data,
    kek,
    { name: "AES-GCM", iv: wrap.iv as BufferSource, ...bound(WRAP_PLACE) },
    { name: "AES-GCM", length: 256 },
    extractable,
    ["encrypt", "decrypt"],
  );
}

/// Each new way's `auth`, by kind.
async function authsOf(news: NewWay[]): Promise<NewAuths> {
  const auths: NewAuths = {};
  for (const { secret, way } of news) auths[way.kind] = await authOf(secret);
  return auths;
}

/// Each way of `news` with `key` wrapped under its secret, passkey first.
async function wrapEach(news: NewWay[], key: CryptoKey): Promise<Way[]> {
  const ways: Way[] = [];
  for (const { secret, way } of news) {
    ways.push({ ...way, wrap: await wrapUnder(await kekOf(secret), key) } as Way);
  }
  return ways.sort((a, b) => (a.kind === "passkey" ? -1 : 0) - (b.kind === "passkey" ? -1 : 0));
}

/// Whether two lists of ways are the same ways, by their wraps.
function sameWays(a: Way[], b: Way[]): boolean {
  return a.length === b.length && a.every((w, i) => sameBytes(w.wrap.iv, b[i].wrap.iv));
}

function randomId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/// How long a database that was closed may take to open again before what
/// asked for it fails; it may still open then, for what asks next.
const OPEN_AGAIN_MS = 5_000;
/// How long a database may take to open at first, and to be deleted: a
/// browser whose storage hangs never says so, and one that another tab holds
/// open waits for that one, which may sleep.
const OPEN_MS = 20_000;
const DELETE_MS = 10_000;
/// How long after one was closed it is opened again by itself, to learn
/// whether it was deleted.
const CLOSED_WAIT_MS = 500;

/// A connection to a database, made again where the browser closed it (its
/// disk was full, say). Not where another tab erases the database, nor once
/// the app is done with it.
class Connection {
  private over = false;
  private opening: Promise<IDBDatabase> | null = null;

  private constructor(
    private readonly name: string,
    private now: IDBDatabase | null,
  ) {
    this.hold(now!);
  }

  /// Opens database `name` at version 1, making its stores with `make` when
  /// new.
  static open(name: string, make: (db: IDBDatabase) => void): Promise<Connection> {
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
        reject(opening.error);
      };
    });
  }

  /// Runs `run` with a transaction over `stores`, or all there are. A
  /// connection found closed as it begins is made again first.
  async begin<T>(stores: string | null, mode: IDBTransactionMode, run: (tx: IDBTransaction) => Promise<T>, durability?: "strict"): Promise<T> {
    return run(this.started(this.now, stores, mode, durability) ?? this.started(await this.again(), stores, mode, durability, true)!);
  }

  close() {
    this.over = true;
    this.now?.close();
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
      if (last) throw new StorageClosed();
      return null;
    }
  }

  private hold(db: IDBDatabase) {
    this.now = db;
    db.onversionchange = () => this.close();
    db.onclose = () => {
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
    this.opening ??= new Promise<IDBDatabase>((resolve, reject) => {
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
        reject(isFull(opening.error) ? opening.error : new StorageClosed(gone));
      };
    }).finally(() => {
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
}

/// Deletes the database `name`. Where another tab holds it, that is said
/// after a while; it is still deleted once that one lets go.
function dropDatabase(name: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const deleting = indexedDB.deleteDatabase(name);
    const late = setTimeout(
      () => reject(new StorageStuck("What is stored on this device isn't deleted yet, as the app is open elsewhere. Close the app everywhere else on this device, then try again.")),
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
async function everyOne(jobs: Promise<void>[]): Promise<void> {
  const failed = (await Promise.allSettled(jobs)).find((job) => job.status === "rejected");
  if (failed) throw failed.reason;
}

function call<T>(db: Connection, mode: IDBTransactionMode, run: (s: IDBObjectStore) => IDBRequest): Promise<T> {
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

/// The account's records: under `account` and `signing-in` while sealed
/// under the browser-made key, and `account@2` and `signing-in@2` once a
/// lock was first set, so a tab of an older release, which knows only the
/// first names, can't overwrite what the new key seals.
const ACCOUNT = ["account", "account@2"] as const;
/// Beside each, the texts queued since it was written (`Beside`).
const QUEUED = { account: "account-queued", "account@2": "account@2-queued" } as const;
const SIGNING_IN = ["signing-in", "signing-in@2"] as const;
const DESK = ["desk", "desk@2"] as const;
/// What this device asked an account's friends for (helpers.ts).
const ASKING = ["asking", "asking@2"] as const;
/// What is written and not sent, under names of its own: an app from before
/// drafts were kept neither reads nor writes them.
const DRAFTS = ["drafts", "drafts@2"] as const;
/// The messages received, and those deleted, that were not in the kept
/// history yet when the account was saved, sealed as the account is, with
/// the mark of the account they go with: beside another (one an app saved
/// that doesn't know them) they are out of date and are dropped.
const UNKEPT = ["unkept", "unkept@2"] as const;
/// What the history was handed since, each part written at once beside the
/// account under its name and this: `unkept+{n}`, numbered in the order
/// the writes are made, from any tab.
const SINCE = "+";
const since = (name: string) => IDBKeyRange.bound(`${name}${SINCE}`, `${name}${SINCE}\uffff`);
/// What the parts hold, to be handed over again: the messages first, then
/// the deletions, so that no deletion comes before the message it takes,
/// whatever order the parts were written in.
const handedAgain = (parts: { value: Unwritten[] }[]): Unwritten[] => {
  const all = parts.flatMap((part) => part.value);
  return [...all.filter((each) => "keep" in each), ...all.filter((each) => !("keep" in each))];
};
/// Before the name a record had, and its mark: one that didn't open, kept as
/// it was. Nothing takes its place, and only forgetting the account or
/// erasing the device deletes it.
const ASIDE = "unopened";
/// Beside those, the ones the person was told of.
const ASIDE_TOLD = `${ASIDE}/told`;
/// Anew, at random, each time the account's keys change here: a tab that
/// opened before then writes and deletes nothing more.
const EPOCH = "epoch";
/// The sign-in whose data this is, at random: made as an account comes to
/// this device, and anew as it goes. None where there never was one. A
/// change of the account's keys keeps it. In the messages' database too
/// (`META`). A tab writes and deletes only under the one it opened with.
const SIGN_IN = "signIn";
/// The devices signed out here lately, as `deviceMark` names them: a device
/// that signed out never comes back, as each sign-in makes a new one.
const SIGNED_OUT = "signedOut";
const SIGNED_OUT_KEPT = 16;
/// How many times the files are still to be rid of a key that opened what is
/// kept here before a lock (`wipeTraces`), and what is written for that. With
/// the lock's generation: a version before this one leaves the number as it is
/// when it sets a lock of its own.
const TRACES = "traces";
interface Traces {
  left: number;
  generation: string;
}
/// Once at a start, and once more at the next: not all goes at once.
const TRACES_WIPED = 2;
const FILLER = "traces/filler";
const FILLER_OWN = IDBKeyRange.bound(`${FILLER}/`, `${FILLER}/\uffff`);
/// 100 MB at a time, in records the browser keeps in the database itself
/// (larger ones get files of their own).
const FILLER_ROUNDS = 20;
const FILLER_RECORDS = 84;
const FILLER_BYTES = 60_000;

/// Names the device of `account` by a hash of its secret seed, which goes with
/// the account: nothing a server or anyone else has of the device or the
/// account gives the same, and it leads back to neither.
async function deviceMark(account: { identity?: unknown } | null): Promise<string | null> {
  if (typeof account?.identity !== "string") return null;
  try {
    const { deviceSeed } = JSON.parse(account.identity) as { deviceSeed?: string };
    if (!deviceSeed) return null;
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`moose signed out ${deviceSeed}`)));
    return Array.from(digest.subarray(0, 16), (b) => b.toString(16).padStart(2, "0")).join("");
  } catch {
    return null;
  }
}
/// Set until the messages of an account no longer here are deleted, which
/// the next start does if this one can't.
const FORGETTING = "forgetting";
const FORGETTING_LOCK = "moose-forgetting";
/// How long deleting them may take before the app goes on without kept
/// messages: another tab may never let go of them.
const FORGET_WAIT_MS = 5000;
/// While the kept messages are repaired: how far that is (`Rescue`), and
/// beside it, numbered, what could be read of them (`Rescued`), until it is
/// in the new database. An app that doesn't know them leaves them alone.
const RESCUE = "rescue";
const RESCUED = "rescued/";
const RESCUED_ALL = IDBKeyRange.bound(RESCUED, `${RESCUED}\uffff`);
interface Rescue {
  /// "reading": nothing is deleted yet, and it starts over. "read": all is
  /// in the parts, and the damaged one may be there still. "deleted": the
  /// parts go into the new one. "back": all are in it.
  step: "reading" | "read" | "deleted" | "back";
  /// It was cut short, and an older version may have run since: what that
  /// heard deleted wasn't there to go (`Store.unlooked`).
  cut?: true;
  /// The sign-in whose messages they are (`SIGN_IN`).
  signIn: string | undefined;
  /// How many messages that open are among them.
  saved: number;
}
/// As they lie in the messages' database: sealed, under the same names.
type Rescued = { rows: Row[] } | { files: { key: Key; index: number; of: KeptFile; sealed: Uint8Array }[] };
/// Held while they are repaired, and shared by each tab that opens them.
const REPAIR_LOCK = "moose-history-repair";
/// How long opening them waits for another tab's repair.
const REPAIR_WAIT_MS = 5_000;
/// How long one reading may take before nothing more is asked of a damaged
/// database: nothing of it is deleted then.
const RESCUE_READ_MS = 20_000;
/// A database that doesn't open is tried once more after this long.
const SHUT_AGAIN_MS = 1_000;
/// What must fit beside the account for a failure not to be the full disk's.
const ROOM_TRIED = 1_000_000;
const OPEN_ELSEWHERE = "Moose is open elsewhere on this device. Close it there, then try again. Nothing was deleted.";
const NO_ROOM_TO_SAVE =
  "There isn't enough free space on this device to save what can still be read. Free some space, then try again. Nothing was deleted.";
/// One tab at a time changes the drafts, each only its own.
const DRAFTS_LOCK = "moose-drafts";

/// A message on its way (`pending.failed` false) or not sent, kept until it
/// arrives or is removed: the account has the first as well, but each tab
/// saves its own account over the others'. Its files are not kept: they are
/// the person's own, and were never copied here.
export interface KeptUnsent {
  /// The community or conversation it was for, as the app shows it.
  where: string;
  pending: PendingMessage;
  request: Extract<Request, { op: "send" }>;
  /// The tab sending it, where one is.
  tab?: string;
}

/// What was written here and has gone nowhere else.
export interface Written {
  drafts: Record<string, Draft>;
  /// By `PendingMessage.key`.
  unsent: Record<string, KeptUnsent>;
  /// What became of a message, by its send id. Another tab's account, or
  /// the texts beside it, may still hold it to be sent: it isn't, whatever
  /// they say. That it has no entry in `unsent` would prove nothing: a
  /// reaction, an edit or a command never has one.
  gone: Record<string, Gone>;
  /// What each tab's engines still have to send, by its send id: a tab that
  /// stays sends it once that one ends.
  waits: Record<string, Waits>;
}

/// A text of an engine that waits to be sent, as the engine gave it: a
/// message, an edit, a reaction or a deletion.
export interface Waits {
  /// The community or conversation whose engine has it.
  place: string;
  tab: string;
  text: string;
  /// The message (`Written.unsent`) or edit (`Written.drafts`) it is.
  message?: string;
  edit?: string;
}

export type Gone = "arrived" | "removed";

/// What to keep in place of what was kept under each key; null erases it.
export interface WrittenChanges {
  drafts?: Record<string, Draft | null>;
  unsent?: Record<string, KeptUnsent | null>;
  gone?: Record<string, Gone | null>;
  waits?: Record<string, Waits | null>;
}

/// What the identity `of` wrote, changed in the same write as the account
/// or the texts beside it, so that whenever the app ends, they agree.
export interface WrittenBy {
  of: string;
  changes: WrittenChanges;
}

interface KeptDrafts extends Partial<Written> {
  /// The identity that wrote them: another account's are not shown.
  of: string;
}

export class Store {
  /// Writes and the switch to a new storage key run one at a time, so no
  /// write seals under the old key after the switch.
  private turn: Promise<unknown> = Promise.resolve();
  /// The account's mark as this tab saved it last; null before that.
  private saved: string | null = null;

  private constructor(
    private db: Connection,
    /// The storage key; null while locked.
    private key: CryptoKey | null,
    /// The lock record as last read or written; null before any lock.
    private lock: Lock | null,
    /// `EPOCH` as this tab opened or wrote it.
    private epoch: string | undefined,
    /// `SIGN_IN` as this tab opened or wrote it.
    private signIn: string | undefined,
  ) {}

  /// The kept history opened with this store.
  private history: History | null = null;
  /// What waits for a history while none opens.
  private held: Held | null = null;
  /// Handed to the history and not written beside the account yet.
  private handed: Unwritten[] = [];
  private writingHanded: Promise<void> | null = null;
  /// The last write of what was handed while it goes on; see `onDisk`.
  private handing: Promise<void> | null = null;
  /// The parts written beside the account since it was last saved, oldest
  /// first, by name and weight, and the weight of what went with it then:
  /// together at most `UNWRITTEN_MAX`.
  private parts: { name: string; weight: number }[] = [];
  private besideWeight = 0;
  private partsOverflowed = false;
  /// The mark of the account saved last while `UNKEPT` with messages goes
  /// with it.
  private carrying: string | null = null;
  /// Throws where the disk has no room to seal everything here again beside
  /// what is there (`NoRoom` with `took`), with nothing changed yet;
  /// answers the bytes the databases take now, null where the app can't
  /// tell. `took`: to go on with what began as they took that many.
  room: (took?: number) => Promise<number | null> = () => Promise.resolve(null);
  /// Hears that something that didn't open was set aside.
  onAside: () => void = () => {};
  /// Hears how far a repair is with putting the messages back, 0 to 1.
  onPuttingBack: (part: number) => void = () => {};
  /// The device of the account here, as `deviceMark` names it.
  private device: string | null = null;

  /// Opens this browser's store, locked when a lock was set.
  static async open(): Promise<Store> {
    const db = await Connection.open(DB, (db) => db.createObjectStore(STORE));
    const store = await Store.openedIn(db);
    db.onClosed = (error) => store.onClosed(error);
    return store;
  }

  private static async openedIn(db: Connection): Promise<Store> {
    // What is there, made where it isn't in the same transaction, so that two
    // tabs opening at once have the same.
    const fresh = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
    const read = async (s: IDBObjectStore, make: boolean) => {
      const [epoch, signIn, lock, key, accounts] = await Promise.all([
        request<string | undefined>(s.get(EPOCH)),
        request<string | undefined>(s.get(SIGN_IN)),
        request<Lock | undefined>(s.get("lock")),
        request<CryptoKey | undefined>(s.get("key")),
        request<number>(s.count(IDBKeyRange.bound(...ACCOUNT))),
      ]);
      // An account from before sign-ins had one.
      const made = make && signIn === undefined && accounts > 0 ? randomId() : undefined;
      if (made) s.put(made, SIGN_IN);
      if (make && !lock && !key) s.put(fresh, "key");
      return { epoch, signIn: signIn ?? made, lock: lock ?? null, key: key ?? (make ? fresh : undefined) };
    };
    const { epoch, signIn, lock, key } = await inKv(db, (s) => read(s, true)).catch(async (error: unknown) => {
      // No room for a mark: what is kept opens as before, without one.
      const kept = await transaction(db, "readonly", (tx) => read(tx.objectStore(STORE), false));
      if (!kept.lock && !kept.key) throw error;
      return kept;
    });
    if (lock) {
      const device = lock.ways.find((w): w is DeviceWay => w.kind === "device");
      // A lock turned off opens as a device with none.
      return new Store(db, device ? await unwrapUnder(device.key, device.wrap) : null, lock, epoch, signIn);
    }
    return new Store(db, key!, null, epoch, signIn);
  }

  /// Deletes everything this browser keeps for Moose, whether or not it
  /// can be opened: the person lost their way to unlock it. Throws
  /// `StaleKey`, deleting nothing, where another tab signed out or in since.
  async erase(): Promise<void> {
    await inKv(this.db, async (s) => {
      await this.checkOwn(s);
      s.clear();
    });
    await Store.erase();
  }

  /// The same where nothing opened. All of it is asked for at once, so that
  /// what another tab holds keeps nothing else here.
  static async erase(): Promise<void> {
    await everyOne([History.erase(), dropDatabase(DB), forgetPushNames()]);
  }

  /// Hears that the browser closed what this has open, and that it doesn't
  /// open again (`error`).
  onClosed: (error: unknown) => void = () => {};

  /// Whether no account was ever here since the browser made this storage.
  neverHeld(): boolean {
    return this.signIn === undefined;
  }

  /// Whether this browser is seen to keep an account and messages, though
  /// something failed. Changes nothing.
  static async holds(): Promise<boolean> {
    const count = (name: string, store: string, key?: IDBKeyRange) =>
      new Promise<number>((resolve, reject) => {
        const opening = indexedDB.open(name);
        // Not there: it isn't made by looking.
        opening.onupgradeneeded = () => opening.transaction!.abort();
        opening.onerror = () => reject(opening.error);
        opening.onsuccess = () => {
          const db = opening.result;
          const counting = db.transaction(store).objectStore(store).count(key);
          counting.onsuccess = () => resolve(counting.result);
          counting.onerror = () => reject(counting.error);
          db.close();
        };
      });
    const all = Promise.all([count(DB, STORE, IDBKeyRange.bound("account", "account@2")), count(HISTORY_DB, MESSAGES)]);
    const late = new Promise<number[]>((resolve) => setTimeout(resolve, FORGET_WAIT_MS, [0]));
    return (await Promise.race([all, late]).catch(() => [0])).every((n) => n > 0);
  }

  /// How this device unlocks, while it is locked; null once open.
  locked(): LockInfo | null {
    if (this.key || !this.lock) return null;
    const info: LockInfo = this.lock.server ? { remote: true } : {};
    if (this.lock.system) info.kept = true;
    for (const way of this.lock.ways) {
      if (way.kind === "pin") info.pin = { digits: way.digits };
      if (way.kind === "passkey") info.passkey = { credentialId: way.credentialId, salt: way.salt };
      if (way.kind === "system-pin") info.pin = { digits: true };
      if (way.kind === "finger") info.finger = { sealed: way.sealed };
      if (way.kind === "system") info.system = true;
      if (way.kind === "account") info.account = true;
    }
    return info;
  }

  /// Whether a lock record exists (set now, or set once and turned off).
  isLockSet(): boolean {
    return this.lock !== null;
  }

  /// Whether a PIN or password is one of the ways (open or not).
  hasPin(): boolean {
    return this.typedWay() !== null;
  }

  /// Minutes without input after which the app locks again (null: only
  /// when it closes).
  idle(): number | null {
    return this.lock?.idle === undefined ? IDLE_MINUTES : this.lock.idle;
  }

  async setIdle(minutes: number | null): Promise<void> {
    const lock = this.lock;
    if (!lock) return;
    this.lock = await this.changeLock(lock, (stored) => ({ ...stored, idle: minutes }));
  }

  /// The way of `kind`, or null.
  way<K extends Kind>(kind: K): Extract<Way, { kind: K }> | null {
    return this.lock?.ways.find((w): w is Extract<Way, { kind: K }> => w.kind === kind) ?? null;
  }

  /// The way that opens with what the person types, with the salt and cost
  /// its secret is made with.
  typedWay(): PinWay | SystemPinWay | null {
    return this.way("pin") ?? this.way("system-pin");
  }

  /// The passkey way's credential and salt, for its PRF output.
  passkeyWay(): PasskeyWay | null {
    return this.way("passkey");
  }

  /// What the system's key store sealed for this lock.
  system(): SystemSeal | null {
    return this.lock?.system ?? null;
  }

  /// Whether this lock was made with the system's key store.
  isKept(): boolean {
    return !!this.lock?.system;
  }

  /// Opens the store with a way's 32-byte secret, finishing any re-keying
  /// a closed tab left. Answers whether it re-keyed, and the wrong proofs
  /// the home counted since this device last opened (0 without remote
  /// wipe).
  /// Throws `WrongUnlock` when it doesn't open, `LockGone` when the home's
  /// share is gone.
  async unlock(
    proof: Proof,
    history: boolean,
    remote: Remote | null,
  ): Promise<{ rekeyed: boolean; failures: number; total: number }> {
    if (!this.lock) throw new Error("This device has no lock to open.");
    const opened = await this.openWith(proof, false, remote);
    if (!opened) throw new Error("This device has no such way to open.");
    const unfinished = this.isUnfinished();
    // Open only once re-keying is done, or waits for room, so a failure
    // there can be tried again with the PIN or passkey.
    await this.finish(opened.key, history, true);
    const rekeyed = unfinished && !this.isUnfinished();
    this.key = opened.key;
    const id = this.lock.server?.id;
    // A record that doesn't open only loses the count told before: the
    // device still opens.
    const seen = id
      ? ((
          await this.read<Auths>([AUTHS]).catch((error: unknown) => {
            console.error("moose: the lock's kept proofs didn't open; wrong tries told again:", error);
            return null;
          })
        )?.seen ?? null)
      : null;
    const before = seen && seen.id === id ? seen.failures : 0;
    await this.noteAuths(
      { [proof.kind]: await authOf(proof.secret) },
      id ? { id, failures: opened.failures } : undefined,
    ).catch((error: unknown) => console.error("moose: couldn't note the lock's proof; kept as it was:", error));
    return { rekeyed, failures: Math.max(0, opened.failures - before), total: opened.failures };
  }

  /// The storage key `proof` unwraps (extractable when asked), with the
  /// home's share and failure count under remote wipe; null when no way
  /// is of its kind. Throws `WrongUnlock` when it doesn't open.
  private async openWith(
    proof: Proof,
    extractable: boolean,
    remote: Remote | null,
  ): Promise<{ key: CryptoKey; share: Uint8Array<ArrayBuffer> | null; failures: number } | null> {
    const way = this.way(proof.kind);
    if (!way) return null;
    const wrong =
      way.kind === "passkey"
        ? "That passkey doesn't open this device's lock."
        : way.kind === "account"
          ? "That account doesn't open this device."
          : way.kind === "system"
            ? "The system's key store doesn't open this device."
            : way.kind === "finger"
              ? "Your finger or face doesn't open this device."
              : way.kind === "system-pin" || way.digits
                ? "That PIN isn't right."
                : "That password isn't right.";
    let share: Uint8Array<ArrayBuffer> | null = null;
    let failures = 0;
    if (this.lock?.server && way.kind !== "system" && way.shared) {
      if (!remote) throw new Error("This lock needs its home server.");
      try {
        ({ share, failures } = await remote.open(this.lock.server.id, await authOf(proof.secret)));
      } catch (error) {
        if (!(error instanceof RemoteWrong)) throw error;
        const left = error.triesLeft;
        // The last wrong try: the home has deleted its share.
        if (left === 0) throw new LockGone();
        throw new WrongUnlock(left !== null && left <= 5 ? `${wrong} ${left} ${left === 1 ? "try" : "tries"} left.` : wrong);
      }
    }
    try {
      const plain = await unshareWay(way, share);
      return { key: await unwrapUnder(await kekOf(proof.secret), plain.wrap, extractable), share, failures };
    } catch {
      throw new WrongUnlock(wrong);
    }
  }

  /// Adds `auths` to those kept under the storage key, each for this
  /// lock's way of its kind, with the home's count of wrong tries when
  /// given.
  private async noteAuths(
    auths: NewAuths,
    seen?: { id: string; failures: number },
  ): Promise<void> {
    const kept = (await this.read<Auths>([AUTHS])) ?? {};
    const next: Auths = { ...kept, ...(seen ? { seen } : {}) };
    for (const kind of SALTED) {
      const auth = auths[kind];
      const way = this.way(kind);
      if (auth && way) next[kind] = { salt: Array.from(way.salt), auth: Array.from(auth) };
    }
    if (JSON.stringify(next) !== JSON.stringify(kept)) await this.write(() => AUTHS, next);
  }

  /// Locks this device with one or more ways: the data is sealed again
  /// under a new storage key kept only wrapped under each, and under a new
  /// share at the home when `remote` is given. `system` is what the system's
  /// key store sealed, where that is one of them.
  /// Only for a device with no lock set yet.
  private async lockWith(
    news: NewWay[],
    history: History | boolean,
    remote: Remote | null,
    system?: SystemSeal,
  ): Promise<void> {
    if (this.lock || !this.key) throw new Error("This device is already locked.");
    const took = await this.room();
    const fresh = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt", "decrypt"]);
    const auths = await authsOf(news);
    let ways = await wrapEach(news, fresh);
    const lock: Lock = { v: 1, generation: randomId(), ways, rekeying: this.key, ...(system ? { system } : {}), ...(took === null ? {} : { took }) };
    if (remote) {
      // Stored at the home before the lock names it: a lock written first
      // would open nowhere if the home refused.
      const share = crypto.getRandomValues(new Uint8Array(32));
      const id = randomId();
      await remote.put(id, share, Object.values(auths), null);
      ways = await Promise.all(ways.map((w) => shareWay(w, share)));
      lock.ways = ways;
      lock.server = { id };
    }
    const key = await crypto.subtle.importKey("raw", await crypto.subtle.exportKey("raw", fresh), "AES-GCM", false, [
      "encrypt",
      "decrypt",
    ]);
    await this.exclusive(async () => {
      // Only if no other tab set a lock meanwhile.
      await this.guarded(null, (s) => {
        // Proofs of a lock forgotten since, sealed under its key.
        s.delete(AUTHS);
        s.delete(RECOVERY);
        if (system) s.delete(TRIAL);
        return s.put(lock, "lock");
      }, "strict");
      this.lock = lock;
      this.key = key;
    });
    // Before the long part, which may fail: what is kept of the ways then
    // doesn't wait for it.
    await this.noteAuths(auths);
    await this.keepKeys(news);
    await this.rekey(key, history);
  }

  /// Keeps this device's copy of the secret of an account's way in `news`.
  private async keepKeys(news: NewWay[]): Promise<void> {
    for (const { secret, way } of news) if (way.kind === "account") await this.keepDeviceKey({ item: way.item, secret });
  }

  /// Has the system's key store open this device: `news` are the ways it
  /// then has, `system` what the store sealed. The storage key is new either
  /// way, so nothing kept of the old one opens what is written from here on.
  /// `current` proves a way set now, where one is asked for, and `home`
  /// reaches the home for that and to delete the old share.
  async startKeeping(
    news: NewWay[],
    system: SystemSeal,
    history: History | boolean,
    remote: Remote | null,
    current: Proof | null = null,
    home: Remote | null = null,
  ): Promise<void> {
    if (this.lock) await this.renewWith(news, system, history, remote, current, home);
    else await this.lockWith(news, history, remote, system);
  }

  /// `lockWith` for a device that has a lock record, set or turned off: its
  /// records keep their names, and each is sealed again where it is. Until
  /// that is done the lock keeps both keys, and reads try the new one first.
  private async renewWith(
    news: NewWay[],
    system: SystemSeal,
    history: History | boolean,
    remote: Remote | null,
    current: Proof | null,
    home: Remote | null,
  ): Promise<void> {
    if (!this.key) throw new Error("This device is locked.");
    await this.finish(this.key, history);
    const lock = this.lock!;
    if (!lock.ways.some((w) => w.kind === "device")) {
      if (!current) throw new WrongUnlock("Enter your current PIN or use your passkey.");
      await this.check(current, home);
    }
    const took = await this.room();
    const fresh = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt", "decrypt"]);
    const key = await crypto.subtle.importKey("raw", await crypto.subtle.exportKey("raw", fresh), "AES-GCM", false, [
      "encrypt",
      "decrypt",
    ]);
    const auths = await authsOf(news);
    let ways = await wrapEach(news, fresh);
    let server: { id: string } | undefined;
    if (remote) {
      // As in `relock`: the home keeps the current share beside the new one
      // until the lock below names the new one.
      const share = crypto.getRandomValues(new Uint8Array(32));
      server = { id: randomId() };
      await remote.put(server.id, share, Object.values(auths), lock.server?.id ?? null);
      ways = await Promise.all(ways.map((w) => shareWay(w, share)));
    }
    await this.exclusive(async () => {
      this.lock = await this.replaceLock(lock, (stored, s) => {
        const next: Lock = { ...stored, generation: randomId(), ways, system, renewing: this.key! };
        if (server) next.server = server;
        else delete next.server;
        if (took === null) delete next.took;
        else next.took = took;
        if (stored.server) next.stale = [...(stored.stale ?? []), stored.server.id];
        // Sealed under the old key, and about the old lock.
        for (const name of [AUTHS, RECOVERY, TRIAL]) s.delete(name);
        return next;
      });
      this.key = key;
    });
    await this.noteAuths(auths);
    await this.keepKeys(news);
    await this.renew(key, history);
    if (home) await this.dropStale(home);
  }

  /// This device's copy of the secret in its vault item, or null.
  async deviceKey(): Promise<DeviceKey | null> {
    const kept = await this.read<{ item: string; secret: number[] }>([RECOVERY]);
    return kept && { item: kept.item, secret: new Uint8Array(kept.secret) };
  }

  async keepDeviceKey(key: DeviceKey): Promise<void> {
    await this.write(() => RECOVERY, { item: key.item, secret: Array.from(key.secret) });
  }

  async recoveryCopies(): Promise<KeptCopies | null> {
    return (await call<KeptCopies | undefined>(this.db, "readonly", (s) => s.get(RECOVERY_COPY))) ?? null;
  }

  async keepRecoveryCopies(copies: KeptCopies | null): Promise<void> {
    await this.exclusive(() =>
      this.guarded(this.lock?.generation ?? null, (s) => (copies ? s.put(copies, RECOVERY_COPY) : s.delete(RECOVERY_COPY))),
    );
  }

  async trial(): Promise<Trial | null> {
    return (await call<Trial | undefined>(this.db, "readonly", (s) => s.get(TRIAL))) ?? null;
  }

  async setTrial(trial: Trial | null): Promise<void> {
    await this.exclusive(() =>
      this.guarded(this.lock?.generation ?? null, (s) => (trial ? s.put(trial, TRIAL) : s.delete(TRIAL))),
    );
  }

  /// Keeps what the system's key store sealed as `change` makes it of what
  /// is kept now.
  async changeSystem(change: (system: SystemSeal) => SystemSeal): Promise<void> {
    if (!this.lock?.system) return;
    this.lock = await this.changeLock(this.lock, (stored) => (stored.system ? { ...stored, system: change(stored.system) } : stored));
  }

  /// Throws `WrongUnlock` unless `proof` opens this device's lock.
  async check(proof: Proof, remote: Remote | null): Promise<void> {
    if (!(await this.openWith(proof, false, remote))) throw new WrongUnlock("This device isn't locked that way.");
  }

  /// Whether a PIN, a password or a passkey is asked for at each opening,
  /// so a change needs a proof.
  asksProof(): boolean {
    return !this.way("system") && (this.typedWay() !== null || this.passkeyWay() !== null);
  }

  /// Every way as it is, for a change of one.
  asIs(): NextWays {
    const kinds = this.lock?.ways.flatMap((w) => (w.kind === "device" ? [] : [w.kind])) ?? [];
    return Object.fromEntries(kinds.map((kind) => [kind, "keep"])) as NextWays;
  }

  /// Whether remote wipe is on.
  isRemote(): boolean {
    return !!this.lock?.server;
  }

  /// Whether shares this lock no longer uses may still be at the home.
  hasStale(): boolean {
    return (this.lock?.stale?.length ?? 0) > 0;
  }

  /// Changes how this device unlocks, each way as `next` says; with none,
  /// the lock is off. With `remote` given (remote wipe on after the
  /// change), a new share is stored at the home, so wraps a copy holds
  /// under the old one stop opening and the home's count starts again.
  /// `current` proves a way set now (null when none is, or the lock is
  /// off); throws
  /// `WrongUnlock` when it doesn't open the lock, `AuthMissing` when a
  /// kept way's proof for the home isn't known here.
  async relock(
    current: Proof | null,
    next: NextWays,
    history: History | boolean,
    remote: Remote | null,
    /// Reaches the home for the change's proof, and to delete shares no
    /// longer used, whether or not remote wipe stays on.
    home: Remote | null,
    /// What the system's key store sealed in place of what it can't open
    /// any more; the ways set anew here go with it. Null: this lock goes on
    /// without it.
    system?: SystemSeal | null,
  ): Promise<void> {
    if (!this.lock) {
      const news = [next.passkey, next.pin].filter((n): n is NewWay => !!n && n !== "keep");
      if (news.length > 0) await this.lockWith(news, history, remote);
      return;
    }
    // A first lock cut short is finished first: the record written below
    // would otherwise keep the old key's data unread on a device that
    // opens with no prompt.
    await this.finish(this.key!, history);
    const lock = this.lock;
    // The storage key, this once in a form that can be wrapped again.
    let key: CryptoKey;
    let oldShare: Uint8Array<ArrayBuffer> | null = null;
    const device = lock.ways.find((w): w is DeviceWay => w.kind === "device");
    if (!device) {
      if (!current) throw new WrongUnlock("Enter your current PIN or use your passkey.");
      const opened = await this.openWith(current, true, home);
      if (!opened) throw new WrongUnlock("This device isn't locked that way.");
      key = opened.key;
      oldShare = opened.share;
    } else {
      key = await unwrapUnder(device.key, device.wrap, true);
    }
    const kept = await this.read<Auths>([AUTHS]);
    // A finger stays as long as a PIN or password is asked for beside it.
    const typed = !next.system && !!(next.pin || next["system-pin"]);
    const fingers = typed ? (next.finger === undefined && this.way("finger") ? "keep" : next.finger) : null;
    const changes: NextWays = { ...next, finger: fingers };
    const auths: NewAuths = {};
    if (current) auths[current.kind] = await authOf(current.secret);
    let ways: Way[] = [];
    for (const kind of ["passkey", "finger", "system", "system-pin", "pin", "account"] as const) {
      const set = changes[kind];
      if (set === "keep") {
        const way = this.way(kind);
        if (!way) throw new Error(`No ${kind} to keep.`);
        ways.push(await unshareWay(way, oldShare));
        if (auths[kind]) continue;
        if (way.kind === "account") {
          const own = await this.deviceKey();
          if (own?.item === way.item) auths.account = await authOf(own.secret);
        } else if (way.kind !== "system") {
          const known = kept?.[way.kind];
          if (keptFor(known, way)) auths[kind] = new Uint8Array(known.auth);
        }
      } else if (set) {
        ways.push(...(await wrapEach([set], key)));
        auths[kind] = await authOf(set.secret);
      }
    }
    let server: { id: string } | undefined;
    if (ways.length === 0) {
      const device = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["wrapKey", "unwrapKey"]);
      ways.push({ kind: "device", key: device, wrap: await wrapUnder(device, key) });
    } else if (remote) {
      const needed = ways.map((w) => w.kind as Kind);
      if (needed.some((kind) => !auths[kind])) {
        throw new AuthMissing("Unlock once in each of your ways, then try again.");
      }
      const share = crypto.getRandomValues(new Uint8Array(32));
      const id = randomId();
      // The home keeps the current share beside the new one until the
      // lock below names the new one.
      await remote.put(id, share, needed.map((kind) => auths[kind]!), lock.server?.id ?? null);
      ways = await Promise.all(ways.map((w) => shareWay(w, share)));
      server = { id };
    }
    const off = ways[0].kind === "device";
    this.lock = await this.changeLock(lock, (stored, s) => {
      const changed: Lock = { ...stored, ways };
      if (server) changed.server = server;
      else delete changed.server;
      if (stored.server) changed.stale = [...(stored.stale ?? []), stored.server.id];
      if (system) changed.system = system;
      if (off || system === null) delete changed.system;
      if (!ways.some((w) => w.kind === "account")) s.delete(RECOVERY);
      return changed;
    });
    await this.noteAuths(auths);
    await this.keepKeys(Object.values(next).filter((n): n is NewWay => !!n && n !== "keep"));
    if (home) await this.dropStale(home);
  }

  /// Deletes at the home the shares this lock no longer uses, keeping the
  /// ids of those it couldn't for a later try.
  async dropStale(home: Remote): Promise<void> {
    for (const id of this.lock?.stale ?? []) {
      try {
        await home.remove(id);
      } catch (error) {
        console.error("moose: couldn't delete an old device-lock share at the home; kept to try again:", error);
        continue;
      }
      const lock = this.lock!;
      this.lock = await this.changeLock(lock, (stored) => {
        const changed: Lock = { ...stored, stale: (stored.stale ?? []).filter((s) => s !== id) };
        if (changed.stale!.length === 0) delete changed.stale;
        return changed;
      });
    }
  }

  /// Writes `change` of the stored lock record, only while its ways are
  /// still those of `lock` (as this tab read them): another tab's change
  /// makes this one stale rather than undone.
  private changeLock(lock: Lock, change: (stored: Lock, s: IDBObjectStore) => Lock): Promise<Lock> {
    return this.exclusive(() => this.replaceLock(lock, change));
  }

  /// `changeLock` for a job that has its turn already.
  private async replaceLock(lock: Lock, change: (stored: Lock, s: IDBObjectStore) => Lock): Promise<Lock> {
    let changed: Lock | null = null;
    let moved = false;
    await this.guarded(lock.generation, (s) => {
      const read = s.get("lock");
      read.onsuccess = () => {
        const stored = read.result as Lock;
        if (!sameWays(stored.ways, lock.ways)) {
          moved = true;
          s.transaction.abort();
          return;
        }
        changed = change(stored, s);
        s.put(changed, "lock");
      };
      return read;
    }, "strict").catch((error: unknown) => {
      throw moved ? new StaleKey() : error;
    });
    return changed!;
  }

  /// Whether a closed tab left data under the old key.
  isUnfinished(): boolean {
    return !!(this.lock?.rekeying || this.lock?.renewing);
  }

  /// The bytes the databases took as that began, where they were known.
  took(): number | undefined {
    return this.lock?.took;
  }

  /// Goes on with that, where there is any, for the storage key `key`. With
  /// `opening`, the kept messages may wait, as for room: until a later start has
  /// them sealed again, both keys stay, and each message opens with the one that sealed it.
  private async finish(key: CryptoKey, history: History | boolean, opening = false): Promise<void> {
    if (this.lock?.rekeying) await this.rekey(key, history, opening);
    if (this.lock?.renewing) await this.renew(key, history, opening);
  }

  /// As `rekey`, for records that keep their names.
  private async renew(key: CryptoKey, history: History | boolean, opening = false): Promise<void> {
    const lock = this.lock!;
    const old = lock.renewing!;
    for (const [, name] of [ACCOUNT, SIGNING_IN, ASKING, DESK, DRAFTS]) await this.exclusive(() => this.sealAgain(name, key, old));
    if (!(await this.adopted(key, old, history, opening))) return;
    this.lock = await this.changeLock(lock, (stored, s) => {
      s.put({ left: TRACES_WIPED, generation: stored.generation } satisfies Traces, TRACES);
      const done: Lock = { ...stored };
      delete done.renewing;
      delete done.took;
      return done;
    });
  }

  /// Has the kept messages sealed again under `key` too. Answers whether
  /// they all are: with `opening`, they wait where that fails.
  private async adopted(key: CryptoKey, old: CryptoKey, history: History | boolean, opening: boolean): Promise<boolean> {
    const { generation, took } = this.lock!;
    try {
      if (took !== undefined) await this.room(took);
      // Where the room was seen to be there, none of them has to go for it.
      const drops = took === undefined;
      if (history instanceof History) await history.adopt(key, generation, old, drops);
      else if (history) {
        await this.finishRepair(key);
        await History.adoptAll(key, generation, this.signIn, old, drops);
      }
      return true;
    } catch (error) {
      // The account opens without them: they may be damaged for good.
      if (!opening || error instanceof StaleKey) throw error;
      console.warn("moose: kept messages wait to be sealed again:", error);
      return false;
    }
  }

  /// Seals the record `name` again under `key` where `old` sealed it, and
  /// what goes with it if it is the account. Only in this tab's order, so
  /// that nothing here writes in between.
  private async sealAgain(name: string, key: CryptoKey, old: CryptoKey): Promise<void> {
    const isAccount = name === ACCOUNT[1];
    const beside = QUEUED[ACCOUNT[1]];
    const [sealed, queued, unkept] = await this.peek([name, beside, UNKEPT[1]]);
    if (!sealed || (await unseal(key, sealed).then(() => true, () => false))) return;
    const value = await unseal<unknown>(old, sealed).catch((error: unknown) => {
      // It stays where it is: moved away, the next start would find none.
      if (isAccount) throw error;
      console.error(`moose: ${name} didn't open while re-keying; set aside:`, error);
      return undefined;
    });
    const again = value === undefined ? null : await seal(key, value);
    let texts: Sealed | null = null;
    let waiting: Unkept | null = null;
    const lost: [string, Sealed][] = [];
    let size = 0;
    if (isAccount && again) {
      // Either may be newer than the account, and under the new key then.
      const either = <T>(at: string, record: Sealed | undefined) =>
        record && openEither<T>(key, old, record).catch(() => void lost.push([at, record]));
      const kept = await either<Beside>(beside, queued);
      if (kept && kept.after === mark(sealed)) texts = await seal(key, { ...kept, after: mark(again) } satisfies Beside);
      const rest = await either<Unwritten[]>(UNKEPT[1], unkept);
      const parts = await this.handedParts(UNKEPT[1], key, old);
      const moving = [
        ...(rest && (unkept as Unkept).of === mark(sealed) ? rest : []),
        ...handedAgain(parts.filter((part) => part.of === mark(sealed))),
      ];
      if (moving.length > 0) waiting = { ...(await seal(key, moving)), of: mark(again) };
      size = moving.reduce((sum, each) => sum + weight(each), 0);
    }
    let done = false;
    await this.guarded(this.lock!.generation, (s) => {
      const now = s.get(name);
      now.onsuccess = () => {
        // Changed or deleted since it was read, by another tab.
        if (!now.result || mark(now.result as Sealed) !== mark(sealed)) return;
        done = true;
        if (again) s.put(again, name);
        else {
          s.put(sealed, aside(name, sealed));
          s.delete(name);
        }
        if (!isAccount) return;
        for (const [at, record] of lost) s.put(record, aside(at, record));
        if (texts) s.put(texts, beside);
        else s.delete(beside);
        if (waiting) s.put(waiting, UNKEPT[1]);
        else s.delete(UNKEPT[1]);
        s.delete(since(UNKEPT[1]));
      };
      return now;
    }, "strict");
    if (!done || !isAccount || !again) return;
    // The account this tab saved last is this one, under its new mark.
    if (this.saved === mark(sealed)) this.saved = mark(again);
    if (this.carrying === mark(sealed)) this.carrying = waiting && mark(again);
    this.parts = [];
    this.besideWeight = size;
  }

  /// Seals what the old key sealed again under the current one, then
  /// forgets the old key. Every step is safe to repeat.
  private async rekey(key: CryptoKey, history: History | boolean, opening = false): Promise<void> {
    const lock = this.lock!;
    const old = lock.rekeying!;
    const queued = await call<Sealed | undefined>(this.db, "readonly", (s) => s.get(QUEUED.account));
    const beside = queued && (await unseal<Beside>(old, queued).catch(() => null));
    const unkept = await call<Unkept | undefined>(this.db, "readonly", (s) => s.get(UNKEPT[0]));
    const rest = unkept && (await unseal<Unwritten[]>(old, unkept).catch(() => null));
    const parts = await this.handedParts(UNKEPT[0], old);
    for (const [before, after] of [ACCOUNT, SIGNING_IN, ASKING, DESK, DRAFTS]) {
      const sealed = await call<Sealed | undefined>(this.db, "readonly", (s) => s.get(before));
      if (sealed) {
        const value = await unseal<unknown>(old, sealed).catch(async (error: unknown) => {
          // Without one saved since, this is the account: it stays where it
          // is. Moved away, the next start would find none.
          const newer = await call<Sealed | undefined>(this.db, "readonly", (s) => s.get(after));
          if (before === "account" && !newer) throw error;
          console.error(`moose: ${before} didn't open while re-keying; set aside:`, error);
          return undefined;
        });
        const again = value === undefined ? null : await seal(key, value);
        // The texts beside the account move with it, and the messages the
        // history hasn't written: apart from it they are out of date.
        const texts =
          again && before === "account" && beside?.after === mark(sealed)
            ? await seal(key, { ...beside, after: mark(again) } satisfies Beside)
            : null;
        const moving = [
          ...(rest && unkept?.of === mark(sealed) ? rest : []),
          ...handedAgain(parts.filter((part) => part.of === mark(sealed))),
        ];
        const waiting: Unkept | null =
          again && before === "account" && moving.length > 0 ? { ...(await seal(key, moving)), of: mark(again) } : null;
        await this.guarded(lock.generation, (s) => {
          const now = s.get(before);
          // A newer value written under the new key since stays.
          const kept = s.get(after);
          kept.onsuccess = () => {
            // Deleted since it was read: it isn't brought back.
            if (!now.result || mark(now.result as Sealed) !== mark(sealed)) return;
            if (!again) s.put(sealed, aside(before, sealed));
            else if (kept.result === undefined) {
              s.put(again, after);
              if (texts) s.put(texts, QUEUED["account@2"]);
              if (waiting) s.put(waiting, UNKEPT[1]);
            }
            s.delete(before);
            if (before !== "account") return;
            if (queued && beside === null) s.put(queued, aside(QUEUED.account, queued));
            s.delete(QUEUED.account);
            if (unkept && rest === null) s.put(unkept, aside(UNKEPT[0], unkept));
            s.delete(UNKEPT[0]);
            s.delete(since(UNKEPT[0]));
          };
          return kept;
        }, "strict");
      }
    }
    if (!(await this.adopted(key, old, history, opening))) return;
    this.lock = await this.changeLock(lock, (stored) => {
      const done: Lock = { ...stored };
      delete done.rekeying;
      delete done.took;
      return done;
    });
    await this.exclusive(() =>
      this.guarded(lock.generation, (s) => {
        s.put({ left: TRACES_WIPED, generation: lock.generation } satisfies Traces, TRACES);
        return s.delete("key");
      }),
    );
  }

  /// Whether the files may still hold a key from before the lock.
  async hasTraces(): Promise<boolean> {
    return (await this.traces()) > 0;
  }

  private async traces(): Promise<number> {
    if (!this.lock || this.isUnfinished()) return 0;
    const kept = await call<Traces | undefined>(this.db, "readonly", (s) => s.get(TRACES));
    return kept?.generation === this.lock.generation ? kept.left : TRACES_WIPED;
  }

  /// Deletes what `wipeTraces` wrote, where the app was stopped before it did.
  async dropFiller(): Promise<void> {
    await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(FILLER_OWN)));
  }

  /// Has the browser write its files anew, without the key deleted from
  /// them: it leaves deleted bytes until enough is written beside them. What
  /// is written is random and goes again. Cut short, the next start does it
  /// over.
  async wipeTraces(): Promise<void> {
    const left = await this.traces();
    if (left <= 0) return;
    const { generation } = this.lock!;
    const write = (run: (s: IDBObjectStore) => IDBRequest) => this.exclusive(() => this.guarded(generation, run));
    try {
      for (let round = 0; round < FILLER_ROUNDS; round += 1) {
        const filler = Array.from({ length: FILLER_RECORDS }, () => crypto.getRandomValues(new Uint8Array(FILLER_BYTES)));
        await write((s) => filler.map((bytes, i) => s.put(bytes, `${FILLER}/${round}/${i}`)).at(-1)!);
      }
    } finally {
      await write((s) => s.delete(FILLER_OWN));
    }
    await write((s) => s.put({ left: left - 1, generation } satisfies Traces, TRACES));
  }

  ///
  /// Not one that was signed out here: a tab of 0.9.2, asleep since before
  /// that, wrote it over the account here now, and what is kept isn't its own.
  async load(): Promise<Saved | SavedV1 | null> {
    const account = await this.read<Saved | SavedV1>(ACCOUNT);
    const device = await deviceMark(account);
    const out = device && (await call<string[] | undefined>(this.db, "readonly", (s) => s.get(SIGNED_OUT)));
    if (out && out.includes(device)) {
      console.error("moose: the account kept here is one that was signed out: it is deleted");
      // Else the next start does it.
      await this.dropAccount(device).catch((error: unknown) => console.warn("moose: it couldn't be deleted:", error));
      return null;
    }
    this.device = device;
    return account;
  }

  /// Deletes the account of `device`, with what is queued beside it, where it
  /// is still the one here.
  private dropAccount(device: string): Promise<void> {
    return this.exclusive(async () => {
      const name = this.account();
      const [sealed] = await this.peek([name]);
      if (!sealed || (await deviceMark(await unseal<Saved>(this.key!, sealed).catch(() => null))) !== device) return;
      await this.guarded(this.lock?.generation ?? null, (s) => {
        const now = s.get(name);
        now.onsuccess = () => {
          if (!now.result || mark(now.result as Sealed) !== mark(sealed)) return;
          const unkept = UNKEPT[ACCOUNT.indexOf(name)];
          for (const each of [name, QUEUED[name], unkept]) s.delete(each);
          s.delete(since(unkept));
        };
        return now;
      });
    });
  }

  /// The texts queued since what `load` reads was saved. None where another
  /// version of the app saved since: it knows nothing of them, and they are
  /// older than what it saved.
  async loadQueued(): Promise<QueuedText[]> {
    const beside = await this.take<Beside>([QUEUED.account, QUEUED["account@2"]]);
    if (!beside) return [];
    const saved = await this.exclusive(() => this.peek([this.account()]));
    return saved[0] && beside.value.after === mark(saved[0]) ? beside.value.texts : [];
  }

  /// Saves the account, and `texts` and what `by` changes beside it in the
  /// same transaction. The name is chosen when the write's turn comes,
  /// after any switch.
  ///
  /// With it goes what the history hasn't written yet. `saved` counts those
  /// messages as received, and the server that could give them again may be
  /// gone: the app may end at any moment, or the history fail, and they are
  /// still here.
  ///
  /// `anew`: its keys change with this, so no other tab writes from here on
  /// what it read before.
  async save(saved: Saved, texts: QueuedText[], by?: WrittenBy, anew = false): Promise<void> {
    await this.history?.room();
    await this.beside(by, async (written) => {
      const name = this.account();
      const at = ACCOUNT.indexOf(name);
      // Both read before anything is awaited, so that they agree.
      const unkept = (this.held ?? this.history)?.unwritten() ?? [];
      const [sealed, rest, device] = await Promise.all([
        seal(this.key!, saved),
        // Also when there are none: `nowSaved` goes by it.
        seal(this.key!, unkept),
        deviceMark(saved),
      ]);
      this.device = device;
      const queued = texts.length > 0 ? await seal(this.key!, { after: mark(sealed), texts } satisfies Beside) : null;
      const epoch = anew ? randomId() : this.epoch;
      // No account is kept without one: there was no room for it at first.
      const signIn = this.signIn ?? randomId();
      await this.guarded(this.lock?.generation ?? null, (s) => {
        if (anew) s.put(epoch, EPOCH);
        if (!this.signIn) s.put(signIn, SIGN_IN);
        if (queued) s.put(queued, QUEUED[name]);
        else s.delete(QUEUED[name]);
        s.put({ ...rest, of: mark(sealed) } satisfies Unkept, UNKEPT[at]);
        // All of them are in what goes with it now.
        for (const name of UNKEPT) s.delete(since(name));
        this.besideWeight = unkept.reduce((sum, each) => sum + weight(each), 0);
        this.parts = [];
        this.partsOverflowed = false;
        written(s);
        return s.put(sealed, name);
      }, "strict");
      this.epoch = epoch;
      this.signIn = signIn;
      this.saved = mark(sealed);
      this.carrying = unkept.length > 0 ? this.saved : null;
      // Written meanwhile: nothing else would bring it up to date.
      if (this.carrying && this.history?.unwritten().length === 0) void this.history.follow();
    });
  }

  /// Brings what goes with the account saved last up to what the history
  /// has still to write. Otherwise a message deleted since would come back
  /// at the next start.
  private async carry(): Promise<void> {
    await this.exclusive(async () => {
      const of = this.carrying;
      if (!of) return;
      const at = ACCOUNT.indexOf(this.account());
      const unkept = (this.held ?? this.history)?.unwritten() ?? [];
      const rest = await seal(this.key!, unkept);
      await this.guarded(this.lock?.generation ?? null, (s) =>
        this.nowSaved(s, (now) => {
          // Another tab's save brought its own.
          if (now !== of) return;
          s.put({ ...rest, of } satisfies Unkept, UNKEPT[at]);
          for (const name of UNKEPT) s.delete(since(name));
          this.besideWeight = unkept.reduce((sum, each) => sum + weight(each), 0);
          this.parts = [];
          this.partsOverflowed = false;
        }),
        lasting(rest),
      );
      if (unkept.length === 0) this.carrying = null;
    });
  }

  /// Gives `then` the mark of the account as it is on the disk now, null
  /// where there is none. The account holds megabytes in a large community,
  /// and reading it for its mark takes a slow device longer than all else a
  /// message does. While what this tab's last save put beside it stands, no
  /// other save came after: each puts its own there, or deletes it.
  private nowSaved(s: IDBObjectStore, then: (of: string | null) => void): IDBRequest {
    const name = this.account();
    const beside = s.get(UNKEPT[ACCOUNT.indexOf(name)]) as IDBRequest<Unkept | undefined>;
    beside.onsuccess = () => {
      if (this.saved !== null && beside.result?.of === this.saved) return then(this.saved);
      const account = s.get(name) as IDBRequest<Sealed | undefined>;
      account.onsuccess = () => then(account.result ? mark(account.result) : null);
    };
    return beside;
  }

  /// Writes what the history was just handed beside the account on the
  /// disk, at once and in small parts, so that a message shown is on the
  /// disk within moments, not only at the next save of the account: until
  /// then the account saved counts it as received or not, and the next
  /// start takes it either way.
  private hand(all: Unwritten[]) {
    this.handed.push(...all);
    if (this.writingHanded) return;
    this.writingHanded = Promise.resolve().then(() =>
      this.exclusive(async () => {
        this.writingHanded = null;
        const parts = this.handed.splice(0);
        if (parts.length === 0 || !this.key) return;
        const beside = `${this.account() === ACCOUNT[0] ? UNKEPT[0] : UNKEPT[1]}${SINCE}`;
        const sealed = await seal(this.key, parts);
        await this.guarded(this.lock?.generation ?? null, (s) => this.nowSaved(s, (of) => {
          if (of === null) return;
          const last = s.openKeyCursor(since(beside.slice(0, -1)), "prev");
          last.onsuccess = () => {
            const name = `${beside}${String(last.result ? Number(String(last.result.key).slice(beside.length)) + 1 : 0).padStart(12, "0")}`;
            s.put({ ...sealed, of } satisfies Unkept, name);
            this.carrying ??= of;
            // Past the bound, the oldest parts go; the newest always stays.
            this.parts.push({ name, weight: parts.reduce((sum, each) => sum + weight(each), 0) });
            let size = this.parts.reduce((sum, part) => sum + part.weight, this.besideWeight);
            let gone = 0;
            while (size > UNWRITTEN_MAX && this.parts.length > 1) {
              const oldest = this.parts.shift()!;
              s.delete(oldest.name);
              size -= oldest.weight;
              gone += 1;
            }
            if (gone > 0 && !this.partsOverflowed) {
              this.partsOverflowed = true;
              console.error(`moose: messages received wait beside the account past ${UNWRITTEN_MAX} characters with no save of it; the oldest ${gone} parts went, and more go until it is saved`);
            }
          };
        }));
      }).catch((error: unknown) => {
        // The next save of the account takes them.
        if (!(error instanceof StaleKey)) console.error("moose: messages just received weren't written beside the account:", error);
      }),
    );
    const writing = this.writingHanded;
    this.handing = writing;
    void writing.then(() => {
      if (this.handing === writing) this.handing = null;
    });
  }

  /// Resolves once what was handed to the history so far is on the disk
  /// beside the account, or its write failed (and the next save takes it);
  /// null when it is.
  onDisk(): Promise<void> | null {
    return this.handing;
  }

  /// Saves `texts`, and what `by` changes, beside the account as this tab
  /// saved it last, a small write however much the account holds. False,
  /// writing nothing, when the account was saved by another tab since, or
  /// not yet by this one.
  saveQueued(texts: QueuedText[], by?: WrittenBy): Promise<boolean> {
    return this.beside(by, async (put) => {
      const name = this.account();
      const after = this.saved;
      if (after === null) return false;
      const queued = await seal(this.key!, { after, texts } satisfies Beside);
      let written = false;
      await this.guarded(this.lock?.generation ?? null, (s) => {
        return this.nowSaved(s, (now) => {
          if (now !== after) return;
          written = true;
          s.put(queued, QUEUED[name]);
          put(s);
        });
      }, put.lasting ?? lasting(queued));
      return written;
    });
  }

  private account(): (typeof ACCOUNT)[number] {
    return this.lock ? ACCOUNT[1] : ACCOUNT[0];
  }

  /// Runs `job` in this tab's order, giving it what puts the changes of
  /// `by` into its own transaction.
  private beside<T>(by: WrittenBy | undefined, job: (put: ((s: IDBObjectStore) => void) & { lasting?: "strict" }) => Promise<T>): Promise<T> {
    if (!by) return this.exclusive(() => job(() => undefined));
    return this.changing(by.of, by.changes, (written) =>
      this.exclusive(async () => {
        const at = this.lock ? 1 : 0;
        const sealed = written && (await seal(this.key!, written));
        const put = (s: IDBObjectStore) => {
          if (sealed) s.put(sealed, DRAFTS[at]);
          else for (const name of DRAFTS) s.delete(name);
        };
        return job(Object.assign(put, { lasting: lasting(sealed || null) }));
      }),
    );
  }

  /// Deletes everything kept for the account, the messages it received
  /// included: this device was removed. Its lock goes too. Throws
  /// `StaleKey`, deleting nothing, where another tab signed out or in, or
  /// changed the account's keys, since this one opened.
  async forget(): Promise<void> {
    const next = randomId();
    await inKv(this.db, async (s) => {
      await this.checkOwn(s);
      for (const name of [...ACCOUNT, ...Object.values(QUEUED), ...SIGNING_IN, ...ASKING, ...DESK, ...DRAFTS, ...UNKEPT, "lock", AUTHS, RECOVERY, RECOVERY_COPY, TRIAL, TRACES]) s.delete(name);
      for (const name of UNKEPT) s.delete(since(name));
      s.delete(FILLER_OWN);
      s.delete(RESCUE);
      s.delete(RESCUED_ALL);
      s.delete(IDBKeyRange.bound(`${ASIDE}/`, `${ASIDE}/\uffff`));
      if (this.device) {
        const out = (await request<string[] | undefined>(s.get(SIGNED_OUT))) ?? [];
        s.put([...out.filter((each) => each !== this.device), this.device].slice(-SIGNED_OUT_KEPT), SIGNED_OUT);
      }
      s.put(next, SIGN_IN);
      s.put(true, FORGETTING);
    });
    this.signIn = next;
    this.device = null;
    this.lock = null;
    this.history?.end();
    this.history = null;
    this.held = null;
    this.carrying = null;
    await this.finishForgetting().catch((error: unknown) => {
      console.error("moose: the messages kept aren't deleted yet; the next start goes on with it:", error);
    });
    await forgetPushNames().catch((error: unknown) => {
      console.error("moose: the names push notifications show weren't deleted:", error);
    });
  }

  /// Deletes the messages of an account no longer here, where that didn't
  /// end yet. Only its mark says they may go: an account that isn't found
  /// may be one that couldn't be read. Throws while they may still be there.
  finishForgetting(): Promise<void> {
    // One tab at a time, and none while another empties them for an account
    // it makes: what that one receives would go too.
    return navigator.locks.request(FORGETTING_LOCK, () => this.eraseForgotten());
  }

  private async eraseForgotten(): Promise<void> {
    if (!(await call(this.db, "readonly", (s) => s.get(FORGETTING)))) return;
    await inTime(History.erase());
    await this.forgotten();
  }

  private forgotten(): Promise<void> {
    return this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(FORGETTING)));
  }

  /// An account comes to this device: what other tabs opened isn't its.
  async begin(): Promise<void> {
    const signIn = randomId();
    await this.exclusive(async () => {
      // Not where another tab made an account or set a lock.
      await this.guarded(this.lock?.generation ?? null, (s) => {
        s.put(signIn, SIGN_IN);
        return s.put(true, FORGETTING);
      });
      this.signIn = signIn;
    });
  }

  /// Deletes any messages here before an account made now (`begin`): they are
  /// another account's, and don't say whose. Answers the history to go on
  /// with, from `open` where the one there can't be emptied, or null for none: then
  /// the next start deletes them before it opens any.
  newHistory(open: () => Promise<History>): Promise<History | null> {
    return navigator.locks.request(FORGETTING_LOCK, () => this.emptied(open));
  }

  private async emptied(open: () => Promise<History>): Promise<History | null> {
    await this.begin();
    try {
      if (!this.history) throw new Error("The kept messages aren't open.");
      await inTime(this.history.clear(this.signIn));
      await this.forgotten();
      return this.history;
    } catch (error) {
      if (error instanceof StaleKey) throw error;
      console.error("moose: couldn't empty the kept messages; deleting them whole:", error);
    }
    this.history?.end();
    this.history = null;
    try {
      await this.eraseForgotten();
      return await inTime(open());
    } catch (error) {
      if (error instanceof StaleKey) throw error;
      console.error("moose: couldn't delete the kept messages; going on without any:", error);
      return null;
    }
  }

  /// The names of drafts and messages not sent that were set aside and the
  /// person wasn't told of.
  async untold(): Promise<string[]> {
    const kept = (names: readonly string[]) =>
      Promise.all(
        names.map((name) =>
          call<IDBValidKey[]>(this.db, "readonly", (s) => s.getAllKeys(IDBKeyRange.bound(`${ASIDE}/${name}/`, `${ASIDE}/${name}/\uffff`))),
        ),
      );
    const told = (await call<string[] | undefined>(this.db, "readonly", (s) => s.get(ASIDE_TOLD))) ?? [];
    return (await kept([...DRAFTS, ...Object.values(QUEUED)])).flat().map(String).filter((name) => !told.includes(name));
  }

  /// The person was told of `names`.
  async tell(names: string[]): Promise<void> {
    await this.exclusive(() =>
      this.guarded(this.lock?.generation ?? null, (s) => {
        const told = s.get(ASIDE_TOLD) as IDBRequest<string[] | undefined>;
        told.onsuccess = () => s.put([...(told.result ?? []), ...names], ASIDE_TOLD);
        return told;
      }),
    );
  }

  /// The device a sign-in in progress made, kept until one succeeds so a
  /// reload between attempts doesn't make another.
  async loadSigningIn<T>(): Promise<T | null> {
    return this.read<T>(SIGNING_IN);
  }

  async saveSigningIn(value: unknown | null): Promise<void> {
    await this.put(SIGNING_IN, value);
  }

  async loadAsking(): Promise<unknown> {
    return this.read<unknown>(ASKING);
  }

  async saveAsking(value: unknown | null): Promise<void> {
    await this.put(ASKING, value);
  }

  private async put(names: typeof SIGNING_IN | typeof ASKING, value: unknown | null): Promise<void> {
    const name = () => (this.lock ? names[1] : names[0]);
    if (value === null) {
      await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(name())));
    } else {
      await this.write(name, value);
    }
  }

  /// Where the person was.
  async loadDesk(): Promise<Remembered | null> {
    return this.read<Remembered>(DESK);
  }

  /// Changes the desk as last stored, which another tab may have written.
  changeDesk(change: (desk: Remembered | null) => Remembered): Promise<void> {
    return this.exclusive(async () => {
      // What doesn't open is a place forgotten: the next one replaces it.
      const { value } = await this.opened<Remembered>(DESK);
      const sealed = await seal(this.key!, change(value?.value ?? null));
      await this.guarded(this.lock?.generation ?? null, (s) => s.put(sealed, this.lock ? DESK[1] : DESK[0]));
    });
  }

  /// What `of` left written and unsent. Throws where that can't be told, so
  /// that what is kept isn't taken for nothing and written over.
  async written(of: string): Promise<Written> {
    const kept = (await this.take<KeptDrafts>(DRAFTS))?.value;
    if (kept?.of !== of) return { drafts: {}, unsent: {}, gone: {}, waits: {} };
    return { drafts: kept.drafts ?? {}, unsent: kept.unsent ?? {}, gone: kept.gone ?? {}, waits: kept.waits ?? {} };
  }

  /// Keeps `changes`. The others stay as another tab may have left them.
  async changeWritten(of: string, changes: WrittenChanges): Promise<void> {
    await this.changing(of, changes, (written) =>
      written ? this.write(() => DRAFTS[this.lock ? 1 : 0], written) : this.eraseDrafts(),
    );
  }

  /// Changes the messages and drafts `of` hasn't sent as `act` does, no other tab
  /// between its reading and its writing, and answers what it answers. Null,
  /// changing nothing, where another identity's are kept by now: the
  /// account's keys changed.
  changeUnsent<T>(of: string, act: (unsent: Written["unsent"], drafts: Written["drafts"], gone: Written["gone"], waits: Written["waits"]) => T): Promise<T | null> {
    return navigator.locks.request(DRAFTS_LOCK, async () => {
      const kept = (await this.take<KeptDrafts>(DRAFTS))?.value;
      if (kept && kept.of !== of) return null;
      const { drafts = {}, unsent = {}, gone = {}, waits = {} } = kept ?? {};
      const answer = act(unsent, drafts, gone, waits);
      const left = [drafts, unsent, gone, waits].some((by) => Object.keys(by).length > 0);
      if (left) await this.write(() => DRAFTS[this.lock ? 1 : 0], { of, drafts, unsent, gone, waits } satisfies KeptDrafts);
      else await this.eraseDrafts();
      return answer;
    });
  }

  /// Gives `put` what `of` wrote with `changes` made to it, null for
  /// nothing, while no other tab changes it.
  private changing<T>(
    of: string,
    changes: WrittenChanges,
    put: (written: KeptDrafts | null) => Promise<T>,
  ): Promise<T> {
    return navigator.locks.request(DRAFTS_LOCK, async () => {
      const { drafts, unsent, gone, waits } = await this.written(of);
      const change = <T>(kept: Record<string, T>, by: Record<string, T | null> = {}) => {
        for (const [key, value] of Object.entries(by)) {
          if (value) kept[key] = value;
          else delete kept[key];
        }
        return Object.keys(kept).length;
      };
      const left = change(drafts, changes.drafts) + change(unsent, changes.unsent) + change(gone, changes.gone) + change(waits, changes.waits);
      return put(left > 0 ? { of, drafts, unsent, gone, waits } : null);
    });
  }

  async eraseDrafts(): Promise<void> {
    await this.exclusive(() =>
      this.guarded(this.lock?.generation ?? null, (s) => {
        s.delete(DRAFTS[0]);
        return s.delete(DRAFTS[1]);
      }),
    );
  }

  /// The messages this browser keeps, sealed under the same key.
  /// `failing` hears that messages can't be written, and once they can.
  async openHistory(onStale: () => void, failing: (failing: boolean) => void = () => {}, limit = HISTORY_LIMIT): Promise<History> {
    const older = this.lock?.renewing ?? this.lock?.rekeying ?? null;
    // One that was cut short: what it saved comes back before anything is
    // read or deleted here.
    await this.finishRepair(this.key!);
    // Only while they are this tab's own to take, as `older` does at once.
    const own = () => this.exclusive(() => this.peek([]));
    if (older) await own();
    const history = await shared(() => History.open(this.key!, this.lock?.generation ?? null, this.signIn, onStale, limit, true, older));
    try {
      await own();
      await history.claim();
    } catch (error) {
      history.close();
      throw error;
    }
    history.failing = failing;
    history.carry = () => this.carry();
    history.handed = (all) => this.hand(all);
    this.history = history;
    // What the app ended before writing.
    history.hand(await this.unkept(), true);
    return history;
  }

  /// Keeps what is received while no history opens, beside the account,
  /// until one does at a later start. `left`: with what the last start left
  /// waiting for the same account, which would be lost at the next save.
  async hold(left: boolean): Promise<Held> {
    this.held = new Held(left ? await this.unkept() : [], (all) => this.hand(all));
    return this.held;
  }

  /// As `hold`, in place of the history open here, which is damaged: what it
  /// hasn't written waits beside the account.
  holdInstead(): Held {
    this.held = new Held(this.history?.unwritten() ?? [], (all) => this.hand(all));
    this.history?.close();
    this.history = null;
    return this.held;
  }

  /// What is wrong with the kept messages where using them failed with
  /// `error`; null where nothing is, or where it may be the disk that is
  /// full, another tab or the browser: only damage lets the person delete
  /// them (`repairHistory`).
  async damage(error: unknown): Promise<Damage | null> {
    if (!saysDamage(error) || !(await this.hasRoom())) return null;
    return History.damageIn();
  }

  /// Whether this device's storage still takes something, beside the account.
  private async hasRoom(): Promise<boolean> {
    // Random, as the browser would press anything else into nothing.
    const filler = new Uint8Array(ROOM_TRIED);
    for (let at = 0; at < filler.length; at += 65_536) crypto.getRandomValues(filler.subarray(at, at + 65_536));
    const name = `${FILLER}/room`;
    try {
      await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.put(filler, name)));
      await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(name)));
      return true;
    } catch (error) {
      if (error instanceof StaleKey) throw error;
      return false;
    }
  }

  /// Makes the messages' database anew where it is damaged, with what can
  /// still be read of the old one: that is written beside the account and
  /// read back before anything is deleted, and stays there until it is in
  /// the new one, so that a cut anywhere loses nothing of it. Only as the
  /// person asks, and not while `others` run: what they keep meanwhile would
  /// be deleted unread. Answers how many messages were saved, null where all
  /// of them can be read after all and nothing was done. The history here is
  /// closed (`holdInstead`), and the next start opens it.
  repairHistory(others: () => Promise<boolean>): Promise<number | null> {
    const alone = async () => {
      if (await others()) throw new Error(OPEN_ELSEWHERE);
    };
    return navigator.locks.request(FORGETTING_LOCK, () =>
      navigator.locks.request(REPAIR_LOCK, async () => {
        await alone();
        const begun = await this.rescue();
        const anew = !begun || begun.step === "reading" || begun.step === "back";
        const cut = begun?.cut && begun.signIn === this.signIn ? ({ cut: true } as const) : {};
        if (anew) {
          await this.dropRescued();
          const damage = await History.damageIn();
          if (!damage) return null;
          if (!(await this.hasRoom())) throw new Error(NO_ROOM_TO_SAVE);
          const saved = await this.saveReadable(damage, cut).catch(async (error: unknown) => {
            await this.dropRescued().catch(() => undefined);
            throw isFull(error) ? new Error(NO_ROOM_TO_SAVE) : error;
          });
          await alone();
          await this.rescueStep({ step: "read", signIn: this.signIn, saved, ...cut });
          await History.erase();
        }
        return this.putBack(this.key!, anew);
      }),
    );
  }

  /// Goes on with a repair that was cut short, where there is one.
  private async finishRepair(key: CryptoKey): Promise<void> {
    const rescue = await this.rescue();
    if (!rescue) return;
    if (rescue.step === "back" && rescue.signIn === this.signIn) {
      this.unlooked = true;
      return;
    }
    await navigator.locks.request(REPAIR_LOCK, { signal: AbortSignal.timeout(REPAIR_WAIT_MS) }, () => this.putBack(key));
  }

  /// Whether messages came back from a repair that was cut short, and it
  /// isn't looked at yet whether they were deleted meanwhile (`lookedAt`).
  unlooked = false;

  async lookedAt(): Promise<void> {
    this.unlooked = false;
    await this.dropRescued();
  }

  private rescue(): Promise<Rescue | undefined> {
    return call<Rescue | undefined>(this.db, "readonly", (s) => s.get(RESCUE));
  }

  /// Written through to the disk: what is deleted next may go from it first.
  private rescueStep(step: Rescue): Promise<void> {
    return this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.put(step, RESCUE), "strict"));
  }

  private dropRescued(): Promise<void> {
    return this.exclusive(() =>
      this.guarded(this.lock?.generation ?? null, (s) => {
        s.delete(RESCUED_ALL);
        return s.delete(RESCUE);
      }),
    );
  }

  private rescuedParts(): Promise<string[]> {
    return call<string[]>(this.db, "readonly", (s) => s.getAllKeys(RESCUED_ALL));
  }

  /// Writes what can still be read of the kept messages beside the account,
  /// and reads it back. Answers how many messages of it open.
  private async saveReadable(damage: Damage, cut: { cut?: true }): Promise<number> {
    await this.rescueStep({ step: "reading", signIn: this.signIn, saved: 0, ...cut });
    if (damage === "shut") return 0;
    const older = this.lock?.renewing ?? this.lock?.rekeying ?? null;
    let parts = 0;
    let rows = 0;
    const write = async (part: Rescued) => {
      const name = `${RESCUED}${String(parts).padStart(9, "0")}`;
      await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.put(part, name), "strict"));
      parts += 1;
    };
    await History.readable(
      async (found) => {
        await write({ rows: found });
        rows += found.length;
      },
      // Pictures can be fetched again: the messages matter more.
      (files) => write({ files }).then(() => true, (error: unknown) => {
        if (!isFull(error)) throw error;
        return false;
      }),
    );
    let [back, saved] = [0, 0];
    for (const name of await this.rescuedParts()) {
      const part = await call<Rescued>(this.db, "readonly", (s) => s.get(name));
      if (!("rows" in part)) continue;
      back += part.rows.length;
      saved += (await openRows(this.key!, part.rows, older)).length;
    }
    if (back !== rows) throw new Error("What was saved of your messages didn't read back. Nothing was deleted. Try again.");
    return saved;
  }

  /// Puts what a repair saved into the new database, part by part. Safe to
  /// repeat. `erased`: the damaged one is known to be gone.
  private async putBack(key: CryptoKey, erased = false): Promise<number> {
    const rescue = await this.rescue();
    if (!rescue) return 0;
    // Nothing was deleted yet, or it is another account's.
    if (rescue.step === "reading" || rescue.signIn !== this.signIn) {
      await this.dropRescued();
      return 0;
    }
    if (rescue.step === "back") return rescue.saved;
    const cut = !erased || rescue.cut ? ({ cut: true } as const) : {};
    if (rescue.step === "read") {
      // Not one made since, by a version that knows of no repair.
      if (!erased && (await History.damageIn())) await History.erase();
      await this.rescueStep({ ...rescue, ...cut, step: "deleted" });
    }
    const older = this.lock?.renewing ?? this.lock?.rekeying ?? null;
    const history = await History.open(key, this.lock?.generation ?? null, this.signIn, () => undefined, HISTORY_LIMIT, false, older);
    try {
      await history.claim();
      const parts = await this.rescuedParts();
      for (const [done, name] of parts.entries()) {
        this.onPuttingBack(done / parts.length);
        await history.putBack(await call<Rescued>(this.db, "readonly", (s) => s.get(name)));
        await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(name)));
      }
    } finally {
      history.close();
    }
    if (cut.cut) {
      await this.rescueStep({ ...rescue, ...cut, step: "back" });
      this.unlooked = true;
    } else await this.dropRescued();
    return rescue.saved;
  }

  /// What the history hadn't written when the app ended: what went with
  /// the account, and what was handed to it since.
  private async unkept(): Promise<Unwritten[]> {
    const unkept = await this.take<Unwritten[]>(UNKEPT);
    const name = this.account() === ACCOUNT[0] ? UNKEPT[0] : UNKEPT[1];
    const parts = await this.handedParts(name, this.key!);
    const [account] = await this.exclusive(() => this.peek([this.account()]));
    if (!account) return [];
    const of = mark(account);
    const beside = unkept && (unkept.sealed as Unkept).of === of ? unkept.value : [];
    const after = parts.filter((part) => part.of === of);
    this.besideWeight = beside.reduce((sum, each) => sum + weight(each), 0);
    this.parts = after.map((part) => ({ name: part.name, weight: part.value.reduce((sum, each) => sum + weight(each), 0) }));
    const all = [...beside, ...handedAgain(after)];
    if (all.length > 0) this.carrying = of;
    return all;
  }

  /// The parts handed to the history that were written beside the account
  /// `name` since it was saved, in order, opened with `key`, or with `old`
  /// where that is given. One that doesn't open is passed over: the account
  /// doesn't rest on it.
  private async handedParts(name: string, key: CryptoKey, old: CryptoKey | null = null): Promise<{ name: string; of: string; value: Unwritten[] }[]> {
    const [names, kept] = await this.db.begin(
      STORE,
      "readonly",
      (tx) =>
        new Promise<[string[], Unkept[]]>((resolve, reject) => {
          const names = tx.objectStore(STORE).getAllKeys(since(name));
          const kept = tx.objectStore(STORE).getAll(since(name));
          tx.oncomplete = () => resolve([names.result as string[], kept.result as Unkept[]]);
          tx.onabort = () => reject(tx.error ?? new StorageClosed());
        }),
    );
    const parts: { name: string; of: string; value: Unwritten[] }[] = [];
    for (const [i, sealed] of kept.entries()) {
      try {
        parts.push({ name: names[i], of: sealed.of, value: await openEither<Unwritten[]>(key, old, sealed) });
      } catch (error) {
        console.error("moose: messages handed to the history don't open:", error);
      }
    }
    return parts;
  }

  /// Opens what is kept under `names` (before a first lock, and after it),
  /// null where there is nothing. Throws where the newest doesn't open.
  private async read<T>(names: Names): Promise<T | null> {
    const { value, failed } = await this.exclusive(() => this.opened<T>(names));
    const lost = failed.find((f) => f.newest);
    if (lost) throw lost.error;
    return value?.value ?? null;
  }

  /// As `read`, for what the app goes on without: what doesn't open is set
  /// aside as it is first, so that no write takes its place.
  private take<T>(names: Names): Promise<Opened<T> | null> {
    return this.exclusive(async () => {
      const { value, failed } = await this.opened<T>(names);
      if (failed.length > 0) {
        await this.guarded(this.lock?.generation ?? null, (s) => {
          for (const { name, sealed, error } of failed) {
            console.error(`moose: ${name} didn't open; set aside:`, error);
            s.put(sealed, aside(name, sealed));
            const now = s.get(name);
            now.onsuccess = () => {
              if (now.result && mark(now.result as Sealed) === mark(sealed)) s.delete(name);
            };
          }
          return s.count();
        }, lasting(...failed.map((f) => f.sealed)));
        this.onAside();
      }
      return value;
    });
  }

  /// What is kept under `names`, the newer first, and what there doesn't
  /// open. Only in this tab's order (`exclusive`): the lock, which says the
  /// name, and the key then change together, and neither meanwhile. Throws
  /// `StaleKey` where another tab set a lock: it moved what was here.
  private async opened<T>(names: Names): Promise<{ value: Opened<T> | null; failed: Unopened[] }> {
    if (!this.key) throw new Error("This device is locked.");
    const [first, second] = names;
    const places: [string, CryptoKey | undefined][] = [[(this.lock && second) ?? first, this.key]];
    // While what the old key sealed is being sealed again, both are used.
    if (this.lock && second) places.push([first, this.lock.rekeying]);
    const old = this.lock?.renewing ?? null;
    const kept = await this.peek(places.map(([name]) => name));
    let value: Opened<T> | null = null;
    const failed: Unopened[] = [];
    for (const [i, [name, key]] of places.entries()) {
      const sealed = kept[i];
      if (!sealed) continue;
      try {
        if (!key) throw new Error("The key it was sealed under is gone.");
        const opened = await openEither<T>(key, old, sealed);
        value ??= { value: opened, sealed };
      } catch (error) {
        failed.push({ name, sealed, error, newest: !value && failed.length === 0 });
      }
    }
    return { value, failed };
  }

  /// The records of `names` as they are kept, read at once, only while the
  /// lock is the one this tab knows.
  private peek(names: readonly string[]): Promise<(Sealed | undefined)[]> {
    const generation = this.lock?.generation ?? null;
    return this.db.begin(
      STORE,
      "readonly",
      (tx) =>
        new Promise((resolve, reject) => {
          const store = tx.objectStore(STORE);
          const lock = store.get("lock") as IDBRequest<Lock | undefined>;
          const [epoch, signIn] = [store.get(EPOCH), store.get(SIGN_IN)];
          const kept = names.map((name) => store.get(name) as IDBRequest<Sealed | undefined>);
          tx.oncomplete = () => {
            const own = (lock.result?.generation ?? null) === generation && epoch.result === this.epoch && signIn.result === this.signIn;
            if (!own) reject(new StaleKey());
            else resolve(kept.map((k) => k.result));
          };
          tx.onabort = () => reject(tx.error ?? new StorageClosed());
        }),
    );
  }

  private write(name: () => string, value: unknown): Promise<void> {
    return this.exclusive(async () => {
      const sealed = await seal(this.key!, value);
      await this.guarded(this.lock?.generation ?? null, (s) => s.put(sealed, name()), lasting(sealed));
    });
  }

  /// Runs `job` after those before it, in this tab's order. A job never
  /// waits for the history: there a deletion waits for `carry`, which takes
  /// its turn here, so each would wait for the other. That is why `rekey`
  /// has the history sealed again outside this order. Nor does a job ask
  /// for `DRAFTS_LOCK`, whose holder may be waiting for its turn.
  private exclusive<T>(job: () => Promise<T>): Promise<T> {
    const done = this.turn.then(job);
    this.turn = done.catch(() => undefined);
    return done;
  }

  /// Throws `StaleKey` where another tab signed out or in, or changed the
  /// account's keys, since this one opened; the check holds for the rest of
  /// the transaction `s` is of.
  private async checkOwn(s: IDBObjectStore): Promise<void> {
    const [epoch, signIn] = await Promise.all([request(s.get(EPOCH)), request(s.get(SIGN_IN))]);
    if (epoch !== this.epoch || signIn !== this.signIn) throw new StaleKey();
  }

  /// Runs `run` in a write transaction only while the lock record's
  /// generation is `generation` (null: no lock set), and the sign-in and the
  /// account's keys are those this tab knows; throws `StaleKey` otherwise,
  /// since another tab replaced them.
  private guarded(generation: string | null, run: (s: IDBObjectStore) => IDBRequest, durability?: "strict"): Promise<void> {
    return this.db.begin(
      STORE,
      "readwrite",
      (tx) =>
        new Promise((resolve, reject) => {
          const store = tx.objectStore(STORE);
          let stale = false;
          const [epoch, signIn] = [store.get(EPOCH), store.get(SIGN_IN)];
          const lock = store.get("lock");
          lock.onsuccess = () => {
            const own = epoch.result === this.epoch && signIn.result === this.signIn;
            if (((lock.result as Lock | undefined)?.generation ?? null) !== generation || !own) {
              stale = true;
              tx.abort();
            } else {
              run(store);
            }
          };
          tx.oncomplete = () => resolve();
          tx.onabort = () => reject(stale ? new StaleKey() : (tx.error ?? new StorageClosed()));
        }),
      durability,
    );
  }
}

export interface Sealed {
  iv: Uint8Array;
  data: ArrayBuffer;
}

/// Texts queued after the account was saved with the mark `after`.
interface Beside {
  after: string;
  texts: QueuedText[];
}

/// What tells one save of the account from any other: its IV, made anew
/// each time, by every version of the app.
function mark(sealed: Sealed): string {
  return sealed.iv.join();
}

/// Changes the service worker's table of token ids (the first 8 bytes of a
/// token, base64url, as a push names them) to the places they wake and
/// their names. Closed after each change: a connection left open keeps the
/// table from being deleted. The Android app's page hears of it, as it hands
/// the names on (notify.tsx).
export function changePushNames(change: (names: IDBObjectStore) => void): Promise<void> {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open(PUSH_DB, 1);
    open.onupgradeneeded = () => open.result.createObjectStore("names", { keyPath: "id" });
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const db = open.result;
      const tx = db.transaction("names", "readwrite");
      change(tx.objectStore("names"));
      tx.oncomplete = () => {
        db.close();
        const channel = new BroadcastChannel(PUSH_DB);
        channel.postMessage("changed");
        channel.close();
        resolve();
      };
      tx.onabort = () => (db.close(), reject(tx.error));
    };
  });
}

/// Leaves none of the names push notifications show. Emptied first: the
/// table itself goes only once no tab or service worker has it open.
async function forgetPushNames(): Promise<void> {
  await changePushNames((names) => names.clear());
  await new Promise<void>((resolve, reject) => {
    const deleting = indexedDB.deleteDatabase(PUSH_DB);
    deleting.onsuccess = deleting.onblocked = () => resolve();
    deleting.onerror = () => reject(deleting.error);
  });
}

/// Runs `open` while no tab repairs the kept messages; fails where one does
/// for long.
function shared<T>(open: () => Promise<T>): Promise<T> {
  return navigator.locks.request(REPAIR_LOCK, { mode: "shared", signal: AbortSignal.timeout(REPAIR_WAIT_MS) }, open) as Promise<T>;
}

/// `promise`, or a failure when it takes longer than `ms`.
function inTime<T>(promise: Promise<T>, ms = FORGET_WAIT_MS): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("It takes too long.")), ms);
    promise.then(resolve, reject).finally(() => clearTimeout(timer));
  });
}

/// Where `sealed`, kept under `name`, goes when it doesn't open.
function aside(name: string, sealed: Sealed): string {
  return `${ASIDE}/${name}/${mark(sealed)}`;
}

/// The names of one record: before a first lock and after it, or its only
/// one.
type Names = readonly [string, string?];

interface Opened<T> {
  value: T;
  sealed: Sealed;
}

interface Unopened {
  name: string;
  sealed: Sealed;
  error: unknown;
  /// Whether no newer one was kept.
  newest: boolean;
}

/// What goes with the account whose mark is `of`.
interface Unkept extends Sealed {
  of: string;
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

/// Opens `sealed` with `key`, or with `old` where there is one still.
async function openEither<T>(key: CryptoKey, old: CryptoKey | null, sealed: Sealed, place?: unknown): Promise<T> {
  return unseal<T>(key, sealed, place).catch((error: unknown) => {
    if (!old) throw error;
    return unseal<T>(old, sealed, place);
  });
}

function bound(place: unknown): { additionalData?: BufferSource } {
  return place === undefined ? {} : { additionalData: new TextEncoder().encode(JSON.stringify(place)) };
}

/// A message as this device received it: what it showed, and what opens
/// its files.
export type KeptMessage = Omit<ChatMessage, "attachments"> & {
  /// paddedSize: what the file was padded to before sealing, absent or 0
  /// for a file sent unpadded.
  attachments: (FileInfo & { readSecret: string; key: string; paddedSize?: number })[];
  /// The text the message's newest edit gives it (one from its own sender
  /// naming its ref, as web/src/rich.ts applies edits), and that edit's id:
  /// what search finds it by.
  shown?: { text: string; by: number };
};

/// Whether `edit` gives `target` the text it shows (web/src/rich.ts
/// `editsMessage`), newer than any edit it already shows.
type Editing = Pick<KeptMessage, "id" | "sender" | "ref" | "targetRef" | "edit" | "reaction" | "deleted" | "shown">;
export function edits(edit: Editing, target: Editing): boolean {
  return !target.edit && !target.reaction && !target.deleted && editsMessage(edit, target) && (target.shown?.by ?? 0) <= edit.id;
}

/// Where kept messages belong: a community's host, or a conversation's
/// key (`{host}/{space}`), and the root of the log they were read under,
/// so a server reset to another community never shows the old one's.
export interface Place {
  where: string;
  root: string;
}

/// What the kept history is still to write: a message to keep, the id of
/// one to drop, with what names it where `answers` says so, or that of one
/// to leave only the place of (`History.empty`).
type Keeping = { place: Place; keep: KeptMessage };
type Dropping = { place: Place; channel: number; drop: number; answers: boolean };
type Emptying = { place: Place; channel: number; empty: number; sender: string; ref: string; hidden: boolean };
type Removing = Dropping | Emptying;
export type Unwritten = Keeping | Removing;
const removes = (each: Removing) => ("drop" in each ? each.drop : each.empty);
/// About how many characters of those go with a save of the account: past
/// it a save waits for the history to write some, as while a device reads
/// many pages at once. A history that can't be written isn't waited for;
/// once it has failed `FAILING` times over, only the newest go.
const UNWRITTEN_MAX = 4_000_000;
const ROOM_WAIT_MS = 10_000;
const FAILING = 3;
const weight = (each: Unwritten) => ("keep" in each ? JSON.stringify(each.keep).length : 0) + 200;
/// How long until what couldn't be written is tried again; doubled each
/// time up to the second.
const KEEP_AGAIN_MS = [2_000, 60_000] as const;

/// Messages received while no history is open, in the order they came,
/// with deletions applied as the history applies them. All go with each
/// save of the account, so at most `UNWRITTEN_MAX`: past it the oldest go.
export class Held {
  private all: Unwritten[] = [];
  private size = 0;

  constructor(
    left: Unwritten[],
    /// Hears of what is added (`Store.hand`).
    private handed: (all: Unwritten[]) => void = () => {},
  ) {
    for (const each of left) this.place(each);
  }

  keep(place: Place, message: KeptMessage) {
    this.add({ place, keep: message });
  }

  drop(place: Place, channel: number, id: number) {
    this.dropping({ place, channel, drop: id, answers: false });
  }

  /// As `History.dropAnswered`: the edits and reactions naming it go too.
  dropAnswered(place: Place, channel: number, id: number) {
    this.dropping({ place, channel, drop: id, answers: true });
  }

  forget(where: string) {
    this.keepOnly((each) => each.place.where !== where);
  }

  /// As `History.empty`: what waits here of the message is emptied at once,
  /// and its edits and reactions go. The emptying stays among the rest, in
  /// its place, for a message kept before.
  empty(place: Place, channel: number, id: number, sender: string, ref: string, hidden: boolean, done: (kept: boolean) => void) {
    const here = (each: Unwritten): each is Keeping =>
      "keep" in each && each.place.where === place.where && each.place.root === place.root && each.keep.channel === channel;
    const its = this.all.find((each): each is Keeping => here(each) && each.keep.id === id && each.keep.sender === sender && each.keep.ref === ref);
    const naming = (m: KeptMessage) => (m.edit?.target ?? m.reaction?.target) === id && m.targetRef === ref;
    if (its) this.all = this.all.map((each) => (each === its ? { place: its.place, keep: emptied(its.keep, hidden) } : each));
    this.keepOnly((each) => !here(each) || !naming(each.keep));
    this.add({ place, channel, empty: id, sender, ref, hidden });
    done(its !== undefined);
  }

  unwritten(): Unwritten[] {
    return this.all;
  }

  /// The deletion stays among the rest: a history kept from before may
  /// hold the message.
  private dropping(d: Dropping) {
    const here = (each: Unwritten): each is Keeping =>
      "keep" in each && each.place.where === d.place.where && each.place.root === d.place.root && each.keep.channel === d.channel;
    const ref = this.all.find((each): each is Keeping => here(each) && each.keep.id === d.drop)?.keep.ref;
    const naming = (m: KeptMessage) =>
      d.answers && (m.edit?.target === d.drop || m.reaction?.target === d.drop) && (ref === undefined || m.targetRef === ref);
    this.keepOnly((each) => !here(each) || (each.keep.id !== d.drop && !naming(each.keep)));
    this.add(d);
  }

  private keepOnly(wanted: (each: Unwritten) => boolean) {
    this.all = this.all.filter(wanted);
    this.size = this.all.reduce((sum, each) => sum + weight(each), 0);
  }

  /// Takes `each`, and has it written beside the account at once.
  add(each: Unwritten) {
    this.place(each);
    this.handed([each]);
  }

  private place(each: Unwritten) {
    this.all.push(each);
    this.size += weight(each);
    let gone = 0;
    while (this.size > UNWRITTEN_MAX) {
      this.size -= weight(this.all.shift()!);
      gone += 1;
    }
    if (gone > 0) console.error(`moose: ${gone} received messages had no room to wait for a history; the oldest went`);
  }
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
  /// When it is due, for one that disappears.
  due?: number;
  /// Only the place of one that disappeared.
  left?: true;
}

/// A row to write, with what its message names, and whether it is without
/// files.
type Writing = Row & { links?: Link[]; bare?: boolean };

/// Messages of one channel that went, and what is left of those whose place
/// stays.
export type Expired = Place & { channel: number; gone: number[]; left: KeptMessage[] };

/// A channel's messages that are over and still kept: those not shown, and
/// those of which the place is, for the replies that need it.
interface Hidden {
  gone: Set<number>;
  places: Set<number>;
}

/// A kept message's key: its place's `where` and `root`, its channel, its id.
type Key = [string, string, number, number];

const MESSAGES = "messages";
const META = "meta";
/// The bytes all rows take, in `META`.
const BYTES = "bytes";
/// The device lock's generation the rows are sealed for, in `META`.
const GENERATION = "generation";
/// The last generation that messages were dropped for to seal the others
/// again, in `META`.
const DROPPED = "dropped";
/// In `META`, by when they are due (Unix seconds): the rows of messages that
/// disappear, as `[DUE, time, ...k]`. A row written again or dropped may
/// leave one behind, which goes when its time comes.
const DUE = "due";
type DueKey = [typeof DUE, number, ...Key];
/// In `META`, by the message named: what edits or reacts to one that
/// disappears (`NAMES`), and what replies to one (`ANSWERS`), as `[NAMES,
/// where, root, channel, named, id]`. The first go with the one named, the
/// others keep its place. A reply whose message isn't here, or only its
/// place, is noted too: that one may come later. Id 0 stands for the replies
/// its server counted, which may not be here.
const NAMES = "names";
const ANSWERS = "answers";
/// What a message names, and the id that goes with it where that isn't its own.
type Link = [kind: typeof NAMES | typeof ANSWERS, named: number, by?: 0];
type LinkKey = [typeof NAMES | typeof ANSWERS, string, string, number, number, number];
/// In `META`: the channels where all of those are noted, as `[LINKED, where,
/// root, channel]`, and the bytes the rows took (`BYTES`) when an app that
/// notes them last changed any. Any other figure means that an app from
/// before messages disappeared did since: they are looked for anew.
const LINKED = "linked";
/// In `META`: the channels where the messages that a version which knows no
/// times may have kept without theirs were asked for again, as `[TIMED,
/// where, root, channel]`.
const TIMED = "timed";
/// None that disappears is older: the first version with them is of
/// December 2026.
const TIMED_SINCE = Date.UTC(2026, 11, 1) / 1000;
/// How many of a channel are asked for again at most.
const TIMED_MOST = 500;
const NOTED = "noted";
/// In `META`: the pictures of kept messages, sealed as their server has them
/// (the message holds the key), as `[FILE, where, root, channel, id, index]`,
/// and beside each what is known of it, as `[FILES, ...]`: when it was last
/// shown, its size, the file it is, and the row it was kept for. They go
/// with their message, and past the limit below those shown longest ago do.
const FILE = "file";
const FILES = "files";
type FileKey = [typeof FILE | typeof FILES, ...Key, number];
interface KeptFile {
  at: number;
  n: number;
  blob: string;
  iv: Uint8Array;
}
export const FILES_LIMIT = 100_000_000;
const FILES_MOST = 1000;
/// When one was shown is written at most this often.
const FILE_SHOWN_MS = 3_600_000;
/// Messages that are due deleted at a time, so that whatever else is read or
/// written takes its turn between; and those looked through for links.
const SWEPT = 100;
const LOOKED = 250;
/// How often some that changed meanwhile are tried again at once.
const SWEEP_TRIES = 3;

/// Runs `body` in one write transaction of `STORE` in `db`.
function inKv<T>(db: Connection, body: (s: IDBObjectStore) => Promise<T>): Promise<T> {
  return transaction(db, "readwrite", (tx) => body(tx.objectStore(STORE)));
}

export function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

function request<T>(r: IDBRequest): Promise<T> {
  return new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result as T);
    r.onerror = () => reject(r.error);
  });
}

/// Runs `body` in one transaction over every store of `db`, resolving
/// once it commits. `body` awaits only requests of that transaction, which
/// keeps it open.
function transaction<T>(db: Connection, mode: IDBTransactionMode, body: (tx: IDBTransaction) => Promise<T>, durability?: "strict"): Promise<T> {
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

/// How a write is to end that takes the place of what was there. A browser
/// puts a large value in a file of its own, which reaches the disk with
/// certainty only where the write itself is "strict": after a power cut the
/// record could name a file that is empty, and the one before is gone.
const lasting = (...records: (Sealed | null | undefined)[]): "strict" | undefined =>
  records.some((r) => r && r.data.byteLength > OWN_FILE) ? "strict" : undefined;
/// Half of what Chromium keeps beside its other values.
const OWN_FILE = 32_768;

/// Every message this device received, kept so it can be read with no
/// server reachable. Calls run one after another, in the order made.
export class History {
  private work: Promise<unknown> = Promise.resolve();
  /// The messages the next write takes, and what the next removes: null
  /// once it began, or where something handed since must come between.
  private keeping: Keeping[] | null = null;
  private removing: Removing[] | null = null;
  /// All that is handed over and not written, in order.
  private unkept = new Map<Unwritten, number>();
  /// What was handed and isn't in the search index yet, in order: written
  /// or not, until its write's index update is done.
  private unindexed = new Set<Unwritten>();
  /// For each search that is running, those and what was handed since.
  private searching = new Set<Set<Unwritten>>();
  /// Told when some of it was written, or couldn't be.
  private moved: (() => void)[] = [];
  /// Those of them that couldn't be written. What is handed over later
  /// waits behind them: a deletion must not come before its message.
  private failed: Unwritten[] = [];
  private failures = 0;
  private again: ReturnType<typeof setTimeout> | null = null;
  private ended = false;
  /// Hears of each failure to read or write here.
  broke: (error: unknown) => void = () => {};
  /// Who hears of each message emptied, while the app runs.
  private emptying = new WeakMap<Emptying, (kept: boolean) => void>();
  /// Hears that writing fails again and again, and once it works.
  failing: (failing: boolean) => void = () => {};
  /// Has what was saved with the account follow (`Store.carry`).
  carry: () => Promise<void> = () => Promise.resolve();
  /// Hears of what is handed over (`Store.hand`).
  handed: (all: Unwritten[]) => void = () => {};
  /// Up to when the messages of a place are over (expiry.ts): whatever reads
  /// what is kept leaves them out, though they may still be here.
  over: (place: Place) => number = () => 0;
  /// Hears that places which replies need are known in a channel that was
  /// read without them.
  linked: (place: Place, channel: number) => void = () => {};
  /// The channels being looked through for what names what (`link`), and
  /// those of them where a message kept meanwhile got a time.
  private linking = new Map<string, Promise<void>>();
  private linkAgain = new Set<string>();

  /// Whether the search index is kept up here (not in `adoptAll`'s copy).
  private live = true;

  private constructor(
    private db: Connection,
    private key: CryptoKey,
    /// The lock's generation this instance writes under (null: no lock).
    private generation: string | null,
    /// The sign-in whose messages these are (`SIGN_IN`).
    private signIn: string | undefined,
    private onStale: () => void,
    private limit: number,
    private index: SearchIndex,
    /// The key before, while messages are still sealed under it.
    private older: CryptoKey | null,
  ) {}

  static async open(
    key: CryptoKey,
    generation: string | null,
    signIn: string | undefined,
    onStale: () => void,
    limit = HISTORY_LIMIT,
    catchUp = true,
    older: CryptoKey | null = null,
  ): Promise<History> {
    const db = await openMessages();
    // Tabs of the key before write nothing from here on.
    if (older && generation) {
      await transaction(db, "readwrite", async (tx) => {
        tx.objectStore(META).put(generation, GENERATION);
      });
    }
    const index = new SearchIndex(
      await openSearch().catch((error: unknown) => {
        db.close();
        throw error;
      }),
      db,
      key,
      generation,
      signIn,
      older,
    );
    if (catchUp) index.catchUp();
    return new History(db, key, generation, signIn, onStale, limit, index, older);
  }

  /// Deletes every kept message, of every account this browser had, and
  /// their search index.
  static async erase(): Promise<void> {
    await everyOne([HISTORY_DB, SEARCH_DB].map(dropDatabase));
  }

  /// The kept messages of `places` that hold every word of `query` and
  /// that `shows`, as `SearchIndex.search` says, with those handed here
  /// and not yet in the index. `own` gives the matches among one's own
  /// messages still on their way, which go first. One leaves those as it is
  /// handed here, so `own` is asked together with what was handed until
  /// then: whenever one arrives, it is in one of the two.
  async search(
    places: SearchPlace[],
    query: string,
    limit: number,
    shows: (hit: SearchHit, m: KeptMessage) => boolean,
    own: () => SearchHit[] = () => [],
  ): Promise<SearchResult> {
    const over = new Map(places.map((p) => [p, this.over(p)]));
    // One indexed while the index is read is in both, and found once.
    const handed = new Set(this.unindexed);
    this.searching.add(handed);
    let found: SearchResult;
    try {
      found = await this.index.search(over, query, limit, shows);
    } finally {
      this.searching.delete(handed);
    }
    const waiting = own();
    const fresh = this.handedMatching(handed, over, terms(query), shows);
    const indexed = new Set(found.hits.map((h) => `${h.where}:${h.channel}:${h.id}`));
    const kept = [...fresh.filter((h) => !indexed.has(`${h.where}:${h.channel}:${h.id}`)), ...found.hits];
    kept.sort((a, b) => b.serverTime - a.serverTime || b.id - a.id);
    const hits = [...waiting, ...kept];
    return { ...found, hits: hits.slice(0, limit), capped: found.capped || hits.length > limit };
  }

  /// Those of `handed`, less those dropped or emptied after, that `search`
  /// would find.
  private handedMatching(
    handed: Set<Unwritten>,
    over: Map<SearchPlace, number>,
    wanted: string[],
    shows: (hit: SearchHit, m: KeptMessage) => boolean,
  ): SearchHit[] {
    if (wanted.length === 0 || handed.size === 0) return [];
    const places = [...over.keys()];
    const latest = new Map<string, { place: SearchPlace; keep: KeptMessage | null }>();
    for (const each of handed) {
      const place = places.find((p) => p.where === each.place.where && p.root === each.place.root);
      if (!place) continue;
      const channel = "keep" in each ? each.keep.channel : each.channel;
      if (!place.channels.includes(channel)) continue;
      const id = "keep" in each ? each.keep.id : "drop" in each ? each.drop : each.empty;
      latest.set(`${place.where}:${channel}:${id}`, { place, keep: "keep" in each ? each.keep : null });
    }
    return [...latest.values()].flatMap(({ place, keep }) => {
      if (!keep || isDue(keep, over.get(place)!) || !matches(wanted, messageWords(keep))) return [];
      const hit = hitOf(place.where, keep);
      return shows(hit, keep) ? [hit] : [];
    });
  }

  /// The time of the oldest message kept in `places`.
  async oldest(places: SearchPlace[]): Promise<number | null> {
    const firsts = await transaction(this.db, "readonly", (tx) =>
      Promise.all(
        places.flatMap(({ where, root, channels }) =>
          channels.map((channel) =>
            request<IDBCursorWithValue | null>(
              tx.objectStore(MESSAGES).openCursor(IDBKeyRange.bound([where, root, channel], [where, root, channel, []])),
            ).then((at) => (at?.value as Row | undefined)?.t ?? Infinity),
          ),
        ),
      ),
    );
    const time = Math.min(...firsts, Infinity);
    return time === Infinity ? null : time;
  }

  /// Seals every kept message again under `key` (from `previous`), for
  /// the lock `generation`; reads wait until it is done. Safe to repeat.
  /// `drops`: where there is no room, the oldest may go for the others.
  adopt(key: CryptoKey, generation: string, previous: CryptoKey, drops: boolean): Promise<void> {
    return this.run("seal kept messages again", async () => {
      this.key = key;
      this.generation = generation;
      // Until all of them are done, which may take until a later start.
      this.older = previous;
      await this.index.join(key, generation, previous);
      await transaction(this.db, "readwrite", async (tx) => {
        await this.checkSignIn(tx);
        tx.objectStore(META).put(generation, GENERATION);
      });
      await this.resealAll(previous, drops);
      this.older = null;
      // The index was sealed under the key before: it is made again.
      await this.index.reset(key, generation);
      if (this.live) this.index.catchUp();
    });
  }

  /// `adopt` for a store no tab has open yet (a re-keying a closed tab
  /// left unfinished).
  static async adoptAll(key: CryptoKey, generation: string, signIn: string | undefined, previous: CryptoKey, drops: boolean): Promise<void> {
    const history = await History.open(key, null, signIn, () => undefined, HISTORY_LIMIT, false);
    history.live = false;
    try {
      await history.claim();
      await history.adopt(key, generation, previous, drops);
    } finally {
      history.close();
    }
  }

  close() {
    this.end();
    this.db.close();
    this.index.close();
  }

  /// Resolves once what was asked for so far is done, or takes too long.
  idle(): Promise<unknown> {
    return inTime(this.work).catch(() => undefined);
  }

  /// What is wrong with the database: null where all of it can be read, and
  /// it can be written to. Throws where that can't be told.
  static async damageIn(): Promise<Damage | null> {
    let db: Connection;
    try {
      db = await openMessages().catch(async (error: unknown) => {
        if (!saysDamage(error)) throw error;
        await new Promise((resolve) => setTimeout(resolve, SHUT_AGAIN_MS));
        return openMessages();
      });
    } catch (error) {
      if (!saysDamage(error)) throw error;
      return "shut";
    }
    try {
      if (!db.has(MESSAGES, META)) return "shut";
      const whole =
        (await readOut(db, MESSAGES, null, RESCUE_ROWS, async () => true)) && (await readOut(db, META, null, RESCUE_NOTES, async () => true));
      if (!whole) return "torn";
      await transaction(db, "readwrite", async (tx) => {
        const row = { k: ["", "", 0, 0], t: 0, n: 0, iv: new Uint8Array(12), data: new ArrayBuffer(ROW_TRIED) } satisfies Row;
        await request(tx.objectStore(MESSAGES).put(row));
        await request(tx.objectStore(MESSAGES).delete(row.k));
      });
      return null;
    } catch (error) {
      if (!saysDamage(error)) throw error;
      return "torn";
    } finally {
      db.close();
    }
  }

  /// Gives `rows` and `files` what can still be read of the database, a part
  /// at a time; `files` answers whether to go on.
  static async readable(
    rows: (rows: Row[]) => Promise<void>,
    files: (files: { key: Key; index: number; of: KeptFile; sealed: Uint8Array }[]) => Promise<boolean>,
  ): Promise<void> {
    const db = await openMessages();
    try {
      await readOut<Row>(db, MESSAGES, null, RESCUE_ROWS, async (found) => {
        // One that doesn't open is taken along as it is, as `openRows` leaves it.
        const sound = found.map(([, row]) => row).filter((row) => Array.isArray(row?.k) && row.k.length === 4 && row.data && row.iv);
        if (sound.length > 0) await rows(sound.map((row) => ({ ...row, n: Number.isFinite(row.n) ? row.n : row.data.byteLength + 64 })));
        return true;
      });
      let some: Parameters<typeof files>[0] = [];
      let size = 0;
      let full = false;
      const give = async () => {
        const part = some;
        [some, size] = [[], 0];
        full = part.length > 0 && !(await files(part));
        return !full;
      };
      await readOut<KeptFile>(db, META, IDBKeyRange.bound([FILES], [FILES, []]), RESCUE_NOTES, async (found) => {
        for (const [key, of] of found) {
          const [, where, root, channel, id, index] = key as FileKey;
          const sealed = await soon(readAll<Uint8Array>(db, META, IDBKeyRange.only([FILE, where, root, channel, id, index]))).catch((error: unknown) => {
            if (!saysDamage(error)) throw error;
            return [];
          });
          if (!sealed[0]) continue;
          some.push({ key: [where, root, channel, id], index, of, sealed: sealed[0] });
          size += sealed[0].byteLength;
          if (size > RESCUE_BYTES && !(await give())) return false;
        }
        return true;
      });
      if (!full) await give();
    } finally {
      db.close();
    }
  }

  /// Puts back `part` of what a repair saved. What is here since stays.
  putBack(part: Rescued): Promise<void> {
    return this.run("put back messages", () =>
      transaction(this.db, "readwrite", async (tx) => {
        await this.checkGeneration(tx);
        const [store, meta] = [tx.objectStore(MESSAGES), tx.objectStore(META)];
        if ("files" in part) {
          for (const { key, index, of, sealed } of part.files) {
            const row = await request<Row | undefined>(store.get(key));
            if (!row || !sameBytes(row.iv, of.iv)) continue;
            meta.put(sealed, [FILE, ...key, index] satisfies FileKey);
            meta.put(of, [FILES, ...key, index] satisfies FileKey);
          }
          return;
        }
        let bytes = await bytesIn(meta);
        for (const row of part.rows) {
          if (await request(store.getKey(row.k))) continue;
          store.put(row);
          bytes += row.n;
          // What names what is looked for again as it is needed (`link`).
          await note(store, meta, row, []);
        }
        countBytes(meta, bytes);
        // The part itself is deleted next.
      }, "strict"),
    );
  }

  /// The places messages are kept of.
  places(): Promise<string[]> {
    return this.run("look where messages are of", () =>
      transaction(this.db, "readonly", async (tx) => {
        const found: string[] = [];
        for (;;) {
          const after = found.length > 0 ? IDBKeyRange.lowerBound([found[found.length - 1], []], true) : undefined;
          const next = await request<IDBCursor | null>(tx.objectStore(MESSAGES).openKeyCursor(after));
          if (!next) return found;
          found.push((next.key as Key)[0]);
        }
      }),
    );
  }
  /// Those of the messages at `place` that `judge` finds something to do
  /// with, and what; null for one that doesn't open.
  judged<T>(place: Place, judge: (channel: number, id: number, m: KeptMessage | null) => T | null): Promise<{ channel: number; id: number; m: KeptMessage | null; is: T }[]> {
    return this.run("look for deleted messages", async () => {
      const found: { channel: number; id: number; m: KeptMessage | null; is: T }[] = [];
      let after: IDBValidKey = [place.where, place.root];
      for (;;) {
        const rows: Row[] = await readAll<Row>(this.db, MESSAGES, IDBKeyRange.bound(after, [place.where, place.root, []], true), REKEY_BATCH);
        const opened = new Map((await openKeyed(this.key, rows, this.older)).map(({ k, message }) => [JSON.stringify(k), message]));
        for (const { k } of rows) {
          const m = opened.get(JSON.stringify(k)) ?? null;
          const is = judge(k[2], k[3], m);
          if (is !== null) found.push({ channel: k[2], id: k[3], m, is });
        }
        if (rows.length < REKEY_BATCH) return found;
        after = rows[rows.length - 1].k;
      }
    });
  }

  private async resealAll(previous: CryptoKey, drops: boolean): Promise<void> {
    let after: Row["k"] | null = null;
    for (;;) {
      const rows: Row[] = [];
      await transaction(this.db, "readonly", async (tx) => {
        const range = after ? IDBKeyRange.lowerBound(after, true) : undefined;
        let cursor = await request<IDBCursorWithValue | null>(tx.objectStore(MESSAGES).openCursor(range));
        while (cursor && rows.length < REKEY_BATCH) {
          rows.push(cursor.value as Row);
          cursor.continue();
          cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
        }
      });
      if (rows.length === 0) return;
      const redone: { was: Uint8Array; row: Row }[] = [];
      for (const row of rows) {
        if (await unseal(this.key, row, row.k).then(() => true, () => false)) continue;
        try {
          const message = await unseal<KeptMessage>(previous, row, row.k);
          redone.push({ was: row.iv, row: { ...row, ...(await seal(this.key, message, row.k)) } });
        } catch {
          // Opens under neither key: left, as reading leaves it out.
        }
      }
      const put = () =>
        transaction(this.db, "readwrite", async (tx) => {
          await this.checkGeneration(tx);
          const store = tx.objectStore(MESSAGES);
          for (const { was, row } of redone) {
            // Only where the row still holds what was read: one kept anew
            // meanwhile is already under the new key.
            const now = await request<Row | undefined>(store.get(row.k));
            if (now && sameBytes(now.iv, was)) store.put(row);
          }
          // The key before is forgotten next.
        }, "strict");
      for (;;) {
        try {
          await put();
          break;
        } catch (error) {
          if (!isFull(error)) throw error;
          // Pictures can be fetched again, messages can't.
          if (await this.dropFiles()) continue;
          // The browser's quota reached: the oldest tenth goes, as when
          // keeping messages, and the batch is tried once more. Once for each
          // new key: on a full disk, each start would cost another tenth.
          if (!drops || !(await this.mayDrop())) throw error;
          await this.dropOldestTenth();
        }
      }
      after = rows[rows.length - 1].k;
    }
  }

  /// Whether the oldest may go for this generation's key, which is then
  /// noted.
  private mayDrop(): Promise<boolean> {
    return transaction(this.db, "readwrite", async (tx) => {
      const meta = tx.objectStore(META);
      if ((await request<string | undefined>(meta.get(DROPPED))) === this.generation) return false;
      meta.put(this.generation, DROPPED);
      return true;
    });
  }

  /// Records the sign-in as the one these messages are of, and this
  /// instance's generation where a database made after the lock (kept history
  /// was off, or it was lost) has none.
  claim(): Promise<void> {
    return transaction(this.db, "readwrite", async (tx) => {
      const meta = tx.objectStore(META);
      const [kept, signIn] = await Promise.all([
        request<string | undefined>(meta.get(GENERATION)),
        request<string | undefined>(meta.get(SIGN_IN)),
      ]);
      if (kept === undefined && this.generation !== null) meta.put(this.generation, GENERATION);
      // Another version wrote since.
      const [bytes, was] = await Promise.all([request<unknown>(meta.get(BYTES)), request<unknown>(meta.get(NOTED))]);
      if (bytes !== was) meta.delete(IDBKeyRange.bound([TIMED], [TIMED, []]));
      if (signIn !== this.signIn && this.signIn !== undefined) meta.put(this.signIn, SIGN_IN);
    });
  }

  /// Throws `StaleKey` when another tab set a lock, or signed out or in,
  /// after this one opened.
  private async checkGeneration(tx: IDBTransaction): Promise<void> {
    await this.checkSignIn(tx);
    const kept = (await request<string | undefined>(tx.objectStore(META).get(GENERATION))) ?? null;
    if (kept !== this.generation) throw new StaleKey();
  }

  private async checkSignIn(tx: IDBTransaction): Promise<void> {
    if ((await request<string | undefined>(tx.objectStore(META).get(SIGN_IN))) !== this.signIn) throw new StaleKey();
  }

  /// Keeps `message` (replacing any kept under its id), with the others
  /// kept in the same task, in one write.
  keep(place: Place, message: KeptMessage) {
    this.hand([{ place, keep: message }]);
  }

  /// What is handed over and not written yet, to be saved with the account
  /// that counts it as received.
  unwritten(): Unwritten[] {
    const all = [...this.unkept.keys()];
    if (this.failures < FAILING) return all;
    let left = UNWRITTEN_MAX;
    const first = all.findLastIndex((each) => (left -= this.unkept.get(each)!) < 0);
    return all.slice(first + 1);
  }

  /// Resolves once what is not written yet is little enough to be saved
  /// with the account, or won't soon be less.
  async room(): Promise<void> {
    const until = Date.now() + ROOM_WAIT_MS;
    const size = () => [...this.unkept.values()].reduce((sum, n) => sum + n, 0);
    while (this.failures === 0 && Date.now() < until && size() > UNWRITTEN_MAX) {
      await new Promise<void>((resolve) => {
        this.moved.push(resolve);
        setTimeout(resolve, until - Date.now());
      });
    }
  }

  /// `kept`: already where the next start finds them.
  hand(all: Unwritten[], kept = false) {
    for (const each of all) {
      this.unkept.set(each, weight(each));
      this.unindexed.add(each);
      for (const handed of this.searching) handed.add(each);
      this.queue(each);
    }
    if (!kept && all.length > 0) this.handed(all);
  }

  /// Stops trying: the history is deleted.
  end() {
    this.ended = true;
    if (this.again) clearTimeout(this.again);
  }

  private queue(each: Unwritten) {
    if (this.failed.length > 0) this.failed.push(each);
    else if ("keep" in each) {
      // One removed before it is kept again must go first.
      const again = this.removing?.some((r) => removes(r) === each.keep.id && r.channel === each.keep.channel && r.place.where === each.place.where);
      if (this.keeping && !again) {
        this.keeping.push(each);
        return;
      }
      const all = [each];
      [this.keeping, this.removing] = [all, null];
      const take = () => {
        if (this.keeping === all) this.keeping = null;
        return all;
      };
      this.write("keep messages", take, (all) => this.keepNow(all));
    } else if (this.removing) this.removing.push(each);
    else {
      const all = [each];
      this.removing = all;
      const take = () => {
        if (this.removing === all) this.removing = null;
        return all;
      };
      this.write("remove deleted messages", take, (all) => this.removeNow(all));
    }
  }

  /// Has `act` write what `take` gives, in its turn; `act` answers what is
  /// left to do once that is written.
  private write<T extends Unwritten>(what: string, take: () => T[], act: (all: T[]) => Promise<() => Promise<void>>) {
    this.run(what, async () => {
      const all = take();
      if (this.failed.length > 0) {
        this.waitBehind(all);
        return;
      }
      let rest: () => Promise<void>;
      try {
        rest = await act(all);
      } catch (error) {
        // Another tab set a lock: this one starts again, from what was
        // saved with the account.
        if (!(error instanceof StaleKey)) this.tryAgain(all);
        throw error;
      }
      for (const each of all) this.unkept.delete(each);
      for (const resolve of this.moved.splice(0)) resolve();
      if (this.failures > 0) {
        this.failures = 0;
        this.failing(false);
      }
      if (this.unkept.size === 0) void this.follow();
      try {
        await rest();
      } finally {
        for (const each of all) this.unindexed.delete(each);
      }
    }).catch(() => undefined);
  }

  /// Puts `all` among those that couldn't be written, in the order they were
  /// handed over, less what `forget` took out meanwhile.
  private waitBehind(all: Unwritten[]) {
    const failed = new Set([...this.failed, ...all]);
    this.failed = [...this.unkept.keys()].filter((each) => failed.has(each));
  }

  private tryAgain(all: Unwritten[]) {
    this.waitBehind(all);
    if (this.ended || this.failed.length === 0) return;
    const [first, most] = KEEP_AGAIN_MS;
    if (this.again) clearTimeout(this.again);
    this.again = setTimeout(() => this.tryNow(), Math.min(first * 2 ** this.failures, most));
    this.failures += 1;
    for (const resolve of this.moved.splice(0)) resolve();
    if (this.failures === FAILING) this.failing(true);
  }

  /// Tries again what couldn't be written, sooner than by itself.
  tryNow() {
    if (this.again) clearTimeout(this.again);
    this.again = null;
    if (this.ended) return;
    for (const each of this.failed.splice(0)) this.queue(each);
  }

  async follow() {
    await this.carry().catch((error: unknown) => {
      console.error("moose: what was saved with the account didn't follow what is kept:", error);
    });
  }

  private async keepNow(all: Keeping[]): Promise<() => Promise<void>> {
    const batch = all.map(({ place, keep: message }) => ({
      row: { k: [place.where, place.root, message.channel, message.id] as Key, t: filedAt(message.serverTime) },
      message,
    }));
    // One kept again has its time from when this device first had it.
    for (const each of batch) {
      const { k } = each.row;
      if (!each.message.disappearsAfter) continue;
      const [was] = await openRows(this.key, await readAll<Row>(this.db, MESSAGES, IDBKeyRange.only(k)), this.older);
      if (was?.received === undefined || was.sender !== each.message.sender || was.ref !== each.message.ref) continue;
      each.message = { ...each.message, received: Math.min(was.received, each.message.received ?? Infinity) };
    }
    // An edit is kept on the message it edits too, as the text it now
    // shows, so search finds the message by what it says now.
    for (const { row, message } of [...batch]) {
      if (!message.edit) continue;
      const k: Key = [row.k[0], row.k[1], row.k[2], message.edit.target];
      const same = batch.find((b) => b.row.k[2] === k[2] && b.row.k[3] === k[3] && b.row.k[0] === k[0] && b.row.k[1] === k[1]);
      // One that doesn't open is skipped by openRows and left as kept.
      const stored = await readAll<Row>(this.db, MESSAGES, IDBKeyRange.only(k));
      const target = same?.message ?? (await openRows(this.key, stored, this.older))[0];
      if (!target || !edits(message, target)) continue;
      const shown = { text: message.text, by: message.id };
      if (same) same.message = { ...same.message, shown };
      else batch.push({ row: { k, t: filedAt(target.serverTime) }, message: { ...target, shown } });
    }
    const rows: Writing[] = await Promise.all(
      batch.map(async ({ row, message }) => {
        const sealed = await seal(this.key, message, row.k);
        // The sealed text, and about what its key and fields take.
        return { ...row, ...sealed, n: sealed.data.byteLength + 64, ...noted(message), links: linksOf(message), bare: !message.attachments?.length };
      }),
    );
    const { replaced, dropped } = await this.put(rows);
    return async () => {
      await this.index.added(batch.map(({ row, message }) => ({ k: row.k, message, replaced: replaced.has(JSON.stringify(row.k)) })));
      await this.index.removed(dropped);
    };
  }

  /// Drops the kept message `id` of `channel`: one deleted for everyone.
  drop(place: Place, channel: number, id: number) {
    this.hand([{ place, channel, drop: id, answers: false }]);
  }

  /// Drops the kept message `id` of `channel` and the kept edits and
  /// reactions naming it (by id and ref): its edits hold its newer text.
  dropAnswered(place: Place, channel: number, id: number) {
    this.hand([{ place, channel, drop: id, answers: true }]);
  }

  /// Leaves of the kept message `id` only its place (`emptied`), and drops
  /// the kept edits and reactions naming it, when `sender` sent it and
  /// `ref` is its own; `done` hears whether it was so kept.
  empty(place: Place, channel: number, id: number, sender: string, ref: string, hidden: boolean, done: (kept: boolean) => void) {
    const each: Emptying = { place, channel, empty: id, sender, ref, hidden };
    this.emptying.set(each, done);
    this.hand([each]);
  }

  /// Does what `all` say, in their order and in one write: after a long time
  /// away there may be thousands, and each write waits for the disk.
  private async removeNow(all: Removing[]): Promise<() => Promise<void>> {
    await this.follow();
    const channels = new Map<string, Removing[]>();
    for (const each of all) {
      const name = channelName(each.place, each.channel);
      const its = channels.get(name);
      if (its) its.push(each);
      else channels.set(name, [each]);
    }
    const gone: Key[] = [];
    const left: { k: Key; message: KeptMessage }[] = [];
    const told: (() => void)[] = [];
    for (const its of channels.values()) {
      const [{ place, channel }] = its;
      const at = (id: number): Key => [place.where, place.root, channel, id];
      const kept = await this.found(place, channel, [...new Set(its.map(removes))]);
      const going = new Set<number>();
      const emptying = new Set<number>();
      /// The ref of each whose edits and reactions go too. Where the message
      /// itself has aged out, anything naming its id goes: a row whose ref
      /// matches no kept message is never shown.
      const naming = new Map<number, string | undefined>();
      for (const each of its) {
        const id = removes(each);
        const m = kept.get(id);
        if ("drop" in each) {
          if (each.answers) naming.set(id, m?.ref ?? naming.get(id));
          going.add(id);
          kept.delete(id);
          continue;
        }
        const is = m?.sender === each.sender && m.ref === each.ref;
        told.push(() => this.emptying.get(each)?.(is));
        if (!is || (m.deleted && (m.hidden ?? false) === each.hidden)) continue;
        naming.set(id, each.ref);
        emptying.add(id);
        kept.set(id, emptied(m, each.hidden));
      }
      // Edits and reactions come after the message they name.
      let after: Key | null = naming.size > 0 ? at([...naming.keys()].reduce((least, id) => Math.min(least, id))) : null;
      while (after) {
        const rows: Row[] = await readAll<Row>(this.db, MESSAGES, IDBKeyRange.bound(after, at(Infinity), true), REKEY_BATCH);
        for (const m of await this.open(rows)) {
          const target = m.edit?.target ?? m.reaction?.target;
          if (target === undefined || !naming.has(target)) continue;
          const ref = naming.get(target);
          if (ref === undefined || m.targetRef === ref) going.add(m.id);
        }
        after = rows.length < REKEY_BATCH ? null : rows[rows.length - 1].k;
      }
      for (const id of going) gone.push(at(id));
      for (const id of emptying) if (!going.has(id)) left.push({ k: at(id), message: kept.get(id)! });
    }
    const rows = await Promise.all(
      left.map(async ({ k, message }): Promise<Writing> => {
        const sealed = await seal(this.key, message, k);
        return { k, t: filedAt(message.serverTime), ...sealed, n: sealed.data.byteLength + 64, ...noted(message), bare: true };
      }),
    );
    const { dropped } = rows.length + gone.length > 0 ? await this.put(rows, gone) : { dropped: [] };
    return async () => {
      for (const tell of told) tell();
      await this.index.added(left.map((each) => ({ ...each, replaced: true })));
      await this.index.removed([...gone, ...dropped]);
    };
  }

  /// The messages `ids` of `channel` kept at `place`, by id.
  private async found(place: Place, channel: number, ids: number[]): Promise<Map<number, KeptMessage>> {
    const found = new Map<number, KeptMessage>();
    for (let i = 0; i < ids.length; i += REKEY_BATCH) {
      const rows = await transaction(this.db, "readonly", (tx) =>
        Promise.all(ids.slice(i, i + REKEY_BATCH).map((id) => request<Row | undefined>(tx.objectStore(MESSAGES).get([place.where, place.root, channel, id])))),
      );
      for (const m of await this.open(rows.filter((row) => row !== undefined))) found.set(m.id, m);
    }
    return found;
  }

  /// Deletes the messages of `places` that disappear and are due by the time
  /// given for each (expiry.ts), with their edits and reactions, leaving
  /// the place of one that replies need. `went` hears of each part as it is
  /// done.
  async expire(places: (Place & { until: number })[], went: (part: Expired) => void): Promise<void> {
    const until = new Map(places.map((p) => [JSON.stringify([p.where, p.root]), p.until]));
    const most = Math.max(0, ...until.values());
    const due = await this.run("look for messages that are due", async () => {
      await this.follow();
      return transaction(this.db, "readonly", (tx) => dueKeys(tx, most));
    });
    const channels = new Map<string, { place: Place; channel: number; until: number; due: DueKey[] }>();
    for (const key of due) {
      const [, at, where, root, channel] = key;
      const upTo = until.get(JSON.stringify([where, root]));
      if (upTo === undefined || at > upTo) continue;
      const name = JSON.stringify([where, root, channel]);
      const of = channels.get(name) ?? { place: { where, root }, channel, until: upTo, due: [] };
      of.due.push(key);
      channels.set(name, of);
    }
    for (const { place, channel, until, due } of channels.values()) {
      await this.link(place, channel);
      const part = async (keys: DueKey[], strays: number[]): Promise<KeptMessage | null> => {
        for (let tries = 1; ; tries += 1) {
          const { expired, newest, again } = await this.run("delete messages that are due", () => this.expireIn(place, channel, until, keys, strays));
          if (expired.gone.length + expired.left.length > 0) went(expired);
          if (!again || tries === SWEEP_TRIES) return newest;
        }
      };
      let last: KeptMessage | null = null;
      for (let i = 0; i < due.length; i += SWEPT) {
        const newest = await part(due.slice(i, i + SWEPT), []);
        if (newest && newest.id > (last?.id ?? -1)) last = newest;
      }
      const newest = last;
      const rest = newest ? await this.run("look for edits of messages that went", () => this.straysOf(place, channel, newest)) : [];
      for (let i = 0; i < rest.length; i += SWEPT) await part([], rest.slice(i, i + SWEPT));
    }
  }

  /// Deletes those of `due` that are, and `others`. `newest`: the newest
  /// message among them. `again`: some changed here meanwhile, and are left.
  private async expireIn(
    place: Place,
    channel: number,
    until: number,
    due: DueKey[],
    others: number[],
  ): Promise<{ expired: Expired; newest: KeptMessage | null; again: boolean }> {
    const at = (id: number): Key => [place.where, place.root, channel, id];
    const key = ([kind, named, by]: Link, id: number): LinkKey => [kind, place.where, place.root, channel, named, by ?? id];
    const was = new Map<number, Row>();
    const get = async (ids: Iterable<number>) => {
      const rows = await transaction(this.db, "readonly", (tx) =>
        Promise.all([...ids].map((id) => request<Row | undefined>(tx.objectStore(MESSAGES).get(at(id))))),
      );
      const found = rows.filter((r) => r !== undefined);
      for (const row of found) was.set(row.k[3], row);
      return this.open(found);
    };
    const ids = new Set(due.map((key) => key[5]));
    const over = (await get(ids)).filter((m) => isDue(m, until));
    // The place of one that disappeared before may be needed no more, and
    // fewer of the replies counted at one are left.
    const named = await get(new Set(over.flatMap(linksOf).map(([, id]) => id).filter((id) => !ids.has(id))));
    const own = new Set([...over, ...named.filter((m) => m.disappeared)].map((m) => m.id));
    const naming = new Map<number, Set<number>>();
    await transaction(this.db, "readonly", (tx) =>
      Promise.all([...own].map(async (id) => naming.set(id, new Set((await linksTo(tx, at(id))).map((l) => l[5]))))),
    );
    const list = [...over, ...named];
    const have = new Set(list.map((m) => m.id));
    list.push(...(await get(new Set([...naming.values()].flatMap((s) => [...s]).filter((id) => id !== 0 && !have.has(id))))));
    const { gone, emptied: places, fewer } = sweep(list, until, (id) => own.has(id));
    const more = await get(others);
    for (const m of more) gone.add(m.id);
    const byId = new Map([...list, ...more].map((m) => [m.id, m]));
    const stay = await Promise.all(
      [...new Set([...places, ...fewer.keys()])]
        .filter((id) => !gone.has(id))
        .map(async (id) => {
          const m = byId.get(id)!;
          const counted = m.replies ? { ...m, replies: Math.max(0, m.replies - (fewer.get(id) ?? 0)) } : m;
          const message = places.has(id) ? disappeared(counted) : counted;
          const sealed = await seal(this.key, message, at(id));
          return { id, message, row: { k: at(id), t: filedAt(m.serverTime), ...sealed, n: sealed.data.byteLength + 64, ...noted(message) } as Row };
        }),
    );
    const expired: Expired = { ...place, channel, gone: [], left: [] };
    /// Changed since they were read.
    const moved = new Set<number>();
    await transaction(this.db, "readwrite", async (tx) => {
      await this.checkGeneration(tx);
      const [store, meta] = [tx.objectStore(MESSAGES), tx.objectStore(META)];
      let bytes = await bytesIn(meta);
      /// The row of `id`, where it is still as read: another tab may have
      /// deleted it, or kept it or a reply to it since.
      const still = async (id: number) => {
        const row = await request<Row | undefined>(store.get(at(id)));
        if (!row) return undefined;
        const links = gone.has(id) && naming.has(id) ? await linksTo(tx, at(id)) : [];
        if (sameBytes(row.iv, was.get(id)!.iv) && links.every((l) => naming.get(id)!.has(l[5]))) return row;
        moved.add(id);
        return undefined;
      };
      for (const id of gone) {
        const row = await still(id);
        if (!row) continue;
        bytes -= row.n;
        store.delete(row.k);
        if (row.due !== undefined) meta.delete([DUE, row.due, ...row.k]);
        for (const link of linksOf(byId.get(id)!)) meta.delete(key(link, id));
        for (const kind of [NAMES, ANSWERS, FILE, FILES]) meta.delete(linkRange(kind, row.k));
        expired.gone.push(id);
      }
      for (const { id, message, row } of stay) {
        const old = await still(id);
        if (!old) continue;
        bytes += row.n - old.n;
        store.put(row);
        if (!message.replies) meta.delete(key([ANSWERS, id, 0], id));
        if (places.has(id)) for (const kind of [FILE, FILES]) meta.delete(linkRange(kind, row.k));
        if (places.has(id)) expired.left.push(message);
      }
      // Not of one that is still there: it changed, or didn't open now.
      for (const key of due) {
        const row = await request<Row | undefined>(store.get(at(key[5])));
        if (row?.due !== key[1] && !moved.has(key[5])) meta.delete(key);
      }
      countBytes(meta, bytes);
    });
    // Made again from what is kept now, without the words of either.
    await this.index.removed([...expired.gone, ...expired.left.map((m) => m.id)].map(at));
    const newest = over.reduce<KeptMessage | null>((last, m) => (changes(m) === undefined && m.id > (last?.id ?? -1) ? m : last), null);
    return { expired, newest, again: moved.size > 0 };
  }

  /// The edits and reactions of `channel` that are over with `last` and
  /// whose message isn't here (`strays`).
  private async straysOf(place: Place, channel: number, last: KeptMessage): Promise<number[]> {
    const at: Key = [place.where, place.root, channel, last.id];
    const rows = await transaction(this.db, "readonly", async (tx) => {
      const store = tx.objectStore(MESSAGES);
      const links = await request<LinkKey[]>(tx.objectStore(META).getAllKeys(IDBKeyRange.bound([NAMES, ...at.slice(0, 3)], [NAMES, ...at])));
      const named = [...new Set(links.map((l) => l[4]))];
      const there = await Promise.all(named.map((id) => request<Key | undefined>(store.getKey([place.where, place.root, channel, id]))));
      const missing = new Set(named.filter((_, i) => !there[i]));
      return Promise.all(
        links.filter((l) => missing.has(l[4])).map((l) => request<Row | undefined>(store.get([place.where, place.root, channel, l[5]]))),
      );
    });
    return strays(await this.open(rows.filter((r) => r !== undefined)), last).map((m) => m.id);
  }

  /// Notes what names what in `channel`, unless that is noted: an app from
  /// before messages disappeared may have kept some of it since. It wrote no
  /// time either beside a message it kept again. In parts, each in its turn;
  /// `from`: after which message, where that is known.
  private link(place: Place, channel: number, from: number | null = null): Promise<void> {
    const name = channelName(place, channel);
    const under = this.linking.get(name);
    if (under) return under;
    const linking = (async () => {
      let after = from ?? (await this.run("look for replies", () => this.unlinked(place, channel)));
      while (after !== null && !this.ended) {
        const from: number = after;
        after = await this.run("look for replies", () => this.linkPart(place, channel, from));
      }
    })().finally(() => this.linking.delete(name));
    this.linking.set(name, linking);
    return linking;
  }

  /// After which message of `channel` there may be some that name one which
  /// disappears and aren't noted; null where all are.
  private unlinked(place: Place, channel: number): Promise<number | null> {
    this.linkAgain.delete(channelName(place, channel));
    return transaction(this.db, "readonly", async (tx) => {
      const meta = tx.objectStore(META);
      const [bytes, was, linked] = await Promise.all([BYTES, NOTED, [LINKED, place.where, place.root, channel]].map((k) => request<unknown>(meta.get(k))));
      if (linked && bytes === was) return null;
      // What names a message that disappears comes after it.
      const ids = (await dueKeys(tx, Infinity)).filter((k) => k[2] === place.where && k[3] === place.root && k[4] === channel).map((k) => k[5]);
      return ids.length > 0 ? ids.reduce((least, id) => Math.min(least, id)) - 1 : null;
    });
  }

  /// One part of `link`, after message `from`; answers where the next begins.
  private async linkPart(place: Place, channel: number, from: number): Promise<number | null> {
    const at = (id: number): Key => [place.where, place.root, channel, id];
    const rows = await readAll<Row>(this.db, MESSAGES, IDBKeyRange.bound(at(from), at(Infinity), true), LOOKED);
    const messages = await this.open(rows);
    const iv = new Map(rows.map((row) => [row.k[3], row.iv]));
    const more = rows.length === LOOKED;
    // One kept meanwhile has a time now, and what names it lies behind.
    const again = !more && this.linkAgain.has(channelName(place, channel));
    await transaction(this.db, "readwrite", async (tx) => {
      await this.checkGeneration(tx);
      const [store, meta] = [tx.objectStore(MESSAGES), tx.objectStore(META)];
      for (const m of messages) {
        const row = await request<Row | undefined>(store.get(at(m.id)));
        if (!row || !sameBytes(row.iv, iv.get(m.id)!)) continue;
        const say = noted(m);
        if (row.due !== say.due || row.left !== say.left) store.put({ ...row, ...say });
        await note(store, meta, { ...row, ...say }, linksOf(m));
      }
      if (more || again) return;
      countBytes(meta, await bytesIn(meta));
      meta.put(true, [LINKED, place.where, place.root, channel]);
    });
    return more ? rows[rows.length - 1].k[3] : again ? this.unlinked(place, channel) : null;
  }

  /// Whether messages of `place` are kept that are over after `from`, up to
  /// `to`.
  keepsOver(place: Place, from: number, to: number): Promise<boolean> {
    return this.run("look for messages that are over", () =>
      transaction(this.db, "readonly", async (tx) => (await dueKeys(tx, to)).some((k) => k[1] > from && k[2] === place.where && k[3] === place.root)),
    );
  }

  /// As a read begins: notes what names what in the channels at `place`, or
  /// in one, that have messages which are over, so that none is read without
  /// the place it belongs to. What takes more than one part goes on beside
  /// the reading, which shows nothing of what is over until then: once all is
  /// noted, `linked` hears of it.
  private async linkOver(place: Place, channel?: number): Promise<void> {
    const until = this.over(place);
    const due = await transaction(this.db, "readonly", (tx) => dueKeys(tx, until));
    const channels = new Set(due.filter((k) => k[2] === place.where && k[3] === place.root && (channel === undefined || k[4] === channel)).map((k) => k[4]));
    let looked = false;
    try {
      for (const of of channels) {
        if (this.linking.has(channelName(place, of))) continue;
        let after = await this.unlinked(place, of);
        if (after !== null && !looked) {
          looked = true;
          after = await this.linkPart(place, of, after);
        }
        if (after === null) continue;
        void this.link(place, of, after).then(
          () => this.ended || this.linked(place, of),
          // Said by `run`; the next read tries again.
          () => undefined,
        );
      }
    } catch (error) {
      if (error instanceof StaleKey) throw error;
      // The disk is full, say: what is there can still be read.
      console.error("moose: couldn't look for replies kept on this device:", error);
    }
  }

  /// What is over and still kept of the channels at `place`, or of one.
  private async hidden(tx: IDBTransaction, place: Place, channel?: number): Promise<Map<number, Hidden>> {
    const found = new Map<number, Hidden>();
    const naming = async (kind: typeof NAMES | typeof ANSWERS, of: number) => {
      const from = [kind, place.where, place.root, of];
      return request<LinkKey[]>(tx.objectStore(META).getAllKeys(IDBKeyRange.bound(from, [...from, []])));
    };
    for (const [, , where, root, of, id] of await dueKeys(tx, this.over(place))) {
      if (where !== place.where || root !== place.root || (channel !== undefined && of !== channel)) continue;
      const hidden = found.get(of) ?? { gone: new Set(), places: new Set() };
      hidden.gone.add(id);
      found.set(of, hidden);
    }
    for (const [of, { gone, places }] of found) {
      // An edit says what its message did, with a time of its own or none (as
      // a version that knows no times kept it).
      const changing = (await naming(NAMES, of)).filter((l) => gone.has(l[4])).map((l) => l[5]);
      const links = await naming(ANSWERS, of);
      const store = tx.objectStore(MESSAGES);
      const wanted = links.filter((l) => gone.has(l[4]) && !gone.has(l[5]));
      const there = await Promise.all(wanted.map((l) => l[5] === 0 || request<Key | undefined>(store.getKey([place.where, place.root, of, l[5]]))));
      wanted.forEach((l, i) => there[i] && places.add(l[4]));
      for (const id of places) gone.delete(id);
      for (const id of changing) gone.add(id);
    }
    return found;
  }

  /// The rows of `range`, within one channel: up to `count` from its start,
  /// or its end where `last`, less what is `hidden`, and whether there are
  /// more.
  private async within(tx: IDBTransaction, range: IDBKeyRange, count: number, last: boolean, hidden: Hidden): Promise<{ rows: Row[]; more: boolean }> {
    const store = tx.objectStore(MESSAGES);
    const keys = (await request<Key[]>(store.getAllKeys(range))).filter((k) => !hidden.gone.has(k[3]));
    const taken = last ? keys.slice(-count) : keys.slice(0, count);
    const rows = await Promise.all(taken.map((k) => request<Row>(store.get(k))));
    return { rows, more: keys.length > count };
  }

  /// The last `count` rows of `range`, and whether it has more. All at once,
  /// as a cursor asks the browser for each row anew: seconds at the start of
  /// a slow device in a hundred channels.
  private async last(tx: IDBTransaction, range: IDBKeyRange, count: number): Promise<{ rows: Row[]; more: boolean }> {
    const store = tx.objectStore(MESSAGES);
    let before = await request<IDBCursor | null>(store.openKeyCursor(range, "prev"));
    if (before) {
      before.advance(count);
      before = await request<IDBCursor | null>(before.request as IDBRequest);
    }
    const rows = await request<Row[]>(store.getAll(before ? IDBKeyRange.bound(before.key, range.upper, true, range.upperOpen) : range));
    return { rows, more: before !== null };
  }

  /// As `open`, of one that is over only its place.
  private async shown(rows: Row[], hidden: Map<number, Hidden>): Promise<KeptMessage[]> {
    return (await this.open(rows)).map((m) => (hidden.get(m.channel)?.places.has(m.id) ? disappeared(m) : m));
  }

  /// Drops every message kept for `where`, under any root.
  forget(where: string) {
    // What comes of it later isn't forgotten.
    [this.keeping, this.removing] = [null, null];
    for (const each of this.unkept.keys()) if (each.place.where === where) this.unkept.delete(each);
    for (const all of [this.unindexed, ...this.searching]) for (const each of all) if (each.place.where === where) all.delete(each);
    this.failed = this.failed.filter((each) => this.unkept.has(each));
    this.run("forget messages", async () => {
      await this.follow();
      await this.remove(IDBKeyRange.bound([where], [where, []]));
      await transaction(this.db, "readwrite", async (tx) => {
        await this.checkGeneration(tx);
        const meta = tx.objectStore(META);
        const due = await request<DueKey[]>(meta.getAllKeys(IDBKeyRange.bound([DUE], [DUE, []])));
        for (const key of due) if (key[2] === where) meta.delete(key);
        for (const kind of [NAMES, ANSWERS, LINKED, TIMED]) meta.delete(IDBKeyRange.bound([kind, where], [kind, where, []]));
      });
      await this.index.forget(where);
    }).catch(() => undefined); // `run` says so
  }

  /// Drops every message: another account's, before one made here, which
  /// goes on under `signIn`.
  clear(signIn: string | undefined): Promise<void> {
    [this.keeping, this.removing] = [null, null];
    this.unkept.clear();
    for (const all of [this.unindexed, ...this.searching]) all.clear();
    this.failed = [];
    return this.run("forget every message", async () => {
      await this.follow();
      await transaction(this.db, "readwrite", async (tx) => {
        const meta = tx.objectStore(META);
        tx.objectStore(MESSAGES).clear();
        countBytes(meta, 0);
        for (const kind of [DUE, NAMES, ANSWERS, LINKED, TIMED, FILE, FILES]) meta.delete(IDBKeyRange.bound([kind], [kind, []]));
        meta.put(signIn, SIGN_IN);
        // It may name a lock that went with that account.
        if (this.generation === null) meta.delete(GENERATION);
        else meta.put(this.generation, GENERATION);
        // That they are still to go is forgotten next.
      }, "strict");
      this.signIn = signIn;
      await this.index.clear(signIn);
    });
  }

  /// The newest `count` messages of each channel kept at `place`, and the
  /// channels that keep more before them.
  newest(place: Place, count: number): Promise<{ messages: KeptMessage[]; earlier: number[] }> {
    return this.run("read messages", async () => {
      const range = IDBKeyRange.bound([place.where, place.root], [place.where, place.root, []]);
      await this.linkOver(place);
      const { pages, hidden } = await transaction(this.db, "readonly", async (tx) => {
        const hidden = await this.hidden(tx, place);
        const reading: Promise<{ channel: number; rows: Row[]; more: boolean }>[] = [];
        // From the last key of one channel to the last of the one before.
        let cursor = await request<IDBCursor | null>(tx.objectStore(MESSAGES).openKeyCursor(range, "prev"));
        while (cursor) {
          const channel = (cursor.key as Key)[2];
          const from = [place.where, place.root, channel];
          const its = hidden.get(channel);
          const all = IDBKeyRange.bound(from, [...from, Infinity]);
          const page = (its ? this.within(tx, all, count, true, its) : this.last(tx, all, count)).then((read) => ({ channel, ...read }));
          // Said by the transaction, which it ends.
          page.catch(() => undefined);
          reading.push(page);
          cursor.continue([...from, -Infinity]);
          cursor = await request<IDBCursor | null>(cursor.request as IDBRequest);
        }
        return { pages: await Promise.all(reading), hidden };
      });
      const rows = pages.flatMap((p) => p.rows);
      const earlier = pages.filter((p) => p.more).map((p) => p.channel);
      return { messages: await this.shown(rows, hidden), earlier };
    });
  }

  /// Up to `count` messages of `channel` kept at `place` before message
  /// `before`, and whether more are kept before those.
  earlier(place: Place, channel: number, before: number, count: number): Promise<{ messages: KeptMessage[]; more: boolean }> {
    return this.run("read messages", async () => {
      const range = IDBKeyRange.bound([place.where, place.root, channel], [place.where, place.root, channel, before], false, true);
      await this.linkOver(place, channel);
      const { rows, more, hidden } = await transaction(this.db, "readonly", async (tx) => {
        const hidden = await this.hidden(tx, place, channel);
        const its = hidden.get(channel);
        if (its) return { ...(await this.within(tx, range, count, true, its)), hidden };
        return { ...(await this.last(tx, range, count)), hidden };
      });
      return { messages: await this.shown(rows, hidden), more };
    });
  }

  /// The messages of `channel` kept at `place` from message `from` to
  /// before message `before`, oldest first, when there are at most
  /// `count` of them; null when there are more.
  between(place: Place, channel: number, from: number, before: number, count: number): Promise<KeptMessage[] | null> {
    return this.run("read messages", async () => {
      const range = IDBKeyRange.bound([place.where, place.root, channel, from], [place.where, place.root, channel, before], false, true);
      const { messages, more } = await this.first(place, channel, range, count);
      return more ? null : messages;
    });
  }

  /// Up to `count` messages of `channel` kept at `place` after message
  /// `after` and before message `before`, oldest first, and whether more
  /// are kept between those and `before`.
  later(place: Place, channel: number, after: number, before: number, count: number): Promise<{ messages: KeptMessage[]; more: boolean }> {
    return this.run("read messages", async () => {
      if (after + 1 >= before) return { messages: [], more: false };
      const range = IDBKeyRange.bound([place.where, place.root, channel, after], [place.where, place.root, channel, before], true, true);
      return this.first(place, channel, range, count);
    });
  }

  /// The first `count` messages of `range` in `channel`, and whether there
  /// are more.
  private async first(place: Place, channel: number, range: IDBKeyRange, count: number): Promise<{ messages: KeptMessage[]; more: boolean }> {
    await this.linkOver(place, channel);
    const { rows, more, hidden } = await transaction(this.db, "readonly", async (tx) => {
      const hidden = await this.hidden(tx, place, channel);
      const its = hidden.get(channel);
      if (its) return { ...(await this.within(tx, range, count, false, its)), hidden };
      const rows = await request<Row[]>(tx.objectStore(MESSAGES).getAll(range, count + 1));
      return { rows: rows.slice(0, count), more: rows.length > count, hidden };
    });
    return { messages: await this.shown(rows, hidden), more };
  }

  /// The messages `ids` of `channel` that are kept at `place`.
  some(place: Place, channel: number, ids: number[]): Promise<KeptMessage[]> {
    return this.run("read messages", async () => {
      const rows: Row[] = [];
      await this.linkOver(place, channel);
      const hidden = await transaction(this.db, "readonly", async (tx) => {
        const hidden = await this.hidden(tx, place, channel);
        const store = tx.objectStore(MESSAGES);
        const shown = ids.filter((id) => !hidden.get(channel)?.gone.has(id));
        const asked = shown.map((id) => request<Row | undefined>(store.get([place.where, place.root, channel, id])));
        for (const row of await Promise.all(asked)) if (row) rows.push(row);
        return hidden;
      });
      return this.shown(rows, hidden);
    });
  }

  /// How many messages of `channel` are kept at `place` before message
  /// `before` and after message `after`.
  count(place: Place, channel: number, before: number, after = -Infinity): Promise<number> {
    return this.run("count messages", async () => {
      if (after >= before) return 0;
      const range = IDBKeyRange.bound([place.where, place.root, channel, after], [place.where, place.root, channel, before], true, true);
      let count = 0;
      await this.linkOver(place, channel);
      await transaction(this.db, "readonly", async (tx) => {
        const its = (await this.hidden(tx, place, channel)).get(channel);
        const store = tx.objectStore(MESSAGES);
        count = its ? (await request<Key[]>(store.getAllKeys(range))).filter((k) => !its.gone.has(k[3])).length : await request(store.count(range));
      });
      return count;
    });
  }

  /// The id of the message `rank` places after the oldest of `channel`
  /// kept at `place`; null past the newest.
  idAt(place: Place, channel: number, rank: number): Promise<number | null> {
    return this.run("find a message", async () => {
      const range = IDBKeyRange.bound([place.where, place.root, channel], [place.where, place.root, channel, Infinity]);
      let id: number | null = null;
      await this.linkOver(place, channel);
      await transaction(this.db, "readonly", async (tx) => {
        const its = (await this.hidden(tx, place, channel)).get(channel);
        if (its) {
          const keys = await request<Key[]>(tx.objectStore(MESSAGES).getAllKeys(range));
          id = keys.filter((k) => !its.gone.has(k[3]))[rank]?.[3] ?? null;
          return;
        }
        let cursor = await request<IDBCursor | null>(tx.objectStore(MESSAGES).openKeyCursor(range));
        if (cursor && rank > 0) {
          cursor.advance(rank);
          cursor = await request<IDBCursor | null>(cursor.request as IDBRequest);
        }
        id = cursor ? (cursor.primaryKey as Key)[3] : null;
      });
      return id;
    });
  }

  private run<T>(what: string, job: () => Promise<T>): Promise<T> {
    const done = this.work.then(job);
    this.work = done.catch((error: unknown) => {
      if (error instanceof StaleKey) this.onStale();
      else {
        console.error(`moose: couldn't ${what} kept on this device:`, error);
        this.broke(error);
      }
    });
    return done;
  }

  /// Opens `rows`, oldest first. A row that doesn't open under its place
  /// (altered, or moved from another) is left out and reported.
  private async open(rows: Row[]): Promise<KeptMessage[]> {
    return (await openRows(this.key, rows, this.older)).sort((a, b) => a.id - b.id);
  }

  /// Deletes `gone` and puts `rows`, then drops the oldest while more than the limit is kept.
  /// Where the browser's own quota is reached first, the oldest tenth goes
  /// and the write is tried once more. Answers the rows that replaced one
  /// kept under their key (as JSON) and the keys of those dropped.
  private async put(rows: Writing[], gone: Key[] = [], retried = false): Promise<{ replaced: Set<string>; dropped: Key[] }> {
    const replaced = new Set<string>();
    const dropped: Key[] = [];
    try {
      await transaction(this.db, "readwrite", async (tx) => {
        await this.checkGeneration(tx);
        const store = tx.objectStore(MESSAGES);
        const meta = tx.objectStore(META);
        let bytes = await bytesIn(meta);
        for (const k of gone) {
          for (const kind of [FILE, FILES]) meta.delete(linkRange(kind, k));
          const old = await request<Row | undefined>(store.get(k));
          if (!old) continue;
          bytes -= old.n;
          store.delete(k);
        }
        for (const { links = [], bare, ...row } of rows) {
          const old = await request<Row | undefined>(store.get(row.k));
          if (old && bare) for (const kind of [FILE, FILES]) meta.delete(linkRange(kind, row.k));
          if (old) replaced.add(JSON.stringify(row.k));
          bytes += row.n - (old?.n ?? 0);
          store.put(row);
          if (old?.due !== undefined && old.due !== row.due) meta.delete([DUE, old.due, ...row.k]);
          // What names it wasn't noted while it was to stay.
          if (old && !old.left && old.due === undefined && row.due !== undefined) {
            meta.delete([LINKED, ...row.k.slice(0, 3)]);
            this.linkAgain.add(channelName({ where: row.k[0], root: row.k[1] }, row.k[2]));
          }
          await note(store, meta, row, links);
        }
        bytes = await this.dropOldest(store, bytes, this.limit, dropped);
        countBytes(meta, bytes);
        // The copy beside the account goes once they are here, and what was
        // deleted is counted there as gone.
      }, "strict");
      return { replaced, dropped };
    } catch (error) {
      // Once for what is tried again and again: where something else fills
      // the disk, each time would cost another tenth.
      if (retried || !isFull(error)) throw error;
      // Pictures can be fetched again, messages can't.
      if (await this.dropFiles()) return this.put(rows, gone);
      if (this.failures > 0) throw error;
      const freed = await this.dropOldestTenth();
      const again = await this.put(rows, gone, true);
      return { replaced: again.replaced, dropped: [...freed, ...again.dropped] };
    }
  }

  /// Drops the oldest tenth of what is kept; answers the keys dropped.
  private async dropOldestTenth(): Promise<Key[]> {
    const dropped: Key[] = [];
    await transaction(this.db, "readwrite", async (tx) => {
      await this.checkGeneration(tx);
      const meta = tx.objectStore(META);
      const bytes = await bytesIn(meta);
      countBytes(meta, await this.dropOldest(tx.objectStore(MESSAGES), bytes, Math.floor(bytes * 0.9), dropped));
    });
    return dropped;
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
      for (const kind of [FILE, FILES]) store.transaction.objectStore(META).delete(linkRange(kind, row.k));
      cursor.delete();
      cursor.continue();
      cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
    }
    return bytes;
  }

  /// Written through to the disk, as the account counts it as done; nothing
  /// is written where nothing is there, as it is asked for again and again.
  private async remove(range: IDBKeyRange): Promise<void> {
    const files = (kind: string) => IDBKeyRange.bound([kind, ...range.lower], [kind, ...range.upper, []]);
    const some = await transaction(this.db, "readonly", (tx) =>
      Promise.all([tx.objectStore(MESSAGES).getKey(range), tx.objectStore(META).getKey(files(FILES)), tx.objectStore(META).getKey(files(FILE))].map((r) => request<unknown>(r))),
    );
    if (some.every((key) => key === undefined)) return;
    await transaction(this.db, "readwrite", async (tx) => {
      await this.checkGeneration(tx);
      const meta = tx.objectStore(META);
      let bytes = await bytesIn(meta);
      let cursor = await request<IDBCursorWithValue | null>(tx.objectStore(MESSAGES).openCursor(range));
      while (cursor) {
        bytes -= (cursor.value as Row).n;
        cursor.delete();
        cursor.continue();
        cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
      }
      countBytes(meta, bytes);
      for (const kind of [FILE, FILES]) meta.delete(files(kind));
    }, "strict");
  }

  /// Whether messages of `place` are kept that disappear.
  async hasTimed(place: Place): Promise<boolean> {
    const due = await this.run("look for messages that disappear", () => transaction(this.db, "readonly", (tx) => dueKeys(tx, Infinity)));
    return due.some((k) => k[2] === place.where && k[3] === place.root);
  }

  /// The newest messages of `channel` that a version which knows no times
  /// kept, and which may have one: their server says so where it still has
  /// them. None once they were `asked` for.
  untimed(place: Place, channel: number): Promise<number[]> {
    const from = [place.where, place.root, channel];
    return this.run("look for messages kept without their time", async () => {
      const rows = await transaction(this.db, "readonly", async (tx) => {
        const rows: Row[] = [];
        if (await request(tx.objectStore(META).get([TIMED, ...from]))) return rows;
        let cursor = await request<IDBCursorWithValue | null>(tx.objectStore(MESSAGES).openCursor(IDBKeyRange.bound(from, [...from, []]), "prev"));
        while (cursor && rows.length < TIMED_MOST) {
          const row = cursor.value as Row;
          if (row.t < TIMED_SINCE) break;
          if (row.due === undefined && !row.left) rows.push(row);
          cursor.continue();
          cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
        }
        return rows;
      });
      // Every version since notes when it had a message.
      return (await this.open(rows)).filter((m) => m.received === undefined && !m.deleted && !m.disappeared).map((m) => m.id).sort((a, b) => b - a);
    });
  }

  /// Those of `untimed` were asked for.
  asked(place: Place, channel: number): Promise<void> {
    return this.run("note what was asked for", () =>
      transaction(this.db, "readwrite", async (tx) => {
        await this.checkGeneration(tx);
        tx.objectStore(META).put(true, [TIMED, place.where, place.root, channel]);
      }),
    );
  }

  // -- Pictures ---------------------------------------------------------------

  /// Keeps `sealed`, file `index` of the kept message `id`, known as `blob`,
  /// unless that message is gone or has it no more.
  keepFile(place: Place, channel: number, id: number, index: number, blob: string, sealed: Uint8Array): Promise<void> {
    const k: Key = [place.where, place.root, channel, id];
    return this.run("keep a picture", async () => {
      if (sealed.length > FILES_LIMIT / 4) return;
      const row = await this.rowWith(k, index, blob);
      if (!row) return;
      await transaction(this.db, "readwrite", async (tx) => {
        await this.checkGeneration(tx);
        const now = await request<Row | undefined>(tx.objectStore(MESSAGES).get(k));
        if (!now || !sameBytes(now.iv, row.iv)) return;
        const meta = tx.objectStore(META);
        const its = [...k, index] as const;
        meta.put(sealed, [FILE, ...its] satisfies FileKey);
        meta.put({ at: Date.now(), n: sealed.length, blob, iv: row.iv } satisfies KeptFile, [FILES, ...its] satisfies FileKey);
        const all = await filesIn(meta);
        let [bytes, count] = [all.reduce((sum, { of }) => sum + of.n, 0), all.length];
        for (const { key, of } of all.sort((a, b) => a.of.at - b.of.at)) {
          if (bytes <= FILES_LIMIT && count <= FILES_MOST) break;
          for (const kind of [FILE, FILES]) meta.delete([kind, ...key.slice(1)]);
          bytes -= of.n;
          count -= 1;
        }
      });
    });
  }

  /// File `index` of message `id`, known as `blob`, as it was kept; null
  /// where it isn't.
  file(place: Place, channel: number, id: number, index: number, blob: string): Promise<Uint8Array | null> {
    const its = [place.where, place.root, channel, id, index] as const;
    return this.run("read a picture", async () => {
      const [of, sealed] = await transaction(this.db, "readonly", (tx) => {
        const meta = tx.objectStore(META);
        return Promise.all([request<KeptFile | undefined>(meta.get([FILES, ...its])), request<Uint8Array | undefined>(meta.get([FILE, ...its]))]);
      });
      if (!of || !sealed || of.blob !== blob) return null;
      if (Date.now() - of.at > FILE_SHOWN_MS) {
        await transaction(this.db, "readwrite", async (tx) => {
          const meta = tx.objectStore(META);
          if (await request(meta.getKey([FILES, ...its]))) meta.put({ ...of, at: Date.now() }, [FILES, ...its]);
        });
      }
      return sealed;
    });
  }

  /// Deletes the pictures whose message went, or was emptied, under a version
  /// of the app that knows nothing of them.
  tidyFiles(): Promise<void> {
    return this.run("look for pictures whose message is gone", async () => {
      for (const { key, of } of await transaction(this.db, "readonly", (tx) => filesIn(tx.objectStore(META)))) {
        const [, where, root, channel, id, index] = key;
        const k: Key = [where, root, channel, id];
        const row = (await readAll<Row>(this.db, MESSAGES, IDBKeyRange.only(k)))[0];
        if (row && sameBytes(row.iv, of.iv)) continue;
        // Written again since: read once, and known from then on.
        const still = row && (await this.rowWith(k, index, of.blob));
        await transaction(this.db, "readwrite", async (tx) => {
          await this.checkGeneration(tx);
          const meta = tx.objectStore(META);
          if (still) meta.put({ ...of, iv: still.iv }, key);
          else for (const kind of [FILE, FILES]) meta.delete([kind, ...key.slice(1)]);
        });
      }
    });
  }

  /// The row kept under `k`, where its message carries `blob` as file `index`.
  private async rowWith(k: Key, index: number, blob: string): Promise<Row | null> {
    const [row] = await readAll<Row>(this.db, MESSAGES, IDBKeyRange.only(k));
    const [message] = row ? await this.open([row]) : [];
    return message && !message.deleted && !message.disappeared && message.attachments?.[index]?.blob === blob ? row : null;
  }

  /// Deletes every picture; answers whether there were any.
  private dropFiles(): Promise<boolean> {
    return transaction(this.db, "readwrite", async (tx) => {
      await this.checkGeneration(tx);
      const meta = tx.objectStore(META);
      const any = (await request<number>(meta.count(IDBKeyRange.bound([FILES], [FILES, []])))) > 0;
      if (any) for (const kind of [FILE, FILES]) meta.delete(IDBKeyRange.bound([kind], [kind, []]));
      return any;
    });
  }

  /// `dropFiles`, in its turn: for room that something else needs.
  makeRoom(): Promise<boolean> {
    return this.run("delete pictures", () => this.dropFiles());
  }
}

/// The pictures kept, by the keys of what is known of them.
async function filesIn(meta: IDBObjectStore): Promise<{ key: FileKey; of: KeptFile }[]> {
  const range = IDBKeyRange.bound([FILES], [FILES, []]);
  const [keys, all] = await Promise.all([request<FileKey[]>(meta.getAllKeys(range)), request<KeptFile[]>(meta.getAll(range))]);
  return keys.map((key, i) => ({ key, of: all[i] }));
}

const channelName = (place: Place, channel: number) => JSON.stringify([place.where, place.root, channel]);

/// What a row says of `message` for the sweep, beside the sealed text.
const noted = (message: KeptMessage): Pick<Row, "due" | "left"> => {
  const due = dueAt(message);
  return { ...(due === null ? {} : { due }), ...(message.disappeared ? { left: true } : {}) };
};

/// What `m` names: the message it edits or reacts to, those it replies to,
/// and itself where its server counted replies.
const linksOf = (m: KeptMessage): Link[] => {
  const changed = changes(m);
  if (changed !== undefined) return [[NAMES, changed]];
  const links = [m.thread?.id, m.replyTo].filter((id) => id !== undefined).map((id): Link => [ANSWERS, id]);
  return m.replies && (m.disappearsAfter || m.disappeared) ? [...links, [ANSWERS, m.id, 0]] : links;
};

/// Notes `row` in `META`: when it is due, and what of its `links` counts.
async function note(store: IDBObjectStore, meta: IDBObjectStore, row: Row, links: Link[]) {
  const [where, root, channel, own] = row.k;
  if (row.due !== undefined) meta.put(true, [DUE, row.due, ...row.k] satisfies DueKey);
  for (const [kind, id, by] of links) {
    const named = row.due === undefined && by === undefined ? await request<Row | undefined>(store.get([where, root, channel, id])) : undefined;
    const counts = row.due !== undefined || by !== undefined || named?.due !== undefined || (kind === ANSWERS && (!named || !!named.left));
    if (counts) meta.put(true, [kind, where, root, channel, id, by ?? own] satisfies LinkKey);
  }
}

/// The rows that are due by `until`.
const dueKeys = (tx: IDBTransaction, until: number) =>
  request<DueKey[]>(tx.objectStore(META).getAllKeys(IDBKeyRange.bound([DUE], [DUE, until, []])));

const linkRange = (kind: string, k: Key) => IDBKeyRange.bound([kind, ...k], [kind, ...k, []]);
/// What names the message kept under `k`.
const linksTo = async (tx: IDBTransaction, k: Key) =>
  (await Promise.all([NAMES, ANSWERS].map((kind) => request<LinkKey[]>(tx.objectStore(META).getAllKeys(linkRange(kind, k)))))).flat();

/// The bytes all rows take, to be changed and counted anew (`countBytes`) in
/// the same transaction.
async function bytesIn(meta: IDBObjectStore): Promise<number> {
  const [bytes, was] = await Promise.all([BYTES, NOTED].map((k) => request<number | undefined>(meta.get(k))));
  if (bytes !== was) meta.delete(IDBKeyRange.bound([LINKED], [LINKED, []]));
  return bytes ?? 0;
}

function countBytes(meta: IDBObjectStore, bytes: number) {
  for (const k of [BYTES, NOTED]) meta.put(Math.max(0, bytes), k);
}

/// Opens `rows` with `key`, or `older` where there is one still, leaving out
/// and reporting any that don't open (altered, or moved from another key).
async function openRows(key: CryptoKey, rows: Row[], older: CryptoKey | null): Promise<KeptMessage[]> {
  return (await openKeyed(key, rows, older)).map((r) => r.message);
}

/// As `openRows`, each message with its key.
async function openKeyed(key: CryptoKey, rows: Row[], older: CryptoKey | null): Promise<{ k: Key; message: KeptMessage }[]> {
  const opened = await Promise.all(
    rows.map((row) =>
      openEither<KeptMessage>(key, older, row, row.k).then(
        (message) => ({ k: row.k, message }),
        () => null,
      ),
    ),
  );
  const messages = opened.filter((m) => m !== null);
  if (messages.length < rows.length) {
    console.warn(`moose: ${rows.length - messages.length} kept messages didn't open and aren't shown`);
  }
  return messages;
}

function openMessages(): Promise<Connection> {
  return Connection.open(HISTORY_DB, (db) => {
    db.createObjectStore(MESSAGES, { keyPath: "k" }).createIndex("t", "t");
    db.createObjectStore(META);
  });
}

/// How many rows are read at a time out of a damaged database.
const RESCUE_ROWS = 200;
/// About how many bytes of pictures go in one part of a repair.
const RESCUE_BYTES = 4_000_000;
/// The same of what lies beside them, a picture among it.
const RESCUE_NOTES = 20;
/// The bytes of a row written, and taken back, to see that one can be.
const ROW_TRIED = 4_000;
const soon = <T>(promise: Promise<T>) => inTime(promise, RESCUE_READ_MS);

/// Gives `take` what of `store` in `range` can be read, about `count` at a
/// time, until it answers false. Where the reading breaks off, it goes on
/// from the other end, and then by the messages' times, whose list lies
/// apart. Answers whether all of it could be read. Throws where the browser
/// says something else than damage, or nothing.
async function readOut<T>(
  db: Connection,
  store: string,
  range: IDBKeyRange | null,
  count: number,
  take: (found: [IDBValidKey, T][]) => Promise<boolean>,
): Promise<boolean> {
  const ask = <R>(run: (s: IDBObjectStore) => IDBRequest) => soon(transaction(db, "readonly", (tx) => request<R>(run(tx.objectStore(store)))));
  const orNull = <R>(asked: Promise<R>) =>
    asked.catch((error: unknown) => {
      if (!saysDamage(error)) throw error;
      return null;
    });
  let whole = true;
  /// What `keys` hold: at once, or each by itself where that breaks off.
  const values = async (keys: IDBValidKey[]): Promise<[IDBValidKey, T][]> => {
    const all = await orNull(ask<T[]>((s) => s.getAll(IDBKeyRange.bound(keys[0], keys[keys.length - 1]))));
    if (all?.length === keys.length) return keys.map((key, i) => [key, all[i]]);
    const found: [IDBValidKey, T][] = [];
    for (const key of keys) {
      const value = await orNull(ask<T | undefined>((s) => s.get(key)));
      if (value === null || value === undefined) whole = false;
      else found.push([key, value]);
    }
    return found;
  };
  const past = (key: IDBValidKey) => (range ? IDBKeyRange.bound(key, range.upper, true, range.upperOpen) : IDBKeyRange.lowerBound(key, true));
  let last: IDBValidKey | null = null;
  for (;;) {
    const from: IDBKeyRange | null = last === null ? range : past(last);
    const keys: IDBValidKey[] | null = await orNull(ask<IDBValidKey[]>((s) => s.getAllKeys(from, count)));
    if (keys === null) break;
    if (keys.length === 0) return whole;
    if (!(await take(await values(keys)))) return whole;
    last = keys[keys.length - 1];
  }
  /// The keys a cursor over `of` still gives, which aren't had yet.
  const had = new Set<string>();
  const walk = async (of: (s: IDBObjectStore) => IDBObjectStore | IDBIndex, within: IDBKeyRange | null, direction: IDBCursorDirection) => {
    const keys: IDBValidKey[] = [];
    await orNull(
      transaction(db, "readonly", async (tx) => {
        let cursor = await soon(request<IDBCursor | null>(of(tx.objectStore(store)).openKeyCursor(within, direction)));
        while (cursor) {
          const key = cursor.primaryKey;
          const name = JSON.stringify(key);
          if ((last === null || indexedDB.cmp(key, last) > 0) && !had.has(name)) {
            had.add(name);
            keys.push(key);
          }
          cursor.continue();
          cursor = await soon(request<IDBCursor | null>(cursor.request as IDBRequest));
        }
      }),
    );
    let found: [IDBValidKey, T][] = [];
    for (const key of keys) {
      const value = await orNull(ask<T | undefined>((s) => s.get(key)));
      if (value === null || value === undefined) continue;
      found.push([key, value]);
      if (found.length < count) continue;
      if (!(await take(found))) return false;
      found = [];
    }
    return found.length === 0 || take(found);
  };
  const rest = last === null ? range : past(last);
  for (const direction of ["next", "prev"] as const) if (!(await walk((s) => s, rest, direction))) return false;
  if (store === MESSAGES) for (const direction of ["next", "prev"] as const) await walk((s) => s.index("t"), null, direction);
  return false;
}

/// Reads the rows of `store` in `range`, in key order.
async function readAll<T>(db: Connection, store: string, range: IDBKeyRange, count?: number): Promise<T[]> {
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
  /// A forum post's title; empty for none. Automod judges it too.
  title: string;
  /// The names of the files it carries.
  files: string[];
  /// The webhook it is a relayed post of, shown under that name.
  webhook?: number | null;
  /// One's own message still on its way, or not sent, by its key
  /// (`PendingMessage.key`): shown, and so found, though not kept yet.
  pending?: { key: string; failed: boolean };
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
const SEARCH_LOCK = "moose-search-index";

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

/// The words a kept message is found by: those of its text as shown
/// (edited, and without its formatting marks) and of its files' names.
/// Reactions and edits have none: an edit's words are its message's.
function messageWords(m: KeptMessage): string[] {
  if (m.edit || m.reaction) return [];
  return [...new Set([shownText(m), ...m.attachments.map((a) => a.name)].flatMap(words))];
}

/// `m`, kept of `where`, as search finds it.
function hitOf(where: string, m: KeptMessage): SearchHit {
  return {
    where,
    channel: m.channel,
    id: m.id,
    sender: m.sender,
    serverTime: m.serverTime,
    text: shownText(m),
    title: m.title ?? "",
    files: m.attachments.map((a) => a.name),
    ...(m.webhook != null ? { webhook: m.webhook } : {}),
  };
}

function shownText(m: KeptMessage): string {
  return plain(m.shown?.text ?? m.text);
}

/// Opens the index's database. One that doesn't open is made anew: all it
/// holds comes from the kept messages, which it mustn't hold back.
async function openSearch(): Promise<Connection> {
  const open = () =>
    Connection.open(SEARCH_DB, (db) => {
      db.createObjectStore(CHUNKS, { keyPath: "k" });
      db.createObjectStore(STATE);
    });
  try {
    return await open();
  } catch (error) {
    console.warn("moose: the search index doesn't open and is made anew:", error);
    await dropDatabase(SEARCH_DB);
    return open();
  }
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
    private db: Connection,
    private history: Connection,
    private key: CryptoKey,
    /// The lock's generation `key` goes with (null: no lock).
    private generation: string | null,
    /// As `History`'s: no write here needs the check in its own transaction,
    /// since whoever changes it empties the index next, under the same lock.
    private signIn: string | undefined,
    /// As in `History`.
    private older: CryptoKey | null,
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
      const channels = new Map<string, ChunkKey[]>();
      for (const k of keys.filter((k) => covers(progress, k))) {
        const channel = JSON.stringify(k.slice(0, 3));
        const chunks = channels.get(channel) ?? (await this.chunkKeys(k));
        channels.set(channel, chunks);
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

  /// Drops the index of every message, and goes on under `signIn`.
  clear(signIn: string | undefined): Promise<void> {
    this.signIn = signIn;
    return this.change("forget indexed messages", (_) => this.apply({ put: [], drop: [IDBKeyRange.lowerBound([])] }, null));
  }

  /// Goes on under `key`, what is there still opening with `older`.
  join(key: CryptoKey, generation: string, older: CryptoKey): Promise<void> {
    return navigator.locks.request(SEARCH_LOCK, async () => {
      this.key = key;
      this.generation = generation;
      this.older = older;
    });
  }

  /// Drops the whole index, to be made again under `key` from the kept
  /// messages (all sealed under it now) when `catchUp` next runs.
  reset(key: CryptoKey, generation: string): Promise<void> {
    return navigator.locks.request(SEARCH_LOCK, async () => {
      this.key = key;
      this.generation = generation;
      this.older = null;
      await transaction(this.db, "readwrite", async (tx) => {
        tx.objectStore(CHUNKS).clear();
        tx.objectStore(STATE).clear();
      });
    });
  }

  close() {
    this.db.close();
  }

  /// Adds the messages kept before the index covered them, a batch at a
  /// time, until it covers them all. A new index starts empty, and so does
  /// one that missed a change (`SEEN`) when the app starts.
  catchUp(starting = true) {
    void navigator.locks
      .request(SEARCH_LOCK, async () => {
        if (await this.stale()) return true;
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
        const keyed = (await openKeyed(this.key, rows, this.older)).map((r) => ({ ...r, replaced: false }));
        await this.insert(keyed, next, next);
        if (next.done) await this.see();
        return next.done;
      })
      .then(
        (done) => {
          if (!done) setTimeout(() => this.catchUp(false), 0);
        },
        (error: unknown) => console.error("moose: couldn't index the messages kept on this device:", error),
      );
  }

  /// The kept messages of `places`' channels holding a word that begins
  /// with each word of `query` that `shows`, newest first, at most
  /// `limit`. Messages kept of other channels (deleted, or no longer
  /// viewable) are never opened.
  async search(
    /// Each with the time up to which its messages are over.
    places: Map<SearchPlace, number>,
    query: string,
    limit: number,
    shows: (hit: SearchHit, m: KeptMessage) => boolean,
  ): Promise<SearchResult> {
    const wanted = terms(query);
    const progress = await this.progress();
    const partial = !progress?.done;
    if (wanted.length === 0) return { hits: [], capped: false, partial };
    const candidates: { k: ChunkKey; next: number | null; last: number; over: number }[] = [];
    for (const [place, over] of places) {
      const rows = await readAll<ChunkRow>(this.db, CHUNKS, IDBKeyRange.bound([place.where, place.root], [place.where, place.root, []]));
      const chunks = await Promise.all(rows.map((row) => openEither<Chunk>(this.key, this.older, row, chunkPlace(row.k)).catch(() => null)));
      chunks.forEach((chunk, i) => {
        const k = rows[i].k;
        if (!chunk || !place.channels.includes(k[2]) || !matches(wanted, chunk.words)) return;
        const after = rows[i + 1]?.k;
        candidates.push({ k, next: after && after[2] === k[2] ? after[3] : null, last: chunk.last, over });
      });
      if (chunks.includes(null)) console.warn("moose: some of the search index didn't open; searching without it");
    }
    candidates.sort((a, b) => b.last - a.last);
    const hits: SearchHit[] = [];
    for (const c of candidates) {
      if (hits.length >= limit && c.last < hits[limit - 1].serverTime) break;
      const [where, root, channel, start] = c.k;
      const range = IDBKeyRange.bound([where, root, channel, start], [where, root, channel, c.next ?? Infinity], false, c.next !== null);
      for (const m of await openRows(this.key, await readAll<Row>(this.history, MESSAGES, range), this.older)) {
        if (isDue(m, c.over) || !matches(wanted, messageWords(m))) continue;
        const hit = hitOf(where, m);
        if (shows(hit, m)) hits.push(hit);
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
        if (await this.stale()) return;
        const progress = await this.progress();
        // Not yet begun (or failed): the next start makes it from scratch.
        if (!progress) return;
        await job(progress);
        await this.see();
      })
      .catch(async (error: unknown) => {
        console.error(`moose: couldn't ${what} for search; the index is made again at the next start:`, error);
        await transaction(this.db, "readwrite", async (tx) => tx.objectStore(STATE).delete(PROGRESS)).catch(() => {});
      });
  }

  /// Whether another tab sealed the kept messages under a key this one
  /// lacks, which it would take for none and index as done, or signed out or
  /// in.
  private async stale(): Promise<boolean> {
    const [kept, signIn] = await transaction(this.history, "readonly", (tx) => {
      const meta = tx.objectStore(META);
      return Promise.all([request<string | undefined>(meta.get(GENERATION)), request<string | undefined>(meta.get(SIGN_IN))]);
    });
    return (kept !== undefined && kept !== this.generation) || (signIn !== undefined && signIn !== this.signIn);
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
        const old = row ? await openEither<Chunk>(this.key, this.older, row, chunkPlace(k)).catch(() => null) : null;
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
    const messages = (await openRows(this.key, rows, this.older)).sort((a, b) => a.id - b.id);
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
