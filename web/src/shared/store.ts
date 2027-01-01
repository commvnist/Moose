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
import type { Draft, PendingMessage, Remembered, Request, UploadChip } from "./protocol";
import { beforeOpening, isDiskFull, mayDelete, mayOpen, mayStore, saysFull, tore } from "./disk";
import type { QueuedText } from "./saver";
import type { SignInKept } from "./signins";
import type { StatusEntry } from "./status";
import type { HelperEntry } from "./helpers";
import type { StrictEntry } from "./strict";
import type { VaultSeen } from "./vault";
import { begun, turnOn } from "./turns";
import type { KeptWay } from "./ways";
import {
  DB,
  STORE,
  HISTORY_DB,
  PUSH_DB,
  StaleKey,
  isFull,
  StorageClosed,
  StorageStuck,
  HELD,
  Leftover,
  saysDamage,
  READS_EMPTY,
  OPENS_NOT,
  type Damage,
  OPEN_MS,
  DELETE_MS,
  Connection,
  dropDatabase,
  everyOne,
  call,
  SIGN_IN,
  FORGET_WAIT_MS,
  inTime,
  inKv,
  request,
  transaction,
} from "./store/connection";
import { type Sealed, seal, unseal, openEither } from "./store/seal";
import {
  type PinWay,
  type DeviceWay,
  type PasskeyWay,
  type SystemPinWay,
  type Way,
  type Kind,
  type NewWay,
  type Proof,
  type NextWays,
  type SystemSeal,
  type Trial,
  type Remote,
  RemoteWrong,
  LockGone,
  AuthMissing,
  type Lock,
  type LockInfo,
  WrongUnlock,
  IDLE_MINUTES,
  AUTHS,
  type Auths,
  SALTED,
  type NewAuths,
  keptFor,
  RECOVERY,
  RECOVERY_COPY,
  type DeviceKey,
  TRIAL,
  kekOf,
  authOf,
  shareWay,
  unshareWay,
  wrapUnder,
  unwrapUnder,
  authsOf,
  wrapEach,
  sameWays,
} from "./store/lock";
import { MESSAGES, openRows } from "./store/rows";
import { HISTORY_LIMIT, type Rescued, type Unwritten, UNWRITTEN_MAX, weight, Held, History } from "./store/history";

export {
  StaleKey,
  isFull,
  StorageClosed,
  isHeld,
  Leftover,
  storageFailed,
  saysDamage,
  READS_EMPTY,
  OPENS_NOT,
  wasAborted,
  NoRoom,
} from "./store/connection";
export type { Damage } from "./store/connection";
export { sameBytes } from "./store/seal";
export type { Sealed } from "./store/seal";
export {
  RemoteWrong,
  LockGone,
  AuthMissing,
  WrongUnlock,
  IDLE_MINUTES,
  systemPinSecret,
  fingerSecret,
  sha256,
} from "./store/lock";
export type {
  PinWay,
  DeviceWay,
  PasskeyWay,
  SystemWay,
  SystemPinWay,
  FingerWay,
  AccountWay,
  Way,
  NewWay,
  Proof,
  NextWays,
  SystemSeal,
  Trial,
  Remote,
  Lock,
  LockInfo,
  DeviceKey,
} from "./store/lock";
export type { KeptMessage, Place } from "./store/rows";
export type { SearchPlace, SearchHit, SearchResult } from "./store/searchIndex";
export { HISTORY_LIMIT, edits, takenOver, sideOf, Held, FILES_LIMIT, History } from "./store/history";
export type { Unwritten, SomePosts, ListedPost, Page, Kept, KeptReplies, Expired } from "./store/history";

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
  /// `inherit` and `inheritNames` as they stood then.
  before?: { snapshot: string | null; intent: string | null; at?: { host: string; space: string } | null; inherit?: string; inheritNames?: string };
  /// The server refused this account as banned from the community, and it
  /// hasn't been in it since.
  banned?: boolean;
  /// The community was founded from this device and its owner hasn't yet
  /// checked that calls reach the server.
  callCheck?: boolean;
  /// Where the join `intent` was sent on from, each server and space.
  via?: { intent: string; places: string[] };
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
  /// hasn't got it yet waits for it. Not there where nobody looked yet.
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
  /// The recovery key it is sealed to (its public signing key), where that is
  /// known: an account whose document names another can't replace this
  /// member key.
  sealedTo?: string;
  /// The identity keys the account had before while this member key stayed,
  /// oldest first: the community's log may bind it to one of them.
  former?: string[];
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
  via?: { intent: string; places: string[] };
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
  /// set up anew. Absent until read.
  homeKey?: string;
  /// The recovery key, until the user saves it or it is 30 days old.
  recovery: string | null;
  recoveryMadeAt: number;
  /// False until the person writes their first message; absent since.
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
  /// key doesn't say so from here. A device that made the account has no
  /// such mark. It is kept here alone, as a home could take it out of the vault.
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
  /// The member keys (hex) beside whose name the list said that they are new
  /// and nobody read who has them, newest last.
  keysTold?: string[];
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
  /// The keys were changed here, and the app's copy of what was damaged, which
  /// has the old ones, isn't deleted yet.
  copyGoes?: true;
  /// What this device has read, by server host or conversation key.
  read?: Record<string, ReadMarks>;
  /// The places whose messages' numbers are still to be settled.
  anew?: Record<string, Anew>;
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

/// What is still to be settled of a place that another server took over from
/// a copy that may have lagged: it gives the numbers of messages its copy
/// lacked to others.
export interface Anew {
  /// The failovers since, as the engine counts them. What came after each is
  /// kept beside the rest (`sideOf`) until it is known how far the copy went.
  eras: number[];
  /// How far the person read of what came since the last, by channel.
  read: Record<number, number>;
  /// What moderators deleted since the last, `[channel, id]`, by numbers that
  /// here still mean other messages.
  deleted: [number, number][];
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

/// What an account that was saved may lack.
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

function randomId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/// The account's records: under `account` and `signing-in` while sealed
/// under the browser-made key, and `account@2` and `signing-in@2` once a
/// lock was first set, so nothing sealed under that key can take the place of
/// what the new one seals.
const ACCOUNT = ["account", "account@2"] as const;
/// Beside each, the texts queued since it was written (`Beside`).
const QUEUED = { account: "account-queued", "account@2": "account@2-queued" } as const;
const SIGNING_IN = ["signing-in", "signing-in@2"] as const;
const DESK = ["desk", "desk@2"] as const;
/// What this device asked an account's friends for (helpers.ts).
const ASKING = ["asking", "asking@2"] as const;
/// What is written and not sent.
const DRAFTS = ["drafts", "drafts@2"] as const;
/// The messages received, and those deleted, that were not in the kept
/// history yet when the account was saved, sealed as the account is, with
/// the mark of the account they go with: beside another they are out of date
/// and are dropped.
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
/// A number: the account stays here, whatever a note up to it says of its
/// leaving (leaving.ts), wherever that lies and whenever it can be read again.
/// None: nobody ever took one back.
const STAYED = "stayed";
/// The devices signed out here lately, as `deviceMark` names them: a device
/// that signed out never comes back, as each sign-in makes a new one.
const SIGNED_OUT = "signedOut";
const SIGNED_OUT_KEPT = 16;
/// How many times the files are still to be rid of a key that opened what is
/// kept here before a lock (`wipeTraces`), and what is written for that. With
/// the generation of the lock it was counted for.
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
/// While the kept messages are repaired: how far that is (`Rescue`), and
/// beside it, numbered, what could be read of them (`Rescued`), until it is
/// in the new database.
const RESCUE = "rescue";
/// Set once what is kept was looked through for such replies
/// (`Store.mayHaveReplies`). True or false and nothing else, so it stays
/// readable beside a lock: it says nothing of which threads or how many.
const THREADS_LOOKED = "threadsLooked";
/// What is stored here went back to before its damage: when the copy of what
/// was damaged was made, which tells one time from another, and whether the person
/// has read of it.
const WENT_BACK = "wentBack";
const RESCUED = "rescued/";
const RESCUED_ALL = IDBKeyRange.bound(RESCUED, `${RESCUED}\uffff`);
interface Rescue {
  /// "reading": nothing is deleted yet, and it starts over. "read": all is
  /// in the parts, and the damaged one may be there still. "deleted": the
  /// parts go into the new one. "back": all are in it.
  step: "reading" | "read" | "deleted" | "back";
  /// It was cut short, and the app may have run without them since: what it
  /// heard deleted wasn't there to go (`Store.unlooked`).
  cut?: true;
  /// The sign-in whose messages they are (`SIGN_IN`).
  signIn: string | undefined;
  /// How many messages that open are among them.
  saved: number;
}
/// Held while they are repaired, and shared by each tab that opens them.
const REPAIR_LOCK = "moose-history-repair";
/// How long opening them waits for another tab's repair.
const REPAIR_WAIT_MS = 5_000;
/// What must fit beside the account for a failure not to be the full disk's.
const ROOM_TRIED = 1_000_000;
const OPEN_ELSEWHERE = "Moose is open elsewhere on this device. Close it there, then try again. Nothing was deleted.";
const NO_ROOM_TO_SAVE =
  "There isn't enough free space on this device to save what can still be read. Free some space, then try again. Nothing was deleted.";
/// One tab at a time changes the drafts, each only its own.
const DRAFTS_LOCK = "moose-drafts";

/// A message on its way (`pending.failed` false) or not sent, kept until it
/// arrives or is removed: the account has the first as well, but each tab
/// saves its own account over the others'.
export interface KeptUnsent {
  /// The community or conversation it was for, as the app shows it.
  where: string;
  pending: PendingMessage;
  request: Extract<Request, { op: "send" }>;
  /// The tab sending it, where one is.
  tab?: string;
  /// Its files, once its server has them all: what it takes to send them.
  /// What they hold is never copied here, so before that they are gone with
  /// the app.
  files?: StoredFile[];
}

/// A file of a message not sent, as its server has it. It is kept, and
/// erased, with the text it belongs to.
export interface StoredFile {
  id: string;
  name: string;
  type: string;
  /// As sent, in bytes.
  size: number;
  pixels?: { width: number; height: number };
  /// Its id there, what opens it, what fetches it, and what attaches it where
  /// it was uploaded without saying whose it is. All base64url.
  blob: string;
  key: string;
  secret: string;
  attachSecret?: string;
  /// Whether the person wanted its hidden data taken out, and what was found.
  clean: boolean;
  hidden?: UploadChip["hidden"];
  asIs?: boolean;
  song?: boolean;
  /// When all of it was there (Unix ms).
  uploadedAt: number;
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

/// See `Store.handOver`.
export interface HandedOver {
  key: CryptoKey;
  lock: Lock | null;
  epoch: string | undefined;
  signIn: string | undefined;
  saved: Saved;
  texts: QueuedText[];
  by: WrittenBy | undefined;
  anew: boolean;
  unwritten: Unwritten[];
}

interface KeptDrafts extends Partial<Written> {
  /// The identity that wrote them: another account's are not shown.
  of: string;
}

/// Which account a store holds, by its marks: another tab may have put another
/// in its place, or given it new keys.
export interface Leaves {
  epoch?: string;
  signIn?: string;
  /// Whatever its keys are by now: what the app noted, whose one page alone
  /// changes them.
  by?: "sign-in";
  /// The number of the note that says so (leaving.ts).
  at?: number;
}
/// The marks of what is here. `held`: an account is, and not only marks.
/// `forgetting`: what is left of one before is still to be deleted. `stayed`: no
/// note up to that number counts (`Store.stays`).
type Marks = Leaves & { held: boolean; forgetting: boolean; stayed?: number };
/// Whether `there`, the marks of an account here, is what `of` names.
const isNamed = (of: Leaves, there: Marks) =>
  there.signIn === of.signIn && (of.by === "sign-in" || there.epoch === of.epoch) && !(of.at !== undefined && there.stayed !== undefined && of.at <= there.stayed);

/// A storage key for a device without a lock.
const newKey = () => crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);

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
  /// `STAYED` as this tab read or wrote it.
  stayed: number | undefined;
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
    const then = await beforeOpening();
    const db = await Connection.open(DB, (db) => db.createObjectStore(STORE));
    // One that opened may still answer nothing: in WebKit, seldom, after a
    // reload.
    const opened = async () => {
      const store = await Store.openedIn(db);
      store.stayed = await call<number | undefined>(db, "readonly", (s) => s.get(STAYED));
      return store;
    };
    const store = await inTime(opened(), OPEN_MS, new StorageStuck()).catch((error: unknown) => {
      db.close();
      throw error;
    });
    void then?.(store.neverHeld()).catch((error: unknown) => console.warn("moose: whether a full disk left traces isn't settled:", error));
    db.onClosed = (error) => store.onClosed(error);
    return store;
  }

  private static async openedIn(db: Connection): Promise<Store> {
    // What is there, made where it isn't in the same transaction, so that two
    // tabs opening at once have the same.
    const fresh = await newKey();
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

  /// Deletes all this browser keeps for Moose. All of it is asked for at once,
  /// so that what another tab holds keeps nothing else here.
  private static async eraseAll(): Promise<void> {
    const [account, ...rest] = await Promise.allSettled([dropDatabase(DB), History.erase(), forgetPushNames()]);
    if (account.status === "rejected") throw account.reason;
    for (const each of rest) if (each.status === "rejected") throw new Leftover(each.reason, false);
  }

  /// Hears that the browser closed what this has open, and that it doesn't
  /// open again (`error`).
  onClosed: (error: unknown) => void = () => {};

  /// Lets go of the database for good.
  close() {
    this.db.close();
  }

  /// Whether no account was ever here since the browser made this storage.
  neverHeld(): boolean {
    return this.signIn === undefined;
  }

  /// Whether an account is stored here, whether or not it can be read.
  hasAccount(): Promise<boolean> {
    return transaction(this.db, "readonly", async (tx) => (await request<number>(tx.objectStore(STORE).count(IDBKeyRange.bound("account", "account@2")))) > 0);
  }

  /// Whether this browser is seen to keep an account and messages, though
  /// something failed. Changes nothing.
  static async holds(): Promise<boolean> {
    const count = async (name: string, store: string, key?: IDBKeyRange) => {
      await mayOpen();
      return new Promise<number>((resolve, reject) => {
        const opening = indexedDB.open(name);
        // Not there: it isn't made by looking.
        opening.onupgradeneeded = () => opening.transaction!.abort();
        opening.onerror = () => reject(opening.error);
        opening.onsuccess = () => {
          const db = opening.result;
          turnOn(name)
            .then((turn) => {
              const tx = begun(turn, () => db.transaction(store), reject);
              const counting = tx.objectStore(store).count(key);
              counting.onsuccess = () => resolve(counting.result);
              counting.onerror = () => reject(counting.error);
            })
            .catch(reject)
            .finally(() => db.close());
        };
      });
    };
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

  /// The account kept here. Not one that was signed out here and is back, as
  /// where the disk went back to before that: what is kept isn't its own.
  async load(): Promise<Saved | null> {
    const account = await this.read<Saved>(ACCOUNT, (lost) => {
      console.error(`moose: ${lost.name} didn't open:`, lost.error);
      return new DOMException(`${OPENS_NOT}: ${lost.name}`, "DataError");
    });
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

  /// All that another worker needs to do in this one's place what `save` does
  /// (`saveFor`), for when no database opens here any more.
  handOver(saved: Saved, texts: QueuedText[], by: WrittenBy | undefined, anew: boolean): HandedOver {
    const { key, lock, epoch, signIn } = this;
    if (!key) throw new StorageClosed();
    return { key, lock, epoch, signIn, saved, texts, by, anew, unwritten: (this.held ?? this.history)?.unwritten() ?? [] };
  }

  /// Saves what the store of another worker handed over, unless another tab
  /// changed the lock or the sign-in since (`StaleKey`).
  /// Answers the account's mark then, for `savedBy`.
  static async saveFor({ key, lock, epoch, signIn, saved, texts, by, anew, unwritten }: HandedOver): Promise<Leaves> {
    const db = await Connection.open(DB, (db) => db.createObjectStore(STORE));
    try {
      const store = new Store(db, key, lock, epoch, signIn);
      store.held = new Held(unwritten);
      await store.save(saved, texts, by, anew);
      return store.leaves();
    } finally {
      db.close();
    }
  }

  /// What this handed over is stored, as `marks` says: with new keys of the
  /// account, what it hands over next would else pass for another tab's.
  savedBy({ epoch, signIn }: Leaves) {
    if (signIn === this.signIn) this.epoch = epoch;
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
    const asked = this.wiped;
    return this.changing(by.of, by.changes, (written) =>
      this.exclusive(async () => {
        const at = this.lock ? 1 : 0;
        const sealed = written && (await seal(this.key!, written));
        const put = (s: IDBObjectStore) => {
          if (sealed) s.put(sealed, DRAFTS[at]);
          else for (const name of DRAFTS) s.delete(name);
        };
        return job(Object.assign(put, { lasting: lasting(sealed || null) }));
      }, asked),
    );
  }

  /// Deletes everything kept for the account, the messages it received
  /// included: this device was removed. Its lock goes too, and the storage key
  /// first of all, so that nobody can read what can't be deleted yet. Throws
  /// `StaleKey`, deleting nothing, where another tab signed out or in, or
  /// changed the account's keys, since this one opened, and `Leftover` where
  /// only the account itself is gone, and `StorageStuck` where another tab
  /// holds what is stored: it is made unreadable once that lets go, where the
  /// app is still open.
  async forget(): Promise<void> {
    this.wiped++;
    const next = randomId();
    const key = await newKey();
    const wiping = inKv(this.db, async (s) => {
      await this.checkOwn(s);
      for (const name of [...ACCOUNT, ...Object.values(QUEUED), ...SIGNING_IN, ...ASKING, ...DESK, ...DRAFTS, ...UNKEPT, "lock", AUTHS, RECOVERY, RECOVERY_COPY, TRIAL, TRACES]) s.delete(name);
      for (const name of UNKEPT) s.delete(since(name));
      s.delete(FILLER_OWN);
      s.delete(RESCUE);
      s.delete(RESCUED_ALL);
      s.delete(IDBKeyRange.bound(`${ASIDE}/`, `${ASIDE}/\uffff`));
      s.delete(THREADS_LOOKED);
      // Whoever signs in next isn't told of what this account went back to,
      // also where the app couldn't delete its copy yet.
      const back = await request<{ made: number } | undefined>(s.get(WENT_BACK));
      if (back) s.put({ made: back.made, read: true }, WENT_BACK);
      if (this.device) {
        const out = (await request<string[] | undefined>(s.get(SIGNED_OUT))) ?? [];
        s.put([...out.filter((each) => each !== this.device), this.device].slice(-SIGNED_OUT_KEPT), SIGNED_OUT);
      }
      s.put(key, "key");
      s.put(next, SIGN_IN);
      s.put(true, FORGETTING);
    }).then(() => false, async (error: unknown) => {
      if (!isDiskFull(error)) throw error;
      await transaction(this.db, "readonly", (tx) => this.checkOwn(tx.objectStore(STORE)));
      return true;
    }).then((refused) => {
      this.signIn = next;
      this.key = key;
      this.device = null;
      this.lock = null;
      this.history?.end();
      this.history = null;
      this.held = null;
      this.carrying = null;
      return refused;
    });
    const refused = await inTime(wiping, DELETE_MS, new StorageStuck(HELD));
    // On a full disk the marks go too: only deleting all of it needs no room.
    if (refused) return Store.aloneForgetting(() => Store.eraseAll());
    await Store.aloneForgetting(() => Store.eraseRest(true)).catch((error: unknown) => {
      throw error instanceof Leftover ? error : new Leftover(error, true);
    });
    await this.forgotten().catch((error: unknown) => {
      // All it stands for is gone.
      console.warn("moose: the mark of messages to delete stays:", error);
    });
  }

  /// Whether nothing is read or written with this any more, as its database
  /// was deleted.
  isOver(): boolean {
    return this.db.isOver();
  }

  /// The account kept here, for `finishLeaving`.
  leaves(): Leaves {
    return { epoch: this.epoch, signIn: this.signIn };
  }

  /// Has the account that `of` names stay, whatever a note up to `upTo` says.
  /// Needs no key, so a locked device can. Throws where that can't be written.
  static async stays(of: Leaves, upTo: number): Promise<void> {
    if (!(await Store.marks())) return;
    const db = await Connection.open(DB, (db) => db.createObjectStore(STORE));
    try {
      const wrote = inKv(db, async (s) => {
        const [signIn, stayed] = await Promise.all([request<string | undefined>(s.get(SIGN_IN)), request<number | undefined>(s.get(STAYED))]);
        if (signIn === of.signIn) s.put(Math.max(stayed ?? 0, upTo), STAYED);
      });
      await inTime(wrote, DELETE_MS, new StorageStuck(HELD));
    } finally {
      db.close();
    }
  }

  /// Which account is kept here, without opening it: null where nothing is.
  /// Throws where that can't be told, which is never the same as none.
  static async marks(): Promise<Marks | null> {
    await mayOpen();
    return inTime(
      new Promise((resolve, reject) => {
        const opening = indexedDB.open(DB);
        // Gone already: it isn't made by looking.
        opening.onupgradeneeded = () => {
          resolve(null);
          opening.transaction!.abort();
        };
        opening.onerror = () => {
          if (saysFull(opening.error)) tore();
          reject(opening.error);
        };
        opening.onsuccess = () => {
          const db = opening.result;
          if (!db.objectStoreNames.contains(STORE)) {
            resolve(null);
            db.close();
            return;
          }
          turnOn(DB)
            .then((turn) => {
              const kv = begun(turn, () => db.transaction(STORE), reject).objectStore(STORE);
              Promise.all([
                request<string | undefined>(kv.get(EPOCH)),
                request<string | undefined>(kv.get(SIGN_IN)),
                request<number>(kv.count(IDBKeyRange.bound(...ACCOUNT))),
                request<unknown>(kv.get(FORGETTING)),
                request<number | undefined>(kv.get(STAYED)),
              ]).then(([epoch, signIn, accounts, forgetting, stayed]) => resolve({ epoch, signIn, stayed, held: accounts > 0, forgetting: !!forgetting }), reject);
            })
            .catch(reject)
            .finally(() => db.close());
        };
      }),
      OPEN_MS,
      new StorageStuck(HELD),
    );
  }

  /// Deletes all that is still here of the account that left, where `of` names
  /// it (null: only what is marked as left by one before), and nothing of one that came
  /// since. To be called again until it doesn't throw: `Leftover` once the
  /// account itself is gone.
  static async finishLeaving(of: Leaves | null): Promise<void> {
    // Looked at and deleted in one: another tab may be at the same, or making
    // an account.
    await Store.aloneForgetting(async () => {
      const now = await Store.marks();
      // Not the account's database, which another tab may be opening anew.
      if (!now) return Store.eraseRest(false);
      // With neither an account nor a sign-in it was made anew since.
      const isNew = !now.held && now.signIn === undefined;
      if (of && !isNew && isNamed(of, now)) return Store.eraseAll();
      if (now.held || !(now.forgetting || (of && isNew))) return;
      await Store.eraseRest(now.forgetting);
      if (!now.forgetting) return;
      const db = await Connection.open(DB, (db) => db.createObjectStore(STORE));
      await inKv(db, async (s) => void s.delete(FORGETTING))
        // All it stands for is gone.
        .catch((error: unknown) => console.warn("moose: the mark of messages to delete stays:", error))
        .finally(() => db.close());
    });
  }

  /// Runs `job` with no other tab at a deletion, or at making an account. One
  /// that sleeps while it is would never end.
  private static aloneForgetting(job: () => Promise<void>): Promise<void> {
    return navigator.locks.request(FORGETTING_LOCK, { signal: AbortSignal.timeout(DELETE_MS) }, job).catch((error: unknown) => {
      throw error instanceof DOMException && error.name === "TimeoutError" ? new StorageStuck(HELD) : error;
    });
  }

  /// Deletes what an account leaves beside its own database. `marked`: the next
  /// start knows by `FORGETTING` that it is to go.
  private static async eraseRest(marked: boolean): Promise<void> {
    try {
      await everyOne([inTime(History.erase(), FORGET_WAIT_MS, new StorageStuck(HELD)), inTime(forgetPushNames())]);
    } catch (error) {
      throw new Leftover(error, marked);
    }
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
    await inTime(forgetPushNames()).catch((error: unknown) => {
      console.error("moose: the names push notifications showed for an account before aren't deleted:", error);
    });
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
    const asked = this.wiped;
    await this.changing(of, changes, (written) =>
      written ? this.write(() => DRAFTS[this.lock ? 1 : 0], written, asked) : this.eraseDrafts(),
    );
  }

  /// Changes the messages and drafts `of` hasn't sent as `act` does, no other tab
  /// between its reading and its writing, and answers what it answers. Null,
  /// changing nothing, where another identity's are kept by now: the
  /// account's keys changed.
  changeUnsent<T>(of: string, act: (unsent: Written["unsent"], drafts: Written["drafts"], gone: Written["gone"], waits: Written["waits"]) => T): Promise<T | null> {
    const asked = this.wiped;
    return navigator.locks.request(DRAFTS_LOCK, async () => {
      const kept = (await this.take<KeptDrafts>(DRAFTS))?.value;
      if (kept && kept.of !== of) return null;
      const { drafts = {}, unsent = {}, gone = {}, waits = {} } = kept ?? {};
      const answer = act(unsent, drafts, gone, waits);
      const left = [drafts, unsent, gone, waits].some((by) => Object.keys(by).length > 0);
      if (left) await this.write(() => DRAFTS[this.lock ? 1 : 0], { of, drafts, unsent, gone, waits } satisfies KeptDrafts, asked);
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
  private hasRoom(): Promise<boolean> {
    return this.tryRoom().then(
      () => true,
      (error: unknown) => {
        if (error instanceof StaleKey) throw error;
        return false;
      },
    );
  }

  /// Stores as much as an account may take, and deletes it again. Throws what
  /// storing that did.
  async tryRoom(): Promise<void> {
    // Random, as the browser would press anything else into nothing.
    const filler = new Uint8Array(ROOM_TRIED);
    for (let at = 0; at < filler.length; at += 65_536) crypto.getRandomValues(filler.subarray(at, at + 65_536));
    const name = `${FILLER}/room`;
    await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.put(filler, name)));
    await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.delete(name)));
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

  /// Whether messages came back from a repair that was cut short, or as what is
  /// stored went back, and it isn't looked at yet whether they were deleted
  /// meanwhile (`lookedAt`).
  unlooked = false;

  async lookedAt(): Promise<void> {
    const asked = this.wiped;
    this.unlooked = false;
    await this.dropRescued();
    await this.exclusive(() => this.guarded(this.lock?.generation ?? null, (s) => s.put(true, THREADS_LOOKED)), asked);
  }

  /// Notes that what is stored went back to before its damage; a copy of that
  /// was `made`, which tells it from another. Answers whether the person is
  /// still to read of it.
  async wentBack(made: number): Promise<boolean> {
    const known = await call<{ made: number; read: boolean } | undefined>(this.db, "readonly", (s) => s.get(WENT_BACK));
    if (known?.made === made) {
      this.unlooked ||= (await call<boolean | undefined>(this.db, "readonly", (s) => s.get(THREADS_LOOKED))) === false;
      return !known.read;
    }
    // With no account here there is nothing to say of it to whoever signs in.
    const read = this.neverHeld();
    this.unlooked ||= !read;
    await inKv(this.db, async (s) => {
      if (!read) s.put(false, THREADS_LOOKED);
      s.put({ made, read }, WENT_BACK);
    });
    return !read;
  }

  async readOfBack(made: number): Promise<void> {
    await inKv(this.db, async (s) => void s.put({ made, read: true }, WENT_BACK));
  }

  /// Whether replies may be left of threads whose first message was deleted,
  /// as up to 0.17.1 those not on screen stayed.
  async mayHaveReplies(): Promise<boolean> {
    return !(await call<true | undefined>(this.db, "readonly", (s) => s.get(THREADS_LOOKED)));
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
      // Not one made since.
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
  /// null where there is nothing. Throws where the newest doesn't open, what
  /// `says` makes of that.
  private async read<T>(names: Names, says = (lost: Unopened): unknown => lost.error): Promise<T | null> {
    const { value, failed } = await this.exclusive(() => this.opened<T>(names));
    const lost = failed.find((f) => f.newest);
    if (lost) throw says(lost);
    if (!value) await this.lookForEmpty(names);
    return value?.value ?? null;
  }

  /// Throws where something is kept under one of `names` but reads as
  /// nothing: so Chromium does where a large record's file was overwritten,
  /// null among it.
  private async lookForEmpty(names: Names) {
    for (const name of names) {
      const at = await call<IDBCursorWithValue | null>(this.db, "readonly", (s) => s.openCursor(name));
      if (at && at.value == null) throw new DOMException(`${READS_EMPTY}: ${name}`, "DataError");
    }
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

  private write(name: () => string, value: unknown, asked = this.wiped): Promise<void> {
    return this.exclusive(async () => {
      const sealed = await seal(this.key!, value);
      await this.guarded(this.lock?.generation ?? null, (s) => s.put(sealed, name()), lasting(sealed));
    }, asked);
  }

  /// Runs `job` after those before it, in this tab's order. A job never
  /// waits for the history: there a deletion waits for `carry`, which takes
  /// its turn here, so each would wait for the other. That is why `rekey`
  /// has the history sealed again outside this order. Nor does a job ask
  /// for `DRAFTS_LOCK`, whose holder may be waiting for its turn.
  private exclusive<T>(job: () => Promise<T>, asked = this.wiped): Promise<T> {
    const done = this.turn.then(() => {
      this.askedAt = asked;
      return job();
    });
    this.turn = done.catch(() => undefined);
    return done;
  }

  /// How often this tab had an account wiped, and how often it had when the
  /// job whose turn it is was asked for. What was asked before a wiping isn't
  /// written after it: the key that opens it stays here.
  private wiped = 0;
  private askedAt = 0;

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
  /// since another tab replaced them. Does nothing for an account wiped
  /// since the job (`exclusive`) was asked for.
  private guarded(generation: string | null, run: (s: IDBObjectStore) => IDBRequest, durability?: "strict"): Promise<void> {
    if (this.askedAt !== this.wiped) return Promise.resolve();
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
              return;
            }
            try {
              run(store);
            } catch (error) {
              // Firefox refuses a write so right after one found the disk full.
              // It fails as the browser itself has it fail.
              reject(new DOMException(String(error), "AbortError"));
              tx.abort();
            }
          };
          tx.oncomplete = () => resolve();
          tx.onabort = () => reject(stale ? new StaleKey() : (tx.error ?? new StorageClosed()));
        }),
      durability,
    );
  }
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
export async function changePushNames(change: (names: IDBObjectStore) => void): Promise<void> {
  await mayStore();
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
      tx.onabort = () => {
        db.close();
        if (saysFull(tx.error)) tore();
        reject(tx.error);
      };
    };
  });
}

/// Leaves none of the names push notifications show. Emptied first: the
/// table itself goes only once no tab or service worker has it open.
async function forgetPushNames(): Promise<void> {
  // A full disk refuses that, but not the deletion.
  const kept = await changePushNames((names) => names.clear()).then(() => null, (error: unknown) => ({ error }));
  await mayDelete();
  await new Promise<void>((resolve, reject) => {
    const deleting = indexedDB.deleteDatabase(PUSH_DB);
    deleting.onsuccess = () => resolve();
    deleting.onblocked = () => (kept ? reject(kept.error) : resolve());
    deleting.onerror = () => reject(deleting.error);
  });
}

/// Runs `open` while no tab repairs the kept messages; fails where one does
/// for long.
function shared<T>(open: () => Promise<T>): Promise<T> {
  return navigator.locks.request(REPAIR_LOCK, { mode: "shared", signal: AbortSignal.timeout(REPAIR_WAIT_MS) }, open) as Promise<T>;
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

/// How a write is to end that takes the place of what was there. A browser
/// puts a large value in a file of its own, which reaches the disk with
/// certainty only where the write itself is "strict": after a power cut the
/// record could name a file that is empty, and the one before is gone.
const lasting = (...records: (Sealed | null | undefined)[]): "strict" | undefined =>
  records.some((r) => r && r.data.byteLength > OWN_FILE) ? "strict" : undefined;
/// Half of what Chromium keeps beside its other values.
const OWN_FILE = 32_768;
