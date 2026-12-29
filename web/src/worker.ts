// The worker that holds this browser's keys and runs the client engine.
//
// The page asks it to make an account and to send messages; it answers
// with a description of the screen. Keys, the vault key and the engine's
// state never leave it, except encrypted into the browser's storage, and
// a call's frame keys, which go to the page: LiveKit's room needs WebRTC,
// which workers lack.

import { APP } from "./name";
import init, {
  lock_pin_cost,
  lock_pin_secret,
  attachment_keys,
  attachment_fetch_len,
  open_community_name,
  attachment_sealed_len,
  bot_card,
  PasswordLogin,
  PasswordRegistration,
  Session,
  add_this_device,
  change_keys,
  document_info,
  hide_details,
  compare_keys,
  identity_of,
  inbox_item,
  link_code,
  link_key,
  link_open_as_new_device,
  link_open_as_signed_in,
  link_seal_to_new_device,
  link_seal_to_signed_in,
  link_shown,
  mark_entry,
  mark_server,
  merge_entries,
  merge_servers,
  fork_winner,
  merge_fork,
  move_proof,
  notice_answer,
  session_proof,
  device_order,
  recovery_order,
  device_starts,
  moved_document,
  new_device,
  new_identity,
  new_invite_code,
  invite_id,
  new_recovery_key,
  recovery_public,
  open_inbox_item,
  public_key_of,
  qr_svg,
  check_contact_code,
  contact_check,
  rotated_away,
  load_card,
  server_card,
  names_meant,
  user_name,
  vault_key,
  vault_open,
  vault_seal,
  member_identity,
  member_move_proof,
  rotate_member,
  new_member_keys,
  with_address,
  with_device,
  with_display_name,
  with_recovery,
  wrap_for_recovery,
  unwrap_for_recovery,
  recovery_account,
  recovery_account_read,
  reseal_member,
  without_device,
  take_back,
  unwrap_for_passkey,
  unwrap_for_password,
  wrap_for_passkey,
  wrap_for_password,
} from "./wasm/moose_wasm.js";
import wasmUrl from "./wasm/moose_wasm_bg.wasm?url";
import { PutLost, UNOPENABLE, cutToSize, openFile, padFile, paddedSize, putSealed, sealFile } from "./files";
import { FileSecrets, FileTooLarge, Refused, WrongLength, fetchSealed, letGo } from "./fileRead";
import { cleaned, personName, thingName, visible } from "./clean";
import { Cleanings } from "./cleaning";
import { plain } from "./markdown";
import { createPrivate, keepClosed } from "./privateChannel";
import { recentOf, remove, type Hands } from "./removal";
import type {
  AccountChange,
  AuditEntry,
  AuditPage,
  AuditPart,
  TimerSet,
  RoleSees,
  Action,
  Invite,
  CommunityCopies,
  ConversationCall,
  Admission,
  CallEvent,
  CallNote,
  Push,
  Badge,
  ChatMessage,
  Draft,
  Report,
  Connection,
  Contacts,
  CustomEmoji,
  LinkPreview,
  ConversationScreen,
  Former,
  Member,
  Envelope,
  FileInfo,
  FriendRequest,
  Handover,
  HomeScreen,
  HostState,
  CopyState,
  FoundMessage,
  Opened,
  Remembered as Desk,
  SearchReply,
  Spot,
  KeyChange,
  LockPasskey,
  InitReply,
  LockState,
  LockedWays,
  OpenedByAccount,
  KeyStoreState,
  SystemState,
  SignedIn,
  OwnPasskeys,
  WayIn,
  Deleted,
  PendingMessage,
  Profile,
  PushTaken,
  ThreadRef,
  ReplyEnvelope,
  Request,
  Screen,
  Out,
  ServerTab,
  Span,
  TakenBack,
  UploadChip,
  View,
  WakeLevel,
} from "./protocol";
import {
  conversationChannel,
  FILES_GONE,
  GROUP_SIZE,
  PROFILE_ABOUT_MAX,
  PROFILE_PICTURE_MAX,
  PROFILE_PICTURE_TYPES,
  PROFILE_STATUS_MAX,
  shownInline,
  SOUND_TYPES,
  VIDEO_TYPES,
  REPORTED,
} from "./protocol";
import { Sent } from "./changes";
import { cameraKind, isSong, lookInto, MOST as MOST_CLEANED, plainName, Uncleanable } from "./hidden";
import { roomFor } from "./pictures";
import { ForumReading, type Answer as PostsAnswer } from "./forum";
import { ThreadReading, type ThreadAnswer } from "./thread";
import { isRow, Reading } from "./reading";
import { deletionKey, disappeared, emptied } from "./deletions";
import { copyWaits, openCopies, openCopy, passwordOf, sealCopies, sealCopy, signInsIn, type RecoveryCopy, type SignInKey } from "./recoveryCopy";
import { clockBehind, dueUntil, hadAt, hiddenUntil, isDue, sweep, type Timed } from "./expiry";
import { editsMessage, isSentAgain, namingNow, numberOf } from "./rich";
import { asksByWriting, hasRoom, isDiskFull, isInUse, isUnread, opensNothing, isTorn, lastFree, mayOpen, mayStore, needsRoom, saysFull, setApp, setChecking, setStuck } from "./disk";
import { dayOf } from "./dates";
import { leavingBy, leavingNoted, leavingOver, nextNumber, noteLeaving, type Leaving } from "./leaving";
import { judgeStarts, risen } from "./starts";
import { SEALED_PLACEHOLDERS, checkedAs, claimedName, hasUnread, lacksNames, readable, shownName, unnamedGroup, withNames } from "./names";
import { oneLess, replyCounts, takesNaming } from "./threads";
import { highest, indexOf, lacksAll, listingOf, lostFrom, olderIn, VaultSync, wholeVault, type Listing, type VaultDevice, type VaultItem, type VaultSeen } from "./vault";
import { blockedKeys, blockedPeople, entriesOf, learnKeys } from "./blocked";
import { channelPlace, FOR_GOOD, isMuted, levelIn, nextEnd, threadPlace, type PlaceEntry } from "./levels";
import { type FriendLink, communityKey, domainOf, friendLink, hostNaming, originOf, parseCommunityKey, parseFriendLink, parseHost, serverName, splitDoor, typedUrl } from "./links";
import { type Claim, type Compared, type HeldKey, KeyChecks, type Pin } from "./keyChecks";
import {
  AuthMissing,
  History,
  LockGone,
  RemoteWrong,
  NoRoom,
  isHeld,
  Leftover,
  StaleKey,
  StorageClosed,
  isFull,
  OPENS_NOT, READS_EMPTY, saysDamage, storageFailed,
  wasAborted,
  Store,
  WrongUnlock,
  changePushNames,
  edits,
  sameBytes,
  sha256,
  socialDefaults,
  fingerSecret,
  systemPinSecret,
  type ConversationEntry,
  type FriendEntry,
  type KeptKeyChange,
  type KeptMessage,
  type ListEntry,
  type MemberEntry,
  type DeviceKey,
  type LockInfo,
  type NewWay,
  type NextWays,
  type PinWay,
  type SystemSeal,
  type Trial,
  type KeptUnsent,
  type StoredFile,
  type Place,
  type Proof,
  type Remote,
  type SearchHit,
  type SearchPlace,
  type Leaves,
  type ReadMarks,
  type Saved,
  type SavedNotify,
  type SavedServer,
  type SavedSpace,
  type VerifiedEntry,
  type Gone,
  type Expired,
  type Held,
  type WrittenBy,
  type Waits,
  type WrittenChanges,
  type Damage,
  type BlockedEntry,
  sideOf,
  takenOver,
  type HandedOver,
} from "./store";
import { legible } from "./legible";
import { matches, terms, words } from "./search";
import { Views } from "./views";
import { isEmoji, oneLine, type MemberStatus, type Presence, type StatusEntry } from "./status";
import { Helpers, type HelperEntry } from "./helpers";
import { isStrict, STRICT_CHOICES, strictOf, type Strict, type StrictChoice, type StrictEntry } from "./strict";
import { Statuses, type Place as StatusPlace } from "./statuses";
import { unsentWords } from "./unsentWords";
import { queuedText } from "./queuedText";
import { end, Saver, type Keep } from "./saver";
import { GIVEN, NO_PART, NOT_LOADED, NOT_WHOLE, type Given, type GivenFiles } from "./given";
import { heardState } from "./host";
import { MIN_PASSWORD, giveCommon, passwordProblem } from "./password";
import { KEY_STORES_OFFERED, freeUp, keeperFailed, mendFailed, type KeyStoreAnswer, type KeyStoreCall, type KeyStoreError, type KeyStoreKind, likelyStore } from "./keyStore";
import { dropTry, forgetMoveTries, moveTries, noteTry, type MoveTry } from "./moveTries";
import { brokenWords } from "./breaking";
import { P } from "./permissions";
import { noAnswer, refusalOf } from "./refusal";
import { SignIns, type Ordered } from "./signins";
import { ONE_AT_A_TIME } from "./turns";
import { ShutOut, afterFailing, anyDoorOf, asksFirst, doorOf, doubt, enter, fetch, isHidden, isRefused, leadingTo, linkFor, look, offer, otherWays, reach, shutOut, socketAt, spare, takeWays, waysOf } from "./ways";

/// How long this device keeps a recovery key nobody has saved yet. After
/// it, the account can never have one: replacing it takes the old one.
const RECOVERY_KEPT_MS = 30 * 24 * 3600 * 1000;
/// How long a sign-in given here may make a copy of a recovery key made
/// after it.
const GIVEN_MS = 10 * 60_000;
/// How long a change of the password waits for another tab that holds the
/// copies: then it goes on without one.
const COPIES_WAIT_MS = 2_000;
/// What the page of the Android app hands this worker (given.ts), on which
/// every request waits; null elsewhere.
const given =
  self.name === GIVEN
    ? new Promise<GivenFiles>((resolve, reject) => {
        const take = (event: MessageEvent<Given | Envelope>) => {
          if ("id" in event.data) return;
          event.stopImmediatePropagation();
          removeEventListener("message", take);
          if ("missing" in event.data) reject(new Problem(NOT_WHOLE, NO_PART));
          else resolve(event.data);
        };
        addEventListener("message", take);
      })
    : null;
if (given) giveCommon(given.then(({ common }) => common));
let ready: Promise<unknown> = given ? init({ module_or_path: given.then(({ engine }) => engine) }) : loadEngine();
// What isn't there is told to whoever asks for something.
ready.catch(() => {});
/// Whether the engine didn't load: whoever needs it next has it tried again,
/// as the connection may be back.
let missed = false;

/// The engine is there from here on.
function loaded(): Promise<unknown> {
  if (missed) {
    missed = false;
    ready = loadEngine();
  }
  return ready;
}

/// Loads the engine, more than once where the connection drops meanwhile.
async function loadEngine() {
  for (const wait of [500, 2_500, null]) {
    try {
      return await init({ module_or_path: wasmUrl });
    } catch (error) {
      console.warn("moose: the engine didn't load:", error);
      if (wait !== null) await new Promise((done) => setTimeout(done, wait));
    }
  }
  missed = true;
  throw new Problem(NOT_LOADED, NO_PART);
}

// -- Small helpers ----------------------------------------------------------

/// The browser's own way to and from base64, where it has one: for the state
/// of a large community it takes a tenth of the time.
type Native = { toBase64?(how: { alphabet: "base64url"; omitPadding: true }): string };
const fromNative = (Uint8Array as { fromBase64?(text: string, how: { alphabet: "base64url" }): Uint8Array<ArrayBuffer> }).fromBase64?.bind(Uint8Array);

function b64(bytes: Uint8Array): string {
  const native = (bytes as Native).toBase64?.({ alphabet: "base64url", omitPadding: true });
  if (native !== undefined) return native;
  // In chunks: a string grown a character at a time made this most of the
  // cost of saving an engine's state.
  const CHUNK = 0x8000;
  let s = "";
  for (let i = 0; i < bytes.length; i += CHUNK) {
    s += String.fromCharCode.apply(null, bytes.subarray(i, i + CHUNK) as unknown as number[]);
  }
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function unb64(text: string): Uint8Array {
  // Plain base64 too, which the native way refuses as base64url.
  if (fromNative && !/[+/]/.test(text)) return fromNative(text, { alphabet: "base64url" });
  const s = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  // A plain loop: through a function for each character this took most of
  // the time of reading an engine's state.
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

async function hexDigest(bytes: Uint8Array): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes as BufferSource));
  return Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
}

/// The vault item holding the vault key wrapped under the passkey
/// `credentialId` (base64url) names.
async function passkeyWrapItem(credentialId: string): Promise<string> {
  return `wrap/passkey/${(await hexDigest(unb64(credentialId))).slice(0, 32)}`;
}

/// An error a person can read, with the server's code when it gave one.
class Problem extends Error {
  constructor(
    message: string,
    public code?: string,
    public status?: number,
    /// With `SPACE_MOVED`: the server and space the community moved to, the
    /// space in digits: it may be past what a number holds exactly.
    public movedTo?: { domain: string; space: string },
  ) {
    super(message);
  }

  /// Of a request refused for its rate: the seconds to wait, where said.
  wait?: number;
  /// With `KEYS_DIFFER`: the key it is said of, hex.
  identity?: string;
}

/// Whose tries to move here are kept (moveTries.ts), by the identity's document.
const triesOf = async (document: string) => b64(await sha256(new TextEncoder().encode(info(document).identity)));

/// Runs `make`, by which the server makes the account, for a move the one in
/// `move`, which is kept until that is settled (moveTries.ts). The page hears
/// that it starts once that is kept, so that the Android app never sends anyone
/// to a page here that knows nothing. An error that leaves open whether it did,
/// as no answer came or this device failed after a yes, says so: the account
/// may be there. So may it where the server no longer knows the sign-up it is
/// to finish: a browser sends a request again by itself whose answer was lost,
/// and the first one used the sign-up up.
async function maybeMade<T>(move: Pick<MoveTry, "name" | "by"> | null, make: () => Promise<T>): Promise<T> {
  const id = move && (await noteTry(await triesOf(movingHandover().document), move.name, move.by));
  if (id) postMessage({ type: "making" } satisfies Push);
  try {
    return await make();
  } catch (error) {
    const usedUp = error instanceof Problem && error.status === 400 && error.code === "NOT_FOUND";
    if (usedUp) throw new Problem("The server's answer was lost, or this took too long. Try again.", "MAYBE_MADE");
    if (error instanceof Problem && error.status !== undefined && error.status < 500) {
      if (id) await dropTry(id);
      throw error;
    }
    throw new Problem(error instanceof Problem ? error.message : plainly(error), "MAYBE_MADE");
  }
}

async function api<T>(
  path: string,
  body: unknown,
  unreachable = "Can't reach the server. Check your connection and try again.",
): Promise<T> {
  let response: Response;
  let text: string;
  try {
    response = await fetch(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
      ...limitOf(path),
    });
    text = await response.text();
  } catch (error) {
    throw new Problem(error instanceof ShutOut ? error.message : unreachable);
  }
  let parsed: unknown = null;
  try {
    parsed = text ? JSON.parse(response.ok ? text : text.replace(/("space":\s*)(\d+)/g, '$1"$2"')) : null;
  } catch {
    // Not JSON: reported below.
  }
  if (!response.ok) {
    const error = parsed as { code?: string; message?: string; moved_to?: { domain: string; space: string } } | null;
    const problem = new Problem(
      error?.message ?? noAnswer("The server", response.status),
      error?.code,
      response.status,
      error?.moved_to,
    );
    if (response.status === 429) problem.wait = Number(response.headers.get("retry-after")) || undefined;
    throw problem;
  }
  return parsed as T;
}

// -- Servers ------------------------------------------------------------------

waysOf({
  /// Another server's door, which the home knows where the account's own
  /// conversations lead there. It isn't asked about any other: it doesn't
  /// know which communities the account is in.
  async ask(host) {
    if (!saved?.token || movedTo() || !talksTo(host)) return null;
    const answer = await authed(saved.token, "POST", "/v1/account/doors", { servers: [host] });
    return answer.ok ? (((await answer.json()) as { doors: Record<string, string> }).doors[host] ?? null) : null;
  },
  changed() {
    keepDoors();
    push();
  },
});

/// Whether a conversation of the account's is hosted at `host`, or has
/// somebody in it who is at home there.
function talksTo(host: string): boolean {
  const there = serverName(host);
  return present(saved!.conversations).some(({ conversation, host: hub }) => {
    if (serverName(hub) === there || serverName(hostOf(conversation)) === there) return true;
    const members = findSpace(conversation)?.screen.view?.community?.members ?? [];
    const friend = present(saved!.friends).find((f) => f.dm === conversation);
    return [...members, ...(friend ? [friend] : [])].some((m) => domainOf(m.address) === there);
  });
}

/// Keeps the doors of other servers with the account, and in its list for its
/// other devices: a new one gets into a private server only by that.
function keepDoors() {
  if (!saved) return;
  const doors = otherWays();
  if (JSON.stringify(doors) !== JSON.stringify(saved.doors ?? {})) {
    saved.doors = doors;
    void persist();
  }
  let list = saved.list;
  for (const { server, addedAt: _added, removedAt: _removed, ...kept } of present(list)) {
    const door = leadingTo(server.split("!")[0]);
    if (!door || kept.door === door) continue;
    // As in `markMembers`.
    list = JSON.parse(mark_entry(JSON.stringify(list), "server", server, true, 0, JSON.stringify({ ...kept, door }))) as ListEntry[];
  }
  if (list !== saved.list) {
    saved.list = list;
    void persist();
    void syncList();
  }
  // A friend's own word is newer than what is known here.
  for (const { identity, address, door } of present(saved.friends)) {
    const known = door?.host === domainOf(address) ? {} : knownDoor(address);
    if (known.door) noteFriend(identity, known);
  }
}

/// The door that leads to the home of `address`, to be kept with a friend.
function knownDoor(address: string): Pick<FriendEntry, "door"> {
  const host = domainOf(address);
  const door = host && leadingTo(host);
  return door ? { door: { host, door } } : {};
}

/// Takes the door the friend or the one who asks, `item`'s sender, gave of
/// their home, to be tried where the one known leads in no longer: one given
/// to nobody else would tell that server who comes with it.
function doorFrom(item: { sender: string; address: string; door: string | null }) {
  const host = domainOf(item.address);
  if (!host || !item.door || host === serverName(saved!.home)) return;
  const friend = present(saved!.friends).find((f) => f.identity === item.sender);
  // Anybody else may claim an address there: it is yet to be confirmed.
  if (!friend || domainOf(friend.address) !== host) return spare(host, item.door, true);
  spare(host, item.door);
  if (friend.door?.host !== host || friend.door.door !== item.door) noteFriend(item.sender, { door: { host, door: item.door } });
}

/// Whether this account has something to say to `identity`: a friend or
/// somebody it asked, and nobody it blocked.
function hears(identity: string): boolean {
  if (!saved || blocked().has(hexOf(identity))) return false;
  return identity in saved.asked || present(saved.friends).some((f) => f.identity === identity);
}

/// The door of this account's home that `identity`, at `address`, may have
/// now: only somebody who hears from this account, and nobody whose checked
/// keys changed until that is acknowledged. Who is at home here needs none.
function doorFor(identity: string, address: string): string | null {
  const home = saved?.home;
  if (!home || movedTo() || domainOf(address) === serverName(home) || !hears(identity)) return null;
  return unseen().some((n) => holdsBack(n) && (n.next === identity || n.old === identity)) ? null : doorOf(home);
}

/// Whether strangers don't get in at this account's home, so that friends
/// elsewhere need its door.
const givesDoor = async () => !!saved && !movedTo() && !!doorOf(saved.home) && (await isHidden(saved.home));

/// Reads the vault, and answers whether this device now knows whom the
/// account's others befriended, removed and blocked. `anyway`: what the home
/// is known to lack doesn't count, but it has to answer.
async function knowsFriends(anyway = false): Promise<boolean> {
  const from = Date.now();
  await readVault();
  return vaultReadAt >= from && (anyway || (vault.hasNewest("friends") && vault.hasNewest("blocked")));
}

/// Whether apps at each server take a friend's door, as its card says, with
/// when to ask again.
const takingDoors = new Map<string, { takes: boolean; until: number }>();
/// Whether those at `host` do; null where it can't be asked.
async function takesDoors(host: string): Promise<boolean | null> {
  const known = takingDoors.get(host);
  if (known && known.until > Date.now()) return known.takes;
  try {
    const response = await fetch(`${originOf(host)}/.well-known/moose/server`, { cache: "no-store", signal: AbortSignal.timeout(HOME_TIMEOUT_MS) });
    if (!response.ok) return null;
    const { doors } = JSON.parse(server_card(new Uint8Array(await response.arrayBuffer()))) as { doors: boolean };
    takingDoors.set(host, { takes: doors, until: doors ? Infinity : Date.now() + ASK_AGAIN_MS });
    return doors;
  } catch {
    return null;
  }
}

/// The doors other devices were told, for this one.
function doorsOfFriends() {
  for (const { door } of present(saved!.friends)) if (door) spare(door.host, door.door);
}

/// Tells friends on other servers this home's door, once it is private and
/// each time the door is another: an answer to their request once more, which
/// their app takes the door from and no one is told of. Each device of the
/// account does so for those no device told yet. One whose home takes no doors
/// is told once it does.
async function tellFriends() {
  if (!saved?.token || !(await givesDoor()) || !(await knowsFriends()) || !saved) return;
  for (const friend of present(saved.friends)) {
    const door = doorFor(friend.identity, friend.address);
    if (!door || friend.toldDoor === door || (await takesDoors(domainOf(friend.address) ?? "")) === false || !saved) continue;
    const waits = saved.outbox.some((o) => o.recipient === friend.identity && o.kind.type === "friendAccept");
    if (!waits) enqueue(friend.address, friend.identity, { type: "friendAccept", dmsAtHome: saved.dmsAtHome }, true);
  }
}

/// Notes that `identity` was told `door`.
function toldDoor(identity: string, door: string) {
  const ask = saved?.asked[identity];
  if (ask) ask.toldDoor = door;
  const friend = present(saved?.friends ?? []).find((f) => f.identity === identity);
  if (friend && friend.toldDoor !== door) noteFriend(identity, { toldDoor: door });
}

/// Takes the door `session`, signed in at `host`, was told.
async function heardDoor(host: string, session: Session | null) {
  const door = session?.door();
  if (door && door !== doorOf(host)) {
    await offer(host, door);
    await enter(host);
  }
  if (!doorOf(host)) return;
  await look(host);
  keepDoors();
}

/// Tells the home which door this device came through, so that it counts as
/// one that gets in, and learns the newest.
async function askHomesDoor() {
  for (let tries = 0; tries < 2 && saved?.token && !movedTo(); tries++) {
    const by = await enter(saved.home);
    const answer = await authed(saved.token, by ? "POST" : "GET", "/v1/account/door", by ? { door: by } : undefined);
    const { door } = answer.ok ? ((await answer.json()) as { door?: string | null }) : {};
    if (!door || door === by || !saved) break;
    await offer(saved.home, door);
  }
  await tellFriends();
}

/// Connects `c` again at once where a door was found that lets this device in.
async function lookForDoor(c: Conn) {
  const found = await afterFailing(c.host);
  if (found === "out") push();
  if (found !== "in" || c.socket || c.closed || c.halted) return;
  if (c.retryTimer) clearTimeout(c.retryTimer);
  connect(c);
}

/// The connections closed to hear a door (`hearDoorSoon`).
const closedForDoor = new WeakSet<WebSocket>();
/// Those closed as the network changed while they were being made.
const closedAnew = new WeakSet<WebSocket>();
/// How long after joining that is, so that what joining sends is through.
const HEAR_DOOR_MS = 2_000;

/// A server says its door as a member signs in, and `c` joined after it had:
/// signs in there again, or this device doesn't get in once the server is
/// private. The home says its own (`askHomesDoor`).
function hearDoorSoon(c: Conn) {
  const { socket } = c;
  if (!socket || c.community || c.host === saved?.home || doorOf(c.host)) return;
  setTimeout(() => {
    if (c.socket !== socket || !c.signedIn || doorOf(c.host)) return;
    closedForDoor.add(socket);
    hangUp(socket);
  }, HEAR_DOOR_MS);
}

/// Connections waiting for their server's word on its door.
const entering = new WeakSet<Conn>();

// -- State ------------------------------------------------------------------

let store: Store | null = null;

function globalStore(): Store {
  if (!store) throw new Problem("The app's storage isn't open yet.");
  return store;
}
/// The messages this device keeps; null while the app flag is off.
let history: History | null = null;
/// What is received while no history opens, kept beside the account for
/// the next start's.
let held: Held | null = null;
let saved: Saved | null = null;
/// Set where the account's keys change, or are about to: the next save says
/// so to the other tabs, which start again from it.
let keysAnew: object | null = null;
const views = new Views(viewOf, (session) => session.view_pending());
const saver = new Saver(
  {
    save: async (texts) => {
      const [account, at] = [saved, store];
      if (!account || !at) return;
      const kept = texts.filter(({ place }) => account.servers[place] ?? account.spaces[place]);
      const anew = keysAnew;
      if (handing) {
        const to = handing;
        await withWritten(true, async (by) => (to.postMessage(at.handOver(account, kept, by, anew !== null)), false));
        throw new HandedAway();
      }
      await storing(() => withWritten(true, (by) => at.save(account, kept, by, anew !== null).then(() => true)));
      if (!anew) return;
      if (keysAnew === anew) keysAnew = null;
      lockChannel.postMessage("keys");
    },
    saveTexts: async (texts) => {
      const at = store;
      if (!saved || !at) return true;
      return !writtenAs && storing(() => withWritten(true, (by) => at.saveQueued(texts, by)));
    },
  },
  (error) => {
    if (error instanceof StaleKey) stale();
    else console.error("moose: couldn't save; trying again with the next change:", error);
  },
);

/// Where the next save goes instead of the disk (`handOver`). That is no save
/// to this worker: what waits for one goes on waiting.
let handing: MessagePort | null = null;
class HandedAway extends Error {}

// -- While storing fails --------------------------------------------------------

/// What the person is told while nothing can be stored on this device; null
/// while it can. Until then no server is connected to: what this device
/// takes or sends rests on what it stored.
let storageWarning: string | null = null;
/// What was written here and sent, whose words no write holds yet: messages
/// by key and edits by `editKey`, each as it is to be kept.
const unstored = new Map<string, KeptUnsent | KeptEdit>();
let storeAgain: ReturnType<typeof setTimeout> | null = null;
/// The waits before storing is tried again, each twice the last. One that
/// works and soon fails again goes on from where they were.
const STORE_AGAIN_MS = [1_000, 15_000] as const;
/// The longest of them where it is room that lacks.
const FULL_AGAIN_MS = 5_000;
let lacksRoom = false;
const STORES_WELL_MS = 60_000;
let storeWait: number = STORE_AGAIN_MS[0];
let storedAt = 0;
/// How often it is asked whether a full disk has room again. Where only
/// writing something tells, that is ever more rarely, by how long it has been
/// full: other programs may miss the room meanwhile.
const ROOM_AGAIN_MS = 2_000;
const ROOM_BY_WRITING_MS = [
  { until: 30_000, every: 2_000 },
  { until: 2 * 60_000, every: 5_000 },
  { until: 10 * 60_000, every: 10_000 },
  { until: Infinity, every: 30_000 },
];
let fullSince = 0;
const COPY_FIRST = "Copy what you haven't sent before you close the app.";
const SLOWLY = `This device takes very long to store anything. Nothing new is sent until it has. ${COPY_FIRST}`;
const FULL = "This device is full.";
const NOT_STORED = "Your message wasn't sent, because this device can't store it. Your words are still here.";
const EDIT_NOT_STORED = "Your edit wasn't sent, because this device can't store it. Copy your words, or save it again later.";

/// Runs `write`, which keeps what engines and the person rest on, once more
/// where the browser's storage broke off, and has the app wait while it fails.
/// One broken off twice is storage failing, though the browser doesn't say so.
/// One that doesn't end is let go on, as a slow disk may still do it, but the
/// person hears of it.
async function storing(write: () => Promise<boolean>): Promise<boolean> {
  const late = setTimeout(() => {
    if (storageWarning) return;
    slowly = true;
    storageWarning = SLOWLY;
    console.error("moose: a write to this device's storage hasn't ended yet");
    push();
  }, SLOWLY_MS);
  try {
    const wrote = await write().catch((error: unknown) => {
      if (isFull(error) || !(storageFailed(error) || wasAborted(error))) throw error;
      return write().catch((again: unknown) => {
        if (wasAborted(again)) notStored(again);
        throw again;
      });
    });
    if (slowly) stored();
    return wrote;
  } catch (error) {
    if (storageFailed(error)) notStored(error);
    else if (slowly) stored();
    throw error;
  } finally {
    clearTimeout(late);
  }
}

/// How long a write may take before the person is told, and whether that is
/// what they are told.
const SLOWLY_MS = 30_000;
let slowly = false;
/// What the last write failed with, where the browser said that it found no
/// room. That the app itself saw too little ends once it sees more.
let foundNoRoom: unknown = null;

function notStored(what: unknown) {
  // One that only says that it was broken off, behind one that found no room,
  // has the same cause, unless the disk has room by now. Of what the browser
  // allows itself, room on the disk says nothing.
  const before = foundNoRoom;
  const isBehind = before !== null && wasAborted(what);
  const hasRoomNow = (free: number | null) => isBehind && saysFull(before) && free !== null && free >= FULL_BYTES;
  const error = isBehind && !hasRoomNow(lastFree()) ? before : what;
  foundNoRoom = (isFull(error) && !isDiskFull(error)) || saysFull(error) ? error : null;
  if (!storageWarning || slowly) {
    slowly = false;
    if (Date.now() - storedAt > STORES_WELL_MS) {
      storeWait = STORE_AGAIN_MS[0];
      fullSince = Date.now();
    }
    storageWarning = whyNotStored(error, null);
    console.error("moose: this device's storage fails; nothing is sent until it works:", what);
  }
  lacksRoom = isFull(error) || saysFull(error);
  giveUpUnstored();
  push();
  void freeBytes().then((free) => {
    if (!storageWarning) return;
    const has = typeof free === "string" ? null : free;
    storageWarning = whyNotStored(hasRoomNow(has) ? what : error, has);
    push();
  });
  // What the browser deleted doesn't come back.
  if (!(error instanceof StorageClosed && error.gone)) tryStoringSoon();
}

/// Whether the app mends what a full disk broke before anything opens it. In a
/// browser a start could cost what is stored, so there the person decides.
let mends = false;
setChecking((is) => postMessage({ type: "checking", is } satisfies Push));
setStuck(() => {
  if (storageWarning) {
    storageWarning = whyNotStored(null, null);
    push();
  }
  if (mends) postMessage({ type: "anew" } satisfies Push);
});

/// Only what this saves ends the wait, however soon another write works: a
/// device that stores one thing and not the next would connect and break off
/// over and over.
function tryStoringSoon() {
  if (storeAgain) return;
  const full = needsRoom();
  const often = () => (asksByWriting() ? ROOM_BY_WRITING_MS.find(({ until }) => Date.now() - fullSince < until)!.every : ROOM_AGAIN_MS);
  const wait = full ? often() : storeWait;
  storeAgain = setTimeout(async () => {
    if (needsRoom() && !(await hasRoom())) {
      storeAgain = null;
      return tryStoringSoon();
    }
    storeAgain = null;
    saver.save().then(stored, () => tryStoringSoon());
  }, wait);
  if (!full) storeWait = Math.min(storeWait * 2, lacksRoom ? FULL_AGAIN_MS : STORE_AGAIN_MS[1]);
}

/// Whether the app found no room to mend what is damaged, and how many bytes it
/// needs to keep that a second time first, where it does.
let mendsFull = false;
let copyTakes = 0;
/// What to ask for where the disk has `free` bytes left; null where that isn't
/// known.
const roomWanted = (free: number | null) => (free !== null && free < 2 * FULL_BYTES + copyTakes ? freeUp(2 * FULL_BYTES + copyTakes - free) : "Free up some space");

const LET_GO = "Close the app everywhere, or restart this device";

/// `free`: the bytes the disk has left, null where that isn't known.
function whyNotStored(error: unknown, free: number | null): string {
  if (error instanceof StorageClosed && error.gone) {
    return `What the app stored on this device was deleted, so nothing is sent or received. ${COPY_FIRST}`;
  }
  if (opensNothing()) {
    return mends
      ? `There is room on this device again, but the app can store something only once it starts anew. It does that by itself, though not during a call or while you fill something in. ${COPY_FIRST}`
      : `The app can't store anything until it is opened anew, so nothing is sent or received. ${COPY_FIRST} Then open it again.`;
  }
  if (isInUse(error)) {
    return `What the app stored here is damaged, and something still uses it, so nothing is sent or received. ${COPY_FIRST} ${LET_GO}, then open it again.`;
  }
  if (isUnread(error)) {
    return `What the app stored here is damaged, and its files couldn't be read or written, so nothing is sent or received. ${COPY_FIRST} Restart this device, then open the app again.`;
  }
  if (isFull(error) || saysFull(error) || (free !== null && free < FULL_BYTES)) {
    const room = roomWanted(free);
    // Whether it does is over by the time this is known (disk.ts).
    const risk = isTorn() && free === null ? "Your browser may have to delete what is stored here. " : "";
    return `${FULL} ${room} on it: until then nothing is sent or received. ${risk}${COPY_FIRST}`;
  }
  return `The app can't store anything on this device right now, so nothing is sent or received. It keeps trying. ${COPY_FIRST}`;
}

// Whatever ran into the storage failing, though nothing waits for it. It may
// be the first to: a save tried now tells the person, unless storing works.
addEventListener("unhandledrejection", (event) => {
  if (!storageFailed(event.reason) && !wasAborted(event.reason)) return;
  event.preventDefault();
  if (storageWarning) return;
  console.warn("moose: this device's storage failed, and nothing waited for it:", event.reason);
  persist().then(
    // Something else was aborted, as a request is: an error like any other.
    () => wasAborted(event.reason) && reportError(event.reason),
    () => undefined,
  );
});

/// Storing works: where it didn't, the app goes on as before.
function stored() {
  if (!storageWarning) return;
  // One that only took long may not have been the one with new keys.
  if (!slowly) void dropForKeys();
  storageWarning = null;
  foundNoRoom = null;
  slowly = false;
  storedAt = Date.now();
  history?.tryNow();
  if (opened) lookAgain();
  // Where the kept messages didn't open, the app's copy may still have them.
  if (history || !KEEP_HISTORY) void askSystem("mendOver");
  // What wasn't sent says so itself.
  for (const c of allConns()) {
    for (const { screen } of [c, ...c.spaces.values()]) {
      if (screen.notice === NOT_STORED || screen.notice === EDIT_NOT_STORED) screen.notice = null;
    }
  }
  for (const c of allConns()) if (!c.socket && !c.retryTimer && !c.closed && !c.halted) connect(c);
  push();
}

/// Takes back from the engines what was written here and couldn't be stored:
/// it would be gone without a word if the app ended now. The person has its
/// words, and sends it again.
function giveUpUnstored() {
  for (const [key, kept] of [...unstored]) {
    unstored.delete(key);
    const edit = "pending" in kept ? null : kept;
    const where = "pending" in kept ? kept.where : placeOfKey(key);
    const sendId = "pending" in kept ? kept.request.sendId : kept.sendId;
    const at = sessionOf(where);
    // One that waits here is in no engine yet.
    if (!edit && queued.has(key)) notGoing(key, NOT_STORED);
    if (!at || !sendId) continue;
    const done = at.session.forget_queued(unb64(sendId));
    // Gone already, or taken back.
    if (!done) continue;
    saver.found([{ place: where, text: b64(done) }]);
    along.waits[sendId] = null;
    at.screen.notice = edit ? EDIT_NOT_STORED : NOT_STORED;
    if (edit) {
      keepEdit(key, notSent(edit, EDIT_NOT_STORED));
      const k = placeKnown(where);
      if (k) markQueued(where, k);
      continue;
    }
    const row = at.screen.pending.find((p) => p.key === key);
    const sent = outgoing.get(key);
    if (!row || !sent) continue;
    row.failed = true;
    keepUnsent(where, row, sent.request);
  }
}

/// Whether `kept`, written now under `key`, has the words that `unstored`
/// waits for, as on their way.
function holdsUnstored(key: string, kept: KeptUnsent | Draft): boolean {
  const waits = unstored.get(key);
  if (!waits) return false;
  if ("pending" in kept) return "pending" in waits && !kept.pending.failed && kept.request.sendId === waits.request.sendId;
  return !("pending" in waits) && !(kept as KeptEdit).why && (kept as KeptEdit).sendId === waits.sendId;
}

/// What is refused while storing fails: it has no words to give back, and
/// would seem done.
const needsStoring = (request: Request) => request.op === "react" || request.op === "deleteMessage";

/// Conversations read from a copy a server keeps for the hub's network,
/// by key: that server's host and the copy's space there.
const readCopies = new Map<string, { host: string; space: string }>();
/// Conversations whose copy is being looked for on the servers their log
/// names to keep copies, by key: the server asked now, and those left.
const seeking = new Map<string, { at: string; left: string[] }>();
/// Connections opened only to look for or read such copies, by host.
const copyConns = new Set<string>();

/// Another tab set this device's lock or changed the account's keys: this
/// one's are gone, so the page reloads rather than writing what the new key
/// can't open, or the account as it was.
function stale() {
  postMessage({ type: "reload" } satisfies Push);
}

// Whatever ran into another tab's change, though nothing waits for it.
addEventListener("unhandledrejection", (event) => {
  if (!(event.reason instanceof StaleKey)) return;
  event.preventDefault();
  stale();
});

/// Rethrows `error`, reloading this tab first when it is another tab's
/// change that refused it.
function staleThrows(error: unknown): never {
  if (error instanceof StaleKey) stale();
  throw error;
}

/// Tells other tabs the lock or the account's keys were changed, so they reload at once
/// rather than at their next write.
const lockChannel = new BroadcastChannel("moose-lock");
lockChannel.onmessage = () => stale();

/// This tab, to the others. It holds the lock of its name for as long as it
/// runs, so they can tell whether what it was sending still goes.
const TAB = crypto.randomUUID();
const tabLock = (tab: string) => `moose-tab-${tab}`;
/// Resolves once it holds that lock.
const running = new Promise<void>((holds) => {
  void navigator.locks.request(tabLock(TAB), () => {
    holds();
    return new Promise(() => {});
  });
});

/// Tells the other tabs the key of a message that wasn't sent, once this one
/// sends it again or removes it.
/// `takes`: whoever still sends that one is to take it back, for the person
/// removed it elsewhere; `took` answers, whether it could.
type OfUnsent = string | { takes: string } | { took: string; done: boolean };
const unsentChannel = new BroadcastChannel("moose-unsent");
const answersTaken = new Set<(key: string, done: boolean) => void>();
unsentChannel.onmessage = ({ data }: MessageEvent<OfUnsent>) => {
  if (typeof data !== "string") {
    if ("takes" in data) {
      const kept = unsent.get(data.takes);
      if (!kept || kept.pending.failed || kept.tab !== TAB) return;
      const done = stopSending(data.takes);
      unsentChannel.postMessage({ took: data.takes, done } satisfies OfUnsent);
      if (done) push();
      return;
    }
    if (data.done && unsent.has(data.took)) {
      forgetUnsent(data.took, true);
      push();
    }
    for (const heard of answersTaken) heard(data.took, data.done);
    return;
  }
  const key = data;
  if (!unsent.get(key)?.pending.failed) return;
  drop(key);
  push();
};

/// The times without input, in minutes, after which a locked device can
/// lock again.
const IDLE_CHOICES = [5, 15, 60];

/// The shortest PIN (digits only) a lock takes.
const PIN_DIGITS = 6;

/// A PIN or password as a lock reads it: canonically equivalent Unicode
/// forms (NFC) are one password, and spaces at either end don't count.
/// Locks already set depend on this form.
function normalPin(pin: string): string {
  return pin.normalize("NFC").trim();
}

function pinSecret(pin: string, way: { salt: Uint8Array; m: number; t: number; p: number }): Uint8Array<ArrayBuffer> {
  return new Uint8Array(lock_pin_secret(normalPin(pin), way.salt, way.m, way.t, way.p));
}

/// A PRF output or a lock's salt as sent by the page: 32 bytes.
function lockBytes(text: string, what: string): Uint8Array<ArrayBuffer> {
  let bytes: Uint8Array;
  try {
    bytes = unb64(text);
  } catch {
    bytes = new Uint8Array(0);
  }
  if (bytes.length !== 32) throw new Problem(`That passkey's ${what} isn't usable.`);
  return new Uint8Array(bytes);
}

/// What the phone opened for a finger or face (base64): 32 bytes.
function phoneBytes(text: string): Uint8Array<ArrayBuffer> {
  const bytes = new Uint8Array(unb64(text));
  if (bytes.length !== 32) throw new Problem("Your phone couldn't check your finger or face. Use your PIN or password.");
  return bytes;
}

/// The secret `given` proves, for the lock of `store`.
async function lockProof(store: Store, given: { pin: string } | { prf: string } | { finger: string }): Promise<Proof> {
  if ("finger" in given) {
    const way = store.way("finger");
    if (!way) throw new Problem("This device isn't locked that way.");
    return { kind: "finger", secret: await fingerSecret(phoneBytes(given.finger), way.salt) };
  }
  if ("prf" in given) return { kind: "passkey", secret: lockBytes(given.prf, "answer") };
  const way = store.typedWay();
  if (!way) throw new Problem("This device has no PIN or password. Use your passkey.");
  const typed = pinSecret(given.pin, way);
  if (way.kind === "pin") return { kind: "pin", secret: typed };
  const system = await systemSecret();
  if (typeof system === "string") throw new Problem(keeperFailed(keeper, system));
  return { kind: "system-pin", secret: await systemPinSecret(typed, system) };
}

const isPin = (given: string) => /^[0-9]+$/.test(normalPin(given));

/// A new PIN or password way, refusing one that is easy to guess. Those set
/// before the rule for passwords still open their device.
async function newPinWay(given: string): Promise<NewWay> {
  const pin = normalPin(given);
  const digits = isPin(pin);
  if (digits && pin.length < PIN_DIGITS) throw new Problem(`Use at least ${PIN_DIGITS} digits.`);
  if (!digits && [...pin].length < MIN_PASSWORD) {
    throw new Problem(`Use at least ${MIN_PASSWORD} characters, or a PIN of at least ${PIN_DIGITS} digits.`);
  }
  const problem = digits ? null : await passwordProblem(pin, saved ? ownNames(saved) : []);
  if (problem) throw new Problem(problem);
  const [m, t, p] = lock_pin_cost();
  const way = { kind: "pin" as const, salt: crypto.getRandomValues(new Uint8Array(16)), m, t, p, digits };
  return { secret: pinSecret(pin, way), way };
}

/// A new passkey way, from the passkey the page made and its PRF output.
function newPasskeyWay(given: LockPasskey): NewWay {
  if (!given.credentialId || given.credentialId.length > 1024) throw new Problem("That passkey isn't usable.");
  const way = { kind: "passkey" as const, credentialId: given.credentialId, salt: lockBytes(given.salt, "salt") };
  return { secret: lockBytes(given.prf, "answer"), way };
}

/// Waits this long for the home when unlocking with remote wipe on.
const LOCK_OPEN_MS = 15_000;

/// The home's side of remote wipe: this site's own server, which keeps
/// the shares. Opening needs no session; storing and deleting need the
/// account's.
function homeLock(): Remote {
  const signedIn = () => {
    if (!saved?.token || saved.home !== location.host) {
      throw new Problem("Remote wipe works only on your home server's own site, signed in.");
    }
    return saved.token;
  };
  return {
    async open(id, auth) {
      let response: Response;
      try {
        response = await fetch("/v1/device-lock/open", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ id, auth: b64(auth) }),
          signal: AbortSignal.timeout(LOCK_OPEN_MS),
        });
      } catch {
        throw new Problem(
          shutOut(location.host) ? new ShutOut(location.host).message : `Your home server, ${location.host}, can't be reached, and this device needs it to unlock. Try again once you're online.`,
          "UNREACHABLE",
        );
      }
      if (response.status === 403) {
        const body = (await response.json().catch(() => ({}))) as { tries_left?: number };
        throw new RemoteWrong(typeof body.tries_left === "number" ? body.tries_left : null);
      }
      if (response.status === 404) {
        // Only the home's own answer means the share is gone; any other
        // 404 (a proxy, a route) mustn't offer only to erase.
        const body = (await response.json().catch(() => ({}))) as { code?: string };
        if (body.code === "NOT_FOUND") throw new LockGone();
        throw new Problem(`Your home server, ${location.host}, couldn't open the lock. Try again.`);
      }
      if (response.status === 429) throw new Problem("Too many tries from your network. Try again later.", "LIMITED");
      if (!response.ok) throw new Problem(`Your home server, ${location.host}, couldn't open the lock. Try again.`);
      const body = (await response.json()) as { share: string; failures: number };
      return { share: new Uint8Array(unb64(body.share)), failures: body.failures };
    },
    async put(id, share, auths, keep) {
      // It may drop a share left from before, which takes the proof.
      await proveSession();
      const response = await authed(signedIn(), "PUT", "/v1/account/device-lock", {
        id,
        share: b64(share),
        auths: auths.map(b64),
        keep,
      });
      if (!response.ok) {
        const body = (await response.json().catch(() => ({}))) as { message?: string };
        throw new Problem(body.message ?? "Your home server didn't store the lock. Try again.");
      }
    },
    async remove(id) {
      const response = await authed(signedIn(), "DELETE", `/v1/account/device-lock/${id}`);
      if (!response.ok) throw new Problem("Your home server didn't delete an old share.");
    },
  };
}

/// What a lock change or check that failed tells the page.
function lockFailure(error: unknown, proof: Proof | null): never {
  if (error instanceof WrongUnlock) {
    throw new Problem(
      (proof?.kind === "pin" || proof?.kind === "system-pin") && !/tries? left/.test(error.message)
        ? "That isn't your current PIN or password."
        : error.message,
      "WRONG",
    );
  }
  if (error instanceof LockGone) throw new Problem(error.message, "GONE");
  if (error instanceof AuthMissing) throw new Problem(error.message, "AUTH_MISSING");
  return staleThrows(error);
}

/// How a locked device opens, as the page is told.
function lockedWays(info: LockInfo): LockedWays {
  return {
    ...(info.remote ? { remote: location.host } : {}),
    ...(info.pin ? { pin: info.pin } : {}),
    ...(info.passkey ? { passkey: { credentialId: info.passkey.credentialId, salt: b64(info.passkey.salt) } } : {}),
    ...(info.finger ? { finger: { sealed: b64(info.finger.sealed) } } : {}),
    ...(info.account ? { account: true } : {}),
    ...(info.kept ? { kept: true } : {}),
    ...(systemWhy ? { store: { kind: keeper, error: systemWhy } } : {}),
    ...(wentBack ? { back: true as const } : {}),
  };
}

// -- The room on the disk -------------------------------------------------------

// Sealing everything here again under a new key writes about all of it once
// more before the old goes, and a browser whose disk fills up meanwhile may
// lose its databases whole.

/// How many times over what is there is written, and what stays free beside.
const WRITTEN_AGAIN = 1.25;
const SPARE_BYTES = 200_000_000;
/// Less free than this, and the disk counts as full.
const FULL_BYTES = 50_000_000;

/// The bytes this user may still write, "none" where the app has no way to
/// tell (the website), "later" where it gave none.
async function freeBytes(): Promise<number | "none" | "later"> {
  const { bytes, error } = await askSystem("freeSpace");
  if (error === "none") return "none";
  return typeof bytes === "number" && bytes >= 0 ? bytes : "later";
}

/// Whether there is room to seal everything again: how many bytes are
/// `short`, 0 where none are. `took` as in `Store.room`.
async function roomToSeal(took?: number): Promise<{ used: number; short: number } | "none" | "later"> {
  const free = await freeBytes();
  if (typeof free === "string") return free;
  const { usage, quota, usageDetails } = (await navigator.storage.estimate()) as StorageEstimate & { usageDetails?: { indexedDB?: number } };
  const used = usageDetails?.indexedDB ?? usage;
  if (used === undefined) return "later";
  // What was written since it began takes its room already. Half the spare is
  // let go then: a little written by others mustn't keep the device shut.
  const needed =
    took === undefined ? used * WRITTEN_AGAIN + SPARE_BYTES : Math.max(0, took * WRITTEN_AGAIN - Math.max(0, used - took)) + SPARE_BYTES / 2;
  const room = Math.min(free, quota === undefined ? Infinity : quota - (usage ?? 0));
  return { used, short: Math.max(0, Math.ceil(needed - room)) };
}

/// The bytes to free before what began can go on; null where that isn't known.
async function shortToFinish(took: number | undefined): Promise<number | null> {
  const room = took === undefined ? "none" : await roomToSeal(took);
  return typeof room === "string" ? null : room.short;
}

const ROOM_UNKNOWN = "The app couldn't tell how much room this device has left, so nothing was changed. Quit the app and open it again.";

/// `Store.room` for this app.
async function needRoom(took?: number): Promise<number | null> {
  let room = await roomToSeal(took);
  if (took === undefined && typeof room !== "string" && room.short > 0 && (await history?.makeRoom().catch(() => false))) room = await roomToSeal(took);
  // What began isn't held up by a missing answer, which may never come.
  if (room === "none" || (room === "later" && took !== undefined)) return null;
  if (room === "later") throw new Problem(ROOM_UNKNOWN);
  if (room.short === 0) return room.used;
  if (took === undefined) throw new Problem(`${freeUp(room.short)} on this device first. Nothing was changed.`);
  throw new NoRoom(`${freeUp(room.short)} on this device, then quit the app and open it again.`);
}

/// After a full disk even looking would open the databases (disk.ts).
const stillHere = async () => (isTorn() ? " What is stored here isn't touched until then." : (await Store.holds()) ? " Your messages are still here." : "");

/// Runs `job`, which opens this device; where the disk is too full for it,
/// says so in place of what the browser says.
async function opening<T>(job: () => Promise<T>): Promise<T> {
  try {
    return await job();
  } catch (error) {
    if (isInUse(error)) {
      throw new Problem(
        `What the app stored here is damaged, and it can't be mended while something still uses it. ${LET_GO}, then open the app again. What is stored here isn't touched until then.`,
        "IN_USE",
      );
    }
    if (isUnread(error)) {
      throw new Problem(
        "The app couldn't read what it stored here, or couldn't write to it. This device's storage may be failing, or another program may be in the way, such as a virus scanner. Restart this device, then open the app again. What is stored here isn't touched until then.",
        "MEND_UNREAD",
      );
    }
    if (!storageFailed(error) && !wasAborted(error)) throw error;
    let free = isFull(error) || saysFull(error) ? 0 : await freeBytes();
    // A browser says neither how much there is nor, at times, that this is why.
    if (typeof free === "string" && !(await hasRoom())) free = 0;
    if (typeof free === "string" || free >= FULL_BYTES) throw error;
    console.error("moose: the disk is full:", error);
    const left = await freeBytes();
    throw new Problem(`This device is full, so the app can't open. ${roomWanted(typeof left === "string" ? null : left)}, then open the app again.${await stillHere()}`, mendsFull ? "MEND_FULL" : "FULL");
  }
}

// -- The system's key store -----------------------------------------------------

/// The calls the page makes for the worker (system.ts), until it answers.
const systemAsked = new Map<number, (answer: KeyStoreAnswer) => void>();
let systemCalls = 0;

/// How long the desktop app may take to mend what a full disk left.
const MEND_MS = 30_000;

function askSystem(call: KeyStoreCall, bytes?: Uint8Array): Promise<KeyStoreAnswer> {
  const id = systemCalls++;
  return new Promise((resolve) => {
    systemAsked.set(id, resolve);
    postMessage({ type: "system", id, call, bytes } satisfies Push);
  });
}

/// Why `answer` holds nothing of use. One this app doesn't know, a later
/// app's, is as none yet.
const systemError = ({ error }: KeyStoreAnswer): KeyStoreError =>
  error === "refused" || error === "none" || error === "lost" ? error : "later";

/// What keeps the key in this run of the app, as last told.
let keeper: KeyStoreKind | null = null;

/// The system's key store in this run of the app, or why there is none.
async function systemHere(): Promise<{ kind: KeyStoreKind; run: string } | KeyStoreError> {
  const { kind, run, error } = await askSystem("keyStore");
  if (error !== undefined) return systemError({ error });
  if (kind === "none") return "none";
  if ((kind !== "windows" && kind !== "android" && kind !== "keyring") || !run) return "later";
  keeper = kind;
  return { kind, run };
}

/// Opens `blob`, which holds the secret whose hash is `hash`.
async function openSealed(blob: Uint8Array, hash: Uint8Array): Promise<{ secret: Uint8Array<ArrayBuffer>; again: boolean } | KeyStoreError> {
  const answer = await askSystem("openKey", blob);
  if (!(answer.secret instanceof Uint8Array)) return systemError(answer);
  const secret = new Uint8Array(answer.secret);
  if (!sameBytes(await sha256(secret), hash)) return "lost";
  return { secret, again: answer.again === true };
}

/// A new secret sealed by the system's key store, seen to open.
async function sealNew(): Promise<{ secret: Uint8Array<ArrayBuffer>; system: SystemSeal } | KeyStoreError> {
  const secret = crypto.getRandomValues(new Uint8Array(32));
  const answer = await askSystem("sealKey", secret);
  if (!(answer.blob instanceof Uint8Array)) return systemError(answer);
  const system = { blob: new Uint8Array(answer.blob), hash: await sha256(secret) };
  const opened = await openSealed(system.blob, system.hash);
  if (typeof opened === "string") return opened === "lost" ? "later" : opened;
  return { secret, system };
}

/// The secret the system's key store keeps for this device, or why it gives
/// none. What it asks to have sealed anew is, beside the one there, whose
/// place it takes once it opened in another run of the app: that it opens
/// in the run that sealed it shows little.
async function systemSecret(): Promise<Uint8Array<ArrayBuffer> | KeyStoreError> {
  const at = globalStore();
  const seal = at.system();
  if (!seal) return "none";
  const here = await systemHere();
  if (typeof here === "string") return here;
  const change = (to: (now: SystemSeal) => SystemSeal) =>
    at
      .changeSystem((now) => (sameBytes(now.hash, seal.hash) ? to(now) : now))
      .catch((error: unknown) => console.warn("moose: what the system's key store sealed anew wasn't kept:", error));
  const next = seal.next?.run === here.run ? null : seal.next;
  if (next) {
    const opened = await openSealed(next.blob, seal.hash);
    if (typeof opened !== "string") {
      await change(({ hash }) => ({ blob: next.blob, hash }));
      return opened.secret;
    }
    if (opened === "lost") await change(({ blob, hash }) => ({ blob, hash }));
  }
  const opened = await openSealed(seal.blob, seal.hash);
  if (typeof opened === "string") return opened;
  if (opened.again && !seal.next) {
    const { blob } = await askSystem("sealKey", opened.secret);
    if (blob instanceof Uint8Array) await change((now) => ({ ...now, next: { blob: new Uint8Array(blob), run: here.run } }));
  }
  return opened.secret;
}

/// The proof this run was unlocked with, while the lock is as it was then
/// and a trial waits: the move to the system's key store, some time after the
/// start, takes the PIN or password there along.
let unlockedBy: Proof | null = null;
/// The proof that the person who opened this device with its account's
/// password may give it a new PIN or password, until they did or didn't.
let accountProof: Proof | null = null;

/// Once another way opened this device, whose key the system's key store
/// lost: has it keep a new secret in place of that one. The other ways stay.
/// That is safe in this same run, unlike the first move (`keepBySystem`): a
/// way that needs no key store is always among them, as `takeTrial` and
/// `setKept` refuse the store alone, so a new secret lost too costs nothing
/// but this once more.
async function mendSystem(proof: Proof, why: KeyStoreError | null) {
  const at = globalStore();
  if (why !== "lost" || !at.way("system")) return;
  const made = await sealNew();
  if (typeof made === "string") return;
  const next: NextWays = {
    system: { secret: made.secret, way: { kind: "system" } },
    pin: at.way("pin") ? "keep" : null,
    account: at.way("account") ? "keep" : null,
  };
  await at.relock(proof, next, KEEP_HISTORY, null, null, made.system);
}

/// Why the system's key store didn't open this device at its start.
let systemWhy: KeyStoreError | null = null;

/// Goes on to the other ways while the system's key store is waited for.
let dontWait: (() => void) | null = null;

/// What the system's key store gives at a start, or "later" once the person
/// chose not to wait. An answer that still comes then has the page start
/// again, for as long as nothing else opened this device.
async function secretAtStart(): Promise<Uint8Array<ArrayBuffer> | KeyStoreError> {
  const asked = systemSecret();
  const other = new Promise<"other">((resolve) => (dontWait = () => resolve("other")));
  const first = await Promise.race([asked, other]);
  dontWait = null;
  if (first !== "other") return first;
  void asked.then(
    (late) => typeof late !== "string" && globalStore().locked() && stale(),
    (error: unknown) => console.warn("moose: the system's key store failed:", error),
  );
  return "later";
}

/// Opens the account this device keeps, or says how it opens.
async function openOrLocked(): Promise<InitReply> {
  const at = globalStore();
  const locked = at.locked();
  // Another tab may set a lock meanwhile.
  if (!locked) return openAccount(stepAsked).catch(staleThrows);
  systemWhy = null;
  if (at.way("system") || at.way("system-pin")) {
    const secret = await secretAtStart();
    if (typeof secret === "string") systemWhy = secret;
    else if (at.way("system")) {
      const opened = await at.unlock({ kind: "system", secret }, KEEP_HISTORY, null).catch((error: unknown) => {
        if (error instanceof WrongUnlock) return null;
        throw error;
      });
      if (opened) {
        if (opened.rekeyed) lockChannel.postMessage("locked");
        return openAccount(stepAsked).catch(staleThrows);
      }
      systemWhy = "lost";
    }
  }
  return { locked: lockedWays(locked) };
}

/// Opens this device with `proof`.
async function unlockWith(proof: Proof) {
  const at = globalStore();
  try {
    const opened = await at.unlock(proof, KEEP_HISTORY, homeLock());
    if (opened.rekeyed) lockChannel.postMessage("locked");
    if (await at.trial()) unlockedBy = proof;
    await mendSystem(proof, systemWhy).catch((error: unknown) => console.warn("moose: the system's key store keeps no new key:", error));
    return opened;
  } catch (error) {
    if (error instanceof WrongUnlock) throw new Problem(error.message, "WRONG");
    if (error instanceof LockGone) throw new Problem(error.message, "GONE");
    throw error;
  }
}

/// Opens this device by its account: signs in without naming a device, so
/// that none is added, for the secret the vault keeps for this one.
async function unlockByAccount(asTyped: string, password: string): Promise<OpenedByAccount> {
  const at = globalStore();
  const way = at.way("account");
  if (!at.locked() || !way) throw new Problem("This device isn't locked.");
  const { session, exportKey } = await underItsName(asTyped, (name) => signInByPassword(name, password));
  let secret: Uint8Array<ArrayBuffer>;
  let signedInAt: number | null;
  try {
    const items = await vaultItems(session.token);
    secret = deviceSecretIn(items, way.item, exportKey);
    signedInAt = await startOf(session.token);
  } finally {
    void signOut(session.token);
  }
  const proof: Proof = { kind: "account", secret };
  const { failures, total } = await unlockWith(proof).catch((error: unknown) => {
    throw error instanceof Problem && error.code === "WRONG" ? new Problem(OPENS_NOTHING, "WRONG") : error;
  });
  ownSignIn = signedInAt;
  const ask = at.asksProof();
  accountProof = ask ? proof : null;
  const opened = await openAccount(stepAsked).catch(staleThrows);
  void tookSignIn({ exportKey });
  return { ...opened, ask, wrongTries: failures, totalTries: total };
}

/// Said once the password was right: whose device this is can't be told
/// before it opens.
const OPENS_NOTHING =
  "Your password is right, but it doesn't open this device. Perhaps the device belongs to another account of yours. Or your server was put back to an older copy: ask whoever runs it before you erase anything.";

/// The secret of this device's vault item `item`, among the `items` of the
/// account whose password gave `exportKey`.
function deviceSecretIn(items: VaultItem[], item: string, exportKey: string): Uint8Array<ArrayBuffer> {
  const wrapped = items.find((i) => i.item === "wrap/password");
  if (!wrapped) throw new Problem("Your server didn't give what your password opens. Try again in a moment.");
  const vaultKey = unwrap_for_password(wrapped.ciphertext, exportKey);
  const held = (name: string) => {
    const found = items.find((i) => i.item === name);
    if (!found) return null;
    try {
      return new TextDecoder().decode(vault_open(vaultKey, name, found.ciphertext));
    } catch {
      return null;
    }
  };
  const key = deviceKeyIn(held(item));
  if (key?.secret) return key.secret;
  // The index names what the server left out.
  if (!key && indexOf(held("index") ?? "")?.items[item]) {
    throw new Problem("Your server didn't give what opens this device, though your account has it. Try again later, or use another way to open it.");
  }
  throw new Problem(OPENS_NOTHING, "WRONG");
}

/// When the session `token` began, by the home's clock; null where it
/// doesn't say.
async function startOf(token: string): Promise<number | null> {
  try {
    const response = await authed(token, "GET", "/v1/account/sessions");
    const { sessions } = (await response.json()) as { sessions: { current: boolean; created: number }[] };
    return sessions.find((s) => s.current)?.created ?? null;
  } catch {
    return null;
  }
}

/// When this device signed in to be opened by its account, by the home's
/// clock: the person isn't told of that sign-in here.
let ownSignIn: number | null = null;

// Vault items `device-key/<32 hex>`: each device's own holds the secret of its
// `account` way, for a sign-in to open it where nothing else does. One no
// longer needed is emptied, never deleted, so that one missing always means
// that the home left it out, and is used again.

const DEVICE_KEY = "device-key/";

interface DeviceKeyItem {
  v: 1;
  device?: string;
  secret?: string;
  gone?: true;
}

/// What `text`, such an item's, holds; null where it is none.
function deviceKeyIn(text: string | null): { device: string; secret: Uint8Array<ArrayBuffer> | null } | null {
  try {
    const { device, secret, gone } = JSON.parse(text!) as Partial<DeviceKeyItem>;
    const bytes = !gone && secret ? new Uint8Array(unb64(secret)) : null;
    return { device: device ?? "", secret: bytes?.length === 32 ? bytes : null };
  } catch {
    return null;
  }
}

/// The secret in the vault that opens this device, once it is known here.
let ownKey: DeviceKey | null = null;

const thisDevice = () => public_key_of(keysOf(saved!).deviceSeed);
const deviceKeyItem = (secret: Uint8Array): DeviceKeyItem => ({ v: 1, device: thisDevice(), secret: b64(secret) });

/// Notes `key` as this device's own, which it puts back where the vault has
/// an older one or none.
function noteOwnKey(key: DeviceKey | null) {
  if (ownKey) vault.hold(ownKey.item, null);
  ownKey = key;
  if (key) vault.hold(key.item, () => ({ ...deviceKeyItem(key.secret) }));
}

/// The one job at a time that changes how this device's key is kept, also of
/// this app's other tabs.
function keeping<T>(job: () => Promise<T>): Promise<T> {
  return navigator.locks.request("moose-key-store", job) as Promise<T>;
}

/// Whether the system's key store may be given this device's key to keep, or
/// what stands in the way, but for the store itself.
function keepable(): KeyStoreState | null {
  const at = globalStore();
  if (!saved?.token || !saved.vaultKey || saved.keyChange || keysUnsettled || accountLost) return "signedOut";
  if (saved.home !== location.host || movedTo()) return "moved";
  if (at.passkeyWay()) return "passkey";
  const own = at.way("pin");
  if (passwordKnown === false && !(own && !own.digits)) return "noPassword";
  if (!saved.keyStore) return passwordKnown === false ? "own" : "password";
  // A recovery key kept nowhere else goes along only once this device saw the
  // account's password open what the home has of it: the copy shows that.
  if (saved.recovery && passwordKnown !== false && !passwordCopied()) return "password";
  return null;
}

/// Whether the account has a password, by its vault as last read; null
/// before that.
let passwordKnown: boolean | null = null;
/// The last try to have the system's key store keep the key failed.
let keepFailed = false;

/// Has the system's key store keep this device's key, in two runs of the
/// app. The first makes what will open it, and sees each part open, with
/// nothing changed yet. A later one sees them open again, as a store may
/// give back in one run what it never wrote down, and only then puts the key
/// under them. Anything that is missing leaves the device as it is.
async function keepBySystem() {
  const at = globalStore();
  if (at.isKept()) return;
  if (saved?.recovery && copiesOpen === null) await lookAtCopies();
  if (keepable()) return;
  const here = await systemHere();
  if (typeof here === "string" || !KEY_STORES_OFFERED.includes(here.kind)) return;
  const room = await roomToSeal();
  if (typeof room === "string" || room.short > 0) return;
  keepFailed = true;
  const trial = await at.trial();
  if (trial?.run !== here.run && !(trial && (await takeTrial(trial)))) await makeTrial(here.run);
  keepFailed = !at.isKept() && !(await at.trial());
}

/// Makes a trial in this `run`.
async function makeTrial(run: string) {
  const at = globalStore();
  await at.setTrial(null);
  unlockedBy = null;
  const made = await sealNew();
  if (typeof made === "string") return;
  const listing = await vault.list();
  if (!listing) return;
  const hasPassword = listing.items.some((i) => i.item === "wrap/password");
  const own = at.way("pin");
  // Never by the store alone.
  if (!hasPassword && (!own || own.digits)) return;
  const account = hasPassword ? await putDeviceKey(listing) : null;
  if (hasPassword && !account) return;
  await at.setTrial({ system: made.system, account, run });
}

/// The name of an emptied item, or of a new one.
async function unusedItem(listing: Listing): Promise<string> {
  const emptied = listing.items.find(({ item }) => item.startsWith(DEVICE_KEY) && deviceKeyIn(vaultText(listing, item))?.secret === null);
  return emptied?.item ?? DEVICE_KEY + (await hexDigest(crypto.getRandomValues(new Uint8Array(32)))).slice(0, 32);
}

/// Puts a new secret in the vault for this device, and reads it back.
async function putDeviceKey(listing: Listing): Promise<Trial["account"]> {
  const secret = crypto.getRandomValues(new Uint8Array(32));
  const item = await unusedItem(listing);
  await vault.change(item, (held) => (held && !held.gone ? null : { ...deviceKeyItem(secret) }));
  const kept = await readDeviceKey(item);
  return kept && kept !== "unread" && sameBytes(kept, secret) ? { item, hash: await sha256(secret) } : null;
}

/// This device's secret in the vault's `item`: null where it holds none for
/// this device, "unread" where the home doesn't answer.
async function readDeviceKey(item: string): Promise<Uint8Array<ArrayBuffer> | null | "unread"> {
  const listing = await vault.list().catch(() => null);
  if (!listing || !saved) return "unread";
  const key = deviceKeyIn(vaultText(listing, item));
  return key?.device === thisDevice() ? key.secret : null;
}

/// The text of `item` in `listing`; null where it isn't there or doesn't open.
function vaultText(listing: Listing, item: string): string | null {
  const found = listing.items.find((i) => i.item === item);
  try {
    return found ? new TextDecoder().decode(vault_open(saved!.vaultKey!, item, found.ciphertext)) : null;
  } catch {
    return null;
  }
}

/// Puts this device's key under what `trial` made in an earlier run of the
/// app, once all of it opened again. Resolves false where another trial is
/// to be made, and true also where it goes on in a later run.
async function takeTrial(trial: Trial): Promise<boolean> {
  const at = globalStore();
  const opened = await openSealed(trial.system.blob, trial.system.hash);
  if (typeof opened === "string") return opened !== "lost";
  const system = opened.secret;
  const news: NewWay[] = [];
  if (trial.account) {
    const { item, hash } = trial.account;
    const secret = await readDeviceKey(item);
    if (secret === "unread") return true;
    if (!secret || !sameBytes(await sha256(secret), hash)) return false;
    news.push({ secret, way: { kind: "account", item } });
  }
  const typed = at.way("pin");
  // A PIN or password goes along, by what it was typed as at this start.
  const proof = typed && unlockedBy?.kind === "pin" ? unlockedBy : null;
  if (!typed) news.push({ secret: system, way: { kind: "system" } });
  else if (!proof) return true;
  else if (typed.digits) {
    const { salt, m, t, p } = typed;
    news.push({ secret: await systemPinSecret(proof.secret, system), way: { kind: "system-pin", salt, m, t, p } });
  } else {
    const { salt, m, t, p } = typed;
    news.push({ secret: proof.secret, way: { kind: "pin", salt, m, t, p, digits: false } });
  }
  if (!news.some(({ way }) => way.kind === "account" || way.kind === "pin")) return false;
  const first = !at.isLockSet();
  try {
    await at.startKeeping(news, { blob: trial.system.blob, hash: trial.system.hash }, keptForLock(), at.isRemote() ? homeLock() : null, proof, homeLock());
  } finally {
    // Also where it failed with the messages still to be sealed again, which
    // the next start goes on with: the lock is the new one then.
    if (at.isKept()) {
      unlockedBy = null;
      noteOwnKey(await at.deviceKey());
    }
  }
  // Other tabs reload: what they hold is the old key.
  lockChannel.postMessage(first ? "locked" : "changed");
  return true;
}

/// Gives this device's `account` way a new secret, whose place in the vault
/// is `item`, as nothing holds the one it had.
async function renewAccountWay(item: string) {
  const at = globalStore();
  const system = await systemSecret();
  if (typeof system === "string") return;
  const secret = crypto.getRandomValues(new Uint8Array(32));
  const next: NextWays = {
    system: "keep",
    pin: at.way("pin") ? "keep" : null,
    account: { secret, way: { kind: "account", item } },
  };
  await at.relock({ kind: "system", secret: system }, next, keptForLock(), null, homeLock());
  noteOwnKey({ item, secret });
  lockChannel.postMessage("changed");
}

/// Sees that the vault still holds this device's secret, for this device, and
/// empties the items of devices that are off the account, and those this one
/// made and doesn't use.
async function tendDeviceKeys() {
  const at = globalStore();
  if (!saved?.token || !saved.vaultKey || saved.home !== location.host || keysUnsettled || saved.keyChange || movedTo()) return;
  // Read before the account's devices are: one added meanwhile, whose item
  // this holds, is on them then.
  const listing = await vault.list();
  const newest = listing && (await homeDocument(homeName(saved)));
  if (!newest || !saved) return;
  const known = info(keysOf(saved).document).version;
  if (info(newest).version < known) return;
  const me = thisDevice();
  const devices = info(newest).devices.map((d) => d.device);
  if (!devices.includes(me)) return;
  let way = at.way("account");
  if (way && ownKey?.item !== way.item) {
    // Closed before this device kept its own copy.
    const secret = deviceKeyIn(vaultText(listing, way.item))?.secret;
    if (secret && (await at.check({ kind: "account", secret }, homeLock()).then(() => true, () => false))) {
      await at.keepDeviceKey({ item: way.item, secret });
      noteOwnKey({ item: way.item, secret });
    } else if (at.way("system")) {
      await renewAccountWay(await unusedItem(listing));
      way = at.way("account");
    }
  }
  const own = ownKey;
  if (way && own) {
    const there = deviceKeyIn(vaultText(listing, own.item));
    if (there?.device !== me || !there.secret || !sameBytes(there.secret, own.secret)) {
      await vault.change(own.item, () => ({ ...deviceKeyItem(own.secret) }));
    }
  }
  const trial = await at.trial();
  for (const { item } of listing.items) {
    if (!item.startsWith(DEVICE_KEY) || item === way?.item || item === trial?.account?.item) continue;
    const key = deviceKeyIn(vaultText(listing, item));
    if (!key?.secret) continue;
    // Another device's is needed until the person removed it: a document
    // without it may be one that they refuse.
    if (key.device !== me && (devices.includes(key.device) || !(await wasRemoved(key.device)))) continue;
    await vault.change(item, (held) => (held && !held.gone && held.device === key.device ? { v: 1, gone: true } : null));
  }
  if (saved?.keyToEmpty && deviceKeyIn(vaultText((await vault.list()) ?? listing, saved.keyToEmpty))?.secret === null) {
    delete saved.keyToEmpty;
    await persist();
  }
}

/// What this device does about its key each time it starts, and whenever
/// something that stood in the way of it may be gone.
function tendKey(): Promise<void> {
  return keeping(async () => {
    await keepBySystem();
    const at = globalStore();
    if (at.isKept() || saved?.keyToEmpty || (await at.trial())) await tendDeviceKeys();
  }).catch((error: unknown) => {
    if (error instanceof StaleKey) stale();
    else console.warn("moose: how this device's key is kept wasn't seen to; the next start tries again:", error);
  });
}

/// How the system's key store and this device stand, for the settings; null
/// where it isn't offered, whether or not it answers.
async function systemState(): Promise<SystemState | null> {
  const at = globalStore();
  if (at.isKept()) return { kind: keeper, state: "used" };
  const here = await systemHere();
  const its = typeof here === "string" ? likelyStore() : here.kind;
  if (its && !KEY_STORES_OFFERED.includes(its)) return null;
  if (here === "none") return { kind: null, state: "none" };
  if (typeof here === "string") return { kind: keeper, state: "failed" };
  const { kind } = here;
  if (passwordKnown === null && saved?.token) await vault.list().catch(() => null);
  if (saved?.recovery && copiesOpen === null) await lookAtCopies().catch(copyFailed);
  const trial = await at.trial();
  const waitsFor = trial ? null : keepable();
  if (waitsFor && waitsFor !== "password" && waitsFor !== "own") return { kind, state: waitsFor };
  const room = await roomToSeal();
  if (typeof room === "string") return { kind, state: "room", short: null };
  if (room.short > 0) return { kind, state: "room", short: room.short };
  return { kind, state: waitsFor ?? (keepFailed && !trial ? "failed" : "waits") };
}

/// Throws unless `password` is the account's, by the home's own answer to it,
/// which only that opens, and by the vault key it unwraps. Answers the key
/// that this gave.
async function provePassword(password: string): Promise<SignInKey> {
  if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device first.");
  const wrong = "That isn't your account password.";
  const login = new PasswordLogin(password);
  try {
    const started = await api<{ response: string }>("/v1/account/password/login/start", { name: homeName(saved), request: login.request });
    let exportKey: string;
    try {
      exportKey = (JSON.parse(login.finish(password, started.response)) as { exportKey: string }).exportKey;
    } catch {
      throw new Problem(wrong, "WRONG");
    }
    const wrapped = (await vaultItems(saved.token)).find((i) => i.item === "wrap/password");
    let vaultKey = "";
    try {
      vaultKey = unwrap_for_password(wrapped?.ciphertext ?? "", exportKey);
    } catch {
      // As another one.
    }
    if (vaultKey !== saved.vaultKey) throw new Problem("Your server didn't give what your password opens. Try again in a moment.");
    await tookSignIn({ exportKey });
    return { exportKey };
  } finally {
    login.free();
  }
}

/// The same of a passkey, by the vault key its output unwraps.
async function provePasskey(given: { prfOutput: string; credentialId: string }): Promise<SignInKey> {
  if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device first.");
  const item = await passkeyWrapItem(given.credentialId);
  const wrapped = (await vaultItems(saved.token)).find((i) => i.item === item);
  let vaultKey = "";
  try {
    vaultKey = unwrap_for_passkey(wrapped?.ciphertext ?? "", given.prfOutput, given.credentialId);
  } catch {
    // As another one.
  }
  if (vaultKey !== saved.vaultKey) throw new Problem("That passkey isn't your account's. Use the one you sign in with.", "WRONG");
  await tookSignIn(given);
  return given;
}

/// Starts to have the system's key store keep this device's key, for someone
/// who asked for it.
async function useSystem(given: { password: string } | { current: { pin: string } }) {
  if ((await needRoom()) === null) throw new Problem(ROOM_UNKNOWN);
  if ("password" in given) await provePassword(given.password);
  else {
    const proof = await lockProof(globalStore(), given.current);
    await globalStore()
      .check(proof, homeLock())
      .catch((error: unknown) => lockFailure(error, proof));
  }
  if (!saved) return;
  saved.keyStore = true;
  await persist();
  await keepBySystem();
  if (!globalStore().isKept() && !(await globalStore().trial())) {
    throw new Problem("That didn't work this time. The app tries again after you quit it and open it again.");
  }
}

/// Sets, changes or turns off the lock of a device that keeps its own key.
async function setLock(request: Extract<Request, { op: "lockSet" }>) {
  if (!store || !saved) throw new Problem("Make an account first.");
  if (store.isKept()) throw new Problem("This device's lock changed. Try again.");
  if (store.asksProof() && !request.current) throw new Problem("Enter your current PIN or use your passkey.");
  const proof = request.current ? await lockProof(store, request.current) : null;
  if ((request.pin === "keep" && !store.hasPin()) || (request.passkey === "keep" && !store.passkeyWay())) {
    throw new Problem("This device's lock changed. Try again.");
  }
  const pin = request.pin && request.pin !== "keep" ? await newPinWay(request.pin.pin) : request.pin;
  const passkey = request.passkey && request.passkey !== "keep" ? newPasskeyWay(request.passkey) : request.passkey;
  const firstLock = !store.isLockSet();
  // Remote wipe stays as it is unless asked, and goes with the lock.
  const remote = (request.remote ?? store.isRemote()) && !!(pin || passkey);
  try {
    await store.relock(proof, { pin, passkey }, keptForLock(), remote ? homeLock() : null, homeLock());
  } catch (error) {
    if (isFull(error) && store.isUnfinished()) {
      throw new Problem("This device is full. The lock is set, but part of what's stored here still opens without it. Free up some space, then open the app again.");
    }
    lockFailure(error, proof);
  }
  unlockedBy = null;
  wakeAll();
  // Other tabs reload, so none keeps offering what this one changed.
  lockChannel.postMessage(firstLock && (pin || passkey) ? "locked" : "changed");
}

/// Has a finger or face the phone knows open this device too, beside its PIN
/// or password, or no longer.
async function setFinger({ current, finger }: Extract<Request, { op: "lockFinger" }>) {
  const at = globalStore();
  if (!at.asksProof() || !at.hasPin()) throw new Problem("Choose a PIN or a password first.");
  const proof = await lockProof(at, current);
  let way: NewWay | null = null;
  if (finger) {
    const salt = crypto.getRandomValues(new Uint8Array(32));
    const sealed = new Uint8Array(unb64(finger.sealed));
    if (sealed.length === 0 || sealed.length > 256) throw new Problem("Your phone's answer isn't usable.");
    way = { secret: await fingerSecret(phoneBytes(finger.opened), salt), way: { kind: "finger", sealed, salt } };
  }
  await at
    .relock(proof, { ...at.asIs(), finger: way }, keptForLock(), at.isRemote() ? homeLock() : null, homeLock())
    .catch((error: unknown) => lockFailure(error, proof));
  wakeAll();
  lockChannel.postMessage("changed");
}

/// Once it is locked, what a move left unlocked needs no word any more.
async function lockedHere() {
  if (!saved?.lockLeft || !store?.asksProof()) return;
  delete saved.lockLeft;
  await persist();
  push();
}

/// The proof for a change of a kept device's lock: what is asked for each
/// time, or else the secrets this open device keeps itself.
async function keptProof(current: { pin: string } | { finger: string } | { byAccount: true } | undefined): Promise<Proof> {
  const at = globalStore();
  if (at.asksProof()) {
    if (current && !("byAccount" in current)) return lockProof(at, current);
    if (current && accountProof) return accountProof;
    throw new Problem("Enter your current PIN or password.");
  }
  if (at.way("account") && ownKey) return { kind: "account", secret: ownKey.secret };
  const secret = await systemSecret();
  if (typeof secret === "string") throw new Problem(keeperFailed(keeper, secret));
  return { kind: "system", secret };
}

/// Changes how a device whose key the system's key store keeps opens.
async function setKept({ current, pin, asks, remote: wanted }: Extract<Request, { op: "systemSet" }>) {
  const at = globalStore();
  if (!at.isKept()) throw new Problem("This device's lock changed. Try again.");
  const typed = at.typedWay();
  if (pin === "keep" && !typed) throw new Problem("Choose a PIN or a password first.");
  const set = pin && pin !== "keep" ? await newPinWay(pin.pin) : null;
  const digits = set ? isPin(pin && pin !== "keep" ? pin.pin : "") : typed?.kind === "system-pin" || !!(typed as PinWay | null)?.digits;
  const account = at.way("account") ? "keep" : null;
  if (asks && !set && pin !== "keep") throw new Problem("Choose a PIN or a password first.");
  if (!asks && set && digits) throw new Problem(`A PIN has to be asked for each time the app opens. Use a password of at least ${MIN_PASSWORD} characters here.`);
  // Never by the system's key store alone.
  if (!account && (digits || (!set && pin !== "keep"))) {
    throw new Problem("Use a password instead: your account can't open this device, so nothing else would if its key storage were lost.");
  }
  const proof = await keptProof(current);
  const next: NextWays = { account };
  let seal: SystemSeal | undefined;
  if (asks ? digits && set : !at.way("system")) {
    let secret = await systemSecret();
    if (secret === "lost") {
      const made = await sealNew();
      if (typeof made !== "string") ({ secret, system: seal } = made);
    }
    if (typeof secret === "string") throw new Problem(keeperFailed(keeper, secret));
    if (!asks) next.system = { secret, way: { kind: "system" } };
    else {
      const { salt, m, t, p } = set!.way as PinWay;
      next["system-pin"] = { secret: await systemPinSecret(set!.secret, secret), way: { kind: "system-pin", salt, m, t, p } };
    }
  } else if (!asks) next.system = "keep";
  if (set && !digits) next.pin = set;
  else if (!set && typed && pin === "keep" && (asks || typed.kind === "pin")) next[typed.kind] = "keep";
  const remote = asks && (wanted ?? at.isRemote());
  await at
    .relock(proof, next, keptForLock(), remote ? homeLock() : null, homeLock(), seal)
    .catch((error: unknown) => lockFailure(error, proof));
  accountProof = null;
  wakeAll();
  lockChannel.postMessage("changed");
}

/// Goes on without the system's key store. What is asked for each time stays
/// asked for.
async function stopSystem(current: { pin: string } | undefined) {
  const at = globalStore();
  if (!at.isKept()) throw new Problem("This device's lock changed. Try again.");
  const proof = await keptProof(current);
  const next: NextWays = {};
  const typed = at.asksProof() ? at.typedWay() : null;
  if (typed?.kind === "pin") next.pin = "keep";
  else if (typed) {
    const { salt, m, t, p } = typed;
    next.pin = { secret: pinSecret(current!.pin, typed), way: { kind: "pin", salt, m, t, p, digits: true } };
  }
  // What a full disk cut short is finished first, and says what it needs.
  const took = at.took();
  if (took !== undefined) await needRoom(took);
  // Before the lock changes: the app ending in between mustn't have the next
  // runs move the key back.
  if (saved) {
    const { keyStore, keyToEmpty } = saved;
    delete saved.keyStore;
    if (ownKey) saved.keyToEmpty = ownKey.item;
    await persist().catch((error: unknown) => {
      if (saved) Object.assign(saved, { keyStore, keyToEmpty });
      throw error;
    });
  }
  await at
    .relock(proof, next, keptForLock(), at.isRemote() ? homeLock() : null, homeLock(), null)
    .catch((error: unknown) => lockFailure(error, proof));
  noteOwnKey(null);
  wakeAll();
  lockChannel.postMessage("changed");
  void tendKey();
}

function emptyScreen(host: string): Screen {
  return {
    host,
    servers: [],
    connection: "connecting",
    view: null,
    messages: {},
    former: {},
    badges: {},
    loaded: {},
    goneThread: null,
    pins: {},
    pending: [],
    uploads: [],
    ready: [],
    waiting: [],
    awaits: {},
    lacking: [],
    earlier: [],
    spans: {},
    inviteLink: null,
    callCheck: false,
    recovery: null,
    recoveryUntil: 0,
    recoveryState: "unknown",
    recoveryCopied: null,
    wrote: true,
    vaultLocked: "unknown",
    renamed: null,
    stuckIn: [],
    keyTakenIn: [],
    warning: null,
    warningEnds: false,
    repairable: null,
    storageFails: null,
    signIn: null,
    startedOver: false,
    notice: null,
    halted: null,
    joinWaits: null,
    joinsAgain: false,
    moveWaits: {},
    failures: 0,
    reports: null,
    closedReports: [],
    atHome: false,
    home: null,
    status: null,
    notify: null,
    contacts: { verified: [], changed: [] },
    blocked: { keys: [], people: [] },
    places: {},
    strict: strictOf([]),
    copies: null,
    moved: false,
  };
}

/// A place whose server can wake this device.
interface Wakeful {
  /// What became of this device's wake here since it last signed in: to be
  /// asked for, asked for at a level, or not to be had. Absent before that.
  wakeAsked?: "due" | WakeLevel | "failed";
  /// How often it was refused there for a move that hadn't landed yet.
  wakeTries?: number;
  /// The name last kept for its pushes.
  wakeName?: string;
}

/// `state` with the communities its server took over called as they are here.
function named(home: Conn, state: HostState): HostState {
  const name = (space: string) => {
    const c = [...conns.values()].find(({ host }) => {
      const at = saved?.servers[host]?.at;
      return at?.host === home.host && at.space === space;
    });
    return c?.screen.view?.community?.name;
  };
  return { ...state, goesOnAt: state.goesOnAt.map((g) => ({ ...g, name: name(g.space) })) };
}

/// One server's session and connection.
interface Conn extends Wakeful {
  host: string;
  session: Session | null;
  /// Whether `session` came from a snapshot, so signs in only.
  restored: boolean;
  socket: WebSocket | null;
  backoff: number;
  wakeTimer: ReturnType<typeof setTimeout> | null;
  retryTimer: ReturnType<typeof setTimeout> | null;
  screen: Screen;
  /// Dropped: nothing reconnects it.
  closed: boolean;
  /// Kept in the rail with its reason shown, but not reconnected.
  halted: boolean;
  /// A Leave was sent; once it lands the server is forgotten.
  leaving: boolean;
  /// A join waiting to settle: answered once a member, or on failure. Until
  /// `until` (Unix ms) one that gets no connection is tried again.
  joining: { resolve: () => void; reject: (e: Problem) => void; until: number } | null;
  /// Signed in at least once: the server may hold this device's join, so
  /// a lost connection no longer means the join never started.
  reached: boolean;
  /// When its server last said that this account is in the community, at
  /// sign-in or by letting it in; 0 before that, and once it says not.
  inSince: number;
  /// Signed in on the current connection, so conversations can open.
  signedIn: boolean;
  /// The server had no place for the current connection, or the last one.
  turnedAway: boolean;
  /// When a connection last failed, and last signed in.
  failedAt: number;
  signedInAt: number;
  /// When a frame last went out on this connection (`keepOpen`), and a
  /// message last came in.
  sentAt: number;
  gotAt: number;
  /// How many frames came in, and when the last one did.
  heard: number;
  heardAt: number;
  /// When its server was last asked whether it is still there; and, where the
  /// next frame out asks that, how long the answer may take (`sayWhere`).
  askedAt: number;
  asks: number | null;
  /// The wait after which it was last taken for dead, unless it has shown
  /// since that it works: 0 (`patienceWith`). And when it was last begun anew
  /// as the network changed.
  gaveUpAfter: number;
  begunAnewAt: number;
  /// Who waits for its server to say anything (`answered`).
  waiting: (() => void)[];
  /// Until when its server asked this device to stay away.
  awayUntil: number;
  /// How this server's machine is doing, told to the owner of its own
  /// community, and when that was asked.
  hostState?: HostState;
  hostStateAsked?: number;
  /// It signed in since.
  hostStateDue?: boolean;
  /// Its server's machine needs its owner, who is another.
  needsOwner?: boolean;
  /// Told how the owner's wish of the machine ended: why not, or null.
  hostWish?: (refused: string | null) => void;
  /// Conversations hosted on this server, by key.
  spaces: Map<string, Space>;
  /// Spaces asked for, answered in order.
  creating: { resolve: (space: string) => void; reject: (e: Problem) => void }[];
  /// Copies asked for, for a move here, answered in order.
  moving: ((answer: MoveAnswer) => void)[];
  keptFor: Session | null;
  marked?: boolean;
  keptShown?: Promise<void>;
  dropped: Set<string>;
  /// Signed in with a member key (its community's), so it hosts no
  /// conversations: those go on a connection signed in with the identity.
  member: boolean;
  /// For a connection to another server than its community's own, signed
  /// in with that community's member key (`memberConns`): the community's
  /// key. Null otherwise.
  via: string | null;
  /// This server's community, where its log moved it to another server
  /// or it was joined at one (`SavedServer.at`): its session runs on that
  /// server's connection, and `session` (if any) only signs in, for the
  /// conversations hosted here.
  community: Space | null;
  /// Where this server was asked where its copy of a community is, for a
  /// move there, answered in order.
  keeping: { from: string; space: string; done: (answer: ReplicaAnswer) => void }[];
  /// Moves to this server under way: it stays open for them, also between
  /// two questions.
  movesHere: number;
  /// The thread the page shows, by its first message.
  thread: OpenThread | null;
  /// A move of this community signed and not yet landed or refused.
  moveSigned: ((refused: { message: string; again: boolean } | null) => void) | null;
}

interface OpenThread {
  channel: number;
  root: number;
  /// Once its first message is here.
  reading?: ThreadReading;
  /// Its first message as last seen: a session made anew begins without it.
  seen?: Pick<ChatMessage, "sender" | "ref" | "sentAt" | "serverTime" | "disappearsAfter" | "received">;
  /// Its server, asked for it, had it no more.
  missing?: boolean;
}

type ReplicaAnswer = Extract<EngineEvent, { type: "replicaProgress" } | { type: "replicaRefused" }>;

type MoveAnswer = Extract<EngineEvent, { type: "moveProgress" } | { type: "moveRefused" }>;

/// A conversation's session, on its host's connection.
interface Space extends Wakeful {
  key: string;
  host: string;
  space: string;
  session: Session | null;
  restored: boolean;
  wakeTimer: ReturnType<typeof setTimeout> | null;
  screen: Omit<
    ConversationScreen,
    | "name"
    | "kind"
    | "connection"
    | "blocked"
    | "places"
    | "gone"
    | "replaced"
    | "host"
    | "moveTo"
    | "homes"
    | "keptAtHome"
    | "network"
    | "reading"
    | "keyChange"
    | "readFrom"
    | "joining"
    | "invited"
    | "people"
  > & { failures: number };
  keptFor: Session | null;
  keptShown?: Promise<void>;
  marked?: boolean;
  dropped: Set<string>;
  /// The intent its session began with: null for one restored, which only
  /// signs in.
  began: string | null;
  /// Whether this account is in it, as its server last said or its log
  /// since showed; null until it says so after its session began or an
  /// invite to it came. The view tells only once the log is read.
  inIt: boolean | null;
  /// The connection its session last signed in on.
  signedInOn: WebSocket | null;
  /// Codes of the invites its session was last given to add to the log, and
  /// of those refused since: one here twice waits for the next sign-in or
  /// the next person added.
  inviting: string[];
  uninvited: string[];
  /// Something was refused while it was adding invites, perhaps one of them
  /// (`checkInvites`): this account's newest entry then, the answers still
  /// needed to tell, and whether more was refused since. Null otherwise.
  doubt: { own: number; left: number; more: boolean } | null;
  /// Openings of the space that the server has yet to answer.
  opens: number;
  /// How often in a row its changes met others' and were made again, and
  /// whether a change the person made may be among them.
  races: number;
  acted: boolean;
  /// The members `notePeople` last took in, as JSON.
  noted: string;
  /// Its server refused this account's join.
  refused: boolean;
  /// This account is leaving: it comes off the list once the log says so.
  leaving: boolean;
  /// This device saw to it that every member of the group may rename it.
  renamable: boolean;
  /// Its timer was asked for in this session (`setTimerOnce`).
  timing: boolean;
  /// A move of this conversation signed and not yet landed or refused.
  moving: ((refused: { message: string; again: boolean } | null) => void) | null;
  /// For a community's session hosted at another server than its key's
  /// (`Conn.community`): that key, whose tab shows it; null for a
  /// conversation.
  of: string | null;
  /// Read from the replica at `host` (its connection's) while its hub,
  /// this host and space, can't be reached; or, with `relayed`, reached
  /// through that replica, this account's home.
  reading: { host: string; space: string } | null;
  /// With `reading`: sent to and heard from the hub through the home,
  /// which relays it, rather than read from the home's copy alone.
  relayed: boolean;
  /// When relaying it last failed, so it isn't tried again at once.
  relayFailedAt: number;
  /// Servers a placement move of this conversation failed to since this
  /// device last shared its round trips: passed over like a full server
  /// until it shares them again, an hour on, so a server that refuses
  /// moves isn't asked again every round.
  placementFailed: Set<string>;
}

const conns = new Map<string, Conn>();

/// Connections signed in with the identity, for conversations hosted on a
/// server whose community this account takes part in under a member key:
/// that community's connection, in `conns`, signs in with the member key,
/// so the server never sees the two keys on one connection.
const identityConns = new Map<string, Conn>();

/// The connection the conversations hosted on `host` use.
function spaceConn(host: string): Conn | undefined {
  return identityConns.get(host) ?? conns.get(host);
}

/// Connections signed in with a community's member key at another server
/// than the community's own: its hub once it moved, or a server keeping a
/// copy, asked for it or read while the hub can't be reached. By
/// `memberConnKey`. Such a server sees the member key, never the identity.
const memberConns = new Map<string, Conn>();

function memberConnKey(community: string, host: string): string {
  return `${community} ${host}`;
}

/// Every connection: communities' and conversations'.
function allConns(): Conn[] {
  return [...conns.values(), ...identityConns.values(), ...memberConns.values()];
}

/// Every conversation open here.
function allSpaces(): Space[] {
  return allConns().flatMap((c) => [...c.spaces.values()]);
}

/// What this device keeps of `c`'s community: none for a connection kept
/// for conversations only, or for another community's member key.
function keptOf(c: Conn): SavedServer | undefined {
  return identityConns.get(c.host) === c || c.via !== null ? undefined : saved?.servers[c.host];
}

/// The community whose member key `s`, a community's session, is reached
/// under: its key; null for a conversation, or a community this account
/// takes part in with its identity.
function keyedOf(s: Space): string | null {
  return s.of !== null && conns.get(s.of)?.member === true ? s.of : null;
}

/// The connection `s` uses at `host`: for a community known by a member
/// key, one signed in with that key (its own connection, at its own
/// server); otherwise the identity's.
function connAt(s: Space, host: string): Conn {
  const keyed = keyedOf(s);
  if (keyed === null) return connFor(host);
  if (keyed === host) {
    // Its founding connection stops once the community is followed
    // elsewhere; coming back to that server signs in again.
    const c = conns.get(keyed)!;
    if (!c.session) start(c, signingInOnlyAs(communityKeys(keyed).identity, keyed));
    return c;
  }
  return memberConnFor(keyed, host);
}

/// The connection `s` is reached on now, if it is open.
function connOf(s: Space): Conn | undefined {
  const keyed = keyedOf(s);
  if (keyed === null) return spaceConn(s.host);
  if (keyed === s.host) return conns.get(keyed);
  return memberConns.get(memberConnKey(keyed, s.host));
}

/// Whether `c` is the connection `s` uses at `c`'s server.
function serves(c: Conn, s: Space): boolean {
  const keyed = keyedOf(s);
  if (keyed === null) return c.via === null && spaceConn(c.host) === c;
  return keyed === c.host ? conns.get(keyed) === c : c.via === keyed;
}

/// The member key this account takes part in `host`'s community under, by
/// the community's root: none where no root is known. Keys are made only
/// away from home, but one stays when the account moves home there.
function memberOf(host: string): MemberEntry | null {
  if (!saved) return null;
  let root = saved.list.find((e) => e.server === host)?.root;
  const intent = saved.servers[host]?.intent;
  if (!root && intent) root = (JSON.parse(intent) as { root?: string }).root;
  if (!root) return null;
  return present(saved.members ?? []).find((m) => m.root === root) ?? null;
}

/// The keys `host`'s community session runs on (identity JSON), and the
/// profile it sends members when that is a member key; `former`: who the
/// account was before under that same key.
function communityKeys(host: string): { identity: string; profile: string | null; former: string[] } {
  const m = memberOf(host);
  if (!m) return { identity: saved!.identity, profile: null, former: [] };
  const made = JSON.parse(member_identity(m.seed, m.recovery, saved!.identity)) as Keys & { profile: string };
  const { profile, ...keys } = made;
  return { identity: JSON.stringify(keys), profile, former: m.former ?? [] };
}

const tellProfile = (session: Session, { profile, former }: ReturnType<typeof communityKeys>) => session.set_member_profile(profile ?? "", former);

/// The server shown.
let active = location.host;
/// Home is shown, with this conversation open in it.
let atHome = false;
let selected: string | null = null;
/// This account's identity key, base64url and hex.
let me: { identity: string; hex: string } | null = null;
/// Friend requests waiting in the inbox.
let requests: FriendRequest[] = [];
/// Whether each waiting request's sender asked to host direct messages.
let requestHosts = new Map<number, boolean>();
let homeNotice: string | null = null;

/// An account being made with a passkey, between the two halves.
let passkeyCeremony: {
  ceremony: string;
  name: string;
  /// The name asked for, of which `name` is a variant where it was taken.
  wanted: string;
  displayName: string;
  admission: Admission;
  communityName?: string;
} | null = null;

/// Why this account isn't in `c`'s community: as the newest entry about it
/// in the log this device holds says, or the server by refusing a banned
/// account, else as the device that left marked in the shared list, since a
/// server tells someone who is out no more of the log. Null while in it,
/// joining, or the server hasn't said.
function outOf(c: Conn): Out | null {
  const view = c.screen.view;
  const kept = saved?.servers[c.host];
  if (!view || !kept || c.halted || c.joining || view.member || kept.intent?.includes('"join"')) return null;
  if (kept.banned) return "banned";
  const signedIn = c.community ? c.community.session !== null && c.reached : c.signedIn;
  const marked = listedLeft(c.host);
  if (!view.community) {
    if (!signedIn || /"(found|rotate)"/.test(kept.intent ?? "")) return null;
    return marked ? "left" : "never";
  }
  // Signed in and not told out: the log is still being read, and an entry
  // further on may tell of a return.
  if (signedIn && !view.removed) return null;
  const last = lastOwn(engineOf(c)!, view.me);
  if (last === "banned" || last === "left") return last;
  if (last === "kicked") return "removed";
  // Until the server answers, the log alone may say so.
  if (!view.removed) return null;
  return marked ? "left" : "out";
}

/// What the newest entry of the log `session` holds about `own`'s place in
/// it says. Only "left" is their own doing: messages are deleted for
/// nothing less, or for being out after asking to leave (`leftNow`).
function lastOwn(session: Session, own: string): string | null {
  const log = JSON.parse(session.audit()) as AuditEntry[];
  const last = log.find((e) => (e.author === own && /^(left|joined)$/.test(e.kind)) || (e.target === own && /^(kicked|banned)$/.test(e.kind)));
  return last?.kind ?? null;
}

/// Whether an account that asked to leave, and is out, left. Where the
/// connection ended before the server's answer, the log here doesn't say:
/// a server tells someone who is out no more of it. Then what they asked
/// for counts, unless the log says somebody else took them out.
function leftNow(session: Session, own: string): boolean {
  return !/^(kicked|banned)$/.test(lastOwn(session, own) ?? "");
}

function tabs(): ServerTab[] {
  if (!saved) return [];
  const listed = new Map(saved.list.map((e, i) => [e.server, i]));
  const order = (host: string) => (host === saved!.home ? -1 : (listed.get(host) ?? Infinity));
  const without = [...waiting].filter((host) => !saved!.servers[host]).map((host): ServerTab => ({
    ...{ host, name: null, connection: "connecting", unread: false, mentions: 0, heard: false },
    ...{ home: false, member: false, confirmed: false, out: "waiting" },
  }));
  const open = [...conns.values()]
    .filter((c) => !c.closed && saved!.servers[c.host])
    .map((c): ServerTab => {
      const b = badges(c.host, c);
      return {
      host: c.host,
      name: c.screen.view?.community?.name ?? null,
      connection: c.screen.connection,
      unread: b.count > 0 && (atHome || c.host !== active),
      mentions: b.mentions,
      heard: levelOf(c.host, false) !== "none",
      home: c.host === saved!.home,
      member: !c.halted && !c.joining && c.screen.view?.member === true,
      confirmed: c.inSince > 0 && !c.joining && c.screen.view?.member === true,
      out: outOf(c),
    };
    });
  return [...open, ...without].sort((a, b) => order(a.host) - order(b.host));
}

const MANAGE_SERVER = 1n << 1n;
/// Whether each server's card says it keeps and serves copies of
/// communities, by host, and when it was read; asked once at a time.
const communityCards = new Map<string, { at: number; copies: boolean }>();
const communityCardsAsked = new Set<string>();

/// Whether `host`'s card says it keeps copies of communities, as last
/// read; reads it again, showing the answer once it comes, when that is
/// over a minute old. False until read.
function keepsCommunityCopies(host: string): boolean {
  const kept = communityCards.get(host);
  if ((!kept || Date.now() - kept.at > NETWORK_KEPT_MS) && !communityCardsAsked.has(host)) {
    communityCardsAsked.add(host);
    void (async () => {
      let copies = kept?.copies ?? false;
      try {
        const response = await fetch(`${originOf(host)}/.well-known/moose/server`, {
          signal: AbortSignal.timeout(CALL_SERVER_TIMEOUT_MS),
        });
        if (response.ok) {
          const card = JSON.parse(server_card(new Uint8Array(await response.arrayBuffer()))) as { domain: string; communityCopies: boolean };
          copies = card.domain === serverName(host) && card.communityCopies;
        }
      } catch (e) {
        console.warn(`moose: couldn't read ${host}'s card:`, e);
      }
      communityCards.set(host, { at: Date.now(), copies });
      communityCardsAsked.delete(host);
      push();
    })();
  }
  return kept?.copies ?? false;
}

/// The copies of community `c` its member may turn on or off, where the
/// member may manage the server, and its server is in a network and says on
/// its card that it keeps copies of communities, or some are named already.
function communityCopies(c: Conn | undefined): CommunityCopies | null {
  const community = c?.screen.view?.community;
  if (!c || !engineOf(c) || !community || !c.screen.view?.member) return null;
  // Read from a copy, nothing about it can change.
  if (c.community && readOnly(c.community)) return null;
  const hub = c.community?.host ?? c.host;
  if ((BigInt(community.permissions) & MANAGE_SERVER) === 0n) return null;
  // The server it moved to is one its log names: not another beside itself.
  // Its former one isn't, and may be named to have it back.
  const named = community.replicaServers.filter((d) => d !== serverName(hub));
  const peers = networkOf(hub);
  // Those named can be told to stop, whatever this server's card says.
  const takes = keepsCommunityCopies(hub);
  if (named.length === 0 && (peers.length === 0 || !takes)) return null;
  const network = peers.filter((d) => {
    if (!takes) return false;
    const host = hostFor(d);
    return !named.includes(d) && d !== serverName(hub) && host !== null && keepsCommunityCopies(host);
  });
  // A move goes only to a server its log names to keep a copy.
  const moveTo = named.filter((d) => {
    if (!takes) return false;
    const host = hostFor(d);
    return host !== null && keepsCommunityCopies(host);
  });
  return { hub: serverName(hub), network, named, revealing: community.revealingInvites, moveTo };
}

/// Names the servers in a network with the shown community's server that
/// keep copies of communities in its log to keep copies of it (`on`), up
/// to 16 named in all, or stops naming every server named. Copies wait
/// until no invite link for anyone reveals its code.
function setCommunityCopies(on: boolean, page?: string) {
  const c = shown(page);
  const copies = communityCopies(c);
  if (!copies) throw new Problem("Copies of this community can't be kept on other servers from this app.");
  if (on && copies.revealing > 0) throw new Problem("Revoke the invite links for anyone first.");
  const add = on ? copies.network.slice(0, 16 - c.screen.view!.community!.replicaServers.length) : [];
  const remove = on ? [] : copies.named;
  if (add.length === 0 && remove.length === 0) {
    throw new Problem(on ? "No other server in this server's network keeps copies of communities now." : "No copies are kept on other servers.");
  }
  c.screen.notice = null;
  if (!engineOf(c)!.set_replica_servers(add, remove, Date.now())) {
    throw new Problem(c.screen.notice ?? "The change couldn't be signed.");
  }
  flush(c);
}

/// Asks `target`'s server for its copy of the community `root` that `hub`
/// hosts; null where it doesn't answer in `ms`.
async function askCopy(target: Conn, hub: { host: string; space: string }, root: string, ms: number): Promise<ReplicaAnswer | null> {
  const from = serverName(hub.host);
  let done!: (answer: ReplicaAnswer) => void;
  const answer = new Promise<ReplicaAnswer>((resolve) => (done = resolve));
  target.keeping.push({ from, space: hub.space, done });
  target.session!.ask_replica(from, hub.space, root, Date.now());
  after(target);
  const a = await within(answer, ms);
  if (a === null) target.keeping = target.keeping.filter((k) => k.done !== done);
  return a;
}

/// How long the servers named to keep copies may take to say how theirs is.
const COPY_STATE_MS = 10_000;

/// How the copy of the shown community is at each server its log names to
/// keep one: being named doesn't mean that it holds one.
async function copyStates(page?: string): Promise<Record<string, CopyState>> {
  const c = shown(page);
  const root = engineOf(c)?.root_hash();
  const hub = c.community ? { host: c.community.host, space: c.community.space } : { host: c.host, space: "0" };
  const states = (communityCopies(c)?.named ?? []).map(async (to): Promise<[string, CopyState]> => {
    const host = hostFor(to);
    if (!host || !root) return [to, "unknown"];
    if (!c.member && !conns.has(host)) copyConns.add(host);
    const target = c.member ? memberConnFor(c.host, host) : connFor(host);
    const until = Date.now() + COPY_STATE_MS;
    target.movesHere++;
    try {
      while (!target.signedIn || !target.session) {
        if (Date.now() > until) return [to, "unknown"];
        await new Promise((done) => setTimeout(done, 200));
      }
      const a = await askCopy(target, hub, root, Math.max(0, until - Date.now()));
      if (a === null) return [to, "unknown"];
      if (a.type === "replicaRefused") return [to, "none"];
      return [to, a.stage === "ready" ? "ready" : "copying"];
    } finally {
      target.movesHere--;
      closeIfIdle(target);
    }
  });
  return Object.fromEntries(await Promise.all(states));
}

/// Moves the shown community to `to`, a server its log names to keep a
/// copy: asks that server where its copy is, then signs the move at the
/// community's server, and settles once this device follows it there.
async function moveCommunity(to: string, page?: string) {
  const c = shown(page);
  const copies = communityCopies(c);
  if (!copies) throw new Problem("Communities can't be moved from this app.");
  if (!copies.moveTo.includes(to)) throw new Problem(`${to} keeps no copy of this community to move it to.`);
  const engine = engineOf(c)!;
  const root = engine.root_hash();
  const host = hostFor(to);
  if (!root || !host) throw new Problem("Open the community first.");
  const hub = c.community ? { host: c.community.host, space: c.community.space } : { host: c.host, space: "0" };
  // Known by a member key, it asks there with that key.
  if (!c.member && !conns.has(host)) copyConns.add(host);
  const target = c.member ? memberConnFor(c.host, host) : connFor(host);
  const deadline = Date.now() + MOVE_TIMEOUT_MS;
  const later = (ms: number) => new Promise((done) => setTimeout(done, ms));
  let why = unreached(to);
  const started = Date.now();
  target.movesHere++;
  try {
    for (let signed = 0; ; signed++) {
      // Where the copy is there.
      let copy: string | null = null;
      while (copy === null) {
        if (Date.now() > deadline) throw notMoved("community", why);
        if (!target.signedIn || !target.session) {
          // Said once a try to reach it failed, not while it is first reached.
          if (target.failedAt >= started) moveWaitsFor(to, unreached(to));
          await later(500);
          continue;
        }
        moveWaitsFor(to, null);
        const a = await askCopy(target, hub, root, Math.min(ASK_TIMEOUT_MS, deadline - Date.now()));
        if (a === null) {
          why = `${to} didn't answer in time.`;
          moveWaitsFor(to, why);
          continue;
        }
        if (a.type === "replicaRefused") throw notMoved("community", a.message);
        if (a.stage === "ready") copy = a.to;
        else {
          why = `${to} hasn't finished its copy yet.`;
          await later(1000);
        }
      }
      if (serverName(c.community?.host ?? c.host) === to) return;
      const refused = await within(
        new Promise<{ message: string; again: boolean } | null>((done) => {
          c.moveSigned = done;
          if (!engineOf(c)!.move_hub(to, copy!, false, Date.now())) {
            c.moveSigned = null;
            done({ message: c.screen.notice ?? "The move couldn't be signed.", again: false });
            return;
          }
          flush(c);
        }),
        Math.max(0, deadline - Date.now()),
        "late" as const,
      );
      if (refused === "late") {
        c.moveSigned = null;
        throw new Problem(
          `${serverName(hub.host)} hasn't said yet whether this community moved. If it did, the app follows it there by itself.`,
          "UNSURE",
        );
      }
      if (refused === null) return;
      if (!refused.again || signed >= 5 || Date.now() > deadline) throw notMoved("community", refused.message);
      await later(1000);
    }
  } finally {
    moveWaitsFor(to, null);
    target.movesHere--;
    closeIfIdle(target);
  }
}

const sentToPage = new Sent();
let pushing = false;

/// Tells the page what changed, once for all that happens in one go.
function push() {
  if (pushing) return;
  pushing = true;
  queueMicrotask(() => {
    const writing = onDisk();
    if (writing) void writing.then(pushNow);
    else pushNow();
  });
}

/// How long a received message or a choice may wait to be shown for its
/// write; past it, it is shown, and the next save takes it.
const SHOWN_WRITTEN_MS = 2_000;
const lateWrites = new WeakSet<Promise<void>>();

/// Resolves once what was received so far (`Store.onDisk`) or chosen here is
/// on the disk, so that what is shown is there at the next start, whenever
/// the app ends; null when it is. A write that was late once is waited for no
/// more: with one that hangs, everything asked would take that long.
function onDisk(): Promise<void> | null {
  const waits = () => [store?.onDisk(), choosing].find((writing) => writing && !lateWrites.has(writing));
  if (!waits()) return null;
  return (async () => {
    const until = performance.now() + SHOWN_WRITTEN_MS;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<void>((r) => (timer = setTimeout(r, SHOWN_WRITTEN_MS)));
    for (let writing = waits(); writing && performance.now() < until; writing = waits()) {
      // A choice that couldn't be kept shows beside why (`notStored`).
      const written = () => "written";
      if ((await Promise.race([writing.then(written, written), late.then(() => "late")])) === "late") {
        lateWrites.add(writing);
        console.error(`moose: received messages or a choice are shown before they are on the disk, which took over ${SHOWN_WRITTEN_MS} ms`);
        break;
      }
    }
    clearTimeout(timer);
  })();
}

const ownsIt = (view: View | null) => !!view?.community?.members.some((m) => m.owner && m.id === view.me);

/// How many changes made in `c`'s community wait for its server. An engine
/// that broke off answers nothing: none do then, and the page still hears
/// all else.
function changesWaiting(c: Conn): number {
  try {
    return engineOf(c)?.changes_waiting() ?? 0;
  } catch {
    return 0;
  }
}

/// Tells the engine of `place` which channel is open there. One that broke
/// off takes nothing, and is told as it starts again.
function tellOpen(place: string, channel: number | null) {
  try {
    sessionOf(place)?.session.set_open_channel(channel ?? undefined);
  } catch (error) {
    console.warn("moose: a place's engine didn't take which channel is open:", error);
  }
}

function pushNow() {
  if (!pushing) return;
  pushing = false;
  // The page that asked for it still shows how signing out or deleting went.
  if (signingOut && !saved) return;
  sendWaiting();
  markSeen();
  const c = conns.get(active);
  const screen = c?.screen ?? emptyScreen(active);
  wantProfiles(c?.screen.view ?? null);
  const servers = tabs();
  const home = homeScreen();
  const standing = saved?.servers[active]?.inviteLink;
  const changed = sentToPage.change({
    ...screen,
    badges: c ? badges(c.host, c).channels : {},
    changing: !!c && changesWaiting(c) > 0,
    host: active,
    servers,
    uploads: uploadsFor(active),
    goneThread: c ? goneThread(c) : null,
    inviteLink: standing && namesRoot(standing) ? linkFor(withNames(standing, screen.view)) : null,
    ...(shutOut(c?.community?.host ?? active) ? { shutOut: new ShutOut(c?.community?.host ?? active, ownsIt(screen.view)).message } : {}),
    callCheck: saved?.servers[active]?.callCheck === true,
    recovery: unsavedRecovery(),
    recoveryState: recoveryState(),
    recoveryTyped: recoverySays() === "typed",
    ...(saved?.accountUnsure ? { accountUnsure: true } : {}),
    wrote: saved?.wrote !== false,
    recoveryLost: copyEndUntold(),
    recoveryCopied: copies.length === 0 || copiesOpen === false ? null : copies.at(-1)!.by.startsWith("wrap/password") ? "password" : "passkey",
    recoveryUntil: saved ? saved.recoveryMadeAt + RECOVERY_KEPT_MS : 0,
    vaultLocked: isLocked() ? "yes" : listWarning === LIST_UNSAVED ? "signedOut" : "unknown",
    renamed:
      saved?.renamedFrom || saved?.nameTaken
        ? { from: (saved.renamedFrom ?? saved.nameTaken)!, address: info(keysOf(saved).document).address, moved: !!saved.renamedFrom }
        : null,
    stuckIn: stuckIn(),
    keyTakenIn: keyTakenIn(),
    warning: accountWarning(),
    signIn: signInAgain(),
    storageFails: storageWarning === null ? null : storageWarning.startsWith(FULL) ? "full" : "other",
    warningEnds: accountWarning() !== null && [olderWarning(), wentBackWarning()].includes(accountWarning()),
    repairable: accountWarning() === KEPT_DAMAGED ? damage : null,
    startedOver: !!listWarning && startedOver && !inHome(),
    // With no community shown (none at home), Home is.
    atHome: atHome || !(saved?.servers[active] || waiting.has(active)),
    home,
    status: saved && statuses.own(),
    notify: saved?.notify ? { ...saved.notify, refused: refusedNames() } : null,
    contacts: contacts(),
    places: placeChoices(),
    strict: strictOf(saved?.strict),
    blocked: {
      keys: [...blocked()],
      people: blockedPeople(present(saved?.blocked ?? [])).map(({ identity, name, address, addedAt }) => ({
        identity,
        name,
        address,
        since: Math.floor(addedAt / 1000),
      })),
    },
    copies: communityCopies(c),
    moved: !!c?.community && (hubOf(c.community).host !== c.host || hubOf(c.community).space !== "0"),
    moveWaits: Object.fromEntries(moveWaits),
  });
  if (changed) postMessage({ type: "screen", change: changed } satisfies Push);
}

// -- The engine -------------------------------------------------------------

function setConnection(c: Conn, connection: Connection) {
  c.screen.connection = connection;
  push();
}

/// Set from the start until the account's homes have said whether its keys
/// were changed, or didn't in time: until then no connection opens, and no
/// inbox item or server list is sent.
let keysUnsettled = false;

/// While the account opens and what this device kept of the place shown is
/// read: what servers say meanwhile waits for it, as working through that
/// can take a slow device seconds.
let keptComing: Promise<void> | null = null;
/// How long it waits at most.
const KEPT_WAIT_MS = 3_000;

/// Does `act` once what was kept shows, one after another as they came.
function afterKept(act: () => void) {
  if (keptComing) void keptComing.then(act);
  else act();
}

/// How long a server may say nothing while a connection is made and signed in.
const SIGN_IN_MS = 45_000;

/// What each connection does as it ends.
const endings = new WeakMap<WebSocket, () => void>();

/// Closes `ws` and takes it as ended at once: the browser waits for the other
/// side to agree, a minute and more where that is gone, and nothing would
/// connect until then. Not within the caller's own step, which may still be
/// at work on what the connection brought.
function hangUp(ws: WebSocket) {
  ws.close();
  queueMicrotask(() => endings.get(ws)?.());
}

function connect(c: Conn) {
  if (!c.session || c.closed) return;
  c.retryTimer = null;
  c.turnedAway = false;
  // Connected by `stored`.
  if (storageWarning) return setConnection(c, "offline");
  setConnection(c, "connecting");
  // Connected by `settleKeys`.
  if (keysUnsettled) return;
  if (asksFirst(c.host)) {
    if (entering.has(c)) return;
    entering.add(c);
    void enter(c.host).finally(() => {
      entering.delete(c);
      if (!c.socket) connect(c);
    });
    return;
  }
  for (const session of sessionsOf(c)) apart(c.host, session, (session) => statuses.begin(session));
  const ws = new WebSocket(socketAt(c.host));
  ws.binaryType = "arraybuffer";
  const take = (data: ArrayBuffer) => {
    if (!c.session || c.socket !== ws) return;
    const frame = new Uint8Array(data);
    if (tellsOfMessage(frame) && wokenOver(c)) {
      c.gotAt = Date.now();
      speakTimer ??= setTimeout(speak, SPEAK_AFTER_MS);
    }
    // Each conversation's session takes only its own space's frames. One
    // that refuses a frame, or breaks on it, keeps it from no other.
    let bad = false;
    for (const session of sessionsOf(c)) {
      try {
        session.receive(frame, Date.now());
      } catch (error) {
        console.warn(`moose: closing the connection to ${c.host} after a bad frame:`, error);
        bad = true;
      }
    }
    // Also after a bad one: what another session took of it is in its state,
    // and a save due now would count it as handled.
    after(c);
    if (bad) hangUp(ws);
  };
  // One that says nothing before this device is signed in is closed: the
  // browser may never notice that it is dead, and nothing is asked of it yet.
  const quiet = () => {
    if (c.socket === ws && !c.signedIn) hangUp(ws);
  };
  let signingIn = setTimeout(quiet, SIGN_IN_MS);
  ws.onmessage = (event) => {
    // One that ended may still bring something.
    if (c.socket !== ws) return;
    c.heard += 1;
    c.heardAt = Date.now();
    if (c.signedIn) {
      for (const goOn of c.waiting.splice(0)) goOn();
      // It works, unless something large is still to come over it.
      if (c.gaveUpAfter > 0 && !awaitsMuch(c)) c.gaveUpAfter = 0;
    }
    clearTimeout(signingIn);
    if (!c.signedIn) signingIn = setTimeout(quiet, SIGN_IN_MS);
    afterKept(() => take(event.data as ArrayBuffer));
  };
  const ended = (closed: Pick<CloseEvent, "code" | "reason">) => {
    clearTimeout(signingIn);
    if (c.socket !== ws) return;
    const wasSignedIn = c.signedIn;
    if (wasSignedIn && c.via === null && c.host === saved?.home) noticesDue = true;
    doubt(c.host);
    c.socket = null;
    c.signedIn = false;
    endWaits(c);
    if (c.session) apart(c.host, c.session, (session) => session.disconnected());
    spacesOffline(c);
    if (c.joining && !c.reached) {
      // Closed to make room for others signing in, from anywhere: the
      // server is busy, not this network.
      const busy = closed.code === 1013 && !OWN_NETWORK.test(closed.reason);
      void keepJoining(c, c.joining, busy, closedAnew.has(ws) || closedUnstored.has(ws));
      return;
    }
    if (closedUnstored.has(ws) || closedForDoor.has(ws)) {
      setConnection(c, "offline");
      if (!c.closed && !c.halted) connect(c);
      return;
    }
    c.failedAt = Date.now();
    if (saved && !saved.unreachable?.[c.host]) {
      (saved.unreachable ??= {})[c.host] = Date.now();
      // Shown offline once kept, so what the page shows is what a reload finds.
      const shows = () => {
        if (!c.socket) setConnection(c, "offline");
      };
      void persist().then(shows, shows);
    } else {
      setConnection(c, "offline");
    }
    if (!wasSignedIn) copyUnreached(c);
    if (c.closed || c.halted) return;
    readReplicasLater(c);
    unrelayLater(c);
    // Back off, with jitter, so a restarted server isn't met by every
    // client at once; at least as long as a server that turned this
    // sign-in away asked (close 1013, its reason starting with the whole
    // seconds to wait), up to an hour.
    const asked = closed.code === 1013 ? Number.parseInt(closed.reason, 10) : NaN;
    const floor = Number.isFinite(asked) ? Math.min(Math.max(asked, 0), 3600) * 1000 : 0;
    let wait = Math.max(c.backoff * (0.5 + Math.random()), floor * (1 + Math.random() / 2));
    // Out of the only thing it is connected for, and told so: it needs no
    // place that others wait for, and looks now and then for a return by
    // another of the account's devices.
    const out = c.screen.view?.removed || saved?.servers[c.host]?.banned;
    if (out && (c.turnedAway || closed.code === 1013) && c.host !== saved?.home && c.spaces.size === 0) wait = Math.max(wait, OUT_WAITS_MS);
    c.backoff = Math.min(c.backoff * 2, 30_000);
    c.awayUntil = floor > 0 || wait >= OUT_WAITS_MS ? Date.now() + wait : 0;
    c.retryTimer = setTimeout(() => connect(c), wait);
    if (!wasSignedIn) void lookForDoor(c);
  };
  ws.onclose = (closed) => afterKept(() => ended(closed));
  endings.set(ws, () => afterKept(() => ended({ code: 1006, reason: "" })));
  c.socket = ws;
}

/// Goes on with `joining` at `c`, whose connection ended before it was
/// signed in. A server that has no place free for now is tried again, at
/// uneven, growing waits: as many join behind one address as open a link
/// together, and it takes a few at a time. One that isn't there is not.
/// `busy`: it closed the connection for those signing in from everywhere,
/// not for this network's. `anew`: the app closed it itself, so nobody else is
/// in the way.
async function keepJoining(c: Conn, joining: NonNullable<Conn["joining"]>, busy: boolean, anew: boolean) {
  // Where too many are signing in at once it refuses the connection, which
  // looks here as if it were away: its card tells the two apart.
  const there = c.turnedAway || busy || (await isThere(c.host));
  if (c.joining !== joining || c.socket || c.closed) return;
  const late = Date.now() >= joining.until;
  // Nothing is kept of a join that didn't start.
  if (!there || (late && anew)) return fail(c, shutOut(c.host) ? new ShutOut(c.host).message : `${serverName(c.host)} can't be reached right now. Try again later.`, "JOIN_WAITED");
  if (late)
    return fail(
      c,
      busy
        ? `${serverName(c.host)} is busy at the moment. Try again in a few minutes.`
        : "Too many people are joining from your network at the moment. Try again in a few minutes.",
      "JOIN_WAITED",
    );
  if (!anew) c.screen.joinWaits = busy ? `${serverName(c.host)} is busy. Trying again…` : "Many people are joining from your network. Trying again…";
  c.retryTimer = setTimeout(() => connect(c), c.backoff * (0.5 + Math.random()));
  c.backoff = Math.min(c.backoff * 1.5, 10_000);
  push();
}

/// Whether `host` answers at all, if not a sign-in.
async function isThere(host: string): Promise<boolean> {
  try {
    const signal = AbortSignal.timeout(CALL_SERVER_TIMEOUT_MS);
    return (await fetch(`${originOf(host)}/.well-known/moose/server`, { cache: "no-store", signal })).ok;
  } catch {
    return false;
  }
}

/// Runs after every call that can change an engine: saves what it asks for
/// before sending what it produced (saver.ts), so a reload never loses a
/// commit, a key package or a text the server has seen, and at once when an
/// entry joined its log (not on presence or voice, which it doesn't keep),
/// so a reload while its server can't be reached finds what the page showed
/// (the servers keeping copies, above all); then shows its events.
function after(c: Conn) {
  if (!c.session) return;
  if (apart(c.host, c.session, (session) => afterOwn(c, session))) schedule(c);
  for (const s of [...c.spaces.values()]) afterSpace(c, s);
}

function afterOwn(c: Conn, session: Session) {
  const { frames, sealed, events: json, keep, queued, logMoved, viewMoved } = session.take() as Taken & { sealed: Sealed[] };
  const events = JSON.parse(json) as EngineEvent[];
  views.gave(session, events, viewMoved);
  const ws = c.socket;
  keepWaits(c.host, queued);
  saver.took(
    session,
    c.host,
    // A session that only signs in, while the community is followed
    // elsewhere, keeps nothing.
    () => !c.community && session === c.session && keepState(c.host, keptOf(c), session),
    logMoved ? "state" : keep,
    queued.map(b64),
    () => {
      if (ws && ws === c.socket && ws.readyState === WebSocket.OPEN) {
        for (const frame of frames) ws.send(frame);
        if (frames.length > 0) {
          c.sentAt = Date.now();
          expectAnswer(c, ws);
        }
        for (const request of sealed) void postSealed(c, session, request, () => c.session === session && (() => after(c)));
      }
    },
    (error) => unsaved(ws, error),
  );
  showEach(session, events, (events) => handle(c, events));
}

/// The engines on `c`: its own, and its conversations'. Its own community,
/// handed over to be read from a copy with none read yet (`onItsOwn`), is
/// left out: it is in the same space as `c`'s own engine, so it would
/// answer the server's sign-in a second time, and it signs in again once
/// handed back (`returnCommunity`).
function sessionsOf(c: Conn): Session[] {
  const spaces = [...c.spaces.values()].filter((s) => !onItsOwn(c, s));
  return [c.session, ...spaces.map((s) => s.session)].filter((s) => s !== null);
}

/// The place `s` is known by in what is saved: a community's is its host.
const keptAs = (s: Space) => s.of ?? s.key;

/// Does `act` with `session`, the engine at `place`, so that what goes
/// wrong there stops nothing for the others on its connection. Answers
/// whether the engine still answers; the place of one that broke off inside
/// a call starts again.
function apart(place: string, session: Session, act: (session: Session) => void): boolean {
  try {
    act(session);
    return true;
  } catch (error) {
    console.error(`moose: something went wrong with ${place}:`, error);
    // What it showed before that, a message received among it, is shown.
    push();
  }
  if (answers(session)) return true;
  setTimeout(() => readAgain(place, session, true));
  return false;
}

/// The event each list of them is at while it is shown.
const reached = new WeakMap<EngineEvent[], EngineEvent>();

/// Shows `events`, which `session` gave. One that can't be shown keeps none
/// behind it from being shown and kept: the engine counts them all as taken.
function showEach(session: Session, events: EngineEvent[], show: (events: EngineEvent[]) => void) {
  for (let left = events; ; ) {
    try {
      return show(left);
    } catch (error) {
      const at = reached.get(left);
      if (!at || !answers(session)) throw error;
      // The kind alone: an error's own words may quote a message.
      console.error(`moose: an event (${at.type}) couldn't be shown: ${error instanceof Error ? error.name : typeof error}`);
      left = [...left.slice(left.indexOf(at) + 1), { type: "changed" }];
    }
  }
}

/// Whether `session` still answers: one that broke off inside a call, even
/// one that only reads, refuses this one.
function answers(session: Session): boolean {
  try {
    session.tick(Date.now());
    return true;
  } catch {
    return false;
  }
}

/// Tells the conversations' engines on `c` that the connection ended.
function spacesOffline(c: Conn) {
  for (const s of c.spaces.values()) if (s.session) apart(keptAs(s), s.session, (session) => session.disconnected());
}

/// What a session gives to send, save and show (`Session.take`).
interface Taken {
  frames: Uint8Array<ArrayBuffer>[];
  events: string;
  keep: Keep;
  queued: Uint8Array[];
  logMoved: boolean;
  viewMoved: boolean;
}

/// Puts the state of `session`, the engine at `place`, in `kept`, for the
/// next whole save, and says whether it differs from what was there.
function keepState(place: string, kept: { snapshot: string | null } | undefined, session: Session): boolean | "same" {
  if (!kept) return false;
  try {
    const now = b64(session.snapshot());
    if (now === kept.snapshot) return "same";
    kept.snapshot = now;
  } catch (error) {
    console.error(`moose: the engine of ${place} can't be read:`, error);
    setTimeout(() => readAgain(place, session));
    throw error;
  }
  return true;
}

/// An engine that broke off inside a call answers nothing any more. The
/// place it ran starts again from what this device saved of it last, as
/// after a reload; where that was tried just before, the person is told,
/// and one that is `mute`, giving nothing at all, ends.
function readAgain(place: string, session: Session, mute = false) {
  const own = allConns().find((c) => c.session === session);
  const s = findSpace(place);
  const broken = own ?? (s?.session === session ? s : null);
  // It ended meanwhile.
  if (!saved || !broken) return;
  // An engine that only signs in keeps nothing that could be read.
  const signsIn = own && (own.community || !keptOf(own)) ? own : null;
  const key = signsIn ? `${place} (signing in)` : place;
  const last = readAgainAt.get(key);
  readAgainAt.set(key, Date.now());
  let at: Conn | Space | null | undefined = broken;
  if (last === undefined || Date.now() - last > READ_AGAIN_MS) {
    try {
      if (signsIn) {
        end(signsIn);
        start(signsIn, signsInOn(signsIn));
      } else if (!place.includes("/")) {
        stopCommunity(conns.get(place)!);
        at = open(place);
      } else if (s) {
        if (s.wakeTimer) clearTimeout(s.wakeTimer);
        connOf(s)?.spaces.delete(place);
        end(s);
        openSpace(place);
        at = findSpace(place);
      }
      push();
      return;
    } catch (error) {
      console.error(`moose: what was saved of ${place} can't be opened:`, error);
    }
  }
  // Left running, it would have every frame close the connection.
  if (mute && broken.session === session) end(broken);
  if (at) at.screen.notice = "Something went wrong here, and new changes aren't saved on this device. Reload the app.";
  push();
}
const readAgainAt = new Map<string, number>();
const READ_AGAIN_MS = 10 * 60_000;

/// Sending without a saved state could lock this device out of a channel
/// after a reload; reconnecting retries from a clean state.
function unsaved(ws: WebSocket | null, error: unknown) {
  if (error instanceof StaleKey) stale();
  else if (storageFailed(error)) {
    // `stored` connects again: the server is there, so nothing says it isn't.
    if (ws) closedUnstored.add(ws);
  } else console.error("moose: couldn't save; reconnecting instead of sending:", error);
  if (ws) hangUp(ws);
}

/// The connections closed as what rested on them couldn't be stored.
const closedUnstored = new WeakSet<WebSocket>();

/// A request the engine sends with no session (decision record 0006).
type Sealed = { id: number; frame: Uint8Array<ArrayBuffer> };

/// Posts a sealed request to the connection's server with nothing that
/// names this device or account (no cookie, no referrer), and gives the
/// answer to the engine as any frame; one that couldn't be posted goes
/// again later.
/// `goesOn` answers what to do once `session` has the answer, or false where
/// it is no longer the one in use.
async function postSealed(c: Conn, session: Session, request: Sealed, goesOn: () => false | (() => void)) {
  let answer: Uint8Array | null = null;
  // Not found: a server without sealed sending (older, or rolled back to
  // one) stored nothing, so the text goes signed in at once.
  let notServed = false;
  try {
    const response = await fetch(`${originOf(c.host)}/v1/sealed`, {
      method: "POST",
      body: request.frame,
      credentials: "omit",
      referrerPolicy: "no-referrer",
      cache: "no-store",
      // It goes again with the same send id, so the server keeps it once.
      signal: AbortSignal.timeout(ACCOUNT_TIMEOUT_MS),
    });
    if (response.ok) answer = new Uint8Array(await response.arrayBuffer());
    notServed = response.status === 404;
  } catch {
    answer = null;
  }
  const then = goesOn();
  if (!then) return;
  try {
    if (notServed) session.sealed_not_served(request.id, Date.now());
    else if (answer) session.receive(answer, Date.now());
    else session.sealed_unposted(request.id, Date.now());
  } catch (error) {
    console.error("moose: a sealed answer didn't read:", error);
    session.sealed_unposted(request.id, Date.now());
  }
  then();
}

/// The longest a timer can wait: with more, the browser runs it at once,
/// again and again. What is due later is looked at again then.
const LONGEST_WAIT_MS = 2 ** 31 - 1;

function schedule(c: Conn) {
  if (c.wakeTimer) clearTimeout(c.wakeTimer);
  c.wakeTimer = null;
  const at = c.session?.next_wakeup();
  if (at === undefined || at === null || c.closed) return;
  c.wakeTimer = setTimeout(
    () => {
      if (c.session) apart(c.host, c.session, (session) => session.tick(Date.now()));
      after(c);
    },
    Math.min(Math.max(0, at - Date.now()), LONGEST_WAIT_MS),
  );
}

/// A message the engine has not sent, as it gives it.
type Unsent = Pick<ChatMessage, "channel" | "text"> & {
  ref: string;
  sendId: string;
  /// Unix seconds, 0 where that isn't known.
  queuedAt: number;
  disappearsAfter: number;
  thread: ThreadRef | null;
  title: string;
  attachments: (ArrivedFile & { attachSecret?: string })[];
  replyTo: number | null;
  targetRef: string | null;
  emoji: CustomEmoji[];
  previews: LinkPreview[];
  /// Where slow mode alone refused it: seconds until it may go.
  wait?: number;
  /// Whether it was refused as its server has not all of its files, or no
  /// longer. Else it has them still.
  filesMissing?: boolean;
};

/// An edit the engine has not sent, as it gives it: of message `target`,
/// whose ref is `targetRef`.
interface UnsentEdit {
  channel: number;
  target: number;
  targetRef: string;
  text: string;
  sendId: string;
  /// Unix seconds; 0 where an older version queued it.
  queuedAt: number;
  emoji: CustomEmoji[];
  previews: LinkPreview[];
}

type EngineEvent =
  | { type: "signedIn"; member: boolean }
  | { type: "spaceCreated"; space: string }
  | { type: "spaceRefused"; message: string }
  | { type: "wakeRefused"; message: string; again: boolean }
  | { type: "moved"; domain: string; space: string }
  | { type: "joinMoved"; domain: string; space: string }
  | { type: "superseded"; domain: string; space: string }
  | { type: "moveProgress"; from: string; space: string; stage: "copying" | "ready" | "moved"; to: string }
  | { type: "moveRefused"; message: string; again: boolean }
  | { type: "replicaProgress"; from: string; space: string; stage: "copying" | "ready" | "hub"; to: string }
  | { type: "replicaRefused"; from: string; space: string; message: string }
  | ({ type: "hostState"; needsOwner?: boolean } & HostState)
  | { type: "relayEnded"; reason: string }
  | { type: "inboxChanged" }
  | { type: "changed" }
  | { type: "ready"; channel: number }
  | { type: "historyRead"; channel: number; newest: number | null }
  /// The answer to `load_posts`; `next` is null where the server refused.
  | { type: "postsRead"; channel: number; before: number; next: number | null; posts: PostsAnswer["posts"] }
  /// The answer to `load_thread`, `next` as there.
  | ({ type: "threadRead"; channel: number; root: number; before: number; next: number | null } & Pick<ThreadAnswer, "ids" | "had">)
  /// What keeps this device out of a channel it may read: "in" for nothing,
  /// "out" while it is being let back in, "waiting" once that takes someone
  /// else online, "contested" while the members `by` list the device as
  /// theirs too (none: they are gone, and only apps of 0.10.0 still keep it
  /// out, until this member joins again).
  | { type: "place"; channel: number; place: "in" | "out" | "waiting" }
  /// What this device waits for before it can write in `channel`; null: for
  /// nothing any more.
  | { type: "awaits"; channel: number; what: "ownDevice" | "others" | null }
  /// A change on its way as the connection dropped wasn't made, and isn't any
  /// more.
  | { type: "changeLost"; message: string }
  /// Whether `channel` has messages here that no key held opens yet.
  | { type: "lacksKeys"; channel: number; lacks: boolean }
  | { type: "place"; channel: number; place: "contested"; by: string[] }
  /// The server was restored from an older backup: "settingUp" while changes
  /// are given back and groups started again, "joinLost" while it doesn't know
  /// this member joined, "keysLost" that they changed their keys, "keysReplaced"
  /// where others have the place of theirs there, "differs" where it has taken
  /// other changes since, "over" once none of that holds.
  | { type: "restored"; state: "over" | "settingUp" | "joinLost" | "keysLost" | "keysReplaced" | "differs" }
  /// This device is in the group of `channels` again, which the app of `by`
  /// changed `times` times within a day as nobody may. The page is told no
  /// name.
  | { type: "takenOut"; channels: number[]; by: string; times: number }
  /// This device couldn't go on with the group of `channels`, `times` times
  /// within a day.
  | { type: "broken"; channels: number[]; times: number }
  /// The server says its time as this device connects, and is asked for it.
  | { type: "timeUnheard" }
  | ({ type: "message"; history: boolean; profileKey: string | null } & ArrivedMessage)
  | { type: "uploadReady"; handle: number; blob: string; token: string; attachSecret?: string }
  | { type: "uploadRefused"; handle: number; message: string }
  /// `unsent`: the message given up, where one was.
  | { type: "failed"; channel: number | null; message: string; unsent: Unsent | null }
  | { type: "admissionRefused"; message: string }
  | { type: "deleted"; channel: number; id: number }
  /// Another server took over from a copy that may have lagged: the numbers
  /// of what was kept here count for nothing until `copiedThrough` says up to
  /// which its copy went. Null where that isn't known.
  | { type: "readAnew" }
  | { type: "copiedThrough"; channel: number; id: number | null; refused: boolean }
  | { type: "deletedRoot"; channel: number; id: number; hash: string; serverTime: number; replies: number; lastReplyAt: number; lastReply: number }
  | { type: "deletionRefused"; channel: number; id: number; message: string; ask: boolean }
  | { type: "editRefused"; edit: UnsentEdit; message: string }
  | { type: "deletionKept"; channel: number; id: number }
  /// The server had the message, edit or reaction with this `ref` before,
  /// and this device was given it then.
  | { type: "stored"; channel: number; ref: string }
  /// A channel's pins changed: `pins` as the list `id` (sent by `by`)
  /// gives them.
  /// `by` null, `id` 0 and no pins: the channel pins nothing yet.
  | { type: "pins"; channel: number; pins: ThreadRef[]; by: string | null; id: number }
  | { type: "reports"; reports: Report[] }
  | { type: "reported"; channel: number; id: number; reached: number; moderators: number }
  | { type: "notice"; notice: "hidingChanges" }
  | { type: "notice"; notice: "trackingSenders" }
  | { type: "notice"; notice: "invalidState"; channel: number; id: number }
  | { type: "notice"; notice: "equivocated"; identity: string }
  | { type: "notice"; notice: "trust"; trust: "fine" | "warn" | "paused" }
  | { type: "ownDocument"; document: string }
  | { type: "statusesChanged" }
  | { type: "accountActivity"; active: boolean }
  | { type: "deviceRevoked" }
  | { type: "keysChanged"; statement: string }
  | { type: "memberKeysChanged"; old: string; new: string }
  | { type: "callTicket"; channel: number; via: string; redeem: string }
  | CallEvent;

/// Hands a call's event to the page, which holds LiveKit's room; a ticket
/// for a call held on another server is redeemed there first.
function callEvent(where: string, event: EngineEvent): boolean {
  if (event.type === "callToken" || event.type === "callKeys" || event.type === "callPeople" || event.type === "callLeft") {
    if (event.type === "callLeft") callRetried.delete(`${where}#${event.channel}`);
    postMessage({ type: "call", where, event } satisfies Push);
    return true;
  }
  if (event.type === "callTicket") {
    void redeemTicket(where, event);
    return true;
  }
  return false;
}

// -- Choosing a call's server -------------------------------------------------

/// Round trips timed per server; the median counts.
const PROBES = 5;
/// The whole of a server's card and probes, and a ticket's redeem.
const CALL_SERVER_TIMEOUT_MS = 3_000;
/// How much nearer another server must be than the conversation's host
/// for the call to go there: within it, the host serves as before.
const CALL_SERVER_MARGIN_MS = 10;

/// Calls whose ticket was refused once and were asked for again at their
/// host, by `where#channel`.
const callRetried = new Set<string>();

/// What a server's card says it does for others, and the median of
/// `PROBES` round trips to it, timed after reading the card over the same
/// connection; null when it doesn't answer within the time allowed.
async function timeServer(
  origin: string,
  domain: string,
): Promise<{ ms: number; calls: boolean; members: boolean; card: Uint8Array } | null> {
  const signal = AbortSignal.timeout(CALL_SERVER_TIMEOUT_MS);
  try {
    const response = await fetch(`${origin}/.well-known/moose/server`, { signal });
    if (!response.ok) return null;
    const card = new Uint8Array(await response.arrayBuffer());
    const read = JSON.parse(server_card(card)) as { domain: string; calls: boolean; members: boolean };
    if (read.domain !== domain) return null;
    const times: number[] = [];
    for (let i = 0; i < PROBES; i++) {
      const start = performance.now();
      const probe = await fetch(`${origin}/v1/probe`, { cache: "no-store", signal });
      if (probe.status !== 204) return null;
      times.push(performance.now() - start);
    }
    times.sort((a, b) => a - b);
    return { ms: times[Math.floor(times.length / 2)], calls: read.calls, members: read.members, card };
  } catch {
    return null;
  }
}

/// As `timeServer`, null too when the server doesn't run calls for
/// others.
async function callServerRoundTrip(origin: string, domain: string): Promise<number | null> {
  const timed = await timeServer(origin, domain);
  return timed?.calls ? timed.ms : null;
}

/// The server whose LiveKit `channel`'s call at `where` should use, by
/// this device's round trips: the conversation's host, or the one
/// answering sooner by more than the margin of the homes of its members
/// (that `mayTime` allows) that serve every one of them and the host's network peers (as it last
/// listed them) that its log names to keep copies. A call under way, or a
/// community's, stays with its host, which names the server it already
/// uses.
async function chooseCallServer(where: string, channel: number): Promise<string> {
  const space = where.includes("/") ? findSpace(where) : null;
  const host = space ? hubOf(space).host : (conns.get(where)?.community?.host ?? where);
  const hub = serverName(host);
  const view = space?.screen.view;
  if (!view?.community) return hub;
  if (view.community.channels.find((c) => c.id === channel)?.voice.length) return hub;
  const members = view.community.members;
  /// Whether `domain` serves `member`: its home, or a member of the
  /// server's own community, as this device's copy of that community's
  /// log says.
  const serves = (domain: string, member: { id: string; address: string }) => {
    if (domainOf(member.address) === domain) return true;
    const there = conns.get(hostNaming(conns.keys(), domain) ?? "");
    return there?.screen.view?.community?.members.some((m) => m.id === member.id) ?? false;
  };
  const homes = new Set(members.map((m) => domainOf(m.address)).filter((d): d is string => d !== null && d !== hub));
  const candidates = [...homes].filter((home) => mayTime(home) && members.every((m) => serves(home, m)));
  // A peer redeems the host's tickets for anyone, so it needn't serve them.
  const keepers = view.community.replicaServers;
  for (const peer of networkOf(host)) {
    if (peer !== hub && keepers.includes(peer) && !candidates.includes(peer)) candidates.push(peer);
  }
  if (candidates.length === 0) return hub;
  const [atHub, ...elsewhere] = await Promise.all([
    callServerRoundTrip(originOf(host), hub),
    ...candidates.map((home) => callServerRoundTrip(originOf(home), home)),
  ]);
  let best: { domain: string; ms: number } | null = null;
  candidates.forEach((domain, i) => {
    const ms = elsewhere[i];
    if (ms !== null && (best === null || ms < best.ms)) best = { domain, ms };
  });
  const chosen = best as { domain: string; ms: number } | null;
  if (!chosen) return hub;
  if (atHub !== null && chosen.ms + CALL_SERVER_MARGIN_MS >= atHub) return hub;
  return chosen.domain;
}

/// Presents a call's ticket at the server holding the call and hands its
/// LiveKit token to the page. Refused there, the call is asked for once
/// more at its host, which may name its own LiveKit; refused again, it
/// ends with the reason.
async function redeemTicket(where: string, event: { channel: number; via: string; redeem: string }) {
  const key = `${where}#${event.channel}`;
  const end = (message: string) => {
    callRetried.delete(key);
    const sending = sessionOf(where);
    sending?.session.leave_call(event.channel, Date.now());
    sending?.flush();
    postMessage({ type: "call", where, event: { type: "callLeft", channel: event.channel, message } } satisfies Push);
  };
  const again = (message: string) => {
    const sending = sessionOf(where);
    if (callRetried.has(key) || !sending) return end(message);
    callRetried.add(key);
    sending.session.join_call(event.channel, serverName(sending.host), Date.now());
    sending.flush();
  };
  let response: Response;
  try {
    response = await fetch(`${originOf(event.via)}/v1/calls/ticket`, {
      method: "POST",
      headers: { "content-type": "application/x-protobuf" },
      body: unb64(event.redeem) as BufferSource,
      signal: AbortSignal.timeout(CALL_SERVER_TIMEOUT_MS),
    });
  } catch {
    return again(`This call is on ${event.via}, which can't be reached right now.`);
  }
  if (!response.ok) {
    const refusal = (await response.json().catch(() => null)) as { code?: string; message?: string } | null;
    const message = refusal?.message ?? noAnswer(event.via, response.status);
    if (refusal?.code === "TICKET_NOT_SERVED" || refusal?.code === "UNAVAILABLE") return again(message);
    return end(message);
  }
  const token = (await response.json().catch(() => null)) as { livekit_url: string; token: string; room: string } | null;
  if (!token) return again(`${event.via} gave no answer that could be read.`);
  callRetried.delete(key);
  postMessage({
    type: "call",
    where,
    event: { type: "callToken", channel: event.channel, url: token.livekit_url, token: token.token, room: token.room },
  } satisfies Push);
}

/// What a community's session tells of the community: none comes from a
/// session that only signs in.
const COMMUNITY_EVENTS = new Set([
  "message",
  "readAnew",
  "postsRead",
  "threadRead",
  "copiedThrough",
  "deleted",
  "deletedRoot",
  "deletionRefused",
  "editRefused",
  "deletionKept",
  "stored",
  "ready",
  "changed",
  "notice",
  "failed",
  "admissionRefused",
  "uploadReady",
  "uploadRefused",
  "memberKeysChanged",
  "statusesChanged",
]);

/// Shows the events of `c`'s sessions: its own, or with `elsewhere`, its
/// community's session hosted at another server (`Conn.community`).
function handle(c: Conn, events: EngineEvent[], elsewhere = false) {
  const screen = c.screen;
  const kept = keptOf(c);
  let changed = false;
  for (const event of events) {
    reached.set(events, event);
    if (callEvent(c.host, event)) continue;
    if (event.type === "historyRead") for (const heard of [...readers]) heard(c.host, event.channel, event.newest);
    if (c.community && !elsewhere && event.type === "failed" && event.channel === null) {
      // Only signing in here, for what this server hosts besides the
      // community (conversations, the account's home), and refused: said
      // on the community's screen, as nothing else would show it.
      screen.notice = `${serverName(c.host)} refused this device's sign-in: ${event.message}`;
      screen.failures += 1;
      changed = true;
      continue;
    }
    if (c.community && !elsewhere && COMMUNITY_EVENTS.has(event.type)) {
      // Only signing in here: the community is followed elsewhere.
      continue;
    }
    switch (event.type) {
      case "moved":
        followCommunity(c, event.domain, event.space);
        return;
      case "superseded":
        giveWayCommunity(c, event.domain, event.space);
        return;
      case "joinMoved":
        joinAt(c, event.domain, event.space);
        return;
      case "hostState": {
        const { type: _, ...state } = event;
        c.hostState = heardState(state);
        c.needsOwner = event.needsOwner === true;
        c.hostWish?.(null);
        changed = true;
        break;
      }
      case "ownDocument":
        // A member key's own document is made here from the identity's.
        if (!c.member) void adopt(event.document, "heard");
        break;
      case "deviceRevoked":
        void lookForRemoval();
        break;
      case "accountActivity":
        if (c.host === saved?.home && !elsewhere) statuses.setInUse(event.active);
        break;
      case "keysChanged":
        void keysChangedElsewhere(event.statement);
        break;
      case "memberKeysChanged":
        follow(event.old, event.new, memberName(screen.view, event.old, event.new));
        break;
      case "signedIn":
        setTimeout(uploadWaiting, 0, c.host);
        if (!elsewhere && c.session) statuses.signedIn(c.session);
        void heardDoor(elsewhere ? c.community!.host : c.host, elsewhere ? c.community!.session : c.session);
        // Only signing in here, the community's wake is for the other server.
        if (elsewhere || !c.community) wakeAgain(c.community ?? c);
        if (event.member) {
          delete kept?.banned;
          // A leave on its way when the connection was lost never landed, and
          // one the list tells of was followed by a return.
          if (c.leaving) {
            c.leaving = false;
            screen.notice = "You're still in this community: the connection dropped before you left it. Leave again to go.";
          }
          c.inSince = Date.now();
          if (c.host === saved?.home) {
            homeRefused = false;
            unmarkLeft(c);
          }
        } else {
          c.inSince = 0;
          // Perhaps the home has no such account either.
          if (c.host === saved?.home && saved.token) void syncList();
        }
        if (elsewhere) {
          const s = c.community!;
          screen.connection = "online";
          c.reached = true;
          if (!event.member && s.restored && kept?.intent) {
            startSpace(connOf(s)!, s, null, kept.intent);
            return;
          }
          if (!event.member && kept && kept.intent === null) void lookForRemoval();
          changed = true;
          break;
        }
        if (!c.community) screen.connection = "online";
        c.reached = c.reached || !c.community;
        if (!event.member && c.restored && kept?.intent && !c.community) {
          // A restored session only signs in; join again with the intent
          // that brought this device here.
          restart(c, kept.intent);
          return;
        }
        // No longer a member where this device was one: perhaps removed,
        // perhaps its account's keys were changed while it was away.
        if (!event.member && kept && kept.intent === null && !c.community) void lookForRemoval();
        if (event.member && c.restored && kept?.setup) c.session?.resume_setup(kept.setup);
        c.signedIn = true;
        c.backoff = 1000;
        c.screen.joinWaits = null;
        c.signedInAt = Date.now();
        // The start's own try failed, with the home out of reach.
        if (c.host === saved?.home) void vault.idle.then(() => isLocked() || lockToRecovery());
        if (saved?.unreachable?.[c.host]) {
          delete saved.unreachable[c.host];
          void persist();
        }
        for (const s of c.spaces.values()) {
          if (s.session && !onItsOwn(c, s)) apart(keptAs(s), s.session, (session) => session.open_space(Date.now()));
        }
        askForCopies(c);
        backToHub(c);
        // What was wrong with the server may be mended by now.
        c.hostStateDue = true;
        queueMicrotask(askHostState);
        // The account's work at home. A member key's connection reaching
        // another community there doesn't start it; the home's own
        // connection does, even one signed in with a member key (after a
        // move home to a community known by one, there may be no other).
        if (c.via === null && c.host === saved?.home) relayAll();
        if (c.via === null && c.host === saved?.home) {
          void askHomesDoor().catch((error: unknown) => console.warn("moose: the home didn't say its door:", error));
          void syncInbox();
          void readVault();
          void readNotices();
          void helpers.read();
          void startDms().catch((error: unknown) => console.warn("moose: direct conversations not started yet:", error));
        }
        changed = true;
        break;
      case "spaceCreated":
        c.creating.shift()?.resolve(event.space);
        break;
      case "moveRefused":
        if ((elsewhere || c.moving.length === 0) && c.moveSigned) {
          // The community's own move, signed here, was refused.
          c.moveSigned({ message: event.message, again: event.again });
          c.moveSigned = null;
          break;
        }
        c.moving.shift()?.(event);
        break;
      case "moveProgress":
        c.moving.shift()?.(event);
        break;
      case "replicaProgress":
      case "replicaRefused": {
        const asked = c.keeping.findIndex((k) => k.from === event.from && k.space === event.space);
        if (asked >= 0) {
          c.keeping.splice(asked, 1)[0].done(event);
          break;
        }
        if (!copyAnswered(c, event)) replicaAnswered(c, event);
        break;
      }
      case "wakeRefused":
        wakeFailed(c.host, c.community ?? c, false, event.again);
        changed = true;
        break;
      case "spaceRefused":
        c.creating.shift()?.reject(new Problem(event.message));
        break;
      case "inboxChanged":
        void syncInbox();
        void readVault();
        void readNotices();
        void helpers.read();
        void lookForRemoval();
        break;
      case "changed":
      case "statusesChanged":
        changed = true;
        break;
      case "place":
        screen.waiting = screen.waiting.filter((id) => id !== event.channel);
        if (event.place === "waiting") screen.waiting.push(event.channel);
        if (event.place === "contested") screen.awaits[event.channel] = { by: event.by };
        else if (typeof screen.awaits[event.channel] === "object") delete screen.awaits[event.channel];
        changed = true;
        break;
      case "awaits":
        if (typeof screen.awaits[event.channel] === "object") break;
        if (event.what) screen.awaits[event.channel] = event.what;
        else delete screen.awaits[event.channel];
        changed = true;
        break;
      case "lacksKeys":
        screen.lacking = screen.lacking.filter((id) => id !== event.channel);
        if (event.lacks) screen.lacking.push(event.channel);
        keysCame(c.host, c, event.channel, event.lacks);
        changed = true;
        break;
      case "ready":
        if (!screen.ready.includes(event.channel)) screen.ready.push(event.channel);
        void fetchPinned(c, event.channel);
        {
          const forum = readings.get(screen.messages)?.get(event.channel);
          if (forum instanceof ForumReading) forum.connected();
          if (viewing.place === c.host && viewing.channel === event.channel) countViewed();
        }
        // What came in it meanwhile, too.
        if (c.thread?.channel === event.channel) {
          c.thread.reading?.connected();
          void fetchThread(c);
        }
        changed = true;
        break;
      case "uploadReady":
      case "uploadRefused":
        uploadAnswered(c.host, event);
        break;
      case "message":
        {
          const kept = received(c.host, c, event);
          if (kept && !isReadAgain(c, event)) arrived(c.host, c, kept, false);
        }
        changed = true;
        break;
      case "postsRead":
        pageCame(postsAsked, `${c.host}#${event.channel}:${event.before}`, event.next === null ? null : { next: event.next, posts: event.posts });
        break;
      case "threadRead":
        pageCame(threadAsked, `${c.host}#${event.channel}/${event.root}:${event.before}`, event.next === null ? null : { next: event.next, ids: event.ids, had: event.had });
        break;
      case "readAnew":
        lookAnew(c.host, c);
        changed = true;
        break;
      case "copiedThrough":
        copiedThrough(c.host, c, event.channel, event.id);
        changed = true;
        break;
      case "deleted":
        deleted(c.host, c, event.channel, event.id);
        changed = true;
        break;
      case "deletedRoot":
      case "deletionRefused":
      case "deletionKept":
        deletionEvent(c.host, c, event);
        changed = true;
        break;
      case "stored":
        storedBefore(c.host, c, event.ref);
        changed = true;
        break;
      case "pins":
        screen.pins[event.channel] = event.pins;
        void fetchPinned(c, event.channel);
        changed = true;
        break;
      case "reports":
        {
          const name = (id: string | null) => (id ? nameOf(engineOf(c), id) : null);
          const all = event.reports.map((r) => ({ ...r, senderName: name(r.sender), closedByName: name(r.closedBy) }));
          screen.reports = all.filter((r) => r.closedAt === null);
          screen.closedReports = all.filter((r) => r.closedAt !== null);
        }
        changed = true;
        break;
      case "reported":
        screen.notice =
          event.reached < event.moderators
            ? `${REPORTED}${event.reached} of ${event.moderators} moderators.`
            : `${REPORTED}the moderators.`;
        changed = true;
        break;
      case "admissionRefused":
        if (kept?.intent?.includes('"rotate"')) {
          // The key change's entry was refused here: say why, and try
          // again when the app next starts (the intent is kept).
          screen.notice = event.message;
          screen.failures += 1;
          changed = true;
          break;
        }
        if (joinRefused(c, kept, event.message)) return;
        if (c.host !== saved?.home) {
          // Opened from the saved list, and not the community it names:
          // say so here, and stop rather than reconnect to it.
          c.halted = true;
          c.screen.halted =
            `This server is now serving a different community from the one you joined there, so ${APP} stopped connecting to it. It may have been reset, or someone may be impersonating it.`;
          const ws = c.socket;
          c.socket = null;
          ws?.close();
          setConnection(c, "offline");
        } else {
          homeRefused = true;
          if (saved.token) void syncList();
          if (CLOCK_OFF.test(event.message) && kept?.intent) joinSoon(c);
          if (COLLECTS.test(event.message)) joinOnceWhole(c);
        }
        screen.notice = event.message;
        screen.failures += 1;
        changed = true;
        break;
      case "editRefused":
        editRefused(c.host, c, event.edit, event.message);
        changed = true;
        break;
      case "timeUnheard":
        if (c.socket?.readyState === WebSocket.OPEN) {
          closedAnew.add(c.socket);
          hangUp(c.socket);
        }
        break;
      case "takenOut":
      case "broken":
        breaking(screen, event);
        changed = true;
        break;
      case "changeLost":
        keepLost(c.host, event.message);
        screen.changesLost = lostIn(c.host);
        screen.failures += 1;
        changed = true;
        break;
      case "failed":
        if (!c.signedIn && PASSING.test(event.message)) c.turnedAway = true;
        if (c.joining && !c.reached) {
          // The server refused the sign-in itself: say what it said, and
          // keep nothing, unless that passes. Then the server closes the
          // connection, and the next one tries again.
          if (!c.turnedAway) fail(c, event.message);
          return;
        }
        // Signed in, but what the join asks for next was refused: a ban
        // is told there.
        if (event.channel === null && c.hostWish) {
          c.hostWish(event.message);
          break;
        }
        if (event.unsent && waitsAgain(c.host, screen, event.unsent)) {
          changed = true;
          break;
        }
        if (event.channel === null && joinRefused(c, kept, event.message)) return;
        if (event.channel === null && CLOCK_OFF.test(event.message) && kept?.intent && !screen.view?.member) joinSoon(c);
        screen.notice = HIDING.test(event.message) ? hidingWords(c.host) : event.message;
        screen.failures += 1;
        if (c.leaving && COLLECTS.test(event.message)) heldLeaves.set(c.host, event.message);
        if (event.unsent) sendFailed(c.host, screen, event.unsent);
        changed = true;
        break;
      case "notice":
        notice(screen, event, c.host);
        if (event.notice === "invalidState") keepAgain(c.host, c, event.channel, event.id);
        changed = true;
        break;
    }
  }
  reached.delete(events);
  const engine = engineOf(c);
  // The answer to a send tells nothing where the message came first.
  if (!changed && c.marked && markQueued(c.host, c)) push();
  if (!changed || !engine) return;
  const wasOut = screen.view?.removed === true;
  screen.view = views.after(engine, screen.view);
  // The page says why this account is out, in place of the engine's words.
  if (screen.view.removed && !wasOut && events.some((e) => e.type === "failed" && e.channel === null)) screen.notice = null;
  // A leave the server refused: a later removal is someone else's doing.
  if (!screen.view.removed && events.some((e) => e.type === "failed" && e.channel === null)) c.leaving = false;
  if (c.community) c.community.screen.view = screen.view;
  wakeDue(c.host, c.community ?? c, false);
  showKept(c.host, c);
  sweepOnceKnown(c.host, c);
  // One followed elsewhere has that server's clock.
  if (!c.community) tellTime(c.host, screen.view.serverAhead);
  judgeHeld(c);
  markQueued(c.host, c);
  nameFormer(c);
  learnAddresses(screen.view.community?.members ?? []);
  if (screen.view.member && kept?.intent) {
    // In: no session is made from the intent again, so neither are the
    // keys it would inherit needed.
    kept.intent = null;
    if (CLOCK_OFF.test(screen.notice ?? "") || COLLECTS.test(screen.notice ?? "")) screen.notice = null;
    if (screen.connection === "online") c.inSince = Date.now();
    delete kept.inherit;
    delete kept.inheritNames;
    // Back in after a reload, with no join left to clear the list's mark.
    if (kept.before && !c.joining) addToList(c.host, screen.view.community?.root);
    delete kept.before;
    delete kept.banned;
    void persist();
  }
  if (!hasUnread(screen.view)) namesFound(c);
  else if (screen.connection === "online") lookForNames(c);
  if (kept?.setup && screen.view.member && engine.is_set_up(kept.setup)) {
    delete kept.setup;
    void persist();
  }
  const root = screen.view.community?.root;
  if (root && kept?.inviteLink && !new URL(kept.inviteLink).hash.includes(".")) {
    // The founding invite was made before the community had a root.
    kept.inviteLink = `${kept.inviteLink}.${root}`;
    void persist();
  }
  if (screen.view.member && c.joining) {
    const joined = c.joining;
    c.joining = null;
    addToList(c.host, screen.view.community?.root);
    joined.resolve();
    hearDoorSoon(c);
  }
  if (c.leaving && screen.view.removed) {
    c.leaving = false;
    // Taken out meanwhile: not theirs to delete what was kept.
    if (!kept?.banned && leftNow(engine, screen.view.me)) {
      if (c.host !== saved?.home) {
        forget(c.host);
        return;
      }
      // The home server stays in the list: the account lives there.
      markLeft(c.host, screen.view.community?.root);
    }
  }
  forgetLeft(c);
  statuses.settle();
  push();
}

/// The server at `host` keeps changes back: what the engine says of it and of
/// each text it then gives up, with the server's name and what to do.
const HIDING = /^This server may be keeping something from you/;
const hidingWords = (host: string) =>
  `${serverName(host)} may be keeping something from you, such as that someone was removed. What you write isn't sent until that's cleared up: ask someone here another way.`;

function notice(
  screen: Pick<Screen, "notice" | "messages"> & { view: View | null },
  event: Extract<EngineEvent, { type: "notice" }>,
  host: string,
) {
  switch (event.notice) {
    case "hidingChanges":
      screen.notice = hidingWords(host);
      break;
    case "trackingSenders":
      screen.notice =
        "This server may be tracking who sends: it gave another member different keys for sending without signing in.";
      break;
    case "invalidState": {
      change(screen.messages[event.channel], event.id, { invalidState: true });
      break;
    }
    case "trust":
      // The view says who wasn't seen (OwnerAway.tsx).
      break;
    case "equivocated": {
      const who = screen.view?.community?.members.find((x) => x.id === event.identity);
      screen.notice = `${who?.name ?? "A member"} signed two different versions of one change; this server's version is kept.`;
      break;
    }
  }
}

/// Says that a channel's encryption keeps breaking: at the second time in a
/// day, the fourth, the eighth and so on, so that a notice the person closed
/// stays closed for a while. It names nobody: what the engine counts can be
/// brought about by somebody else than whom it counts for.
function breaking(
  screen: Pick<Screen, "notice">,
  event: Extract<EngineEvent, { type: "takenOut" | "broken" }>,
) {
  if (event.type === "broken") {
    screen.notice = brokenWords(event.times);
    return;
  }
  if (event.times & (event.times - 1)) return;
  screen.notice = `The encryption of a channel was changed at least ${event.times} times today in a way no app should. It was repaired each time, and messages may have waited for that. An app that needs an update can cause this, so ask everybody there to update theirs.`;
}

/// Where a message of this id is in `list`, or would go.
function placeIn(list: ChatMessage[], id: number): number {
  let low = 0;
  let high = list.length;
  while (low < high) {
    const mid = (low + high) >> 1;
    if (list[mid].id < id) low = mid + 1;
    else high = mid;
  }
  return low;
}

/// Changes a shown message. It becomes another object: the page is sent the
/// messages that are no longer the ones it has (changes.ts).
function change(list: ChatMessage[] | undefined, id: number, fields: Partial<ChatMessage & Pick<KeptMessage, "shown">>) {
  if (!list) return;
  const at = placeIn(list, id);
  if (list[at]?.id === id) changeAt(list, at, fields);
}

function changeAt(list: ChatMessage[], at: number, fields: Partial<ChatMessage & Pick<KeptMessage, "shown">>) {
  const was = list[at];
  list[at] = { ...was, ...fields };
  if (judged.has(was)) judged.add(list[at]);
}

/// The numbers of the messages shown, by channel and ref, and of those sent
/// again by what a thread named them by before. What is told here may have
/// gone since.
const numbers = new WeakMap<object, Map<string, number>>();

const numbersOf = (messages: object) => {
  const known = numbers.get(messages) ?? new Map<string, number>();
  numbers.set(messages, known);
  return known;
};

/// The message shown that is `m`, by another number (rich.ts, `isSentAgain`).
function otherOf(messages: Screen["messages"], m: ChatMessage): ChatMessage | null {
  const id = m.ref && numbers.get(messages)?.get(`${m.channel}:${m.ref}`);
  const list = messages[m.channel];
  const other = id && id !== m.id && list ? list[placeIn(list, id)] : undefined;
  return other && other.id === id && isSentAgain(m, other) ? other : null;
}

/// `m` with what it names by a number from before named as it is now.
function namedNow<M extends KeptMessage>(messages: Screen["messages"], m: M): M {
  const known = numbers.get(messages);
  const list = messages[m.channel];
  if (!known || !list) return m;
  for (const name of [m.targetRef, m.thread && `${m.thread.id}:${m.thread.hash}`]) {
    const id = name && known.get(`${m.channel}:${name}`);
    const now = id ? list[placeIn(list, id)] : undefined;
    if (now && now.id === id && now.was) m = namingNow(m, { ...now.was, ref: now.ref }, now);
  }
  return m;
}

/// Has what is shown and names `now` by what it was before, name it as it is.
function nameAnew(list: ChatMessage[], old: { id: number; ref?: string; hash?: string }, now: ChatMessage) {
  for (let i = placeIn(list, old.id); i < list.length; i++) {
    const named = namingNow(list[i], old, now);
    if (named !== list[i]) changeAt(list, i, named);
  }
}

/// Channels with a message kept by two numbers, and the first of them.
const twice = new Map<string, Map<number, number>>();
/// They come many at a time: one pass over what is kept does for all.
const TWICE_MS = 1_000;

function keepOnce(where: string, channel: number, from: number) {
  if (twice.size === 0) {
    setTimeout(() => {
      const all = [...twice];
      twice.clear();
      for (const [where, channels] of all) {
        const k = where.includes("/") ? findSpace(where) : conns.get(where);
        const place = k && placeOf(where, k);
        if (!k || !place || !history) continue;
        for (const [channel, from] of channels) {
          // Once its numbers are settled each is there once.
          if (unsettledIn(where, k, channel)) continue;
          // What fails is said there, and found again at the next start.
          void history.once(place, channel, from, (m) => wasRead(where, k, m)).catch(() => undefined);
        }
      }
    }, TWICE_MS);
  }
  const channels = twice.get(where) ?? new Map<number, number>();
  twice.set(where, channels);
  channels.set(channel, Math.min(from, channels.get(channel) ?? Infinity));
}

/// How far apart two numbers in a row are only where a server was put back or
/// took over (after-restore.sql, `FAILOVER_GAP`), and how many messages from
/// before are looked through for those that come again.
const NUMBERS_JUMP = 2 ** 24;
const JUMP_BEFORE = 500;

/// What was kept from before the numbers of a channel last jumped, by ref,
/// once a message arrives after.
const beforeJumps = new WeakMap<object, Map<number, Promise<Map<string, KeptMessage>>>>();

/// Notifies of `m`, which arrived, unless it was here before its server was
/// put back. Those on the screen are found at once (`addMessage`); one further
/// back only in what is kept.
function arrived(where: string, k: Keeper & { screen: { loaded?: Screen["loaded"] } }, m: KeptMessage, conversation: boolean) {
  const notify = () => {
    if (!m.reaction && !m.edit) notifyOf(where, k, m, conversation);
  };
  const place = placeOf(where, k);
  const { messages } = k.screen;
  if (m.id < NUMBERS_JUMP || !m.ref || !history || !place || unsettledIn(where, k, m.channel)) return notify();
  const all = beforeJumps.get(messages) ?? new Map<number, Promise<Map<string, KeptMessage>>>();
  beforeJumps.set(messages, all);
  let before = all.get(m.channel);
  if (!before) {
    before = history.beforeJump(place, m.channel, NUMBERS_JUMP, JUMP_BEFORE).then(
      (kept) => new Map(kept.map((old) => [old.ref ?? "", old])),
      () => new Map<string, KeptMessage>(),
    );
    all.set(m.channel, before);
  }
  void before.then((kept) => {
    if (k.screen.messages !== messages) return;
    const old = kept.get(m.ref!);
    if (!old || old.id > m.id || !isSentAgain(old, m)) return notify();
    change(messages[m.channel], m.id, takenOver(m, old, wasRead(where, k, old)));
    const now = messages[m.channel]?.find((x) => x.id === m.id);
    if (now) {
      if (old.hash) numbersOf(messages).set(`${m.channel}:${old.id}:${old.hash}`, now.id);
      nameAnew(messages[m.channel], old, now);
    }
    moveThread(where, m.channel, old.id, m.id);
    keepOnce(where, m.channel, old.id);
    push();
  });
}

/// Whether `m` counts as read by the marks of `where`.
function wasRead(where: string, k: Keeper, m: ChatMessage): boolean {
  const marks = marksOf(where, k);
  const last = marks?.channels[m.channel];
  return !!m.was?.read || (!!marks && (last === undefined ? m.serverTime <= marks.since : m.id <= last));
}

/// What was chosen and noted of the thread under message `from` goes on
/// under `to`.
function moveThread(where: string, channel: number, from: number, to: number) {
  const [old, now] = [from, to].map((id) => threadPlace(where, channel, id));
  if (saved?.inThreads?.includes(old)) saved.inThreads = [...new Set(saved.inThreads.map((place) => (place === old ? now : place)))];
  threadStarters.delete(old);
  const chosen = placesNow().get(old);
  if (!saved || !chosen) return;
  let list = JSON.stringify(saved.places);
  const { level = null, until = null } = chosen;
  if (!placesNow().has(now)) list = mark_entry(list, "place", now, true, Date.now(), JSON.stringify({ level, until }));
  list = mark_entry(list, "place", old, false, Date.now(), JSON.stringify({ level: null, until: null }));
  saved.places = JSON.parse(list) as PlaceEntry[];
  void syncVault("places");
}

/// Shows `m` at `where`, unless shown already, in place of the one on its
/// way that it is; answers whether it was new.
function addMessage(
  screen: Pick<Screen, "messages" | "pending"> & { loaded?: Screen["loaded"]; view: View | null },
  m: KeptMessage,
  where: string,
): boolean {
  // An edit of a deleted message would show what it said.
  if (m.edit && m.targetRef && isDeleted(m.sender, m.targetRef)) return false;
  m = asLeft(m);
  // Kept by the message that carries them, so another message naming the
  // same file with other secrets changes nothing of this one's. A message
  // shown from what this device kept takes them again as it arrives.
  // One given up may have arrived all the same, its answer lost.
  const sent = m.ref ? screen.pending.find((p) => p.ref === m.ref) : undefined;
  const files = sent && outgoing.get(sent.key)?.files;
  m.attachments.forEach((a, index) => {
    const its = files?.[index];
    fileSecrets.set(where, m.channel, m.id, index, {
      blob: a.blob,
      readSecret: a.readSecret,
      key: a.key,
      type: a.type,
      size: a.size,
      paddedSize: a.paddedSize ?? 0,
      ...(its && its.blob === a.blob && its.key === a.key && its.bytes && shownInline(a.type, a.size) ? { sent: its.bytes.file } : {}),
    });
  });
  if (sent) {
    screen.pending = screen.pending.filter((p) => p !== sent);
    settled(sent.key, "arrived");
  }
  const list = (screen.messages[m.channel] ??= []);
  const known = numbersOf(screen.messages);
  const other = otherOf(screen.messages, m);
  if (other) {
    // Sent again after its server was put back: the newer number stays,
    // whichever is heard of first.
    const k = where.includes("/") ? findSpace(where) : conns.get(where);
    const [old, now] = other.id < m.id ? [other, m] : [m, other];
    const taken = takenOver(now, old, !!k && wasRead(where, k, old));
    keepOnce(where, m.channel, old.id);
    moveThread(where, m.channel, old.id, now.id);
    if (screen.loaded?.[m.channel]) screen.loaded[m.channel] = screen.loaded[m.channel].filter((x) => x.id !== old.id);
    old.attachments.forEach((_, index) => fileSecrets.delete(where, m.channel, old.id, index));
    forgotten(screen.messages, m.channel, old.id);
    if (now === other) {
      change(list, now.id, taken);
      nameAnew(list, old, now);
      if (old.hash) known.set(`${m.channel}:${old.id}:${old.hash}`, now.id);
      return false;
    }
    list.splice(placeIn(list, old.id), 1);
    m = { ...m, ...taken };
    change(list, m.id, taken);
    nameAnew(list, old, m);
  }
  if (m.ref) known.set(`${m.channel}:${m.ref}`, m.id);
  if (m.was) {
    if (m.was.hash) known.set(`${m.channel}:${m.was.id}:${m.was.hash}`, m.id);
    nameAnew(list, { ...m.was, ref: m.ref }, m);
  }
  const at = placeIn(list, m.id);
  let shown = list[at]?.id === m.id ? list[at] : undefined;
  if (shown?.deleted && !shown.sender && m.sender) {
    // Only the server said it was deleted, and this device kept it.
    list.splice(at, 1);
    shown = undefined;
  }
  if (shown) {
    // A page of history counts a thread's replies anew, and names a
    // message kept by an app that kept no hashes.
    if (m.replies !== undefined && (m.replies !== shown.replies || m.lastReplyAt !== shown.lastReplyAt)) {
      change(list, m.id, { replies: m.replies, lastReplyAt: m.lastReplyAt, lastReply: m.lastReply, here: undefined });
    }
    // Only the message it kept: a server handing out another under its
    // id names no reply or pin to it.
    if (takesNaming(shown, m)) change(list, m.id, placement(m));
    return false;
  }
  const message: ChatMessage = {
    id: m.id,
    channel: m.channel,
    sender: m.sender,
    sentAt: m.sentAt,
    ...(m.firstSentAt ? { firstSentAt: m.firstSentAt } : {}),
    serverTime: m.serverTime,
    text: m.text,
    attachments: m.attachments.map(shownFile),
    ...(m.invalidState ? { invalidState: true } : {}),
    ...placement(m),
    ...rich(m),
    ...(m.was ? { was: m.was } : {}),
    // Kept with it, so keeping it again (marked, say) keeps it too.
    ...(m.shown ? { shown: m.shown } : {}),
    ...(m.deleted ? { deleted: true } : {}),
    ...(m.hidden ? { hidden: true } : {}),
    ...(m.webhook != null ? { webhook: m.webhook } : {}),
    ...(m.webhookGone ? { webhookGone: true } : {}),
    ...(m.commandFor ? { commandFor: m.commandFor } : {}),
    ...(m.call ? { call: m.call } : {}),
  };
  if (sent) message.sentKey = sent.key;
  list.splice(at, 0, message);
  return true;
}

/// Where a message goes, what names it, and whether the server knows its
/// sender: kept with it, so a reply shown from what this device kept stays
/// in its thread.
function placement(
  m: Pick<ChatMessage, "thread" | "title" | "hash" | "replies" | "lastReplyAt" | "lastReply" | "known">,
): Pick<ChatMessage, "thread" | "title" | "hash" | "replies" | "lastReplyAt" | "lastReply" | "known"> {
  return {
    ...(m.thread ? { thread: { id: m.thread.id, hash: m.thread.hash } } : {}),
    ...(m.title ? { title: legible(m.title) } : {}),
    ...(m.hash ? { hash: m.hash } : {}),
    ...(m.replies !== undefined ? { replies: m.replies, lastReplyAt: m.lastReplyAt, lastReply: m.lastReply } : {}),
    ...(m.known ? { known: true } : {}),
  };
}

/// Messages asked for by id (pinned ones not shown), as
/// `host#channel:id`: they arrive beside the channel's pages, not in them.
const wanted = new Set<string>();

/// Fetches the pinned messages of `channel` that aren't shown: those this
/// device kept from there, so they show with no connection too, the rest
/// from the server, once the channel's first page is here, so none of that
/// page is taken for one asked for.
async function fetchPinned(c: Conn, channel: number) {
  const session = engineOf(c);
  if (!session) return;
  const missing = () => {
    const have = new Set([...(c.screen.messages[channel] ?? []), ...(c.screen.loaded[channel] ?? [])].map((m) => m.id).filter((id) => !isStale(c, channel, id)));
    return (c.screen.pins[channel] ?? []).map((p) => p.id).filter((id) => !have.has(id));
  };
  const place = placeOf(c.host, c);
  // Its numbers are the new server's, which what is kept doesn't go by.
  if (place && !unsettledIn(c.host, c, channel) && missing().length > 0) {
    const kept = await history!.some(place, channel, missing()).catch(() => []);
    if (engineOf(c) !== session) return;
    let added = false;
    for (const m of kept) {
      if (c.dropped.has(`${channel}:${m.id}`) || m.disappeared) continue;
      const held = session.held(m.sender, channel, m.title ?? "", m.text) ?? null;
      added = showBeside(c.host, c.screen, { ...m, held }) || added;
    }
    if (added) push();
  }
  const rest = missing();
  if (rest.length === 0 || !c.screen.ready.includes(channel)) return;
  for (const id of rest) wanted.add(`${c.host}#${channel}:${id}`);
  session.load_messages(channel, JSON.stringify(rest));
  flush(c);
}

/// Whether the server has no message `id` of `channel` any more, asked for it
/// as `session` stands. Only an empty page says so: one that this device can't
/// open is there all the same. Asked twice, as an empty page may be the answer
/// to something else asked before.
async function goneAtServer(c: Conn, session: Session, channel: number, id: number): Promise<boolean> {
  for (let time = 0; time < 2; time++) {
    const empty = await new Promise<boolean>((resolve) => {
      const done = (is: boolean) => {
        clearTimeout(timer);
        readers.delete(heard);
        resolve(is);
      };
      const heard = (at: string, of: number, newest: number | null) => {
        if (at === c.host && of === channel && (newest === null || newest === id)) done(newest === null);
      };
      const timer = setTimeout(() => done(false), ASKED_WAIT_MS);
      readers.add(heard);
      wanted.add(`${c.host}#${channel}:${id}`);
      session.load_messages(channel, JSON.stringify([id]));
      flush(c);
    });
    if (!empty || engineOf(c) !== session) return false;
  }
  return true;
}

/// Leaves the open thread, if there is one: only its newest replies stay held.
function leaveThread(c: Conn) {
  const { thread } = c;
  if (!thread) return;
  readings.get(c.screen.messages)?.get(thread.channel)?.open(null);
  const { reading } = thread;
  c.screen.threadSpan = null;
  void reading?.rest().finally(() => (thread.reading = undefined));
  c.thread = null;
}

const threadRoot = (c: Conn, { channel, root }: OpenThread) =>
  [...(c.screen.messages[channel] ?? []), ...(c.screen.loaded[channel] ?? [])].find((m) => m.id === root);

/// Brings the first message of the open thread where it isn't here: what this
/// device kept, with no connection too, or else from the server once the
/// channel can be read. A session made anew begins with the newest messages.
async function fetchThread(c: Conn) {
  const { thread } = c;
  const session = engineOf(c);
  if (!thread || !session) return;
  const { channel, root } = thread;
  await c.keptShown;
  const still = () => c.thread === thread && engineOf(c) === session && !threadRoot(c, thread) && !c.dropped.has(`${channel}:${root}`);
  const place = placeOf(c.host, c);
  if (still() && place && history) {
    const [m] = await history.some(place, channel, [root]).catch(() => []);
    if (m && !m.disappeared && still()) {
      const held = session.held(m.sender, channel, m.title ?? "", m.text) ?? null;
      if (showBeside(c.host, c.screen, { ...m, held })) push();
    }
  }
  if (c.thread === thread && engineOf(c) === session) threadReading(c);
  if (!still() || !c.screen.ready.includes(channel)) return;
  if ((await goneAtServer(c, session, channel, root)) && still()) {
    thread.missing = true;
    push();
  }
}

/// The open thread where its first message is known to be deleted or over.
function goneThread(c: Conn): string | null {
  const { thread } = c;
  if (!thread) return null;
  const { channel, root } = thread;
  const m = threadRoot(c, thread);
  if (m) {
    thread.missing = false;
    thread.seen = { sender: m.sender || thread.seen?.sender || "", ref: m.ref ?? thread.seen?.ref, sentAt: m.sentAt, serverTime: m.serverTime, disappearsAfter: m.disappearsAfter, received: m.received };
  }
  const { seen } = thread;
  const gone = m
    ? !!(m.deleted || m.disappeared || m.deleting)
    : !!thread.missing ||
      c.dropped.has(`${channel}:${root}`) ||
      (!!seen && ((!!seen.ref && (isDeleted(seen.sender, seen.ref) || memory().hidden.has(deletionKey(seen.sender, seen.ref)))) || !!isOver(c, seen)));
  return gone ? `${channel}:${root}` : null;
}

/// Those who wait until a page of a channel's history was read.
const readers = new Set<(where: string, channel: number, newest: number | null) => void>();
/// How long they wait for it.
const ASKED_WAIT_MS = 5_000;

/// Shows `m` beside its channel's pages, unless it is there; answers
/// whether it was new.
function showBeside(where: string, screen: Pick<Screen, "loaded">, m: KeptMessage): boolean {
  const extra = (screen.loaded[m.channel] ??= []);
  if (extra.some((x) => x.id === m.id)) return false;
  m.attachments.forEach((a, index) =>
    fileSecrets.set(where, m.channel, m.id, index, {
      blob: a.blob,
      readSecret: a.readSecret,
      key: a.key,
      type: a.type,
      size: a.size,
      paddedSize: a.paddedSize ?? 0,
    }),
  );
  extra.push({ ...m, ...(m.title ? { title: legible(m.title) } : {}), attachments: m.attachments.map(shownFile) });
  return true;
}

// -- Messages kept on this device ----------------------------------------------

/// Whether this device keeps the messages it receives, so it shows them
/// with no server reachable: the app flag `VITE_MOOSE_LOCAL_HISTORY`,
/// on unless built with "0". Off, what was kept is erased when the app
/// starts.
const KEEP_HISTORY = import.meta.env.VITE_MOOSE_LOCAL_HISTORY !== "0";
/// Kept messages shown per channel when a session starts: as many as the
/// engine's first page of history, so a community of many channels opens
/// holding no more than it did.
const KEPT_FIRST = 50;

/// A community's or conversation's session, as its kept messages need it.
interface Keeper extends Wakeful {
  session: Session | null;
  screen: Pick<Screen, "messages" | "pending" | "earlier" | "spans"> & { view: View | null };
  /// The session whose kept messages were shown, so a new one shows them
  /// again.
  keptFor: Session | null;
  /// Resolves once they show.
  keptShown?: Promise<void>;
  /// Some shown message's deletion or edit waits to be sent, or an edit
  /// wasn't taken.
  marked?: boolean;
  /// Messages deleted for everyone while kept ones were being read, as
  /// `channel:id`, which the reading mustn't show again.
  dropped: Set<string>;
  /// What failovers left unsettled of its messages' numbers (`anewIn`).
  anew?: Unsettled;
  /// The automod rules the shown messages were last judged by, as JSON.
  heldBy?: string;
  /// The session whose messages that are due went, once it knew its server's
  /// time.
  sweptFor?: Session | null;
  /// How far that server's clock was ahead then.
  sweptAhead?: number | null;
  /// The time up to which messages weren't shown as they last went.
  hidden?: number;
  /// How far this device's clock is behind, in seconds, where that keeps
  /// messages that are over from being deleted; else 0.
  behind?: number;
}

/// The tabs of a device each ask for the keys of what they can't read, and
/// one may be given them long before another. What it opened is on the disk,
/// so it is shown in the others too.
interface KeysCame {
  where: string;
  channel: number;
  /// Asks whether another tab has them.
  asks: boolean;
}
const keysChannel = new BroadcastChannel("moose-keys");
keysChannel.onmessage = ({ data: { where, channel, asks } }: MessageEvent<KeysCame>) => {
  const k = placeKnown(where);
  if (!k || !sessionIn(k)) return;
  const lacks = k.screen.lacking.includes(channel);
  if (asks) {
    if (!lacks) keysCame(where, k, channel, false);
  } else if (lacks) {
    k.keptFor = null;
    showKept(where, k);
  }
};

function keysCame(where: string, k: Keeper, channel: number, lacks: boolean) {
  if (lacks) return keysChannel.postMessage({ where, channel, asks: true } satisfies KeysCame);
  // Once what they opened is written.
  void history?.idle().then(() => {
    if (sessionIn(k)) keysChannel.postMessage({ where, channel, asks: false } satisfies KeysCame);
  });
}

// -- After a failover ----------------------------------------------------------
//
// The server that takes a place over from a copy that lagged gives the numbers
// of messages the copy lacked to others. What this device holds from before may
// be the only copy, so it stays, shown and kept, while its numbers count for
// nothing. What comes since is kept beside it (store.ts `sideOf`). Once the
// engine says how far the copy went, what was up to there counts again, and
// the new server's messages take the place of the rest.

/// What is unsettled of the numbers in a place.
interface Unsettled {
  of: Session;
  /// The last failover, as the engine counts them.
  era: number;
  channels: Set<number>;
  /// The messages here that came since, by channel and number.
  fresh: Map<number, Set<number>>;
  /// Those of them that were here before, by the same number, as
  /// `channel:id`.
  had: Set<string>;
  /// Those of them deleted since, likewise.
  dropped: Set<string>;
  /// How far the copy went, by channel, where that isn't settled: null where
  /// nobody can tell.
  through: Map<number, number | null>;
  /// Channels of which nobody can tell, until they are settled here: the
  /// engine knows of them no more.
  untold: Set<number>;
  /// Channels whose messages are in order on the disk.
  moved: Set<number>;
}

const UNSETTLED = "Another server took over, and the app is still finding out which messages it has. Try again in a moment.";

/// Reads anew what `k`'s engine says is unsettled, and has a new failover
/// begin its own record, saved with the engine's state that knows of it.
function lookAnew(where: string, k: Keeper): Unsettled | null {
  const session = sessionIn(k);
  if (!session || !saved) return null;
  const channels = new Set(JSON.parse(session.unsettled_channels()) as number[]);
  const era = session.times_read_anew();
  if (k.anew?.of === session && k.anew.era === era) for (const channel of k.anew.untold) channels.add(channel);
  const kept = saved.anew?.[where];
  if (channels.size > 0 && kept?.eras.at(-1) !== era) {
    (saved.anew ??= {})[where] = { eras: [...(kept?.eras ?? []), era], read: {}, deleted: [] };
    void persist().catch(() => undefined);
  }
  if (k.anew?.of === session && k.anew.era === era) k.anew.channels = channels;
  else k.anew = { of: session, era, channels, fresh: new Map(), had: new Set(), dropped: new Set(), through: new Map(), untold: new Set(), moved: new Set() };
  return k.anew;
}

/// What is unsettled at `k`, where `channel` is.
function unsettledIn(where: string, k: Keeper, channel: number): Unsettled | null {
  const session = sessionIn(k);
  const anew = session && k.anew?.of === session ? k.anew : lookAnew(where, k);
  return anew?.channels.has(channel) && saved?.anew?.[where] ? anew : null;
}

/// Whether the number of message `id`, as shown, is that of a server before.
const isStale = (k: Keeper, channel: number, id: number) => !!k.anew?.channels.has(channel) && !k.anew.fresh.get(channel)?.has(id);

function mustBeSettled(k: Keeper, channel: number, id: number) {
  if (isStale(k, channel, id) || !Number.isInteger(id)) throw new Problem(UNSETTLED);
}

/// Whether `event` is history that is only read again: it doesn't ring.
const isReadAgain = (k: Keeper, event: { channel: number; history?: boolean }) => !!event.history && !!k.anew?.channels.has(event.channel);

/// Whether what is kept as `m`, from before a failover, is shown as the new
/// server gave it.
function isGivenAgain(k: Keeper, m: KeptMessage): boolean {
  const { anew } = k;
  if (!anew?.channels.has(m.channel) || m.era === anew.era || !m.ref) return false;
  return !!k.screen.messages[m.channel]?.some((x) => x.ref === m.ref && x.sender === m.sender && anew.fresh.get(m.channel)?.has(x.id));
}

/// Gives `h`, found of `m`, the number it shows by where another message
/// has its own.
function numbered(k: Keeper, h: SearchHit, m: KeptMessage): true {
  const { anew } = k;
  const name = `${m.channel}:${m.id}`;
  if (anew?.channels.has(m.channel) && m.era !== anew.era && anew.fresh.get(m.channel)?.has(m.id) && !anew.had.has(name)) {
    h.id = k.screen.messages[m.channel]?.find((x) => numberOf(x) === m.id && x.id !== m.id && x.ref === m.ref)?.id ?? m.id + 0.5;
  }
  return true;
}

/// Where what came since the failovers is kept, the last one's last: of
/// `channel`, or of any. None where that is settled.
function sidesOf(where: string, k: Keeper, channel: number | null, place: Place): Place[] {
  const eras = saved?.anew?.[where]?.eras ?? [];
  return channel !== null && !unsettledIn(where, k, channel) ? [] : eras.map((era) => sideOf(place, era));
}

/// Where a message arriving in `channel` is kept.
function placeFor(where: string, k: Keeper, channel: number, into: History | Held | null): Place | null {
  const place = placeOf(where, k, into);
  const anew = unsettledIn(where, k, channel);
  return place && anew && !anew.moved.has(channel) ? sideOf(place, anew.era) : place;
}

/// An id just after the number `id` that nothing in `list` has.
function besideNumber(list: ChatMessage[], id: number): number {
  let at = id + 0.5;
  while (list.some((m) => m.id === at)) at = (at + id + 1) / 2;
  return at;
}

/// Has `m`, which the new server gave, take its number. What showed under it
/// goes on just after it, and what is the same message, by its ref, goes.
/// Answers whether it was here already.
function takesNumber(where: string, k: Keeper & { screen: { loaded?: Screen["loaded"] } }, anew: Unsettled, m: KeptMessage): boolean {
  const { channel } = m;
  const fresh = anew.fresh.get(channel) ?? new Set<number>();
  anew.fresh.set(channel, fresh);
  if (fresh.has(m.id)) return false;
  const same = (x: ChatMessage) => m.ref !== undefined && x.ref === m.ref && x.sender === m.sender;
  const move = (x: ChatMessage, to: number | null) => {
    x.attachments.forEach((_, index) => {
      const secret = fileSecrets.get(where, channel, x.id, index);
      if (secret && to !== null) fileSecrets.set(where, channel, to, index, secret);
      fileSecrets.delete(where, channel, x.id, index);
    });
    forgotten(k.screen.messages, channel, x.id);
    // By number, it would take the person to the other.
    if (Number.isInteger(x.id)) postMessage({ type: "unnotify", place: where, message: x.id } satisfies Push);
  };
  let had = false;
  for (const lists of [k.screen.messages, k.screen.loaded]) {
    const list = lists?.[channel];
    if (!lists || !list) continue;
    const next = list.filter((x) => {
      if (x.id === m.id || fresh.has(x.id) || !same(x)) return true;
      had = true;
      move(x, null);
      return false;
    });
    const at = next.findIndex((x) => x.id === m.id);
    if (at >= 0 && same(next[at])) {
      had = true;
      anew.had.add(`${channel}:${m.id}`);
    } else if (at >= 0) {
      const [other] = next.splice(at, 1);
      const id = lists === k.screen.messages ? besideNumber(next, other.id) : null;
      move(other, id);
      if (id !== null) next.splice(placeIn(next, id), 0, { ...other, id });
    }
    lists[channel] = next;
  }
  fresh.add(m.id);
  return had;
}

/// Whether `m` counts as read while its channel is unsettled: from before by
/// the mark from before (`last`, or `since`), what came since only as the
/// person read it here.
function isReadAnew(where: string, anew: Unsettled, last: number | undefined, since: number, m: ChatMessage): boolean {
  if (anew.fresh.get(m.channel)?.has(m.id) && !anew.had.has(`${m.channel}:${m.id}`)) return m.id <= (saved!.anew![where].read[m.channel] ?? -1);
  // By the number it had, though another has that now.
  return last === undefined ? m.serverTime <= since : numberOf(m) <= last;
}

/// Up to which message `channel` was read, null where it never was shown.
function readUpTo(where: string | null, k: Keeper | null | undefined, channel: number): number | null {
  if (where === null) return null;
  const mark = saved?.read?.[where]?.channels[channel] ?? null;
  const anew = k && unsettledIn(where, k, channel);
  if (!anew) return mark;
  const read = saved!.anew![where].read[channel];
  if (read !== undefined) return read;
  const first = Math.min(...[...(anew.fresh.get(channel) ?? [])].filter((id) => !anew.had.has(`${channel}:${id}`)));
  return mark === null ? null : Math.min(mark, first - 1);
}

/// Shows what came since the failovers and isn't settled, before what was
/// here from before. What a version that knows none of this left aside joins
/// the rest.
async function showSides(where: string, k: Keeper, place: Place, from: History) {
  const session = sessionIn(k);
  const anew = lookAnew(where, k);
  const eras = saved?.anew?.[where]?.eras ?? [];
  if (!anew || eras.length === 0) return;
  // Those the engine knows of no more are settled, or nobody can tell.
  const sides = eras.map((era) => sideOf(place, era));
  for (const channel of await from.channelsOf(sides)) {
    if (!anew.channels.has(channel)) await from.settle(place, channel, null, sides, eras.at(-1)!);
  }
  if (sessionIn(k) !== session || k.anew !== anew) return;
  if (anew.channels.size === 0) {
    delete saved!.anew![where];
    await persist().catch(() => undefined);
    return;
  }
  for (const era of [...eras].reverse()) {
    const { messages } = await from.newest(sideOf(place, era), SIDE_SHOWN);
    if (sessionIn(k) !== session || k.anew !== anew) return;
    for (const m of messages) addKept(where, k, m);
  }
}
/// The most messages shown in a channel of what came since a failover.
const SIDE_SHOWN = 2_000;

function copiedThrough(where: string, k: Keeper & { screen: { loaded?: Screen["loaded"] } }, channel: number, id: number | null) {
  const anew = lookAnew(where, k);
  // That nobody can tell is said once, and the engine may have forgotten the
  // channel since.
  if (id === null && anew && saved?.anew?.[where]) {
    anew.untold.add(channel);
    anew.channels.add(channel);
  }
  if (!anew?.channels.has(channel)) return;
  anew.through.set(channel, id);
  void settleNumbers(where, k);
}

/// Settles, one after the other, the channels of which it is known how far
/// the copy went. Where the app closes in between, or it fails, the engine
/// says so again at the next start.
async function settleNumbers(where: string, k: Keeper & { screen: { loaded?: Screen["loaded"] } }) {
  const { anew } = k;
  if (!anew || anew.through.size === 0) return;
  await k.keptShown;
  // Until what is kept can be read: `showKept` comes here again.
  if (!history || !placeOf(where, k)) return;
  for (const [channel, to] of [...anew.through]) {
    if (!anew.through.delete(channel)) continue;
    try {
      await settleChannel(where, k, anew, channel, to);
    } catch (error) {
      console.error(`moose: a channel's messages weren't settled after a failover: ${error instanceof Error ? error.name : typeof error}`);
      if (!anew.through.has(channel)) anew.through.set(channel, to);
      setTimeout(() => void settleNumbers(where, k), SETTLE_AGAIN_MS);
    }
  }
}
/// How long after the disk took none of it it is tried again.
const SETTLE_AGAIN_MS = 60_000;

/// `to` null: nobody can tell which of what was here the new server has under
/// the same number. What it gave has its number, and nothing goes for that:
/// what had it before stays just after it.
async function settleChannel(where: string, k: Keeper & { screen: { loaded?: Screen["loaded"] } }, anew: Unsettled, channel: number, to: number | null) {
  const session = sessionIn(k);
  const place = placeOf(where, k);
  const from = history;
  const eras = saved?.anew?.[where]?.eras;
  const goesOn = () => sessionIn(k) === session && k.anew === anew && anew.channels.has(channel) && !!saved?.anew?.[where];
  if (!from || !place || !eras || !goesOn()) return;
  const sides = eras.map((era) => sideOf(place, era));
  await from.settle(place, channel, to, sides, anew.era);
  if (!goesOn()) return;
  // What arrived meanwhile was still kept beside.
  anew.moved.add(channel);
  await from.settle(place, channel, null, sides, anew.era);
  if (!goesOn()) return;
  const fresh = anew.fresh.get(channel) ?? new Set<number>();
  for (const lists of [k.screen.messages, k.screen.loaded]) {
    const list = lists?.[channel];
    if (!lists || !list) continue;
    lists[channel] = list.filter((m) => {
      if (to === null || fresh.has(m.id) || (Number.isInteger(m.id) && m.id <= to)) return true;
      m.attachments.forEach((_, index) => fileSecrets.delete(where, channel, m.id, index));
      if (Number.isInteger(m.id)) postMessage({ type: "unnotify", place: where, message: m.id } satisfies Push);
      return false;
    });
  }
  // The mark is lowered once, in the write that ends the engine's record.
  const kept = saved!.anew![where];
  const marks = saved!.read?.[where]?.channels;
  if (marks) {
    const last = to ?? Math.min(...[...fresh].filter((id) => !anew.had.has(`${channel}:${id}`))) - 1;
    const mark = Math.max(marks[channel] === undefined ? -1 : Math.min(marks[channel], last), kept.read[channel] ?? -1);
    if (mark >= 0) marks[channel] = mark;
  }
  delete kept.read[channel];
  if (to !== null) forgetThreads(where, channel, (id) => id > to && !fresh.has(id), anew.era * 1000);
  const gone = kept.deleted.filter(([c]) => c === channel);
  kept.deleted = kept.deleted.filter(([c]) => c !== channel);
  for (const name of [...k.dropped]) {
    const [c, id] = name.split(":").map(Number);
    if (c === channel && (to === null ? fresh.has(id) : id > to)) k.dropped.delete(name);
  }
  for (const name of anew.dropped) if (name.startsWith(`${channel}:`)) k.dropped.add(name);
  anew.untold.delete(channel);
  session!.copied_through_kept(channel);
  if (lookAnew(where, k)?.channels.size === 0) delete saved!.anew![where];
  // By number alone only what the new server gave under it.
  for (const [, id] of gone) if (to !== null || fresh.has(id)) deleted(where, k, channel, id);
  // Read back anew, by the numbers as they are now.
  readings.get(k.screen.messages)?.delete(channel);
  sessionOf(where)?.flush();
  const holds = saved!.spaces[where] ?? saved!.servers[where];
  if (holds) holds.snapshot = b64(session!.snapshot());
  push();
  await persist();
  await readingOf(where, k, channel, true)?.refresh();
  const c = conns.get(where);
  if (c?.thread?.channel === channel) {
    c.thread.reading = undefined;
    void fetchThread(c);
  }
}

/// Forgets what was noted and chosen, before `until`, of the threads under
/// messages whose numbers `went`: it would count for others.
function forgetThreads(where: string, channel: number, went: (id: number) => boolean, until: number) {
  const its = (place: string) => {
    const start = threadPlace(where, channel, 0).slice(0, -1);
    return place.startsWith(start) && went(Number(place.slice(start.length)));
  };
  if (saved!.inThreads) saved!.inThreads = saved!.inThreads.filter((place) => !its(place));
  for (const place of [...threadStarters.keys()]) if (its(place)) threadStarters.delete(place);
  const chosen = [...placesNow().values()].filter((e) => its(e.place) && e.addedAt < until);
  if (chosen.length === 0) return;
  let list = JSON.stringify(saved!.places);
  for (const { place } of chosen) list = mark_entry(list, "place", place, false, Date.now(), JSON.stringify({ level: null, until: null }));
  saved!.places = JSON.parse(list) as PlaceEntry[];
  void syncVault("places");
}

/// Shown messages already judged by their keeper's current automod rules.
let judged = new WeakSet<ChatMessage>();

/// Judges shown messages by the automod rules as they stand: those kept
/// on this device and shown again, and all of them once the rules change,
/// since the engine judges only what arrives.
function judgeHeld(k: Keeper) {
  const session = sessionIn(k);
  if (!session) return;
  const rules = JSON.stringify(k.screen.view?.community?.automod ?? []);
  const again = k.heldBy !== rules;
  k.heldBy = rules;
  if (again) judged = new WeakSet();
  for (const list of Object.values(k.screen.messages)) {
    list.forEach((m, i) => {
      if (judged.has(m)) return;
      const held = session.held(m.sender, m.channel, m.title ?? "", m.text) ?? null;
      const titleHeld = m.title ? (session.held(m.sender, m.channel, m.title, "") ?? null) : undefined;
      const next = held === m.held && titleHeld === m.titleHeld ? m : { ...m, held, ...(titleHeld !== undefined ? { titleHeld } : {}) };
      judged.add(next);
      list[i] = next;
    });
  }
}

/// Where `k`'s messages are kept: under its log's root, read from the
/// session where the shown view has none yet.
function placeOf(where: string, k: Keeper, kept: History | Held | null = history): Place | null {
  const session = sessionIn(k);
  if (!kept || !session) return null;
  const root = k.screen.view?.community?.root ?? viewOf(session).community?.root;
  return root ? { where, root } : null;
}

/// A message event as the engine gives it (crates/wasm `event_json`): what
/// a message lacks is null there.
type ArrivedMessage = Omit<ChatMessage, "firstSentAt" | "attachments" | "replyTo" | "targetRef" | "reaction" | "edit" | "deletion" | "received"> & {
  firstSentAt?: number | null;
  attachments: ArrivedFile[];
  replyTo: number | null;
  targetRef: string | null;
  reaction: NonNullable<ChatMessage["reaction"]> | null;
  edit: NonNullable<ChatMessage["edit"]> | null;
  deletion: NonNullable<ChatMessage["deletion"]> | null;
};

/// What a note of a call says to apps that don't know it: the first is
/// sent, and any is recognised. Keep old ones when the words change.
const NOTE_WORDS: Record<CallNote, string[]> = { missed: ["Missed call"], declined: ["Declined your call"] };

/// Whether `m`, marked as `note`, is nothing more than that. A mark is only
/// its sender's word, and a note is shown in place of the message: one that
/// says or carries anything else shows as the message it is.
function isNote(where: string, m: ArrivedMessage, note: CallNote): boolean {
  return (
    // A conversation's key; a community is kept by its host alone.
    where.includes("/") &&
    NOTE_WORDS[note].includes(m.text) &&
    m.attachments.length === 0 &&
    !m.thread &&
    !m.title &&
    m.replyTo === null &&
    m.webhook == null &&
    !m.webhookGone &&
    !m.commandFor
  );
}

/// A message the engine opened: shown, and kept if it is new here. Answers
/// it as kept, or null when it was already here. One asked for by id goes
/// beside the channel's pages, and isn't kept.
function received(
  where: string,
  k: Keeper & { screen: { loaded?: Screen["loaded"] } },
  event: ArrivedMessage & { profileKey?: string | null; serverKnows?: boolean },
): KeptMessage | null {
  if (event.profileKey) {
    const sender = k.screen.view?.community?.members.find((m) => m.id === event.sender);
    if (sender) void learnProfileKey(sender.address, sender.identity, event.profileKey);
  }
  if (event.deletion) {
    if (event.targetRef) takeDeletion(where, k, event.channel, event.deletion.target, event.sender, event.targetRef);
    return null;
  }
  // Another tab, or another device, sent the first one.
  if (saved?.wrote === false && event.sender === k.screen.view?.me) {
    delete saved.wrote;
    void persist().catch((error: unknown) => console.warn("moose: that a message was written wasn't kept:", error));
  }
  helpers.wrote(b64OfHex(k.screen.view?.community?.members.find((m) => m.id === event.sender)?.identity ?? event.sender) ?? "", Math.max(event.sentAt, event.serverTime) * 1000);
  const anew = unsettledIn(where, k, event.channel);
  let m: KeptMessage = asLeft({
    ...(anew ? { era: anew.era } : {}),
    id: event.id,
    channel: event.channel,
    sender: event.sender,
    sentAt: event.sentAt,
    ...(event.firstSentAt ? { firstSentAt: event.firstSentAt } : {}),
    serverTime: event.serverTime,
    text: event.text,
    held: event.held ?? null,
    ...(event.serverKnows ? { known: true } : {}),
    ...(event.webhook != null ? { webhook: event.webhook } : {}),
    ...(event.webhookGone ? { webhookGone: true } : {}),
    ...(event.commandFor ? { commandFor: event.commandFor } : {}),
    ...(event.call && isNote(where, event, event.call) ? { call: event.call } : {}),
    attachments: event.attachments.map((a) => ({
      ...shownFile(a),
      readSecret: a.readSecret,
      key: a.key,
      paddedSize: a.paddedSize ?? 0,
    })),
    ...placement(event),
    ...rich(event),
    received: Math.floor(Date.now() / 1000),
  });
  m = namedNow(k.screen.messages, m);
  // Before anything goes by its number.
  const had = (anew !== null && takesNumber(where, k, anew, m)) || otherOf(k.screen.messages, m) !== null;
  const session = m.disappearsAfter ? sessionIn(k) : null;
  if (session) m.received = hadAt(clockOf(session).view, Date.now() / 1000, m.serverTime, m.sender === k.screen.view?.me);
  // One its server still gives after its time: at most its place, for the
  // replies in its thread. Where this device's clock doesn't say so too, it
  // is kept whole, and not shown.
  const over = isOver(k, m);
  const whole = m;
  // Until this device's clock says that it isn't over after all.
  if (session && over === "hidden") k.hidden = Math.max(k.hidden ?? 0, clockOf(session).hidden);
  if (over) {
    const asked = wanted.delete(`${where}#${m.channel}:${m.id}`);
    if (asked || !m.replies) {
      const place = asked || over !== "hidden" ? null : placeFor(where, k, m.channel, history ?? held);
      if (place) (history ?? held)!.keep(place, m);
      return null;
    }
    m = disappeared(m);
  }
  const loaded = k.screen.loaded;
  if (wanted.delete(`${where}#${m.channel}:${m.id}`) && loaded && !k.screen.messages[m.channel]?.some((x) => x.id === m.id)) {
    showBeside(where, { loaded }, m);
    const c = conns.get(where);
    if (c?.thread?.channel === m.channel && c.thread.root === m.id) threadReading(c);
    return null;
  }
  // One of this member's own arrived, whichever tab sent it.
  if (m.edit && m.sender === k.screen.view?.me) {
    const key = editKey(where, m.channel, m.edit.target);
    if (m.ref && keptEdits.get(key)?.sent === m.ref) keepEdit(key, null);
  }
  // An edit of a deleted message would show what it said, and isn't kept.
  if (m.edit && m.targetRef && isDeleted(m.sender, m.targetRef)) return null;
  // The text an edit gives its message goes with that message too, here
  // and where it is kept (History.keep does the same for one kept only
  // there), so it is found by what it says now.
  const list: (ChatMessage & Pick<KeptMessage, "shown">)[] = k.screen.messages[m.channel] ?? [];
  for (const e of list) if (edits(e, m)) m.shown = { text: e.text, by: e.id };
  const there = list.find((x) => x.id === m.id);
  const unnamed = there && !there.hash ? there : undefined;
  // Kept before it is shown, so that what goes wrong there loses nothing.
  const into = history ?? held;
  const place = there && !anew ? null : placeFor(where, k, m.channel, into);
  if (place) into!.keep(place, over === "hidden" ? whole : m);
  if (!addMessage(k.screen, m, where)) {
    // Its replies, by the server's count, keep its place once it is over.
    const counted = there?.disappearsAfter && m.replies !== undefined && m.replies !== there.replies;
    if (unnamed?.hash || counted) keepAgain(where, k, m.channel, m.id);
    return null;
  }
  const target = m.edit && list.find((x) => edits(m, x));
  if (target) change(list, target.id, { shown: { text: m.text, by: m.id } });
  readings.get(k.screen.messages)?.get(m.channel)?.arrived(m);
  threadIn(k, m.channel)?.arrived(m);
  return m.deleted || m.disappeared || had ? null : m;
}

/// The messages remembered as deleted, for everyone or here alone; the
/// oldest are forgotten past this many, when neither the server nor what
/// is kept here holds them any more.
const REMEMBERED = 2_000;
type Remembered = "deleted" | "hidden" | "unmatched";
let remembered: { of: Saved | null } & Record<Remembered, Set<string>> = {
  of: null,
  deleted: new Set(),
  hidden: new Set(),
  /// Deletions whose message hasn't been seen: their sender's word, should
  /// the server still hold it and give it later.
  unmatched: new Set(),
};
/// A save of them is on its way.
let remembering = false;
/// Messages (as deletionKey) whose deletion would tell the server who wrote
/// them: the person is asked first.
const tellsServer = new Set<string>();

function memory(): typeof remembered {
  if (remembered.of !== saved) {
    remembered = {
      of: saved,
      deleted: new Set(saved?.deleted),
      hidden: new Set(saved?.hidden),
      unmatched: new Set(saved?.unmatched),
    };
  }
  return remembered;
}

function remember(what: Remembered, key: string) {
  const set = memory()[what];
  if (!saved || set.has(key)) return;
  set.add(key);
  const list = (saved[what] ??= []);
  list.push(key);
  while (list.length > REMEMBERED) set.delete(list.shift()!);
  // Saved once for all that arrive together, as after a time away.
  if (remembering) return;
  remembering = true;
  setTimeout(() => {
    remembering = false;
    void persist();
  });
}

function isDeleted(sender: string, ref: string): boolean {
  const key = deletionKey(sender, ref);
  return memory().unmatched.has(key) || memory().deleted.has(key);
}

/// `m`, or what is left of it where it was deleted.
function asLeft(m: KeptMessage): KeptMessage {
  if (!m.ref || m.deleted) return m;
  const key = deletionKey(m.sender, m.ref);
  if (isDeleted(m.sender, m.ref)) {
    remember("deleted", key);
    return emptied(m);
  }
  return memory().hidden.has(key) ? emptied(m, true) : m;
}

type Emptying = Keeper & { screen: { loaded?: Screen["loaded"] } };

/// `sender` deletes their message `id` with ref `ref`: what it said goes
/// from the screen, its notification and what this device kept. One with
/// another sender or ref isn't theirs, and stays.
function takeDeletion(where: string, k: Emptying, channel: number, id: number, sender: string, ref: string) {
  // One "Not sent" here had arrived after all.
  const sent = sender === k.screen.view?.me ? k.screen.pending.find((p) => p.ref === ref) : undefined;
  if (sent) {
    k.screen.pending = k.screen.pending.filter((p) => p !== sent);
    settled(sent.key, "arrived");
  }
  if (memory().deleted.has(deletionKey(sender, ref))) return;
  remember("unmatched", deletionKey(sender, ref));
  empty(where, k, channel, id, sender, ref, false);
}

/// Empties the message `sender` sent with ref `ref`, shown or kept.
function empty(where: string, k: Emptying, channel: number, id: number, sender: string, ref: string, hidden: boolean) {
  const what = hidden ? "hidden" : "deleted";
  const key = deletionKey(sender, ref);
  const edited = editKey(where, channel, id);
  // One still to go to the server is forgotten once its engine drops it.
  if (keptEdits.get(edited)?.ref === ref && keptEdits.get(edited)!.why) keepEdit(edited, null);
  // Before it leaves the screen, so that what goes wrong there leaves no
  // text behind.
  const into = history ?? held;
  const place = placeOf(where, k, into);
  const shownAs = [k.screen.messages, k.screen.loaded].flatMap((lists) => lists?.[channel] ?? []).filter((m) => m.sender === sender && m.ref === ref);
  let told = false;
  if (place) {
    // Kept twice while its number isn't settled, perhaps by two numbers: only
    // what `sender` sent with this ref goes.
    for (const at of [place, ...sidesOf(where, k, channel, place)]) {
      for (const as of new Set([id, ...shownAs.map((m) => m.id)].map((id) => numberOf({ id })))) {
        into!.empty(at, channel, as, sender, ref, hidden, (kept) => {
          if (!kept) return;
          remember(what, key);
          // One found by a search may be on no list here.
          if (!told) postMessage({ type: "unnotify", place: where, message: as } satisfies Push);
        });
      }
    }
  }
  for (const lists of [k.screen.messages, k.screen.loaded]) {
    const list = lists?.[channel];
    if (!lists || !list) continue;
    const found = new Set(list.filter((m) => m.sender === sender && m.ref === ref && !(m.deleted && !!m.hidden === hidden)));
    if (found.size === 0) continue;
    told = true;
    remember(what, key);
    for (const m of found) {
      m.attachments.forEach((_, index) => fileSecrets.delete(where, channel, m.id, index));
      postMessage({ type: "unnotify", place: where, message: m.id } satisfies Push);
      forgotten(k.screen.messages, channel, m.id);
      const root = m.thread && !m.deleted ? list.findIndex((x) => numberOf(x) === m.thread!.id && x.hash === m.thread!.hash) : -1;
      if (list[root]?.replies) changeAt(list, root, oneLess(list[root], m));
    }
    lists[channel] = list
      .filter((m) => !((m.edit || m.reaction) && m.targetRef === ref))
      .map((m) => (found.has(m) ? emptied(m, hidden) : m));
  }
}

/// What the server answers of deletions.
function deletionEvent(
  where: string,
  k: Emptying & { screen: { notice: string | null; failures: number } },
  event: Extract<EngineEvent, { type: "deletedRoot" | "deletionRefused" | "deletionKept" }>,
) {
  if (event.type === "deletionKept") {
    k.screen.notice =
      "Your message goes from everyone's app as it connects, but the server may keep its copy of it or of an edit, which it can't read: it couldn't tell that they are yours.";
    return;
  }
  if (event.type === "deletionRefused") {
    const m = withEdits(k, event.channel, event.id)[0];
    if (event.ask && m?.ref) tellsServer.add(deletionKey(m.sender, m.ref));
    k.screen.notice = `Your message wasn't deleted. ${event.message}`;
    k.screen.failures += 1;
    return;
  }
  const { channel, id, hash, serverTime, replies, lastReplyAt, lastReply } = event;
  const left: KeptMessage = {
    id,
    channel,
    sender: "",
    sentAt: serverTime,
    serverTime,
    text: "",
    attachments: [],
    hash,
    replies,
    lastReplyAt,
    lastReply,
    deleted: true,
  };
  const anew = unsettledIn(where, k, channel);
  const other = k.screen.messages[channel]?.find((m) => m.id === id);
  if (anew && !(other?.hash && other.hash === hash)) takesNumber(where, k, anew, left);
  const shown = k.screen.messages[channel]?.some((m) => m.id === id);
  if (wanted.delete(`${where}#${channel}:${id}`) && !shown) (k.screen.loaded![channel] ??= []).push(left);
  else addMessage(k.screen, left, where);
}

/// The session `k`'s messages go through: a community's may be at another
/// server.
function sessionIn(k: Keeper): Session | null {
  return "community" in k ? engineOf(k as Conn) : k.session;
}

/// Marks the messages whose deletion or edit waits to be sent, as the
/// engine's queue has it, and those with an edit that wasn't taken: a
/// refused deletion's message shows again. Answers whether that changed any.
function markQueued(where: string, k: Emptying): boolean {
  const session = sessionIn(k);
  if (!session) return false;
  let changed = false;
  const deletions = JSON.parse(session.deletions_queued()) as [number, number][];
  const edits = JSON.parse(session.edits_queued()) as UnsentEdit[];
  let refused = false;
  for (const [key, edit] of [...keptEdits]) {
    if (placeOfKey(key) !== where) continue;
    // The server took it, or its message is gone.
    if (!edit.why && edit.tab === TAB && !holds(edits, where, key, edit)) keepEdit(key, null);
    refused ||= !!edit.why;
  }
  const any = deletions.length > 0 || edits.length > 0 || refused;
  if (!any && !k.marked) return false;
  k.marked = any;
  const same = (a: unknown, b: unknown) => a === b || (!!a && !!b && JSON.stringify(a) === JSON.stringify(b));
  for (const lists of [k.screen.messages, k.screen.loaded]) {
    for (const [of, list] of Object.entries(lists ?? {})) {
      const channel = Number(of);
      list.forEach((m, at) => {
        // By number alone: that of one whose number another took means it.
        const deleting = deletions.some(([c, id]) => c === channel && id === numberOf(m) && !(Number.isInteger(m.id) && list[at + 1] && numberOf(list[at + 1]) === m.id));
        // Of several, the last to go is the one that will show.
        const edit = edits.findLast((e) => e.channel === channel && e.target === numberOf(m) && e.targetRef === m.ref);
        const saving = edit && { text: edit.text, emoji: edit.emoji, previews: edit.previews };
        const key = editKey(where, channel, numberOf(m));
        // By its ref too: a server may answer the id with another message.
        const refused = keptEdits.get(key);
        const its = refused?.why && refused.ref === m.ref ? { text: refused.text, why: refused.why } : undefined;
        // Its words went with the message, but for one that is only not shown.
        if (its && m.deleted && !m.disappeared) keepEdit(key, null);
        const kept = its && !saving && !m.deleted ? its : undefined;
        if (deleting !== !!m.deleting || !same(saving, m.saving) || !same(kept, m.unsaved)) {
          changeAt(list, at, { deleting, saving, unsaved: kept });
          changed = true;
        }
      });
    }
  }
  return changed;
}

/// This member's edits not taken yet (each with the tab whose engine sends
/// it) or not at all (with `why`), by `editKey`, each with its message's ref,
/// the id it goes under and, as `sent`, the ref it has once sent: kept with
/// the drafts so that their words are there after a restart, a closed tab or
/// a key change too.
interface KeptEdit {
  text: string;
  ref: string;
  sent?: string;
  sendId?: string;
  why?: string;
  tab?: string;
}
const keptEdits = new Map<string, KeptEdit>();
const editKey = (where: string, channel: number, id: number) => `${where}\u0000${channel}\u0000edit ${id}`;
const placeOfKey = (key: string) => key.slice(0, key.indexOf("\u0000"));

const EDIT_NOT_SENT = "Your edit wasn't sent. Save it again, or cancel.";
const EDIT_OLD_KEYS = "Your edit wasn't sent: your account has new keys, and only the old ones can change this message. Copy your words to a new one.";
/// `edit`, which nothing sends any more.
const notSent = ({ tab: _, ...edit }: KeptEdit, why = EDIT_NOT_SENT): KeptEdit => ({ ...edit, why });

const editsIn = (session: Session | null) => JSON.parse(session?.edits_queued() ?? "[]") as UnsentEdit[];
/// Whether `queued`, the edits of an engine at `where`, hold one of the
/// message that `edit`, kept under `key`, is of.
const holds = (queued: UnsentEdit[], where: string, key: string, edit: KeptEdit) =>
  queued.some((q) => editKey(where, q.channel, q.target) === key && q.targetRef === edit.ref);

/// The community or conversation known by `where`, as the page names it.
const placeKnown = (where: string) => (where.includes("/") ? findSpace(where) : conns.get(where));

/// Keeps `edit` under `key`, or forgets the one there: on the device too
/// where this tab holds none, as another tab may have kept it since. One this
/// tab doesn't send that is given up, made again or gone with its message
/// isn't sent once more from what another tab saved.
function keepEdit(key: string, edit: KeptEdit | null) {
  const was = keptEdits.get(key);
  if (was?.sendId && was.tab !== TAB && was.sendId !== edit?.sendId) became(was.sendId, "removed");
  if (edit) keptEdits.set(key, edit);
  else keptEdits.delete(key);
  along.drafts[key] = edit;
  keepSoon();
}

/// An edit won't be sent: says why, and keeps its words, unless a newer one
/// of the same message is on its way or the message is gone.
function editRefused(
  where: string,
  k: Emptying & { screen: { notice: string | null; failures: number } },
  { channel, target, targetRef, text }: UnsentEdit,
  message: string,
) {
  // The engine says so of any text.
  const why = `Your edit wasn't saved. ${message.replace(/^This message wasn't sent: it/, "It")}`;
  k.screen.notice = why;
  k.screen.failures += 1;
  const key = editKey(where, channel, target);
  if (editedGone(where, key, targetRef)) keepEdit(key, null);
  else if (!holds(editsIn(sessionIn(k)), where, key, { text, ref: targetRef })) keepEdit(key, { text, why, ref: targetRef });
}

/// Whether the message with ref `ref` that the edit under `key` is of was
/// deleted, as far as this tab heard: its words went with it.
function editedGone(where: string, key: string, ref: string): boolean {
  const k = placeKnown(where);
  const me = k?.screen.view?.me;
  return !!k?.dropped.has(key.slice(where.length + 1).replace("\u0000edit ", ":")) || (!!me && isDeleted(me, ref));
}

/// This tab's engine sends `edit`, which another tab was to.
function goOn(key: string, { why: _, ...edit }: KeptEdit) {
  keepEdit(key, { ...edit, tab: TAB });
}

/// As `session` starts at `where`: an edit it still sends goes on, one
/// another tab sends does until that tab ends (`ended`), and one that nobody
/// sends any more is there to save again.
function showEdits(where: string, screen: { notice: string | null }, session: Session) {
  const queued = editsIn(session);
  for (const [key, edit] of [...keptEdits]) {
    if (placeOfKey(key) !== where) continue;
    if (editedGone(where, key, edit.ref) && (edit.why || !edit.tab || edit.tab === TAB)) {
      keepEdit(key, null);
      continue;
    }
    if (edit.why === EDIT_NOT_SENT && holds(queued, where, key, edit)) goOn(key, edit);
    if (edit.why) continue;
    if (edit.tab && edit.tab !== TAB) watch(edit.tab);
    else if (!holds(queued, where, key, edit)) {
      keepEdit(key, notSent(edit));
      screen.notice = EDIT_NOT_SENT;
    }
  }
}

/// Takes in what `kept`, the drafts on the device, now say of the edits
/// under `keys`, which a tab that has closed was sending. Where this tab's
/// engine has one too, it goes on from here.
function editsLeft(keys: string[], kept: Record<string, Draft>) {
  for (const key of keys) {
    const where = placeOfKey(key);
    const k = placeKnown(where);
    const edit = kept[key] as KeptEdit | undefined;
    if (!edit) keptEdits.delete(key);
    else if (edit.why && editedGone(where, key, edit.ref)) {
      keptEdits.set(key, edit);
      keepEdit(key, null);
    } else if (edit.why === EDIT_NOT_SENT && k && holds(editsIn(sessionIn(k)), where, key, edit)) goOn(key, edit);
    else {
      keptEdits.set(key, edit);
      if (edit.tab && edit.tab !== TAB) watch(edit.tab);
      else if (edit.why && k) k.screen.notice = edit.why;
    }
    if (k) markQueued(where, k);
  }
}

/// This member's own message `id`, then its edits, oldest first.
function withEdits(k: Emptying, channel: number, id: number): ChatMessage[] {
  const list = [...(k.screen.messages[channel] ?? []), ...(k.screen.loaded?.[channel] ?? [])];
  const m = list.find((x) => x.id === id);
  if (!m) return [];
  const edited = new Map(list.filter((e) => e.ref && editsMessage(e, m)).map((e) => [e.id, e]));
  return [m, ...[...edited.values()].sort((a, b) => a.id - b.id)];
}

/// Whether deleting this member's own message `id` for everyone tells the
/// server that they wrote it, which it doesn't know.
function deletingTells(where: string, k: Emptying, channel: number, id: number): boolean {
  if (where.includes("/")) return false;
  const named = withEdits(k, channel, id);
  const m = named[0];
  if (!m?.ref || named.every((x) => x.known)) return false;
  return tellsServer.has(deletionKey(m.sender, m.ref)) || sessionIn(k)?.seals_deletions(channel) === false;
}

/// Deletes this member's own message `id` for everyone, or (`hide`) any
/// message on this device alone. `agreed`: the server may learn from it
/// who wrote the message.
function deleteMessage(where: string, k: Emptying, channel: number, id: number, hide: boolean, agreed: boolean) {
  const own = withEdits(k, channel, id);
  const m = own[0];
  if (!m?.ref || m.deleted) throw new Problem("That message can't be deleted from here.");
  if (hide) {
    empty(where, k, channel, id, m.sender, m.ref, true);
    markQueued(where, k);
    return;
  }
  if (m.deleting) return;
  sendDeletion(where, k, channel, own, agreed);
  deletingChannel.postMessage({ where, channel, id, ref: m.ref, agreed });
}

/// Has the engine at `where` delete this member's own message and its edits
/// (`own`, as `withEdits` gives them).
function sendDeletion(where: string, k: Emptying, channel: number, own: ChatMessage[], agreed: boolean) {
  const named = own.map((x) => ({ id: x.id, ref: x.ref! }));
  const signing = own.every((x) => x.known) ? "known" : agreed ? "agreed" : "";
  const thread = own[0].thread ? JSON.stringify(own[0].thread) : "";
  sessionIn(k)?.delete_message(channel, JSON.stringify(named), thread, signing, Date.now());
  markQueued(where, k);
}

/// A message this member deletes in one tab, for the others: each has an
/// engine of its own, and one that still sends an edit of it deletes it too,
/// which takes the edit along.
interface Deleting {
  where: string;
  channel: number;
  id: number;
  ref: string;
  agreed: boolean;
}
const deletingChannel = new BroadcastChannel("moose-deletions");
deletingChannel.onmessage = ({ data: { where, channel, id, ref, agreed } }: MessageEvent<Deleting>) => {
  const k = placeKnown(where);
  if (!k || !holds(editsIn(sessionIn(k)), where, editKey(where, channel, id), { text: "", ref })) return;
  const own = withEdits(k, channel, id);
  // Not shown here, where only its edit went on after a restart.
  const alone = { id, ref } as ChatMessage;
  sendDeletion(where, k, channel, own[0]?.ref === ref ? own : [alone], agreed);
  sessionOf(where)?.flush();
  push();
};

/// Tells the other tabs once more of the deletions waiting here of the
/// messages that the edits under `keys`, which one of them now sends, are of.
function tellDeleting(keys: string[]) {
  for (const key of keys) {
    const where = placeOfKey(key);
    const k = placeKnown(where);
    const waiting = JSON.parse((k && sessionIn(k)?.deletions_queued()) ?? "[]") as [number, number][];
    const of = waiting.find(([channel, id]) => editKey(where, channel, id) === key);
    const ref = k && of && withEdits(k, ...of)[0]?.ref;
    if (ref) deletingChannel.postMessage({ where, channel: of[0], id: of[1], ref, agreed: false });
  }
}

/// What a message carries beyond its text and files, leaving out what it
/// lacks.
function rich(m: {
  ref?: string;
  replyTo?: number | null;
  targetRef?: string | null;
  emoji?: CustomEmoji[];
  previews?: LinkPreview[];
  reaction?: ChatMessage["reaction"] | null;
  edit?: ChatMessage["edit"] | null;
  disappearsAfter?: number;
  received?: number;
  disappeared?: boolean;
}): Partial<Pick<ChatMessage, "ref" | "replyTo" | "targetRef" | "emoji" | "previews" | "reaction" | "edit" | "disappearsAfter" | "received" | "disappeared">> {
  const out: ReturnType<typeof rich> = {};
  if (m.ref) out.ref = m.ref;
  if (m.replyTo != null) out.replyTo = m.replyTo;
  if (m.targetRef) out.targetRef = m.targetRef;
  if (m.emoji?.length) out.emoji = m.emoji;
  if (m.previews?.length) out.previews = m.previews;
  if (m.reaction) {
    const { target, emoji, custom, remove } = m.reaction;
    out.reaction = { target, emoji, remove, ...(custom ? { custom } : {}) };
  }
  if (m.edit) out.edit = { target: m.edit.target };
  if (m.disappearsAfter) out.disappearsAfter = m.disappearsAfter;
  if (m.received !== undefined) out.received = m.received;
  if (m.disappeared) out.disappeared = true;
  return out;
}

/// A message deleted for everyone, as the log says: it goes from the
/// screen and from what this device kept. One deleted while this device
/// heard nothing stays as last seen.
/// A thread's root takes its replies with it, as the server deletes them,
/// and each message its edits (which hold its newer text) and reactions.
function deleted(where: string, k: Keeper & { screen: { loaded?: Screen["loaded"] } }, channel: number, id: number) {
  const anew = unsettledIn(where, k, channel);
  // The number is the new server's, and may mean another message here.
  if (anew && !anew.fresh.get(channel)?.has(id)) {
    saved!.anew![where].deleted.push([channel, id]);
    void persist().catch(() => undefined);
    return;
  }
  const of = anew?.fresh.get(channel);
  const list = k.screen.messages[channel] ?? [];
  const removed = list.filter((m) => m.id === id || (m.thread?.id === id && (!of || of.has(m.id))));
  const named = (m: ChatMessage) =>
    removed.some(
      (r) => r.ref !== undefined && m.targetRef === r.ref && (m.edit?.target === r.id || m.reaction?.target === r.id),
    );
  const gone = [...new Set([id, ...removed.map((m) => m.id), ...list.filter(named).map((m) => m.id)])];
  // Dropped here before it leaves the screen, so that what goes wrong there
  // leaves no text behind.
  const into = history ?? held;
  const place = placeOf(where, k, into);
  // First, while each message is still kept to name them: its edits and
  // reactions kept but not loaded.
  const places = place ? (anew ? sidesOf(where, k, channel, place).slice(-1) : [place]) : [];
  // One this device had already, by the same number.
  if (place && anew && anew.had.has(`${channel}:${id}`)) places.push(place);
  for (const at of places) {
    for (const x of removed) if (x.id !== id) into!.dropAnswered(at, channel, x.id);
    // With the replies that aren't loaded, which a search would find. Those from
    // before a failover have the old server's numbers, which may be another
    // message's by now.
    const before = anew && at === place;
    into!.dropThread(at, channel, id, (replies) => {
      for (const x of replies) {
        (before ? k : (anew ?? k)).dropped.add(`${channel}:${x}`);
        if (before) continue;
        keepEdit(editKey(where, channel, x), null);
        postMessage({ type: "unnotify", place: where, message: x } satisfies Push);
      }
    });
  }
  for (const x of gone) {
    (anew ?? k).dropped.add(`${channel}:${x}`);
    for (const at of places) into!.drop(at, channel, x);
  }
  k.screen.messages[channel] = list.filter((m) => !gone.includes(m.id));
  const loaded = k.screen.loaded;
  if (loaded?.[channel]) loaded[channel] = loaded[channel].filter((m) => !gone.includes(m.id));
  for (const x of gone) forgotten(k.screen.messages, channel, x);
  for (const x of new Set([id, ...removed.map((m) => m.id)])) {
    keepEdit(editKey(where, channel, x), null);
    // Also where it was only on the disk: a search may show it.
    postMessage({ type: "unnotify", place: where, message: x } satisfies Push);
  }
}

/// Keeps message `id` again as it is now shown: marked, say.
function keepAgain(where: string, k: Keeper, channel: number, id: number) {
  const m = k.screen.messages[channel]?.find((x) => x.id === id);
  const into = history ?? held;
  const anew = unsettledIn(where, k, channel);
  const fresh = anew !== null && !isStale(k, channel, id);
  const place = fresh ? placeFor(where, k, channel, into) : placeOf(where, k, into);
  // Of one that disappeared more may be kept than is shown.
  if (!m || !place || m.disappeared) return;
  const attachments = m.attachments.flatMap((a, index) => {
    const secret = fileSecrets.get(where, channel, id, index);
    return secret ? [{ ...a, readSecret: secret.readSecret, key: secret.key, paddedSize: secret.paddedSize ?? 0 }] : [];
  });
  const { sentKey: _, saving: _s, unsaved: _u, ...kept } = m;
  into!.keep(place, { ...kept, id: numberOf(m), attachments, ...(fresh ? { era: anew.era } : {}) });
}

/// Shows what this device kept for `k`'s current session, once its root
/// is known: the newest of each channel, beside what the server sends.
function showKept(where: string, k: Keeper) {
  const session = sessionIn(k);
  if (!history || !session || k.keptFor === session) return;
  const place = placeOf(where, k);
  if (!place) return;
  k.keptFor = session;
  k.hidden = Math.max(k.hidden ?? 0, overAt(place));
  const from = history;
  const sides = showSides(where, k, place, from);
  // What a repair brought back first. Else all is looked through once it is
  // shown, as that takes a while; what was heard deleted isn't shown anyway.
  const looked = store?.unlooked ? sides.then(() => lookThrough(where, k, place)) : null;
  k.keptShown = (looked ?? sides).then(() => from.newest(place, KEPT_FIRST)).then(
    ({ messages, earlier }) => {
      if (sessionIn(k) !== session) return;
      for (const m of messages) addKept(where, k, m);
      k.screen.earlier = earlier;
      judgeHeld(k);
      markQueued(where, k);
      push();
      countViewed();
      void settleNumbers(where, k);
      // Only what isn't drawn, as reactions or replies in threads.
      for (const channel of earlier) if (!k.screen.messages[channel]?.some(isRow)) void readingOf(where, k, channel, true)?.refresh();
      if (!looked) lookThrough(where, k, place).catch((error: unknown) => console.warn("moose: what was deleted wasn't looked for:", error));
    },
    () => {
      // Read again when the session next has something to show.
      if (k.keptFor === session) k.keptFor = null;
    },
  );
}

/// Places with messages that came back from a repair cut short, which may
/// have been deleted meanwhile: a version that knows nothing of the repair
/// may have heard of it, with none of them there to go. And once all, for
/// replies left of deleted threads (`Store.mayHaveReplies`).
const unlooked = new Set<string>();

/// What became of `m`, message `id` of `channel`, by what this device heard:
/// null where nothing did.
function wentAs(k: Keeper, byLog: Set<string>, channel: number, id: number, m: KeptMessage | null): "deleted" | "emptied" | "hidden" | null {
  const anew = k.anew?.channels.has(channel) && m?.era === k.anew.era ? k.anew : null;
  // The log's name messages by the number of the server of their day, and it
  // doesn't say which that was: not before that is settled.
  const settled = !k.anew?.channels.has(channel);
  const gone = (id: number) => (anew ?? k).dropped.has(`${channel}:${id}`) || (settled && byLog.has(`${channel}:${id}`));
  if (gone(id) || (m?.thread && gone(m.thread.id))) return "deleted";
  // An edit holds its message's newer text.
  if (m?.edit && m.targetRef && isDeleted(m.sender, m.targetRef)) return "deleted";
  if (!m?.ref || m.deleted) return null;
  if (isDeleted(m.sender, m.ref)) return "emptied";
  return memory().hidden.has(deletionKey(m.sender, m.ref)) ? "hidden" : null;
}

/// The messages moderators deleted, as "channel:id", where `where` is still
/// to be looked through: anywhere else each was dropped as it was heard of.
const deletedByLog = (where: string, session: Session | null) =>
  new Set(unlooked.has(where) && session ? (JSON.parse(session.deleted_by_log()) as [number, number][]).map(([channel, id]) => `${channel}:${id}`) : []);

/// Drops what of `k` was deleted, before any of it is shown, and asks the
/// server for every deletion since the oldest message here: this device
/// remembers only the last of those it heard of (`REMEMBERED`).
async function lookThrough(where: string, k: Emptying, place: Place): Promise<void> {
  const from = history;
  const session = sessionIn(k);
  if (!unlooked.has(where) || !from || !session) return;
  const byLog = deletedByLog(where, session);
  const oldest = new Map<number, number>();
  const found = [];
  for (const at of [place, ...sidesOf(where, k, null, place)]) {
    found.push(
      ...(await from.judged(at, (channel, id, m) => {
        oldest.set(channel, Math.min(id, oldest.get(channel) ?? id));
        return wentAs(k, byLog, channel, id, m);
      })),
    );
  }
  if (sessionIn(k) !== session) return;
  for (const { channel, id, m, is } of found) {
    if (is === "deleted") deleted(where, k, channel, id);
    else empty(where, k, channel, id, m!.sender, m!.ref!, is === "hidden");
  }
  // By number, too: the next start after they are settled looks again.
  if (k.anew && k.anew.channels.size > 0) return;
  // The oldest may be one of them.
  for (const [channel, id] of oldest) session.hear_deletions_again(channel, Math.max(0, id - 1));
  sessionOf(where)?.flush();
  // That they are asked for is saved before it is forgotten why. Where that
  // fails, the next start looks again.
  if (!(await persist().then(() => true, () => false))) return;
  unlooked.delete(where);
  if (unlooked.size > 0) return;
  await from.idle();
  // The account may have been wiped meanwhile, and its history with it.
  if (history === from) await store?.lookedAt();
}

/// Has the places looked through that a repair cut short brought messages
/// back of. What is kept of places left goes: the app may have closed before
/// it did, or the repair brought it back.
async function lookAtRepaired(): Promise<void> {
  unlooked.clear();
  const from = history;
  if (!from || !store || !saved) return;
  const all = store.unlooked || (await store.mayHaveReplies());
  for (const where of await from.places()) {
    if (!saved) return;
    if (saved.servers[where] || saved.spaces[where]) {
      if (all) unlooked.add(where);
    } else if (store.unlooked || isLeft(where)) from.forget(where);
  }
  if (!all || unlooked.size > 0) return;
  await from.idle();
  if (history === from) await store.lookedAt();
}

/// Whether the account's lists say that `where` was left.
function isLeft(where: string): boolean {
  const left = <T extends { addedAt: number; removedAt?: number }>(list: T[], its: (e: T) => boolean) => list.some(its) && !present(list).some(its);
  return where.includes("/") ? left(saved!.conversations, (e) => e.conversation === where) : left(saved!.list, (e) => e.server === where);
}

/// Shows `m`, which this device kept, unless it was deleted since. One that
/// can't be shown doesn't keep the others from it: it is read at each start.
function addKept(where: string, k: Keeper, m: KeptMessage) {
  const anew = unsettledIn(where, k, m.channel);
  const fresh = anew !== null && m.era === anew.era;
  if ((fresh ? anew : k).dropped.has(`${m.channel}:${m.id}`)) return;
  // Over since it was read: its place alone may stay.
  if (!m.disappeared && isOver(k, m)) return;
  try {
    m = namedNow(k.screen.messages, m);
    if (fresh) takesNumber(where, k, anew, m);
    else if (anew) {
      const list = k.screen.messages[m.channel] ?? [];
      const at = list.find((x) => x.id === m.id);
      if (at && at.ref === m.ref) return;
      // The server gave it again, by another number.
      if (m.ref && list.some((x) => x.ref === m.ref && x.sender === m.sender)) return;
      if (at) m = { ...m, id: besideNumber(list, m.id) };
    }
    addMessage(k.screen, m, where);
  } catch (error) {
    console.error(`moose: a kept message couldn't be shown: ${error instanceof Error ? error.name : typeof error}`);
  }
}

/// Counts what is kept before the messages of the channel shown, which is
/// how the page knows that there are any to read back to.
function countViewed() {
  const { place, channel } = viewing;
  if (place === null || channel === null) return;
  const k = place.includes("/") ? findSpace(place) : conns.get(place);
  if (k) void readingOf(place, k, channel)?.count();
}

/// What someone has read back in each channel, by the record its messages
/// are in: a session made anew starts a new one.
const readings = new WeakMap<object, Map<number, Reading | ForumReading>>();

/// `bare`: also of a list with none of the channel's own messages.
function readingOf(where: string, k: Keeper, channel: number, bare = false): Reading | ForumReading | null {
  const messages = k.screen.messages;
  let all = readings.get(messages);
  if (!all) readings.set(messages, (all = new Map()));
  const made = all.get(channel);
  const isForum = !!k.screen.view?.community?.channels.find((c) => c.id === channel)?.forum;
  if (made && made instanceof ForumReading === isForum) return made;
  const place = placeOf(where, k);
  const list = messages[channel];
  // Kept pages go by the channel's own messages; a thread's replies are
  // newer than their root.
  const first = list?.find((m) => !m.thread);
  const shelf = {
    channel,
    list: () => messages[channel] ?? [],
    setList: (list: ChatMessage[]) => void (messages[channel] = list),
    add: (m: KeptMessage) => addKept(where, k, m),
    readTo: () => readUpTo(where, k, channel) ?? Infinity,
    live: () => k.screen.messages === messages,
    changed: (span: Span) => {
      k.screen.spans[channel] = span;
      k.screen.earlier = k.screen.earlier.filter((c) => c !== channel).concat(span.before > 0 ? [channel] : []);
      judgeHeld(k);
      markQueued(where, k);
      push();
    },
  };
  let reading: Reading | ForumReading;
  if (isForum) {
    // Where nothing is kept, it is read from the server alone.
    if (history && !place) return null;
    reading = new ForumReading({
      ...shelf,
      history,
      place: place ?? { where, root: "" },
      ask: (before) => askPosts(where, k, channel, before),
      fetch: (id) => {
        if (unsettledIn(where, k, channel)) return;
        sessionIn(k)?.load_messages(channel, JSON.stringify([id]));
        sessionOf(where)?.flush();
      },
    });
  } else {
    if (!history || !place || !(first || bare)) return null;
    reading = new Reading({ ...shelf, history, place }, first?.id ?? Infinity);
  }
  all.set(channel, reading);
  return reading;
}

/// Message `id` of `channel` went from the list `messages` holds.
function forgotten(messages: Screen["messages"], channel: number, id: number) {
  readings.get(messages)?.get(channel)?.forget(id);
  const c = conns.get(active);
  if (c?.screen.messages === messages) threadIn(c, channel)?.forget(id);
}

/// The reading of the thread open in `channel` of `k`, once there is one.
function threadIn(k: Keeper, channel: number): ThreadReading | undefined {
  const thread = "thread" in k ? (k as Conn).thread : null;
  return thread?.channel === channel ? thread.reading : undefined;
}

/// The reading of `c`'s open thread; null until its first message is here,
/// which the replies name.
function threadReading(c: Conn): ThreadReading | null {
  const { thread } = c;
  const root = thread && threadRoot(c, thread);
  if (!thread || !root?.hash) return null;
  const { channel } = thread;
  const messages = c.screen.messages;
  const made = thread.reading;
  // Made for a session, a history or a number before.
  if (made && made.shelf.live() && !made.shelf.history === !history && made.shelf.root.hash === root.hash && made.shelf.root.id === numberOf(root)) return made;
  const place = placeOf(c.host, c);
  if (history && !place) return null;
  const its = { id: numberOf(root), hash: root.hash };
  readingOf(c.host, c, channel)?.open(root.id);
  const beside = () => {
    const reading = readings.get(messages)?.get(channel);
    return reading instanceof Reading ? reading : null;
  };
  const isIn = (list: ChatMessage[]) => {
    const replies = new Set(list.filter((m) => m.thread?.id === its.id && m.thread.hash === its.hash).map((m) => m.id));
    return (m: ChatMessage) => replies.has(m.id) || replies.has(m.reaction?.target ?? m.edit?.target ?? -1);
  };
  const all = () => messages[channel] ?? [];
  const reading: ThreadReading = new ThreadReading({
    channel,
    root: its,
    history: history && history.inThread(place!, channel, its),
    place: place ?? { where: c.host, root: "" },
    list: () => all().filter(isIn(all())),
    setList: (next) => {
      const mine = isIn(all());
      messages[channel] = inOrder([...all().filter((m) => !mine(m)), ...next]);
    },
    add: (m) => addKept(c.host, c, m),
    readTo: () => readUpTo(c.host, c, channel) ?? Infinity,
    // One left ends with its newest replies, unless it is opened again.
    live: () => thread.reading === reading && c.screen.messages === messages && (c.thread === thread || c.thread?.channel !== channel || c.thread.root !== thread.root),
    changed: (span) => {
      beside()?.knows(reading.shelf.list());
      if (c.thread === thread) c.screen.threadSpan = span;
      judgeHeld(c);
      markQueued(c.host, c);
      push();
    },
    ask: (before) => askThread(c, channel, its.id, before),
    again: (ids) => {
      const lost = ids.filter((id) => !c.dropped.has(`${channel}:${id}`));
      if (lost.length === 0 || unsettledIn(c.host, c, channel)) return;
      sessionIn(c)?.load_again(channel, JSON.stringify(lost));
      sessionOf(c.host)?.flush();
    },
  });
  thread.reading = reading;
  void reading.start().catch((e: unknown) => console.error("moose: a thread couldn't be read:", e));
  return reading;
}

const inOrder = (list: ChatMessage[]) => list.sort((a, b) => a.id - b.id);

/// Those who wait for a page of a forum's posts from its server, and of a
/// thread.
type Waiting<T> = Map<string, { conn: Conn; done: (answer: T | null) => void }>;
const postsAsked: Waiting<PostsAnswer> = new Map();
const threadAsked: Waiting<ThreadAnswer> = new Map();
/// How long at most: other requests may go first.
const POSTS_WAIT_MS = 30_000;

function pageCame<T>(waiting: Waiting<T>, name: string, answer: T | null) {
  waiting.get(name)?.done(answer);
}

/// The connection of `conn` ended, and with it what was asked over it.
function endWaits(conn: Conn) {
  for (const waiting of [postsAsked, threadAsked]) for (const wait of [...waiting.values()]) if (wait.conn === conn) wait.done(null);
}

/// Asks the server of `k` for the posts of `channel` last written in before
/// message `before`.
const askPosts = (where: string, k: Keeper, channel: number, before: number) =>
  askPage(postsAsked, `${where}#${channel}:${before}`, where, k, channel, (session) => session.load_posts(channel, before));

/// Asks the server of `c` for the messages before message `before` in the
/// thread message `root` of `channel` begins.
const askThread = async (c: Conn, channel: number, root: number, before: number): Promise<ThreadAnswer | null> =>
  // A server that took over without it has nothing of it.
  !unsettledIn(c.host, c, channel) && isStale(c, channel, root) ? { next: 0, ids: [], had: [] } : askPage(threadAsked, `${c.host}#${channel}/${root}:${before}`, c.host, c, channel, (session) => session.load_thread(channel, root, before));

/// Has `ask` ask the server of `k` for a page of `channel`, which `waiting`
/// hears of by `name`; null where it can't be asked, or doesn't answer.
async function askPage<T>(waiting: Waiting<T>, name: string, where: string, k: Keeper, channel: number, ask: (session: Session) => void): Promise<T | null> {
  const session = sessionIn(k);
  const conn = sessionOf(where)?.conn;
  const ready = () => !!conn?.signedIn && sessionOf(where)?.conn === conn && sessionIn(k) === session && !!(k.screen as { ready?: number[] }).ready?.includes(channel);
  // By number: not while those of a failover aren't settled.
  if (!session || !conn || !ready() || unsettledIn(where, k, channel)) return null;
  return new Promise((resolve) => {
    const done = (answer: T | null) => {
      clearInterval(look);
      if (waiting.get(name) === wait) waiting.delete(name);
      resolve(answer);
    };
    const until = Date.now() + POSTS_WAIT_MS;
    const look = setInterval(() => (!ready() || Date.now() > until) && done(null), 1000);
    const wait = { conn, done };
    waiting.get(name)?.done(null);
    waiting.set(name, wait);
    ask(session);
    sessionOf(where)?.flush();
  });
}

// -- Messages that disappear ----------------------------------------------------

/// How often messages that are due go; servers too delete them by the hour.
/// By the clock on the wall, looked at every `SWEEP_LOOK_MS`: a timer stands
/// still while the device sleeps.
const SWEEP_EVERY_MS = 3_600_000;
const SWEEP_LOOK_MS = 60_000;
let sweptAt = Date.now();
/// A server's clock that moved by this many seconds has messages looked at
/// again at once.
const CLOCK_MOVED = 300;

/// What a session knows of its server's clock, and up to when messages are
/// deleted and not shown by it (expiry.ts): read once for all that is asked
/// together.
interface Clock {
  view: Pick<View, "serverAhead" | "newestSent">;
  until: number;
  hidden: number;
}
const clocks = new Map<Session, Clock>();

function clockOf(session: Session): Clock {
  let clock = clocks.get(session);
  if (!clock) {
    if (clocks.size === 0) setTimeout(() => clocks.clear());
    const view = JSON.parse(session.view(Date.now())) as View;
    const now = Date.now() / 1000;
    clock = { view, until: dueUntil(view, now), hidden: hiddenUntil(view, now) };
    clocks.set(session, clock);
  }
  return clock;
}

/// Whether `m` is over at `k`: "hidden" where it is kept still, and not
/// shown, as this device's clock doesn't say so too or the server's time
/// isn't known.
function isOver(k: Keeper, m: Timed): boolean | "hidden" {
  const session = m.disappearsAfter ? sessionIn(k) : null;
  if (!session) return false;
  const { until, hidden } = clockOf(session);
  return isDue(m, until) || (isDue(m, hidden) && "hidden");
}

/// Up to when messages of `place` are over, for what reads those kept; by
/// this device's clock where nothing there says more.
function overAt({ where }: Place): number {
  const now = Date.now() / 1000;
  const view = placeKnown(where)?.screen.view;
  return view ? hiddenUntil(view, now) : now;
}

type Sweeping = Keeper & { screen: { loaded?: Screen["loaded"]; pins?: Screen["pins"] } };

/// Every place with messages, and what keeps them: a community followed at
/// another server is its own connection's.
function keepers(): [string, Sweeping][] {
  const rooms = allSpaces().filter((s) => s.of === null);
  return [...[...conns.values()].map((c) => [c.host, c] as [string, Conn]), ...rooms.map((s) => [s.key, s] as [string, Space])];
}

/// Has the messages at `of` that are due go, from the screen and from what
/// this device kept.
async function sweepDue(of?: [string, Sweeping][]) {
  if (!of) sweptAt = Date.now();
  const places: (Place & { until: number })[] = [];
  const swept: { where: string; k: Sweeping; session: Session; until: number; hidden: number; channels: Set<number>; back: boolean }[] = [];
  for (const [where, k] of of ?? keepers()) {
    const session = sessionIn(k);
    // It notices that this device's clock was set anew, before it says what
    // the server's is.
    if (!session || !apart(where, session, (s) => s.tick(Date.now()))) continue;
    clocks.delete(session);
    const { view, until, hidden } = clockOf(session);
    k.sweptFor = view.serverAhead === null ? null : session;
    k.sweptAhead = view.serverAhead;
    // Some that weren't shown aren't over after all.
    const back = hidden < (k.hidden ?? 0);
    k.hidden = hidden;
    swept.push({ where, k, session, until, hidden, channels: sweepShown(where, k, until, hidden), back });
    const place = placeOf(where, k);
    if (place) for (const at of [place, ...sidesOf(where, k, null, place)]) places.push({ ...at, until });
  }
  if (swept.some((s) => s.channels.size > 0)) push();
  for (const c of allConns()) after(c);
  if (!history || places.length === 0) return;
  const live = swept.filter((s) => sessionIn(s.k) === s.session);
  for (const { where, k, channels, back } of live) {
    if (!back) {
      await showLeft(where, k, channels);
      continue;
    }
    // Read again whole where they aren't over.
    for (const lists of [k.screen.messages, k.screen.loaded ?? {}]) {
      for (const channel of Object.keys(lists).map(Number)) lists[channel] = lists[channel].filter((m) => !m.disappeared);
    }
    await showLeft(where, k, Object.keys(k.screen.messages).map(Number));
    k.keptFor = null;
    showKept(where, k);
    const c = conns.get(where);
    if (c === k) for (const channel of Object.keys(c.screen.pins)) void fetchPinned(c, Number(channel));
  }
  const less = new Map<Sweeping, Set<number>>();
  try {
    await history.expire(places, (part) => {
      const at = live.find((s) => s.where === part.where);
      if (!at || sessionIn(at.k) !== at.session) return;
      // What is shown went already (`sweepShown`), and its numbers may mean
      // other messages.
      if (at.k.anew?.channels.has(part.channel)) return;
      wentFromDisk(at.where, at.k, part);
      less.set(at.k, (less.get(at.k) ?? new Set()).add(part.channel));
    });
  } catch (error) {
    // They are looked for again at the next round.
    console.error(`moose: messages that are due weren't deleted: ${error instanceof Error ? error.name : typeof error}`);
  }
  for (const { where, k, session, until, hidden } of live) {
    if (sessionIn(k) !== session) continue;
    await showLeft(where, k, less.get(k) ?? []);
    const place = placeOf(where, k);
    // A clock put right by less than that isn't noticed at once
    // (`sweepIfTime`), and holds up nothing for longer than a round does.
    const behind = hidden - Date.now() / 1000 >= SWEEP_EVERY_MS / 1000;
    k.behind = behind && place && (await history?.keepsOver(place, until, hidden).catch(() => false)) ? hidden - until : 0;
  }
  push();
}

/// Has them go where that is an hour ago, or this device's clock was set
/// back.
function sweepIfTime() {
  const since = Date.now() - sweptAt;
  if (since >= SWEEP_EVERY_MS || since < 0) void sweepDue();
}

/// What is said while this device's clock is behind and that keeps messages
/// from being deleted.
function clockWarning(): string | null {
  const behind = Math.max(0, ...keepers().map(([, k]) => k.behind ?? 0));
  return behind > 0 ? clockBehind(behind) : null;
}

/// Shows what is left of `channels` once messages went.
async function showLeft(where: string, k: Keeper, channels: Iterable<number>) {
  for (const channel of channels) {
    await readingOf(where, k, channel, true)
      ?.refresh()
      .catch((error: unknown) => console.error("moose: couldn't read what is left of a channel:", error));
  }
}

/// Tells the app the time of `host`, where that is the account's own server, by
/// which it counts how long a copy of damaged storage is kept: this device's
/// clock may be wrong.
function tellTime(host: string, ahead: number | null) {
  if (!mends || ahead === null || host !== saved?.home || performance.now() - timeTold < TIME_EVERY_MS) return;
  timeTold = performance.now();
  void askSystem(`mendTime ${Math.round(Date.now() + ahead * 1000)}`);
}
const TIME_EVERY_MS = 6 * 60 * 60_000;
let timeTold = -Infinity;

/// Has them go once `k`'s session knows its server's time, or that moved.
function sweepOnceKnown(where: string, k: Sweeping) {
  const session = sessionIn(k);
  const ahead = k.screen.view?.serverAhead ?? null;
  if (!session || ahead === null) return;
  if (k.sweptFor === session && Math.abs(ahead - (k.sweptAhead ?? ahead)) < CLOCK_MOVED) return;
  k.sweptFor = session;
  k.sweptAhead = ahead;
  setTimeout(() => void sweepDue([[where, k]]));
}

/// Takes the messages over by `hidden` off `k`'s screen, and drops what only
/// this worker holds of those due by `until`. Answers the channels that had
/// any.
function sweepShown(where: string, k: Sweeping, until: number, hidden: number): Set<number> {
  const channels = new Set<number>();
  for (const lists of [k.screen.messages, k.screen.loaded]) {
    for (const [of, list] of Object.entries(lists ?? {})) {
      const channel = Number(of);
      if (!list.some((m) => isDue(m, hidden))) continue;
      channels.add(channel);
      const { gone, emptied: places } = sweep(list, hidden);
      for (const m of list) {
        if (!gone.has(m.id) && !places.has(m.id)) continue;
        m.attachments.forEach((_, index) => fileSecrets.delete(where, channel, m.id, index));
        forgotten(k.screen.messages, channel, m.id);
        if (m.reaction || m.edit) continue;
        postMessage({ type: "unnotify", place: where, message: m.id } satisfies Push);
        if (!isDue(m, until)) continue;
        keepEdit(editKey(where, channel, m.id), null);
        // Until there is a history to look through.
        const place = history ? null : placeOf(where, k, held);
        if (place) held!.dropAnswered(place, channel, m.id);
      }
      const fewer = new Map<number, ChatMessage[]>();
      for (const m of list) if (m.thread && !m.deleted && gone.has(m.id)) fewer.set(m.thread.id, [...(fewer.get(m.thread.id) ?? []), m]);
      lists![channel] = list
        .filter((m) => !gone.has(m.id))
        .map((m) => {
          const left = places.has(m.id) ? disappeared(m) : m;
          return left.replies ? (fewer.get(m.id) ?? []).reduce((root, reply) => ({ ...root, ...oneLess(root, reply) }), left) : left;
        });
    }
  }
  return channels;
}

/// Messages went from what this device kept, whether they were on screen or
/// not: so do their words waiting here, their notifications and open files.
function wentFromDisk(where: string, k: Sweeping, { root, channel, gone, left }: Expired) {
  const places = new Map(left.map((m) => [m.id, m]));
  for (const id of [...gone, ...places.keys()]) {
    if (keptEdits.has(editKey(where, channel, id))) keepEdit(editKey(where, channel, id), null);
    postMessage({ type: "unnotify", place: where, message: id } satisfies Push);
    forgotten(k.screen.messages, channel, id);
  }
  if (placeOf(where, k)?.root !== root) return;
  const all = new Set(gone);
  for (const lists of [k.screen.messages, k.screen.loaded]) {
    if (!lists?.[channel]?.some((m) => all.has(m.id) || places.has(m.id))) continue;
    lists[channel] = lists[channel].filter((m) => !all.has(m.id)).map((m) => (places.has(m.id) && !m.disappeared ? disappeared(m) : m));
  }
}

setInterval(sweepIfTime, SWEEP_LOOK_MS);

/// One place's part in a search: what of it may be shown, and by which
/// names.
function searchable(where: string, conversation: boolean) {
  const k = conversation ? findSpace(where) : conns.get(where);
  const place = k ? placeOf(where, k) : null;
  const view = k?.screen.view ?? null;
  const own = conversation ? conversationChannel(view) : null;
  const shown = conversation
    ? own ? [own] : []
    : (view?.community?.channels ?? []).filter((c) => c.kind === "text" && c.canView);
  if (!k || !place || shown.length === 0) return null;
  // What automod hides is found only by those who may show it.
  const moderated = new Set(shown.filter((c) => c.canManageMessages).map((c) => c.id));
  const session = sessionIn(k);
  // Gone from view already, and found again only if the server refuses.
  const queued = JSON.parse(session?.deletions_queued() || "[]") as [number, number][];
  const deleting = new Set(queued.map(([channel, id]) => `${channel}:${id}`));
  const byLog = deletedByLog(where, session);
  const entry = conversation ? saved?.conversations.find((e) => e.conversation === where) : undefined;
  const channels = shown.map((c) => c.id);
  return {
    places: [place, ...sidesOf(where, k, null, place)].map((at): SearchPlace => ({ ...at, channels })),
    /// One's own messages on screen here that the server hasn't taken
    /// yet, by the same words as kept ones (store.ts `messageWords`),
    /// newest first.
    pending: (wanted: string[]): SearchHit[] =>
      k.screen.pending
        .filter((p) => channels.includes(p.channel) && matches(wanted, [plain(p.text), ...p.files.map((f) => f.name)].flatMap(words)))
        .map((p) => ({
          where,
          channel: p.channel,
          id: 0,
          sender: view?.me ?? "",
          serverTime: p.at,
          text: p.text,
          title: p.title ?? "",
          files: p.files.map((f) => f.name),
          pending: { key: p.key, failed: p.failed },
        }))
        .reverse(),
    shows: (h: SearchHit, m: KeptMessage) =>
      numbered(k, h, m) &&
      !deleting.has(`${h.channel}:${h.id}`) &&
      !wentAs(k, byLog, m.channel, m.id, m) &&
      !isGivenAgain(k, m) &&
      (moderated.has(h.channel) || !session?.held(h.sender, h.channel, h.title, h.text)),
    named: (h: SearchHit): FoundMessage => {
      const member = view?.community?.members.find((m) => m.id === h.sender);
      return {
        ...h,
        conversation,
        place: entry ? title(entry, findSpace(where)) : (view?.community?.name ?? serverName(where)),
        channelName: conversation ? null : (shown.find((c) => c.id === h.channel)?.name ?? null),
        name: member ? shownName(member) : ((conversation && peopleOf(where)[h.sender]?.name) || nameOf(session, h.sender) || "Someone"),
        relayed: relayedAs(view, h),
      };
    },
  };
}

/// Searches what this device kept of `where`'s current session, a
/// community's or a conversation's, or of all of this account's.
async function search(where: string, conversation: boolean, everywhere: boolean, query: string, limit: number): Promise<SearchReply | null> {
  if (!history || !saved) return null;
  const all = everywhere
    ? [
        ...Object.keys(saved.servers).map((host) => [host, false] as const),
        // One with someone blocked is hidden, so nothing in it is found.
        ...saved.conversations.filter((e) => !blockedIn(e)).map((e) => [e.conversation, true] as const),
      ]
    : [[where, conversation] as const];
  const parts = new Map(all.flatMap(([key, isOne]) => {
    const part = searchable(key, isOne);
    return part ? [[key, part] as const] : [];
  }));
  const places = [...parts.values()].flatMap((p) => p.places);
  // One's own messages still on their way are shown, so they are found
  // too, ahead of what is kept.
  const wanted = terms(query);
  const own = () => [...parts.values()].flatMap((p) => p.pending(wanted));
  const [result, since] = await Promise.all([
    history.search(places, query, limit, (h, m) => !blocked().has(h.sender) && parts.get(h.where)!.shows(h, m), own),
    history.oldest(places),
  ]);
  return {
    ...result,
    hits: result.hits.map((h) => parts.get(h.where)!.named(h)),
    since,
    others: devices(saved).some((d) => !d.current),
  };
}

function newConn(host: string, into = conns, key = host): Conn {
  const c: Conn = {
    host,
    session: null,
    restored: false,
    socket: null,
    backoff: 1000,
    wakeTimer: null,
    retryTimer: null,
    turnedAway: false,
    screen: emptyScreen(host),
    closed: false,
    halted: false,
    leaving: false,
    joining: null,
    reached: false,
    inSince: 0,
    signedIn: false,
    failedAt: 0,
    sentAt: 0,
    gotAt: -1,
    heard: 0,
    heardAt: 0,
    askedAt: 0,
    asks: null,
    gaveUpAfter: 0,
    begunAnewAt: 0,
    waiting: [],
    awayUntil: 0,
    signedInAt: 0,
    spaces: new Map(),
    creating: [],
    moving: [],
    keptFor: null,
    dropped: new Set(),
    member: false,
    via: null,
    community: null,
    keeping: [],
    movesHere: 0,
    thread: null,
    moveSigned: null,
  };
  into.set(key, c);
  return c;
}

/// A connection to `host`, started from its saved state. One already
/// open for conversations there takes the community's session instead.
function open(host: string): Conn {
  const kept = saved!.servers[host];
  const keys = communityKeys(host);
  const memberDocument = keys.profile !== null ? (JSON.parse(keys.identity) as Keys).document : undefined;
  let c = conns.get(host);
  if (c && keys.profile !== null && !c.member) {
    // Conversations there keep the identity's connection; the community
    // gets one of its own, signed in with the member key.
    const needed = neededFor(c);
    conns.delete(host);
    if (needed) identityConns.set(host, c);
    else close(c);
    c = undefined;
  }
  c ??= newConn(host);
  c.member = keys.profile !== null;
  end(c);
  if (kept.at) {
    hostCommunity(c, kept.at, kept.snapshot ? restore(host, kept.snapshot, kept.at.host, memberDocument) : null, kept.intent);
    return c;
  }
  if (kept.snapshot) {
    start(c, restore(host, kept.snapshot, host, memberDocument), true);
  } else {
    const session = new Session(keys.identity, serverName(host), kept.intent ?? "{}");
    inherits(session, kept);
    start(c, session);
  }
  // A home whose community knows this account by a member key still
  // hosts its conversations and inbox for the identity.
  if (c.member && host === saved!.home) connFor(host);
  return c;
}

function start(c: Conn, session: Session, fromSnapshot = false) {
  c.session = session;
  // Community texts go sealed, paid with anonymous tokens, where the server
  // takes them (decision record 0006).
  session.set_sealed_sending(true);
  if (saved?.profileKey) session.set_profile_key(saved.profileKey);
  if (c.member) tellProfile(session, communityKeys(c.via ?? c.host));
  if (viewing.place === c.host) session.set_open_channel(viewing.channel ?? undefined);
  session.stop_while_away(strict("ownerAway"));
  statuses.begin(session);
  c.signedIn = false;
  endWaits(c);
  spacesOffline(c);
  c.restored = fromSnapshot;
  c.screen.messages = {};
  c.screen.loaded = {};
  c.screen.pins = {};
  for (const w of [...wanted]) if (w.startsWith(`${c.host}#`)) wanted.delete(w);
  c.screen.ready = [];
  c.screen.waiting = [];
  c.screen.awaits = {};
  c.screen.changesLost = lostIn(c.host);
  c.screen.lacking = [];
  c.screen.earlier = [];
  c.screen.spans = {};
  c.screen.threadSpan = null;
  c.screen.view = viewOf(session);
  if (!c.community) {
    takeUp(c.host, session);
    showUnsent(c.host, c.screen, session);
    showEdits(c.host, c.screen, session);
  }
  showKept(c.host, c);
  void fetchThread(c);
  if (c.socket) {
    const old = c.socket;
    c.socket = null;
    old.close();
  }
  connect(c);
}

/// Joins with `intent` the community of `c` that this account is out of: a
/// session made anew, as at a first join. What this device kept of it comes
/// back if the server refuses. The keys it had of names and older messages go
/// along: it could read those, and may be the last that holds them.
function rejoin(c: Conn, kept: SavedServer, intent: string): Promise<void> {
  const { inherit, inheritNames } = kept;
  kept.before = { snapshot: kept.snapshot, intent: kept.intent, inherit, inheritNames };
  const session = engineOf(c);
  // Another community may be there now, founded anew.
  if (session && session.root_hash() === (JSON.parse(intent) as { root?: string }).root) {
    kept.inherit = session.epoch_keys();
    kept.inheritNames = session.names_keys();
  }
  kept.intent = intent;
  c.screen.notice = null;
  // A connection lost before the server answers ends the join, as at first.
  c.reached = false;
  if (c.retryTimer) clearTimeout(c.retryTimer);
  c.retryTimer = null;
  c.backoff = 1000;
  const done = new Promise<void>((resolve, reject) => {
    c.joining = { resolve, reject, until: Date.now() + JOIN_TRIED_MS };
  });
  void persist();
  const s = c.community;
  const at = s && connOf(s);
  if (s && at) startSpace(at, s, null, intent);
  else restart(c, intent);
  push();
  return done;
}

/// How long the key of a community's names may take to come with what this
/// device still reads of its messages, before the page says that it lacks it.
const NAMES_WAIT_MS = 10_000;
const namesLookedFor = new WeakSet<Session>();

/// Every name of `c`'s community can be read: the next that can't is looked
/// for anew.
function namesFound(c: Conn) {
  const session = engineOf(c);
  if (!session) return;
  namesLookedFor.delete(session);
  namesClosedIn.delete(session);
}

/// Finds the key of the names of `c`'s community, or says that others have
/// to bring it.
function lookForNames(c: Conn) {
  const session = engineOf(c);
  if (!session || namesLookedFor.has(session)) return;
  namesLookedFor.add(session);
  setTimeout(() => {
    if (engineOf(c) !== session || openNames(c)) return;
    setTimeout(() => {
      if (engineOf(c) !== session || !hasUnread(c.screen.view)) return;
      namesClosedIn.add(session);
      c.screen.view = viewOf(session);
      if (c.community) c.community.screen.view = c.screen.view;
      push();
    }, NAMES_WAIT_MS);
  }, 0);
}

/// Opens the community of `c` anew with the key its names are sealed with
/// where this device lacks it: from `names`, an invite link's, or else from
/// one this device made. Only for somebody alone there: whoever else is in
/// it brings the key with their first message. Whether it did.
function openNames(c: Conn, names: string | null = null): boolean {
  const kept = keptOf(c);
  const k = c.community ?? c;
  const view = c.screen.view;
  if (!kept || kept.intent !== null || !k.session || !view?.member || !lacksNames(view)) return false;
  if (view.community?.members.length !== 1 || queuedIn(k.session).length > 0) return false;
  const root = view.community.root;
  if (!names) {
    const secrets = Object.values(kept.links ?? {}).map((link) => new URL(link).hash.slice(1));
    names = secrets.map((secret) => secret.split(".")).find((parts) => parts[1] === root && KEY32.test(parts.at(-1)!) && parts.length > 2)?.at(-1) ?? null;
  }
  if (!names) return false;
  const intent = JSON.stringify({ root, names });
  // What it could read stays readable, as after a key change.
  kept.inherit = k.session.epoch_keys();
  kept.inheritNames = k.session.names_keys();
  kept.snapshot = null;
  kept.intent = intent;
  void persist();
  const at = c.community && connOf(c.community);
  if (c.community && at) startSpace(at, c.community, null, intent);
  else restart(c, intent);
  push();
  return true;
}

/// Gives `session`, a new one, the keys held before it.
function inherits(session: Session, kept: { inherit?: string; inheritNames?: string } | undefined) {
  if (kept?.inherit) session.inherit_keys(kept.inherit);
  if (kept?.inheritNames) session.inherit_names_keys(kept.inheritNames);
}

function restart(c: Conn, intent: string) {
  if (!saved) return;
  end(c);
  const session = new Session(c.member ? communityKeys(c.via ?? c.host).identity : saved.identity, serverName(c.host), intent);
  inherits(session, saved.servers[c.host]);
  start(c, session);
}

/// A connection to `host` signed in only, with the member key of the
/// community `community`, for that community's session there.
function memberConnFor(community: string, host: string): Conn {
  const key = memberConnKey(community, host);
  const existing = memberConns.get(key);
  if (existing) return existing;
  const c = newConn(host, memberConns, key);
  c.member = true;
  c.via = community;
  start(c, signingInOnlyAs(communityKeys(community).identity, host));
  return c;
}

/// A connection to `host` for the conversations it hosts: signed in only,
/// whether or not this account is in its community.
function connFor(host: string): Conn {
  const existing = spaceConn(host);
  if (existing && !existing.member) {
    // With its community followed elsewhere, it was left signed out.
    if (existing.community && !existing.session) start(existing, signingInOnly(host));
    return existing;
  }
  const c = newConn(host, existing ? identityConns : conns);
  start(c, new Session(saved!.identity, serverName(host), "{}"));
  return c;
}

/// Stops `c` for good.
function close(c: Conn) {
  c.closed = true;
  stopCommunity(c);
  for (const s of c.spaces.values()) {
    if (s.wakeTimer) clearTimeout(s.wakeTimer);
    end(s);
  }
  c.spaces.clear();
  if (c.wakeTimer) clearTimeout(c.wakeTimer);
  if (c.retryTimer) clearTimeout(c.retryTimer);
  const ws = c.socket;
  c.socket = null;
  ws?.close();
  end(c);
  if (c.via !== null) {
    memberConns.delete(memberConnKey(c.via, c.host));
    return;
  }
  if (identityConns.get(c.host) === c) {
    identityConns.delete(c.host);
    return;
  }
  conns.delete(c.host);
  if (active === c.host && saved) active = saved.home;
}

/// A server's refusals that pass by themselves, and those of a banned
/// account. The texts are matched, as a refusal carries nothing else.
const PASSING = /^Slow down|^Too many connections are open from your network/;
/// In the reason a server closed a connection for, that its own network
/// filled the places, not everyone (crates/server/src/gateway.rs holds its
/// reasons to this).
const OWN_NETWORK = /from your network/;
/// How long a join is tried that gets no connection: 40 people who open one
/// link behind one address get in some at a time.
const JOIN_TRIED_MS = 3 * 60_000;
/// How long someone out of a community waits to connect there again, once
/// its server had no place.
const OUT_WAITS_MS = 15 * 60_000;
/// Of a device whose clock is off, which passes once it is set right.
const CLOCK_OFF = /^Your device's clock is /;
/// How long after such a refusal a device joins again by itself.
const CLOCK_WAITS_MS = 10_000;
const BANNED = /^You're banned|: banned\.$/;

/// Takes the refusal `message` as the end of the join under way at `c`, if
/// one is; one that passes has it tried again on a new connection. Answers
/// whether it did either. Joining at home for the first time isn't ended
/// by this: the account lives there. Nor is a join that landed, where the
/// engine, still reading the log, tells of leaving once before.
function joinRefused(c: Conn, kept: SavedServer | undefined, message: string): boolean {
  if (c.host === saved?.home && !kept?.before) return false;
  if (!c.joining && !kept?.intent?.includes('"join"')) return false;
  if (/^You're no longer a member/.test(message)) return false;
  const engine = engineOf(c);
  if (engine && viewOf(engine).member) return false;
  // Its server, which just spoke, may say as it closes how long to wait.
  if (PASSING.test(message)) (c.community ? connOf(c.community) : c)?.socket?.close();
  else fail(c, message);
  return true;
}

/// Joins again at `c` in a while, as this device's clock may be right then.
function joinSoon(c: Conn) {
  c.screen.joinsAgain = true;
  setTimeout(() => c.screen.joinsAgain && joinNow(c), CLOCK_WAITS_MS);
}

/// What a server put back to a backup says to a change, a join as well, while
/// it collects what changed since (crates/server/src/collecting.rs).
const COLLECTS = /^This server was put back to a backup/;
/// When a join that it refused is tried again.
const COLLECTS_WAITS_MS = 60_000;

/// Joins again at `c` later, whose server refused it as `COLLECTS` says. A
/// new connection joins by itself.
function joinOnceWhole(c: Conn) {
  const { socket } = c;
  setTimeout(() => c.socket === socket && !c.screen.view?.member && joinNow(c), COLLECTS_WAITS_MS);
}

/// Joins again at `c`, where a wrong clock kept this device out, or its
/// server was collecting.
function joinNow(c: Conn) {
  const intent = saved?.servers[c.host]?.intent;
  c.screen.joinsAgain = false;
  if (c.closed || !intent) return;
  const s = c.community;
  const at = s && connOf(s);
  if (at) startSpace(at, s, null, intent);
  else restart(c, intent);
  push();
}

/// A join that won't happen: nothing of it is kept but what was before.
function fail(c: Conn, message: string, code?: string) {
  const joined = c.joining;
  c.joining = null;
  c.screen.joinWaits = null;
  const kept = saved?.servers[c.host];
  if (kept?.before) {
    // Joining again, refused: as it was before.
    const { snapshot, intent, at, inherit, inheritNames } = kept.before;
    Object.assign(kept, { snapshot, intent });
    if (inherit === undefined) delete kept.inherit;
    else kept.inherit = inherit;
    if (inheritNames === undefined) delete kept.inheritNames;
    else kept.inheritNames = inheritNames;
    if (at) kept.at = at;
    else if (at === null) delete kept.at;
    delete kept.before;
    if (BANNED.test(message)) kept.banned = true;
    c.backoff = 1000;
    open(c.host);
    void persist();
    if (/: already a member\.$/.test(message)) {
      // Another device of this account got in first: signing in finds so.
      c.joining = joined;
    } else if (joined) joined.reject(new Problem(message, code));
    else if (!kept.banned) c.screen.notice = message;
    push();
    return;
  }
  dropCommunity(c);
  if (saved) delete saved.servers[c.host];
  void persist();
  joined?.reject(new Problem(message, code));
  push();
}

/// Stops `c`'s community. Conversations hosted on the same server go on:
/// its community session gives way to one that only signs in.
function dropCommunity(c: Conn) {
  forgetKept(c.host);
  stopCommunity(c);
  if (c.spaces.size === 0 || !saved || !parseHost(c.host)) {
    close(c);
    return;
  }
  end(c);
  c.halted = false;
  c.leaving = false;
  c.screen = emptyScreen(c.host);
  start(c, new Session(saved.identity, serverName(c.host), "{}"));
  if (active === c.host) active = saved.home;
}

/// Drops `host` here and, through the shared list, on every device. The
/// home server stays: the account lives there.
function forget(host: string) {
  if (!saved || host === saved.home) return;
  const c = conns.get(host);
  if (c) dropCommunity(c);
  else forgetKept(host);
  delete saved.servers[host];
  waiting.delete(host);
  saved.list = JSON.parse(mark_server(JSON.stringify(saved.list), host, false, Date.now(), undefined)) as ListEntry[];
  void keepChoice();
  void syncList();
  push();
}

// -- Communities hosted at another server ------------------------------------------

/// The session following `c`'s community: where it is hosted elsewhere
/// (`Conn.community`), that one's; else `c`'s own.
function engineOf(c: Conn): Session | null {
  return c.community ? c.community.session : c.session;
}

/// Sends and shows what `c`'s community session produced.
function flush(c: Conn) {
  const s = c.community;
  if (!s) {
    after(c);
    return;
  }
  const at = connOf(s);
  if (at) afterSpace(at, s);
}

/// A session for `host` that signs in only, for its conversations, while
/// its community is followed at another server.
function signingInOnly(host: string): Session {
  return signingInOnlyAs(saved!.identity, host);
}

/// A session made anew for `c`, which keeps nothing of a community.
function signsInOn(c: Conn): Session {
  if (c.member) return signingInOnlyAs(communityKeys(c.via ?? c.host).identity, c.host);
  return c.community ? signingInOnly(c.host) : new Session(saved!.identity, serverName(c.host), "{}");
}

/// A session for `host` that signs in only, with `keys`.
function signingInOnlyAs(keys: string, host: string): Session {
  const session = new Session(keys, serverName(host), "{}");
  session.sign_in_only();
  return session;
}

/// Follows `c`'s community at `at` (its hub's host and the space there),
/// on that server's connection: from `restored`, or a session made from
/// `intent`, or (`moving`) the session that followed it until now. `c`
/// keeps a connection that only signs in where it has conversations or is
/// the account's home; otherwise none.
function hostCommunity(
  c: Conn,
  at: { host: string; space: string },
  restored: Session | null,
  intent: string | null,
  moving: Session | null = null,
) {
  stopCommunity(c);
  const s: Space = {
    key: c.host,
    host: at.host,
    space: at.space,
    session: null,
    restored: false,
    wakeTimer: null,
    screen: {
      key: c.host,
      view: null,
      messages: {},
      pending: [],
      uploads: [],
      ready: [],
      waiting: [],
      awaits: {},
      lacking: [],
      earlier: [],
    spans: {},
      notice: null,
      failures: 0,
    },
    keptFor: null,
    dropped: new Set(),
    began: null,
    inIt: null,
    signedInOn: null,
    inviting: [],
    uninvited: [],
    doubt: null,
    opens: 0,
    races: 0,
    acted: false,
    noted: "",
    refused: false,
    leaving: false,
    renamable: false,
    timing: false,
    moving: null,
    of: c.host,
    reading: null,
    relayed: false,
    relayFailedAt: 0,
    placementFailed: new Set(),
  };
  c.community = s;
  if (c.member && at.host === c.host) {
    // Read from a copy while its own server can't be reached: `c` stays
    // its connection there, signed in with the member key only.
    if (c.session !== moving) end(c);
    start(c, signingInOnlyAs(communityKeys(c.host).identity, c.host));
  } else if (!c.member && parseHost(c.host) && (neededFor(c) || c.host === saved?.home || at.host === c.host)) {
    if (c.session !== moving) end(c);
    start(c, signingInOnly(c.host));
  } else {
    if (c.session !== moving) end(c);
    c.session = null;
    c.signedIn = false;
    endWaits(c);
    const ws = c.socket;
    c.socket = null;
    ws?.close();
  }
  // Known by a member key, it is followed there signed in with that key.
  const hub = connAt(s, at.host);
  hub.spaces.set(s.key, s);
  if (moving) {
    s.session = moving;
    s.screen.view = viewOf(moving);
    if (hub.signedIn) {
      moving.open_space(Date.now());
      afterSpace(hub, s);
    }
  } else {
    startSpace(hub, s, restored, intent);
  }
  c.screen.view = s.screen.view;
  push();
}

/// Stops the session of `c`'s community hosted at another server, if any.
function stopCommunity(c: Conn) {
  const s = c.community;
  if (!s) return;
  c.community = null;
  if (s.wakeTimer) clearTimeout(s.wakeTimer);
  const at = connOf(s);
  at?.spaces.delete(s.key);
  end(s);
  if (at && at !== c) closeIfIdle(at);
}

/// `c`'s community's log names `domain` as its hub now, as `space` there:
/// its session follows it there, keeping its log, groups and keys, and is
/// kept there from now on.
function followCommunity(c: Conn, domain: string, space: string) {
  const host = hostFor(domain);
  const kept = saved?.servers[c.host];
  const session = engineOf(c);
  if (!host || !kept || !session) return;
  const s = c.community;
  if (s?.relayed) return;
  try {
    session.move_to(domain, space);
  } catch (e) {
    console.error("moose: couldn't follow a community's move:", e);
    return;
  }
  kept.at = { host, space };
  kept.snapshot = b64(session.snapshot());
  lookAnew(c.host, c);
  void persist();
  c.moveSigned?.(null);
  c.moveSigned = null;
  if (s) {
    // Read from a copy, it follows a failover to that copy, now the hub.
    readCopies.delete(s.key);
    s.reading = null;
    const from = connOf(s);
    from?.spaces.delete(s.key);
    s.host = host;
    s.space = space;
    s.moving?.(null);
    s.moving = null;
    const to = connAt(s, host);
    to.spaces.set(s.key, s);
    if (from && from !== to) leftBehind(from, s);
    if (to.signedIn) {
      session.open_space(Date.now());
      afterSpace(to, s);
    }
    push();
    return;
  }
  // Taken from `c`, which keeps only signing in.
  c.session = null;
  hostCommunity(c, kept.at, null, null, session);
}

/// A member key's connection that `s`, a community known by that key,
/// no longer uses: it signs out there. A connection reaching anything
/// else is left as it was.
function leftBehind(c: Conn, s: Space) {
  const keyed = keyedOf(s);
  if (keyed === null || c.spaces.size > 0) return;
  if (c.via === keyed) {
    closeIfIdle(c);
  } else if (c.host === keyed && conns.get(keyed) === c) {
    // Its founding connection, signed in again for a stay there.
    end(c);
    c.signedIn = false;
    endWaits(c);
    const ws = c.socket;
    c.socket = null;
    ws?.close();
  }
}

/// `c`'s community gave way to the side of a split that won against the
/// server it was followed at (its session, rebuilt on that side's log,
/// follows `domain`'s space `space` already): it is kept there from now
/// on, or, where that is `c`'s own space 0 (a failover its founding
/// server refused), returns to `c`; what the losing side showed is read
/// again from the winner.
function giveWayCommunity(c: Conn, domain: string, space: string) {
  const host = hostFor(domain);
  const kept = saved?.servers[c.host];
  const session = engineOf(c);
  if (!host || !kept || !session) return;
  const s = c.community;
  kept.snapshot = b64(session.snapshot());
  lookAnew(c.host, c);
  c.keptFor = null;
  if (s) {
    // Kept from `stopCommunity`, which frees the session it stops.
    s.session = null;
    readCopies.delete(s.key);
  }
  if (host === c.host && space === "0") {
    delete kept.at;
    void persist();
    stopCommunity(c);
    if (c.session !== session) end(c);
    start(c, session);
    return;
  }
  kept.at = { host, space };
  void persist();
  c.screen.messages = {};
  c.screen.ready = [];
  c.screen.waiting = [];
  c.screen.awaits = {};
  c.screen.changesLost = lostIn(c.host);
  c.screen.lacking = [];
  c.screen.earlier = [];
  c.screen.spans = {};
  c.screen.threadSpan = null;
  hostCommunity(c, kept.at, null, null, session);
}

/// Notes that the server `here` sent the join of `kept` on to `there`. False,
/// with nothing noted any more, where it was at `there` before: two servers
/// that name each other would have it go to and fro without end.
function sentOn(kept: SavedServer | SavedSpace, here: { host: string; space: string }, there: { host: string; space: string }): boolean {
  const intent = kept.intent ?? "";
  const places = [...(kept.via?.intent === intent ? kept.via.places : []), `${here.host}/${here.space}`];
  delete kept.via;
  if (places.includes(`${there.host}/${there.space}`)) return false;
  kept.via = { intent, places };
  return true;
}

const eachSaysTheOther = (one: string, other: string, what: string) =>
  `${serverName(one)} and ${serverName(other)} each say that this ${what} is at the other one, so it can't be joined now. One of them may have been put back to an older state. Try again in a few minutes, and if it stays like this, tell somebody who is in it.`;

/// The community `c` is joining moved before this device joined: the
/// join goes on at its hub, `domain`'s space `space`, with the same
/// invite, and the community is kept by the key that names the hub and
/// space (`communityKey`), as one joined there by a new invite is, so the
/// shared list leads the account's other devices there too: the founding
/// server serves a device that isn't a member none of the log.
function joinAt(c: Conn, domain: string, space: string) {
  const host = hostFor(domain);
  const kept = saved?.servers[c.host];
  if (!saved || !host || !kept?.intent) return;
  // One this device was in before, joined again or with new keys: it stays
  // where it is kept, with its messages, and only its log's own server is
  // followed there.
  const root = present(saved.list).find((e) => e.server === c.host)?.root;
  if (!sentOn(kept, kept.at ?? { host: c.host, space: "0" }, { host, space })) {
    const why = eachSaysTheOther(kept.at?.host ?? c.host, host, "community");
    if (joinRefused(c, kept, why)) return;
    c.screen.notice = why;
    c.screen.failures += 1;
    push();
    return;
  }
  const intent = JSON.parse(kept.intent) as { root?: string; rotate?: unknown };
  const was = kept.before || kept.inherit !== undefined || intent.rotate !== undefined;
  if (was && (!root || !intent.root || intent.root === root)) {
    if (kept.before && kept.before.at === undefined) kept.before.at = kept.at ?? null;
    kept.at = { host, space };
    kept.intent = JSON.stringify({ ...intent, ...(root && { root }) });
    if (kept.via) kept.via.intent = kept.intent;
    void persist();
    hostCommunity(c, kept.at, null, kept.intent);
    push();
    return;
  }
  const key = communityKey(host, space);
  const joining = c.joining;
  c.joining = null;
  delete saved.servers[c.host];
  if (active === c.host) active = key;
  dropCommunity(c);
  if (saved.servers[key]) {
    // Already kept there: shown.
    void persist();
    joining?.resolve();
    push();
    return;
  }
  saved.servers[key] = {
    snapshot: null,
    intent: kept.intent,
    inviteLink: null,
    at: { host, space },
    ...(kept.via ? { via: kept.via } : {}),
    ...(kept.inherit ? { inherit: kept.inherit } : {}),
    ...(kept.inheritNames ? { inheritNames: kept.inheritNames } : {}),
  };
  void persist();
  open(key).joining = joining;
}

function addToList(host: string, root?: string) {
  if (!saved) return;
  const member = !!root && present(saved.members ?? []).some((m) => m.root === root);
  const extra = JSON.stringify(root ? { root, member } : {});
  saved.list = JSON.parse(mark_entry(JSON.stringify(saved.list), "server", host, true, Date.now(), extra)) as ListEntry[];
  void keepChoice();
  void syncList();
}

/// Marks in the list every device of the account shares that it left the
/// community of `host`, its home. Joining again clears the mark.
function markLeft(host: string, root?: string) {
  if (!saved) return;
  const extra = JSON.stringify({ ...(root ? { root } : {}), left: true });
  saved.list = JSON.parse(mark_entry(JSON.stringify(saved.list), "server", host, true, Date.now(), extra)) as ListEntry[];
  void keepChoice();
  void syncList();
}

/// Saves the account. Whoever waits hears of a failure; where nobody does,
/// the saver tries again by itself, and says so (`accountWarning`).
function persist(): Promise<void> {
  const kept = saver.save().catch((error: unknown) => {
    if (error instanceof StaleKey) stale();
    throw error;
  });
  kept.catch(() => undefined);
  return kept;
}

/// What a person chose, or wrote and wasn't sent, being kept: what shows it
/// waits (`onDisk`).
let choosing: Promise<void> | null = null;

/// Keeps what a person chose before it shows, so that whoever closes the app
/// once they see it finds it at the next start.
function keepChoice(): Promise<void> {
  const kept = persist();
  showOnceKept(kept);
  return kept;
}

/// Has what is shown from here on wait for `kept` too.
function showOnceKept(kept: Promise<void>) {
  const before = choosing;
  const all = before ? before.catch(() => undefined).then(() => kept) : kept;
  choosing = all;
  const over = () => {
    if (choosing === all) choosing = null;
  };
  void all.then(over, over);
}

/// What changes of what is written here (store.ts `Written`), set by a
/// request or an event and not yet kept. The save that takes what the engine
/// was asked or told in the same step takes these with it, so that whenever
/// the app ends, the engine's record and what is kept of a message agree.
let along = nothing();
/// What a write that failed was to change: the next one takes it with it,
/// but for what that one changes itself.
let carried = nothing();
/// The identity that wrote what is kept, once the account has another
/// (takeNewKeys), until it is saved under that.
let writtenAs: string | null = null;
/// Messages removed or arrived that another tab's account, or the texts
/// beside it, may hold still (store.ts `Written`), by their send ids.
const gone = new Map<string, Gone>();
/// Whether every place has started without those: what this tab saves from
/// then on no longer holds them. Only then does it take over what tabs that
/// end leave (`ended`).
let opened = false;

function nothing(): Required<WrittenChanges> {
  return { drafts: {}, unsent: {}, gone: {}, waits: {} };
}

const over = (was: Required<WrittenChanges>, now: Required<WrittenChanges>): Required<WrittenChanges> => ({
  drafts: { ...was.drafts, ...now.drafts },
  unsent: { ...was.unsent, ...now.unsent },
  gone: { ...was.gone, ...now.gone },
  waits: { ...was.waits, ...now.waits },
});

const isNothing = (changes: Required<WrittenChanges>) => Object.values(changes).every((by) => Object.keys(by).length === 0);

/// The changes that weren't made as the connection dropped, by the key each
/// is kept under with the drafts, sealed as they are, until it was read. The
/// key ends in the text, so that tabs told of one change keep it once.
const lost = new Map<string, { text: string; at: number }>();
const LOST = "\u0000lost ";

/// Those of the community or conversation `place`, the oldest first.
const lostIn = (place: string) =>
  [...lost]
    .filter(([key]) => key.startsWith(place + LOST))
    .sort(([, a], [, b]) => a.at - b.at)
    .map(([, { text }]) => text);

/// Kept in the write that takes what the engine now holds of it: nothing.
function keepLost(place: string, text: string) {
  const key = place + LOST + text;
  if (lost.has(key)) return;
  const kept = { text, at: Date.now() };
  lost.set(key, kept);
  along.drafts[key] = kept;
  keepSoon();
}

/// The first of `place` was read, if it is `text`.
function lostRead(place: string, text: string) {
  if (lostIn(place)[0] !== text) return;
  const key = place + LOST + text;
  lost.delete(key);
  along.drafts[key] = null;
  keepSoon();
}

/// Has `write` keep what changed of what is written here, where devices keep
/// messages at all, in one write with what else it keeps: for `saves`, the
/// account or the texts beside it. It answers whether it wrote.
async function withWritten(saves: boolean, write: (by?: WrittenBy) => Promise<boolean>): Promise<boolean> {
  let changes = over(carried, along);
  along = nothing();
  carried = nothing();
  const of = KEEP_HISTORY ? me?.identity : undefined;
  if (!of) {
    const wrote = await write();
    if (wrote) unstored.clear();
    return wrote;
  }
  // This tab's engines hold none of these, so once it saved, nothing does,
  // but for another tab, which may save its own over it. A message that
  // arrived, the server knows again.
  let done = saves && opened ? [...gone] : [];
  if (done.some(([, how]) => how === "removed") && (await othersRun())) done = done.filter(([, how]) => how === "arrived");
  let wrote = false;
  try {
    if (writtenAs) changes = over(await notSentBy(writtenAs), changes);
    const by = { ...changes, gone: { ...changes.gone, ...Object.fromEntries(done.map(([id]) => [id, null])) } };
    wrote = await write(isNothing(by) ? undefined : { of, changes: by });
  } finally {
    if (wrote) {
      writtenAs = null;
      for (const [id] of done) gone.delete(id);
      tellErased(changes);
      for (const [key, kept] of Object.entries({ ...changes.unsent, ...changes.drafts })) {
        if (kept && holdsUnstored(key, kept)) unstored.delete(key);
      }
    } else {
      carried = over(changes, carried);
    }
  }
  return wrote;
}

/// Whether another tab of the app runs. Said to be so where the browser
/// can't tell.
async function othersRun(): Promise<boolean> {
  const { held } = await navigator.locks.query().catch(() => ({ held: undefined }));
  return !held || held.some(({ name }) => name?.startsWith(tabLock("")) && name !== tabLock(TAB));
}

/// What was written here under the identity `was`, the one before. No engine
/// sends those messages any more: they are shown as not sent. One that went
/// out may have arrived, and under the new keys the server wouldn't know it
/// again.
async function notSentBy(was: string): Promise<Required<WrittenChanges>> {
  const written = { ...(await store!.written(was)), waits: {} };
  for (const [key, kept] of Object.entries(written.unsent)) {
    const now = failed(kept);
    if (kept.request.sendId) now.pending.unsure = true;
    written.unsent[key] = now;
    unsent.set(key, now);
    const row = sessionOf(kept.where)?.screen.pending.find((p) => p.key === key);
    if (row) Object.assign(row, now.pending);
  }
  for (const [key, edit] of Object.entries(written.drafts)) {
    if (edit.ref && edit.tab) written.drafts[key] = notSent(edit as KeptEdit, EDIT_OLD_KEYS);
  }
  return written;
}

/// Keeps what was set outside a save of a session, once the step is over.
const keepSoon = () => queueMicrotask(() => void keepNow());

/// Keeps what changed of what is written here, unless a save takes it first;
/// resolves once every change so far is kept, or failed to be.
async function keepNow(): Promise<void> {
  if (isNothing(along)) return saver.settled();
  await saver
    .also(async () => {
      const [at, account] = [store, saved];
      // The account is about to be saved under its new identity.
      if (!at || !account || writtenAs || isNothing(over(carried, along))) return;
      await withWritten(false, async (by) => {
        if (by) await at.changeWritten(by.of, by.changes);
        return true;
      });
    })
    .catch((error: unknown) => {
      if (error instanceof StaleKey) stale();
      else if (storageFailed(error)) notStored(error);
      else console.error("moose: drafts not kept:", error);
    });
}

/// The drafts as this tab last kept them. A channel has one for all tabs,
/// so sending from one erases what another is writing there: told of it,
/// that one keeps its own again, as it does an edit it still sends. An edit
/// that wasn't taken is one for all tabs too: made again or given up in one,
/// it is forgotten in each.
const typed = new Map<string, Draft>();
const erasedChannel = new BroadcastChannel("moose-drafts");
erasedChannel.onmessage = ({ data: keys }: MessageEvent<string[]>) => {
  const mine = keys.flatMap((key) => {
    const own = typed.get(key) ?? ownEdit(key);
    return own ? [[key, own] as const] : [];
  });
  if (mine.length > 0) void keepDrafts(Object.fromEntries(mine));
  forgetRefused(keys);
};

/// Tells the other tabs the keys of the edits this one now sends, so they
/// see to it that none is lost should this one close.
const editsChannel = new BroadcastChannel("moose-edits");
editsChannel.onmessage = ({ data }: MessageEvent<{ tab: string; keys: string[] }>) => {
  forgetRefused(data.keys);
  watch(data.tab);
  tellDeleting(data.keys);
};

/// The edit under `key` that this tab sends.
function ownEdit(key: string): KeptEdit | undefined {
  const edit = keptEdits.get(key);
  return edit?.tab === TAB ? edit : undefined;
}

function forgetRefused(keys: string[]) {
  let shown = false;
  for (const key of keys) {
    if (lost.delete(key)) {
      const where = placeOfKey(key);
      const k = placeKnown(where);
      if (k) k.screen.changesLost = lostIn(where);
      shown = true;
      continue;
    }
    if (ownEdit(key) || !keptEdits.delete(key)) continue;
    delete along.drafts[key];
    delete carried.drafts[key];
    const where = placeOfKey(key);
    const k = placeKnown(where);
    if (k && markQueued(where, k)) shown = true;
  }
  if (shown) push();
}

function tellErased({ drafts = {} }: WrittenChanges) {
  const keys = Object.keys(drafts).filter((key) => drafts[key] === null);
  if (keys.length > 0) erasedChannel.postMessage(keys);
  const edits = Object.keys(drafts).filter((key) => drafts[key]?.tab === TAB);
  if (edits.length > 0) editsChannel.postMessage({ tab: TAB, keys: edits });
}

function keepDrafts(drafts: Record<string, Draft | null>): Promise<void> {
  Object.assign(along.drafts, drafts);
  return keepNow();
}

/// Forgets what this device kept of a community or conversation: its
/// messages, what of them was read, and what was written there and not sent.
function forgetKept(place: string) {
  const here = (key: string) => key.startsWith(`${place}\u0000`);
  const of = KEEP_HISTORY ? me?.identity : undefined;
  if (of) {
    void saver
      .also(async () => {
        if (!saved || !store) return;
        const kept = await store.written(of);
        const erased = nothing();
        const drafts = { ...kept.drafts, ...carried.drafts };
        for (const key of Object.keys(drafts)) if (here(key)) erased.drafts[key] = null;
        const messages = { ...kept.unsent, ...carried.unsent };
        for (const [key, x] of Object.entries(messages)) if (x?.where === place) erased.unsent[key] = null;
        const waits = { ...kept.waits, ...carried.waits };
        for (const [id, x] of Object.entries(waits)) if (x?.place === place) erased.waits[id] = null;
        along = over(erased, along);
        keepSoon();
      })
      .catch((error: unknown) => console.error("moose: drafts not forgotten:", error));
  }
  for (const key of Object.keys(along.drafts)) if (here(key)) along.drafts[key] = null;
  for (const [key, x] of Object.entries(along.unsent)) if (x?.where === place) along.unsent[key] = null;
  for (const [id, x] of Object.entries(along.waits)) if (x?.place === place) along.waits[id] = null;
  for (const [key, x] of unsent) {
    if (x.where !== place) continue;
    // What still went may be there. These aren't, and somebody else may have
    // ended the place.
    if (x.pending.failed || x.pending.waits) leaveWords(place, x.pending);
    queued.delete(key);
    filesOf(key).forEach(dropUpload);
    unsent.delete(key);
  }
  for (const [id, x] of owed) if (x.place === place) owed.delete(id);
  for (const written of [typed, keptEdits, lost]) for (const key of written.keys()) if (here(key)) written.delete(key);
  (history ?? held)?.forget(place);
  if (saved?.read) delete saved.read[place];
  if (saved?.anew) delete saved.anew[place];
  const token = saved?.notify?.tokens[place];
  if (saved?.notify && token) {
    delete saved.notify.tokens[place];
    // Its name goes too, which a notification could still show.
    void changePushNames((names) => names.delete(pushId(token))).catch((error: unknown) => console.error("moose: a name push notifications show wasn't deleted:", error));
  }
}

/// Whether the shared list says the account left the community of `host`.
function listedLeft(host: string): boolean {
  return saved?.list.find((e) => e.server === host)?.left === true;
}

/// Clears that mark at `c`'s server, which said the account is in. The new
/// entry names the root, as one with no fields would keep the old one's.
function unmarkLeft(c: Conn) {
  const entry = saved?.list.find((e) => e.server === c.host);
  const root = c.screen.view?.community?.root ?? entry?.root;
  if (entry?.left && root) addToList(c.host, root);
}

/// Homes left whose kept messages this device forgot, until in them again.
const leftForgotten = new Set<string>();

/// Leaving a community deletes what every device kept of it. Away from home
/// its removal from the list does so; the home stays listed, so each device
/// does it once it knows.
function forgetLeft(c: Conn) {
  if (c.host !== saved?.home) return;
  if (c.screen.view?.member) {
    leftForgotten.delete(c.host);
    // Told of a leave from before the server last said they are in: it
    // was followed by a return. A mark is only ever made by leaving, so
    // devices can't undo each other's in turn.
    if ((saved.list.find((e) => e.server === c.host)?.addedAt ?? 0) < c.inSince) unmarkLeft(c);
  } else if (!leftForgotten.has(c.host) && listedLeft(c.host) && outOf(c) === "left" && (c.screen.view?.removed || !c.screen.view?.community)) {
    // The list's mark and the server agree with the log, which, read only
    // in part, may end at a leave that a return follows.
    leftForgotten.add(c.host);
    forgetKept(c.host);
    c.screen.messages = {};
    c.screen.earlier = [];
    c.screen.spans = {};
    c.screen.threadSpan = null;
    void persist();
  }
}

// -- Read and unread -------------------------------------------------------------

/// What the page shows and whether it is seen, as it last said.
let viewing: { place: string | null; channel: number | null; visible: boolean } = {
  place: null,
  channel: null,
  visible: false,
};
/// Read marks moved since they were last saved: saved a little later, so
/// a busy channel shown doesn't save the account at every message.
let readTimer: ReturnType<typeof setTimeout> | null = null;

function readSoon() {
  readTimer ??= setTimeout(() => {
    readTimer = null;
    void persist();
  }, 2000);
}

/// The server's time (Unix seconds), by which messages are stamped: this
/// device's clock may be wrong.
const serverNow = (k: Keeper) => Date.now() / 1000 + (k.screen.view?.serverAhead ?? 0);

/// Places first counted before the server's time was known, by this device's
/// clock alone: put right once it is.
const unclocked = new Set<string>();

function marksOf(place: string, k: Keeper): ReadMarks | null {
  if (!saved) return null;
  saved.read ??= {};
  const ahead = k.screen.view?.serverAhead ?? null;
  let marks = saved.read[place];
  if (!marks) {
    marks = saved.read[place] = { since: Math.floor(serverNow(k)), channels: {} };
    // Counted anew by the server's time, it needs no putting right.
    if (ahead === null) unclocked.add(place);
    else unclocked.delete(place);
    readSoon();
  } else if (ahead !== null && unclocked.delete(place)) {
    marks.since += Math.floor(ahead);
    readSoon();
  }
  return marks;
}

/// Marks read what the page shows while it is seen: the channel shown on
/// the server shown, or every channel of the conversation shown.
function markSeen() {
  if (!viewing.visible || !viewing.place) return;
  const place = atHome ? selected : active;
  if (place !== viewing.place) return;
  const k = atHome ? findSpace(place) : conns.get(place);
  const marks = k && marksOf(place, k);
  if (!k || !marks) return;
  const channels = atHome ? Object.keys(k.screen.messages).map(Number) : viewing.channel === null ? [] : [viewing.channel];
  for (const channel of channels) {
    const anew = unsettledIn(place, k, channel);
    if (anew) {
      // How far the person read of what came since; the mark itself waits.
      const { read } = saved!.anew![place];
      const last = Math.max(...(anew.fresh.get(channel) ?? []));
      if (last > (read[channel] ?? -1)) {
        read[channel] = last;
        readSoon();
      }
      continue;
    }
    const newest = k.screen.messages[channel]?.at(-1)?.id;
    if (newest !== undefined && (marks.channels[channel] ?? -1) < newest) {
      marks.channels[channel] = newest;
      readSoon();
    }
  }
}

/// The unread messages of a community or conversation by channel, and
/// in all. A message is unread when another member sent it after the
/// channel's read mark, or, in a channel never shown, after the place was
/// first counted: one that arrives with history after a time offline
/// counts as much as one that arrives live.
function badges(place: string, k: Keeper): { channels: Record<number, Badge>; count: number; mentions: number } {
  const out = { channels: {} as Record<number, Badge>, count: 0, mentions: 0 };
  const me = k.screen.view?.me;
  const marks = me ? marksOf(place, k) : null;
  if (!me || !marks) return out;
  const session = k.screen.view?.community ? sessionIn(k) : null;
  const now = Date.now();
  // A conversation's own mute is shown on its row (`conversationBadge`).
  const all = conns.has(place) && isMuted(placesNow().get(place), now);
  for (const [key, list] of Object.entries(k.screen.messages)) {
    const channel = Number(key);
    const last = marks.channels[channel];
    const anew = unsettledIn(place, k, channel);
    const muted = all || isMuted(placesNow().get(channelPlace(place, channel)), now);
    if (session) {
      list.forEach((m, i) => {
        if (m.mention !== undefined) return;
        const mention = m.sender !== me && session.mentions_me(channel, m.sender, m.text, Date.now());
        list[i] = { ...m, mention };
        if (judged.has(m)) judged.add(list[i]);
      });
    }
    let badge: Badge | null = null;
    for (let i = list.length - 1; i >= 0; i--) {
      const m = list[i];
      // Read before it was sent again.
      if (m.was?.read) continue;
      if (anew) {
        if (isReadAnew(place, anew, last, marks.since, m)) continue;
      } else if (last === undefined ? m.serverTime <= marks.since : m.id <= last) break;
      // Reactions and edits change messages already counted; a call
      // declined was told to its caller as it happened.
      if (m.sender === me || m.reaction || m.edit || m.deleted || m.call === "declined" || blocked().has(m.sender)) continue;
      badge ??= out.channels[channel] = { count: 0, mentions: 0, ...(muted ? { muted } : {}) };
      badge.count += 1;
      if (m.mention || (m.thread && !muted && follows(place, k, channel, m.thread))) badge.mentions += 1;
    }
    if (badge) {
      if (!muted) out.count += badge.count;
      out.mentions += badge.mentions;
    }
  }
  return out;
}

function conversationBadge(
  key: string,
  space: Space | null,
): Pick<HomeScreen["conversations"][number], "unread" | "count" | "mentions" | "muted" | "heard"> {
  const muted = isMuted(placesNow().get(key), Date.now());
  if (!space) return { unread: false, count: 0, mentions: 0, muted, heard: false };
  const b = badges(key, space);
  const unread = b.count > 0 && !(atHome && selected === key);
  return { unread, count: b.count, mentions: b.mentions, muted, heard: !muted && levelOf(key, true) === "all" };
}

// -- Notifications ---------------------------------------------------------------

/// Messages older than this when they arrive (history after a time
/// offline) notify nothing while the app runs: a push told of them.
const NOTIFY_FRESH_SECONDS = 120;

function notifySettings(): SavedNotify | null {
  if (!saved) return null;
  return (saved.notify ??= { on: false, text: true, levels: {}, push: null, tokens: {} });
}

/// Who `id` was in `k`, as last known, where they aren't a member now.
function formerOf(k: Keeper, id: string): Former | undefined {
  const session = sessionIn(k);
  if (!session) return undefined;
  return (JSON.parse(session.former(JSON.stringify([id]))) as Record<string, Former>)[id];
}

/// Someone who left, or is here, with their name as it may be shown.
const formerly = <T extends Former>(who: T): T => ({ ...who, name: personName(who.name), nickname: visible(who.nickname) });

/// Names on `c`'s screen those its messages are from or name, and whoever
/// opened a channel to others, who are no longer members, as its log and
/// their own messages last named them. Nothing is asked of the server for it.
function nameFormer(c: Conn) {
  const community = c.screen.view?.community;
  const engine = engineOf(c);
  if (!community || !engine) return;
  const here = new Set(community.members.map((m) => m.id));
  const missing = new Set<string>();
  const add = (id: string) => id && !here.has(id) && missing.add(id);
  for (const channel of community.channels) if (channel.opened) add(channel.opened.by);
  if (community.namedAnew) add(community.namedAnew.by);
  for (const lists of [c.screen.messages, c.screen.loaded]) {
    for (const m of Object.values(lists).flat()) {
      add(m.sender);
      if (m.text.includes("<@")) for (const [, id] of m.text.matchAll(/<@([0-9a-f]{64})>/g)) add(id);
    }
  }
  const former = missing.size > 0 ? (JSON.parse(engine.former(JSON.stringify([...missing]))) as Screen["former"]) : {};
  c.screen.former = Object.fromEntries(Object.entries(former).map(([id, who]) => [id, formerly(who)]));
}

/// What notifies at `place` as a whole: what was chosen for it, else every
/// message of a conversation, and mentions in a community. Nothing of one
/// muted for good, or with someone blocked.
function levelOf(place: string, conversation: boolean): WakeLevel {
  const own = placesNow().get(place);
  if (own?.until === FOR_GOOD) return "none";
  if (!conversation) return own?.level ?? saved?.notify?.levels[place] ?? "mentions";
  const entry = saved?.conversations.find((e) => e.conversation === place);
  return entry && blockedIn(entry) ? "none" : (own?.level ?? "all");
}

/// Every choice that stands, by place: the same map until one changes.
let placesKept: { list: PlaceEntry[] | undefined; map: Map<string, PlaceEntry> } = { list: undefined, map: new Map() };

function placesNow(): Map<string, PlaceEntry> {
  const list = saved?.places;
  if (placesKept.list !== list) placesKept = { list, map: new Map(present(list ?? []).map((e) => [e.place, e])) };
  return placesKept.map;
}

function placeChoices(): Screen["places"] {
  const now = Date.now();
  return Object.fromEntries(
    [...placesNow().values()].map((e) => [e.place, { level: e.level ?? null, muted: isMuted(e, now) ? e.until! : null }]),
  );
}

/// Every engine, as the account's status goes to it.
function statusPlaces(): StatusPlace[] {
  return allConns().flatMap((c): StatusPlace[] => {
    const own = conns.get(c.host) === c && !c.community;
    const name = (view: View | null) => view?.community?.name ?? serverName(c.host);
    const first: StatusPlace[] = c.session
      ? [{ place: c.host, name: own ? name(c.screen.view) : null, host: serverName(c.host), kind: own ? "community" : null, session: c.session, view: c.screen.view, copy: false }]
      : [];
    const spaces = [...c.spaces.values()].flatMap((s): StatusPlace[] => {
      if (!s.session) return [];
      const at = { place: keptAs(s), host: serverName(c.host), session: s.session, copy: readOnly(s) };
      if (s.of !== null) {
        const view = conns.get(s.of)?.screen.view ?? null;
        return [{ ...at, name: name(view), kind: "community", view }];
      }
      const entry = saved?.conversations.find((e) => e.conversation === s.key);
      return [{ ...at, name: entry ? title(entry, s) : null, kind: entry?.kind ?? null, view: s.screen.view }];
    });
    return [...first, ...spaces];
  });
}

const statuses = new Statuses({
  places: statusPlaces,
  // The home counts by the account's identity, and is to learn of no member
  // key when its person is there.
  home() {
    const c = saved && spaceConn(saved.home);
    return c && !c.member ? c.session : null;
  },
  list: () => saved?.status ?? [],
  mark(kind, on, fields) {
    if (!saved) return;
    saved.status = JSON.parse(mark_entry(JSON.stringify(saved.status ?? []), "kind", kind, on, Date.now(), JSON.stringify(fields))) as StatusEntry[];
    void keepChoice();
    void syncVault("status");
  },
  act(at, act) {
    if (!apart(at.place, at.session, act)) return;
    for (const c of allConns()) {
      if (c.session === at.session) after(c);
      for (const s of c.spaces.values()) if (s.session === at.session) afterSpace(c, s);
    }
  },
  blocked,
  lacks: () => listsLacking.includes("status"),
  readVault: () => void readVault(),
  account,
  oldLine() {
    const own = saved && profiles.get(info(keysOf(saved).document).address);
    return own ? (own.profile?.status ?? "") : undefined;
  },
  async dropOldLine() {
    if (!saved) return;
    // As the home has it now: another device may have changed the rest.
    const address = info(keysOf(saved).document).address;
    const before = profiles.get(address);
    profiles.set(address, { at: 0, profile: before?.profile ?? null });
    await readProfile(address);
    const now = profiles.get(address);
    if (now?.at && now.profile?.status) await storeProfile({ ...now.profile, status: "" });
  },
  keepQuiet: (until) => changePushNames((names) => (until === null ? names.delete("quiet") : names.put({ id: "quiet", until }))),
  changed: push,
});

/// Shows a mute's end when it comes.
let muteEnds: ReturnType<typeof setTimeout> | undefined;

/// After the places' choices changed: shows them, and gives servers the
/// wakes they ask for.
function placesChanged() {
  clearTimeout(muteEnds);
  const end = nextEnd([...placesNow().values()], Date.now());
  if (end !== null) muteEnds = setTimeout(placesChanged, Math.min(end - Date.now() + 50, 2 ** 31 - 1));
  wakeAll();
  push();
}

async function choosePlace(place: string, change: Pick<PlaceEntry, "level" | "until">) {
  if (!saved) throw new Problem("Make an account first.");
  const before = placesNow().get(place);
  const level = change.level === undefined ? (before?.level ?? null) : change.level;
  const until = change.until === undefined ? (before?.until ?? null) : change.until;
  saved.places = JSON.parse(
    mark_entry(
      JSON.stringify(saved.places),
      "place",
      place,
      level !== null || until !== null,
      Date.now(),
      JSON.stringify({ level, until }),
    ),
  ) as PlaceEntry[];
  placesChanged();
  await persist();
  void syncVault("places");
}

/// Whether the person chose this under "Make this stricter" (strict.ts).
const strict = (choice: StrictChoice) => isStrict(saved?.strict, choice);

/// Makes `choices` of that, or takes them back.
function chooseStrict(choices: StrictChoice[], on: boolean) {
  if (!saved) throw new Problem("Make an account first.");
  const before = strictOf(saved.strict);
  let list = JSON.stringify(saved.strict ?? []);
  for (const choice of choices) if (before[choice] !== on) list = mark_entry(list, "choice", choice, on, Date.now(), "{}");
  saved.strict = JSON.parse(list) as StrictEntry[];
  strictChanged(before);
  void keepChoice();
  void syncVault("strict");
}

/// Does at once what a choice made or taken back since `before`, here or on
/// another device, asks for. One that is only looked at when it matters needs
/// nothing here.
function strictChanged(before: Strict) {
  const now = strictOf(saved?.strict);
  if (STRICT_CHOICES.every((choice) => now[choice] === before[choice])) return;
  if (now.hidePush !== before.hidePush) {
    // The service worker and the Android app go by this row.
    void changePushNames((names) => (now.hidePush ? names.put({ id: "plain" }) : names.delete("plain"))).catch((error: unknown) =>
      console.error("moose: what push notifications show wasn't changed:", error),
    );
    wakeAll();
  }
  if (now.password90 !== before.password90) void signInsHere.tend().catch(() => undefined);
  if (now.ownerAway !== before.ownerAway) {
    const never = (session: Session) => session.stop_while_away(now.ownerAway);
    for (const c of allConns()) {
      for (const { session } of [c, ...c.spaces.values()]) if (session) apart(c.host, session, never);
      after(c);
    }
  }
  push();
}

/// Threads remembered as written in.
const IN_THREADS = 500;

/// Keeps that this account wrote in `m`'s thread: the reply itself may be
/// too far back to be loaded when the next one comes.
function wroteIn(place: string, m: KeptMessage) {
  const key = threadPlace(place, m.channel, m.thread!.id);
  const list = saved!.inThreads ?? [];
  if (!list.includes(key)) saved!.inThreads = [...list, key].slice(-IN_THREADS);
}

/// Who started threads whose root isn't loaded, once looked up among the
/// kept messages; undefined while that is under way.
const threadStarters = new Map<string, string | null | undefined>();

/// Whether replies in the thread `root` count as mentions: as chosen for
/// it, else where this account started it or wrote in it. Not known at
/// once for one whose start isn't loaded: that shows once it is.
function follows(place: string, k: Keeper & { screen: { loaded?: Screen["loaded"] } }, channel: number, root: ThreadRef): boolean {
  const me = k.screen.view?.me;
  const key = threadPlace(place, channel, root.id);
  const chosen = placesNow().get(key)?.level;
  if (chosen) return chosen !== "none";
  if (saved?.inThreads?.includes(key)) return true;
  const loaded = [...(k.screen.messages[channel] ?? []), ...(k.screen.loaded?.[channel] ?? [])];
  // Another may have its number since a failover, and it one beside that.
  const start = loaded.find((m) => numberOf(m) === root.id && m.hash === root.hash);
  if (start) return start.sender === me;
  if (!threadStarters.has(key)) void threadStarter(place, k, channel, root).then((who) => who === me && push());
  return threadStarters.get(key) === me;
}

/// How many messages of one number are looked through for the one a thread is
/// under.
const STARTS_LOOKED = 20;
async function threadStarter(place: string, k: Keeper, channel: number, root: ThreadRef): Promise<string | null> {
  const key = threadPlace(place, channel, root.id);
  const known = threadStarters.get(key);
  if (known !== undefined) return known;
  threadStarters.set(key, undefined);
  const kept = placeOf(place, k);
  const its = (kept && (await history!.between(kept, channel, root.id, root.id + 1, STARTS_LOOKED).catch(() => null))) || [];
  const who = its.find((m) => m.hash === root.hash)?.sender ?? null;
  threadStarters.set(key, who);
  return who;
}

/// The webhook whose post `m` is, by the name it is shown under; null for its
/// sender's own words.
function relayedAs(view: View | null, m: Pick<ChatMessage, "webhook" | "webhookGone">): string | null {
  if (m.webhook == null && !m.webhookGone) return null;
  return view?.community?.webhooks.find((w) => w.id === m.webhook)?.name ?? "A webhook that was removed";
}

/// Asks the page to show a notification for message `m` at `place`, when
/// notifications are on, the message is new and from someone else, and
/// the place's level asks for it (`levelOf`). A message automod holds back,
/// or from someone blocked, notifies no one: it shows hidden. The page
/// shows it only while it isn't looked at.
function notifyOf(place: string, k: Keeper, m: KeptMessage, conversation: boolean) {
  const notify = saved?.notify;
  const view = k.screen.view;
  if (view && m.sender === view.me && m.thread) wroteIn(place, m);
  if (statuses.isDnd()) return;
  if (!notify?.on || !view || m.sender === view.me || m.held || blocked().has(m.sender)) return;
  if (serverNow(k) - m.serverTime > NOTIFY_FRESH_SECONDS) return;
  const level = levelIn((p) => placesNow().get(p), place, m.channel, levelOf(place, conversation), Date.now());
  if (level === "none") return;
  const mention = sessionIn(k)?.mentions_me(m.channel, m.sender, m.text, Date.now()) ?? false;
  const answer = !mention && !!m.thread && follows(place, k, m.channel, m.thread);
  if (!mention && !answer && m.thread) {
    const key = threadPlace(place, m.channel, m.thread.id);
    // Turned off in this thread, its replies notify of nothing more.
    if (placesNow().get(key)?.level === "none") return;
    if (threadStarters.has(key) && threadStarters.get(key) === undefined) {
      void threadStarter(place, k, m.channel, m.thread).then(() => notifyOf(place, k, m, conversation));
      return;
    }
  }
  if (level === "mentions" && !mention && !answer) return;
  if (strict("hidePush")) {
    postMessage({ type: "notify", title: APP, body: "Something new arrived.", tag: place, place, conversation, message: m.id });
    return;
  }
  const community = view.community;
  const members = new Map((community?.members ?? []).map((x) => [x.id, x]));
  const who = members.get(m.sender) ?? formerOf(k, m.sender);
  const sender = relayedAs(view, m) ?? (who ? shownName(formerly(who)) : "Someone");
  let heading: string;
  if (conversation) {
    const entry = saved?.conversations.find((e) => e.conversation === place);
    const name = entry ? title(entry, findSpace(place)) : sender;
    heading = name === sender ? sender : `${sender} in ${name}`;
  } else {
    const channel = community?.channels.find((c) => c.id === m.channel)?.name ?? "a channel";
    heading = `${sender} in #${channel} (${community?.name ?? serverName(place)})`;
  }
  const roles = new Map((community?.roles ?? []).map((r) => [r.id, r]));
  // As it reads, without marks and with spoilers kept hidden.
  const text = plain(m.text, true)
    .replace(/<@&(\d+)>/g, (_, id: string) => `@${roles.get(Number(id))?.name ?? "role"}`)
    .replace(/<@([0-9a-f]{64})>/g, (_, id: string) => {
      const x = members.get(id) ?? formerOf(k, id);
      return `@${x ? shownName(formerly(x)) : "someone"}`;
    });
  const files = m.attachments.length;
  // Nothing takes a notification back once the system has ended the app, so
  // what is to disappear isn't shown in one.
  const body = !notify.text || m.disappearsAfter
    ? mention
      ? "Mentioned you"
      : answer
        ? "Answered in a thread"
        : "New message"
    : text.slice(0, 200) || (files ? `Sent ${files === 1 ? "a file" : `${files} files`}` : "New message");
  postMessage({ type: "notify", title: heading, body, tag: place, place, conversation, message: m.id });
}

/// Asks for the wake of `place` as soon as its server would grant one: at
/// the sign-in, or when the log lists this device, after a join, a founding
/// or a link. Keeps the place's name up to date from then on.
function wakeDue(place: string, k: Keeper, conversation: boolean) {
  const named = k.wakeName !== undefined && k.wakeName !== wakeNameOf(place, k, conversation);
  // Once the events at hand are dealt with, as it goes through the session.
  if (k.wakeAsked === "due" || named) queueMicrotask(() => void wake(place, k, conversation));
}

/// Signed in: the wake is to be asked for.
function wakeAgain(k: Keeper) {
  k.wakeAsked = "due";
  k.wakeTries = 0;
}

/// The server of `place` refused this device's wake: for good, or `again`,
/// as a move there hasn't landed yet, which takes seconds. Then it is asked
/// again after 1 s, 2 s and so on, for about two minutes.
function wakeFailed(place: string, k: Keeper, conversation: boolean, again: boolean) {
  k.wakeAsked = "failed";
  const tries = (k.wakeTries = (k.wakeTries ?? 0) + 1);
  if (!again || tries > WAKE_TRIES) {
    wakeRefused.add(place);
    return;
  }
  setTimeout(
    () => {
      if (k.wakeAsked === "failed") void wake(place, k, conversation);
    },
    1000 * 2 ** (tries - 1),
  );
}

const WAKE_TRIES = 7;

/// Gives the server of `place` (a community's host or a conversation's
/// key) this device's wake at its level, once push is on; with
/// notifications off or the level "none", takes it away. Asks once per
/// sign-in and level. A token is made once per place and kept, so a
/// reconnection renews the same one.
async function wake(place: string, k: Keeper, conversation: boolean) {
  const notify = saved?.notify;
  const session = k.session;
  if (!notify || !saved?.token || !session?.lists_this_device()) return;
  const level = !notify.on || !notify.push?.on ? "none" : levelOf(place, conversation);
  const asks = k.wakeAsked !== undefined && k.wakeAsked !== level;
  if (asks) k.wakeAsked = level;
  if (level === "none") {
    wakeRefused.delete(place);
    if (!asks || !notify.tokens[place]) return;
    session.set_wake("", "none", Date.now());
  } else {
    if (!notify.tokens[place]) {
      // The first to ask makes the token.
      if (!asks) return;
      const r = await authed(saved.token, "POST", "/v1/push/tokens").catch(() => null);
      if (!r?.ok) {
        if (k.wakeAsked === level) k.wakeAsked = "failed";
        return;
      }
      const made = (await r.json()) as { id: string; token: string };
      notify.tokens[place] ??= made.token;
      void persist();
    }
    // The account or the place went meanwhile, and what names it with it.
    if (!saved || !notify.tokens[place]) return;
    const token = notify.tokens[place];
    await nameToken(token, place, k, conversation);
    if (!asks || k.session !== session || k.wakeAsked !== level) return;
    // The notice shows only the latest answer.
    wakeRefused.delete(place);
    session.set_wake(token, level, Date.now());
  }
  const c = allConns().find((c) => c === k);
  if (c) after(c);
  for (const at of allConns()) for (const s of [...at.spaces.values()]) if (s === k) afterSpace(at, s);
}

/// What a push from `place` calls it.
function wakeNameOf(place: string, k: Keeper, conversation: boolean): string {
  if (!conversation) return k.screen.view?.community?.name ?? serverName(place);
  const entry = saved?.conversations.find((e) => e.conversation === place);
  return entry ? title(entry, findSpace(place)) : "a conversation";
}

/// What a push calls the place `token` is for.
const pushId = (token: string) => b64(unb64(token).slice(0, 8));

/// What a push with `token`'s id shows: the place's name, kept where the
/// service worker reads it (it has no other way to know). Where the person
/// hides what notifications say, or the app is locked and message text is
/// off, no name is kept, so a locked phone shows none.
async function nameToken(token: string, place: string, k: Keeper, conversation: boolean) {
  const name = (k.wakeName = wakeNameOf(place, k, conversation));
  const hidden = hidesNames();
  const id = pushId(token);
  // While a mute lasts, the service worker shows its pushes without a sound.
  const until = placesNow().get(place)?.until ?? null;
  await changePushNames((names) => names.put({ id, name: hidden ? null : name, place, conversation, until })).catch(() => {});
}

/// Whether the account shares a community or a group with the person `hex`, as
/// far as this device knows. A request of anyone else stays with the home,
/// unseen, while strangers may not ask: it shows once they may, or once they
/// are met.
function isMet(hex: string): boolean {
  const views = allConns().flatMap((c) => [c.screen.view, ...[...c.spaces.values()].map((s) => s.screen.view)]);
  return views.some((v) => v?.member && v.community?.members.some((m) => !m.former && (m.identity === hex || m.id === hex)));
}

/// Whether no name may be kept for the service worker.
const hidesNames = () => strict("hidePush") || (!!store?.isLockSet() && !saved?.notify?.text);

/// Takes the names out of what is kept for the service worker, also of places
/// that aren't connected now, which `nameToken` comes to only later.
function forgetNames() {
  void changePushNames((names) => {
    const rows = names.openCursor();
    rows.onsuccess = () => {
      const row = rows.result;
      if (!row) return;
      const kept = row.value as { name?: string | null };
      if (kept.name) row.update({ ...kept, name: null });
      row.continue();
    };
  }).catch((error: unknown) => console.error("moose: the names push notifications show weren't deleted:", error));
}

/// Places whose server refused this device's latest wake (an older
/// server, say): they push nothing, and Settings says so.
const wakeRefused = new Set<string>();

function refusedNames(): string[] {
  return [...wakeRefused].map((place) => {
    const entry = saved?.conversations.find((e) => e.conversation === place);
    if (entry) return title(entry, findSpace(place));
    return conns.get(place)?.screen.view?.community?.name ?? serverName(place);
  });
}

/// Every place's wake, again: after a change of settings or of push.
function wakeAll() {
  if (hidesNames() && Object.keys(saved?.notify?.tokens ?? {}).length > 0) forgetNames();
  for (const c of allConns()) {
    void wake(c.host, c.community ?? c, false);
    for (const s of c.spaces.values()) if (s.of === null) void wake(s.key, s, true);
  }
}

// -- Files ----------------------------------------------------------------------

/// A file as a message carries it, with what fetches and opens it.
/// paddedSize: what the file was padded to before sealing, absent or 0 for one
/// sent unpadded.
type ArrivedFile = FileInfo & { readSecret: string; key: string; paddedSize?: number; width?: number; height?: number };

/// What the page is told of a file. The size its sender's app gave is read
/// here, once, as the room to keep for it.
function shownFile(a: Pick<ArrivedFile, "blob" | "name" | "type" | "size" | "room" | "width" | "height">): FileInfo {
  const room = a.room ?? roomFor(a.width, a.height);
  return { blob: a.blob, name: legible(a.name), type: a.type, size: a.size, ...(room ? { room } : {}) };
}

/// The secrets of each file messages shown carry, by blob; they stay in
/// this worker, and the page names a file by its blob alone.
const fileSecrets = new FileSecrets();

/// Messages on their way and what they were made of, by their key, to send
/// them once more when they fail. `files` is null for one that had some which
/// can't be had any more: only their names were kept.
const outgoing = new Map<string, { request: SendRequest; where: string; files: Upload[] | null }>();

/// Messages not sent, or not yet, as this device keeps them.
const unsent = new Map<string, KeptUnsent>();

type SendRequest = Extract<Request, { op: "send" }>;

/// Keeps a message until it arrives or is removed: as one this tab sends,
/// or as not sent where `pending` says so.
function keepUnsent(where: string, pending: PendingMessage, { files: _, draft, ...request }: SendRequest) {
  const files = keptFiles(pending);
  const kept: KeptUnsent = { where, pending: { ...pending }, request, ...(files ? { files } : {}), ...(pending.failed ? {} : { tab: TAB }) };
  unsent.set(pending.key, kept);
  along.unsent[pending.key] = kept;
  if (draft) {
    typed.delete(draft);
    along.drafts[draft] = null;
  }
  // One that isn't sent has nobody else who holds its words: whoever sees
  // that, and closes the app, finds it again.
  if (pending.failed) showOnceKept(Promise.resolve().then(keepNow));
  else keepSoon();
}

/// The files of message `p` as they are kept with it, once its server has all
/// of them; null while it hasn't, and for one without.
function keptFiles(p: PendingMessage): StoredFile[] | null {
  const files = filesOf(p.key);
  if (p.filesGone || files.length === 0 || files.length < p.files.length || !files.every(there)) return null;
  return files.map((u) => ({
    id: u.id,
    name: u.name,
    type: u.type,
    size: u.size,
    ...(u.pixels ? { pixels: u.pixels } : {}),
    blob: u.blob!,
    key: u.key,
    secret: u.secret,
    ...(u.attachSecret ? { attachSecret: u.attachSecret } : {}),
    clean: u.clean,
    ...(u.hidden ? { hidden: u.hidden } : {}),
    ...(u.asIs ? { asIs: true } : {}),
    ...(u.song ? { song: true } : {}),
    uploadedAt: u.uploadedAt!,
  }));
}

/// The files kept with message `key`, to go with it once more.
function filesBack(key: string, { where, pending, files }: KeptUnsent): Upload[] | null {
  if (pending.files.length === 0 && !pending.filesGone) return [];
  if (!files || pending.filesGone) return null;
  return files.map((f) => fromServer(where, pending.channel, pending.thread, key, f));
}

/// Keeps what became of what went, or was to go, as `sendId`.
function became(sendId: string, how: Gone) {
  gone.set(sendId, how);
  along.gone[sendId] = how;
  along.waits[sendId] = null;
  keepSoon();
}

/// Keeps what the engine at `place` says of the texts it is to send, in the
/// write its sending waits for.
function keepWaits(place: string, texts: Uint8Array[]) {
  for (const text of texts) {
    const its = queuedText(text);
    if (!its) continue;
    const id = b64(its.sendId);
    if (its.done) {
      along.waits[id] = null;
      continue;
    }
    const message = [...unsent].find(([, kept]) => kept.request.sendId === id)?.[0];
    const edit = message === undefined ? [...keptEdits].find(([, kept]) => kept.sendId === id)?.[0] : undefined;
    along.waits[id] = { place, tab: TAB, text: b64(text), ...(message !== undefined && { message }), ...(edit !== undefined && { edit }) };
  }
}

/// Forgets what was kept of message `key`: it arrived, or was removed. An
/// arrival is kept in the same write as the engine's own record of it.
function settled(key: string, how: Gone) {
  outgoing.delete(key);
  const kept = unsent.get(key);
  if (!kept) return;
  unsent.delete(key);
  along.unsent[key] = null;
  const id = kept.request.sendId;
  if (id) became(id, how);
  keepSoon();
}

/// What waits at `where` with `ref` had arrived, though not on the screen,
/// where its row or edit would otherwise wait for it for good.
function storedBefore(where: string, { screen }: Keeper, ref: string) {
  const row = screen.pending.find((p) => p.ref === ref);
  if (row) {
    screen.pending = screen.pending.filter((p) => p !== row);
    settled(row.key, "arrived");
  }
  for (const [key, edit] of keptEdits) if (edit.sent === ref && placeOfKey(key) === where) keepEdit(key, null);
}

/// Message `key` was removed before it went: this tab neither shows nor
/// sends it any more, whatever its engine has of it. Its files are given up
/// here, but where `elsewhere` another tab does that, or has them again.
function forgetUnsent(key: string, elsewhere = false) {
  queued.delete(key);
  const kept = unsent.get(key);
  const at = kept && sessionOf(kept.where);
  const id = kept?.request.sendId;
  if (id) owed.delete(id);
  const done = id && at?.session.forget_queued(unb64(id));
  filesOf(key).forEach(elsewhere ? letGoOf : dropUpload);
  if (done) saver.found([{ place: kept.where, text: b64(done) }]);
  if (at) at.screen.pending = at.screen.pending.filter((p) => p.key !== key);
  settled(key, "removed");
  at?.flush();
}

/// Takes back message `key`, which this tab is to send: false where it may be
/// at the server already.
function stopSending(key: string): boolean {
  if (queued.has(key)) {
    forgetUnsent(key);
    return true;
  }
  const kept = unsent.get(key);
  const id = kept?.request.sendId;
  if (!id) return false;
  // What waits for an engine hasn't gone from here.
  if (!owed.has(id)) {
    const done = sessionOf(kept.where)?.session.take_back(unb64(id));
    if (!done) return false;
    saver.found([{ place: kept.where, text: b64(done) }]);
  }
  forgetUnsent(key);
  return true;
}

/// How long the tab that sends a message has to take it back, and how often
/// it is asked: one that ends meanwhile leaves its messages to another.
const TAKES_MS = 1_000;
const TAKES_TIMES = 5;

/// Removes message `key`, on its way still, wherever it is sent from: false
/// where that can't be stopped any more, null where no tab says so.
async function removeUnsent(key: string): Promise<boolean | null> {
  for (let i = 0; i < TAKES_TIMES; i++) {
    const kept = unsent.get(key);
    // Taken away by the tab that had it.
    if (!kept) return true;
    if (kept.pending.failed) {
      // Being tried again here, which stops as it is gone.
      const again = sessionOf(kept.where)?.screen.pending.some((p) => p.key === key && !p.failed);
      if (again || (await claim(key, true))) forgetUnsent(key);
      else drop(key);
      return true;
    }
    if ((kept.tab ?? TAB) === TAB) {
      const done = stopSending(key);
      if (done) unsentChannel.postMessage({ took: key, done } satisfies OfUnsent);
      return done;
    }
    const answer = await new Promise<boolean | null>((resolve) => {
      const heard = (of: string, done: boolean) => {
        if (of === key) end(done);
      };
      const end = (is: boolean | null) => {
        clearTimeout(timer);
        answersTaken.delete(heard);
        resolve(is);
      };
      const timer = setTimeout(() => end(null), TAKES_MS);
      answersTaken.add(heard);
      unsentChannel.postMessage({ takes: key } satisfies OfUnsent);
    });
    if (answer !== null) return answer;
  }
  return null;
}

/// Removes message `key`, on its way still, or throws why it can't be.
async function mustRemove(key: string): Promise<void> {
  const done = await removeUnsent(key);
  push();
  if (done === null) throw new Problem("This message is being sent from another tab of this app, which doesn't answer. Remove it there.");
  if (!done) throw new Problem("This message is being sent already. Once it is there, you can delete it.");
}

/// Takes the row of message `key` away here: another tab has it.
function drop(key: string) {
  queued.delete(key);
  // Those kept with it are the other tab's now.
  const its = new Set(unsent.get(key)?.files?.map((f) => f.blob));
  for (const u of filesOf(key)) (u.blob && its.has(u.blob) ? letGoOf : dropUpload)(u);
  const screen = sessionOf(unsent.get(key)?.where ?? outgoing.get(key)?.where ?? "")?.screen;
  if (screen) screen.pending = screen.pending.filter((p) => p.key !== key);
  unsent.delete(key);
  outgoing.delete(key);
  elsewhere.add(key);
}

/// Messages another tab sent again or removed, which the page here may
/// still show.
const elsewhere = new Set<string>();

/// Takes message `key`, which wasn't sent, for this tab to send again or
/// `remove`, gone from the disk then too; false where another tab has done
/// either since it was shown here.
async function claim(key: string, remove = false): Promise<boolean> {
  const of = me?.identity;
  if (!unsent.has(key) || !store || !of || !KEEP_HISTORY) return true;
  await keepNow();
  // Not stored, as the disk is full: no other tab knows of it.
  if (carried.unsent[key]) return true;
  const taken = await store
    .changeUnsent(of, (all, _drafts, gone, waits) => {
      const kept = all[key];
      if (!kept?.pending.failed) return false;
      if (kept.request.sendId) delete waits[kept.request.sendId];
      if (remove) {
        delete all[key];
        // An account another tab saved may still send it.
        if (kept.request.sendId) gone[kept.request.sendId] = "removed";
      } else all[key] = { ...kept, pending: { ...kept.pending, failed: false }, tab: TAB };
      return true;
    })
    .catch((error: unknown) => {
      console.error("moose: a message not sent wasn't found in what is kept:", error);
      return true;
    });
  // The keys changed meanwhile: it is kept under the new ones.
  if (taken === null && me?.identity !== of) return claim(key, remove);
  if (taken !== false) unsentChannel.postMessage(key);
  return taken !== false;
}

/// The server stores a text once, however often it comes, for as long as it
/// holds the message, and for 180 days after that was deleted. Ten days
/// before those can be over since one was written (`at`), it isn't sent by
/// itself where its answer never came: deleted meanwhile, it would come back.
/// The same goes for an edit, stored as a message is.
const KNOWN_AGAIN_SECONDS = 170 * 86_400;
const waitedLong = (at: number) => Date.now() / 1000 - at > KNOWN_AGAIN_SECONDS;

/// Tabs whose end is waited for, for what they were sending.
const watched = new Set<string>();

function watch(tab: string) {
  if (watched.has(tab)) return;
  watched.add(tab);
  void navigator.locks
    .request(tabLock(tab), () => undefined)
    .then(() => ended(tab))
    .catch((error: unknown) => {
      console.error("moose: messages of another tab not looked at:", error);
      watched.delete(tab);
      endedEarly.add(tab);
      againLater ??= setTimeout(lookAgain, LOOK_AGAIN_MS);
    });
}

/// Tabs that ended before this one had started, or whose messages couldn't be
/// looked at yet, as on a full disk: they are gone through again once this
/// has started, storing works, or some time went by.
const endedEarly = new Set<string>();
let againLater: ReturnType<typeof setTimeout> | null = null;
const LOOK_AGAIN_MS = 20_000;

function lookAgain() {
  if (againLater) clearTimeout(againLater);
  againLater = null;
  for (const tab of [...endedEarly]) {
    endedEarly.delete(tab);
    watch(tab);
  }
}

/// Watches every other tab, those that start later too, once this one has
/// started: `waits` is what the device kept to be sent as it did.
async function watchTabs(waits: Record<string, Waits>) {
  lookAgain();
  for (const { tab } of Object.values(waits)) if (tab !== TAB) watch(tab);
  // Whichever of two tabs looks first, the other finds it or is told of it.
  await running;
  editsChannel.postMessage({ tab: TAB, keys: [] });
  const { held = [] } = await navigator.locks.query();
  for (const { name } of held) if (name?.startsWith(tabLock("")) && name !== tabLock(TAB)) watch(name.slice(tabLock("").length));
}

/// What this tab took over for a place that has no engine yet, by send id.
const owed = new Map<string, Waits>();

/// Gives `session`, the engine at `place`, what this tab took over for it.
/// The server stores a text sent before only once, by its send id.
function takeUp(place: string, session: Session) {
  for (const [id, { place: at, text, message, edit }] of [...owed]) {
    if (at !== place) continue;
    owed.delete(id);
    const row = message === undefined ? undefined : unsent.get(message);
    const lists = Object.values(placeKnown(place)?.screen.messages ?? {});
    const shown = !!row?.pending.ref && lists.some((list) => list.some((m) => m.ref === row.pending.ref));
    try {
      if (!shown && session.take_over(unb64(text), Date.now())) continue;
    } catch (error) {
      console.error("moose: what another tab was sending couldn't be taken over:", error);
      along.waits[id] = null;
      if (row) keepUnsent(row.where, { ...row.pending, failed: true }, row.request);
      const its = edit === undefined ? undefined : keptEdits.get(edit);
      if (its) keepEdit(edit!, notSent(its));
      continue;
    }
    // It arrived.
    if (message !== undefined) settled(message, "arrived");
    if (edit !== undefined) keepEdit(edit, null);
    became(id, "arrived");
  }
}

/// A tab has closed: this one goes on with what it was still sending, unless
/// another tab does. What can't be told to be the same message again wasn't
/// sent.
async function ended(tab: string) {
  watched.delete(tab);
  const of = me?.identity;
  if (!store || !of || !opened) {
    endedEarly.add(tab);
    return;
  }
  await keepNow();
  const taken = new Map<string, Waits>();
  const waiting = new Set<string>();
  const edits = [...keptEdits].flatMap(([key, edit]) => (edit.tab === tab ? [key] : []));
  const left = await store.changeUnsent(of, (all, drafts, gone, waits) => {
    for (const [id, its] of Object.entries(waits)) {
      if (its.tab !== tab) continue;
      // Given up, made again or gone since, it isn't sent.
      const still = (kept: { tab?: string } | undefined, sendId: string | undefined) => kept?.tab === tab && sendId === id;
      const row = its.message === undefined ? null : all[its.message];
      const edit = its.edit === undefined ? null : (drafts[its.edit] as KeptEdit | undefined);
      const goes =
        !!(saved?.servers[its.place] ?? saved?.spaces[its.place]) &&
        !gone[id] &&
        (row === null || (!!row && !row.pending.failed && !waitedLong(row.pending.at) && still(row, row.request.sendId))) &&
        (edit === null || (still(edit, edit?.sendId) && !waitedLong(queuedText(unb64(its.text))?.at ?? Infinity) && !arrivedHere(its.edit!, edit?.sent) && !editedGone(placeOfKey(its.edit!), its.edit!, edit!.ref)));
      if (!goes) {
        delete waits[id];
        continue;
      }
      const mine = { ...its, tab: TAB };
      waits[id] = mine;
      taken.set(id, mine);
    }
    for (const [key, kept] of Object.entries(all)) {
      if (kept.tab !== tab) continue;
      // One that waited there goes on waiting here. Files that were still to
      // be uploaded are gone with that tab.
      const waits = !kept.pending.failed && !!kept.pending.waits && (kept.pending.files.length === 0 || !!kept.files);
      if (waits) waiting.add(key);
      all[key] = waits || taken.has(kept.request.sendId ?? "") ? { ...kept, tab: TAB } : failed(kept);
    }
    for (const [key, edit] of Object.entries(drafts)) {
      if (edit.tab !== tab) continue;
      edits.push(key);
      if (arrivedHere(key, edit.sent)) {
        delete drafts[key];
        if (edit.sendId) became(edit.sendId, "arrived");
      } else drafts[key] = taken.has(edit.sendId ?? "") ? { ...edit, tab: TAB } : notSent(edit as KeptEdit);
    }
    return { unsent: all, drafts };
  });
  // The keys changed meanwhile, which gave up what it was sending
  // (`takeNewKeys`).
  if (!left || me?.identity !== of) return;
  const { unsent: now, drafts } = left;
  const places = new Set<string>();
  for (const [id, its] of taken) {
    owed.set(id, its);
    places.add(its.place);
    if (its.message !== undefined) unsent.set(its.message, now[its.message]);
    if (its.edit !== undefined) keptEdits.set(its.edit, drafts[its.edit] as KeptEdit);
  }
  const open = [...places].flatMap((place) => sessionOf(place) ?? []);
  for (const place of places) {
    const at = sessionOf(place);
    if (at) takeUp(place, at.session);
  }
  // As that left them: some had arrived.
  for (const { message, edit } of taken.values()) {
    if (message !== undefined) {
      const kept = unsent.get(message);
      if (kept) now[message] = kept;
      else delete now[message];
    }
    if (edit !== undefined) {
      const kept = keptEdits.get(edit);
      if (kept) drafts[edit] = kept;
      else delete drafts[edit];
    }
  }
  editsLeft([...new Set(edits)], drafts);
  for (const [key, was] of [...unsent]) {
    if (was.tab !== tab) continue;
    const kept = now[key];
    if (!kept) {
      drop(key);
      continue;
    }
    unsent.set(key, kept);
    const here = sessionOf(kept.where);
    const row = here?.screen.pending.find((p) => p.key === key);
    const sent = outgoing.get(key);
    // This tab's engine has it too: it goes on from here.
    if (here && row && sent && kept.pending.failed && queuedIn(here.session).some((u) => u.ref === row.ref)) {
      keepUnsent(kept.where, row, sent.request);
      continue;
    }
    if (row) {
      row.failed = kept.pending.failed;
      const files = filesBack(key, kept);
      outgoing.set(key, { request: kept.request, where: kept.where, files });
      if (!files) row.filesGone = true;
    }
    if (row && waiting.has(key)) {
      row.waits = {};
      queued.add(key);
    }
    if (kept.tab) watch(kept.tab);
  }
  // Those this tab never showed, as they were written in the other.
  const mine = new Set([...taken.values()].map(({ message }) => message).concat([...waiting]));
  for (const [key, kept] of Object.entries(now)) {
    if (!mine.has(key) && (kept.tab || !kept.pending.failed || unsent.has(key) || along.unsent[key] === null)) continue;
    unsent.set(key, kept);
    elsewhere.delete(key);
    const screen = sessionOf(kept.where)?.screen;
    if (!screen || screen.pending.some((p) => p.key === key || (p.ref && p.ref === kept.pending.ref))) continue;
    const { ref } = kept.pending;
    if (ref && Object.values(placeKnown(kept.where)?.screen.messages ?? {}).some((list) => list.some((m) => m.ref === ref))) settled(key, "arrived");
    else screen.pending = [...screen.pending, keptRow(key, kept)].sort((a, b) => a.at - b.at);
  }
  push();
  for (const at of open) at.flush();
}

/// The row of a message kept on the device that this tab didn't write.
function keptRow(key: string, kept: KeptUnsent): PendingMessage {
  const { where, pending, request, tab } = kept;
  const back = filesBack(key, kept);
  // Its server has none that old.
  const files = pending.failed && back?.some(tooOld) ? null : back;
  outgoing.set(key, { request, where, files });
  // On its way still in another tab, it may only not be uploaded yet.
  const row = { ...pending, ...(files || (tab && !pending.failed) ? {} : { filesGone: true as const }) };
  // What it waits for in another tab isn't known here.
  if (tab !== TAB) delete row.waits;
  if (row.waits && !row.failed) queued.add(key);
  return row;
}

/// Whether the edit with ref `sent`, kept under `key`, is among the messages
/// this tab was given.
function arrivedHere(key: string, sent: string | undefined): boolean {
  const lists = Object.values(placeKnown(placeOfKey(key))?.screen.messages ?? {});
  return !!sent && lists.some((list) => list.some((m) => m.ref === sent));
}

function failed({ tab: _, ...kept }: KeptUnsent): KeptUnsent {
  const { waits: __, ...pending } = kept.pending;
  return { ...kept, pending: { ...pending, failed: true } };
}

/// The row of a message the engine has, and what it would be sent again
/// with, for one written before the app was last closed.
function rowOf(where: string, u: Unsent): PendingMessage {
  const key = [...unsent.values()].find((k) => k.pending.ref === u.ref)?.pending.key ?? u.ref;
  const row: PendingMessage = {
    key,
    ref: u.ref,
    channel: u.channel,
    ...(u.thread ? { thread: u.thread.id } : {}),
    ...(u.title ? { title: u.title } : {}),
    text: u.text,
    at: u.queuedAt || Math.floor(Date.now() / 1000),
    files: u.attachments.map((a) => {
      const { blob: _, ...file } = shownFile(a);
      return file;
    }),
    ...(u.replyTo !== null ? { replyTo: u.replyTo } : {}),
    ...(u.emoji.length ? { emoji: u.emoji } : {}),
    ...(u.previews.length ? { previews: u.previews } : {}),
    failed: false,
  };
  const request: SendRequest = {
    op: "send",
    key,
    channel: u.channel,
    ...(where.includes("/") ? { conversation: where } : {}),
    text: u.text,
    ...(u.thread ? { thread: u.thread } : {}),
    ...(u.title ? { title: u.title } : {}),
    ...(u.replyTo !== null && u.targetRef ? { replyTo: { id: u.replyTo, ref: u.targetRef } } : {}),
    ...(u.emoji.length ? { emoji: u.emoji } : {}),
    ...(u.previews.length ? { previews: u.previews } : {}),
    sendId: u.sendId,
    disappearsAfter: u.disappearsAfter,
  };
  const kept = unsent.get(row.key);
  const files = (kept?.files && filesBack(row.key, kept)) || u.attachments.map((a) => placed(where, u, row.key, a));
  outgoing.set(row.key, { request, where, files });
  return row;
}

/// Marks the message the engine gave up as not sent. Those behind it still
/// go. One that is shown had arrived, its answer lost.
function sendFailed(where: string, screen: Pick<Screen, "pending" | "messages">, u: Unsent) {
  if (screen.messages[u.channel]?.some((m) => m.ref === u.ref)) return;
  let row = screen.pending.find((p) => p.ref === u.ref);
  if (!row) screen.pending.push((row = rowOf(where, u)));
  row.failed = true;
  const sent = outgoing.get(row.key);
  if (!sent) return;
  if (u.filesMissing) {
    if (sent.files?.every((f) => f.bytes)) sent.files = sent.files.map(instead);
    else lose(row, sent);
  } else if (!sent.files) {
    sent.files = u.attachments.map((a) => placed(where, u, row.key, a));
    delete row.filesGone;
  }
  keepUnsent(where, row, sent.request);
}

/// The files of `row` can't be had any more: they have to be chosen again.
function lose(row: PendingMessage, sent: { files: Upload[] | null }) {
  filesOf(row.key).forEach(dropUpload);
  sent.files = null;
  row.filesGone = true;
}

/// Has a message wait here that the engine gave back for slow mode alone (one
/// of an earlier run, or written on another device too, may be sent too soon),
/// or as its server has its files no longer, which are uploaded once more.
/// Those behind it still wait their turn. Answers false for any other.
function waitsAgain(where: string, screen: Pick<Screen, "pending" | "messages">, u: Unsent): boolean {
  const known = outgoing.get(screen.pending.find((p) => p.ref === u.ref)?.key ?? "");
  const again = !!u.filesMissing && !!known?.files?.length && known.files.every((f) => f.bytes && !f.again);
  if (!u.wait && !again) return false;
  if (screen.messages[u.channel]?.some((m) => m.ref === u.ref)) return true;
  const row = screen.pending.find((p) => p.ref === u.ref) ?? rowOf(where, u);
  const sent = outgoing.get(row.key);
  if (!sent) return true;
  sent.files ??= u.attachments.map((a) => placed(where, u, row.key, a));
  if (again) sent.files = sent.files.map((f) => ({ ...instead(f), again: true as const }));
  for (const file of sent.files) {
    file.message = row.key;
    uploads.set(file.id, file);
  }
  if (again) for (const file of sent.files) void upload(file);
  row.failed = false;
  delete row.filesGone;
  // It goes before all that no engine had yet.
  const rest = screen.pending.filter((p) => p !== row);
  const next = rest.findIndex((p) => p.channel === row.channel && bySlowMode(p) && !outgoing.get(p.key)?.request.sendId);
  screen.pending = next < 0 ? [...rest, row] : [...rest.slice(0, next), row, ...rest.slice(next)];
  row.waits = waitsFor(row, { ...sent, files: sent.files }) ?? { until: Date.now() + 1000 * (u.wait ?? 0) };
  queued.add(row.key);
  keepUnsent(where, row, sent.request);
  unstored.set(row.key, unsent.get(row.key)!);
  wakeFor(row.waits);
  return true;
}

/// Whether `p` waits for slow mode alone.
const bySlowMode = (p: PendingMessage) => !p.failed && !!p.waits && !p.waits.files && !p.waits.stuck;

/// File `a` of a message `u` that comes back, of which nothing else was kept.
/// Whether its hidden data was taken out isn't known: it counts as left in.
function placed(where: string, u: Unsent, key: string, a: Unsent["attachments"][number]): Upload {
  return fromServer(where, u.channel, u.thread?.id, key, {
    id: crypto.randomUUID(),
    name: a.name,
    type: a.type,
    size: a.size,
    ...(a.width && a.height ? { pixels: { width: a.width, height: a.height } } : {}),
    blob: a.blob,
    key: a.key,
    secret: a.readSecret,
    ...(a.attachSecret ? { attachSecret: a.attachSecret } : {}),
    clean: false,
    hidden: "goes",
    uploadedAt: u.queuedAt ? 1000 * u.queuedAt : Date.now(),
  });
}

/// A file that its server has and this device no longer.
function fromServer(where: string, channel: number, root: number | undefined, message: string, file: StoredFile): Upload {
  const total = sealedSize(file.size);
  return {
    ...file,
    where,
    channel,
    ...(root !== undefined ? { root } : {}),
    message,
    bytes: null,
    batch: "",
    nth: uploadsBegun++,
    known: true,
    readHash: "",
    sent: total,
    total,
    put: null,
  };
}

const queuedIn = (session: Session) => JSON.parse(session.queued()) as Unsent[];

/// Shows the messages not sent at `where`, as `session` starts: those it
/// still sends, those another tab does, and those given up until now. One
/// nobody sends any more won't go: the engine lost it, made anew or with the
/// account another tab saved over this one's.
function showUnsent(where: string, screen: { pending: PendingMessage[] }, session: Session) {
  const was = screen.pending;
  const rows = queuedIn(session).map((u) => {
    const row = was.find((p) => p.ref === u.ref) ?? rowOf(where, u);
    row.failed = false;
    // Where another tab sends it, it says so until that one ends (`ended`).
    const tab = unsent.get(row.key)?.tab;
    if (!tab) keepUnsent(where, row, outgoing.get(row.key)!.request);
    else if (tab !== TAB) watch(tab);
    return row;
  });
  for (const p of was) {
    if (rows.includes(p)) continue;
    const sent = outgoing.get(p.key);
    if (p.ref && !p.failed && sent && (unsent.get(p.key)?.tab ?? TAB) === TAB) {
      p.failed = true;
      keepUnsent(where, p, sent.request);
    }
    rows.push(p);
  }
  for (const [key, kept] of unsent) {
    if (kept.where !== where || rows.some((p) => p.key === key || (p.ref && p.ref === kept.pending.ref))) continue;
    rows.push(keptRow(key, kept));
    if (kept.tab && kept.tab !== TAB) watch(kept.tab);
  }
  screen.pending = rows.sort((a, b) => a.at - b.at);
}

/// Messages of this tab that wait here (`PendingMessage.waits`), by key.
const queued = new Set<string>();
let slowTimer: ReturnType<typeof setTimeout> | null = null;
/// When it goes off (Unix ms).
let slowAt = 0;

/// The uploads that go with message `key`.
function filesOf(key: string): Upload[] {
  const its = outgoing.get(key)?.files ?? [];
  return [...its, ...[...uploads.values()].filter((u) => u.message === key && !its.some((o) => o.id === u.id))];
}

/// Whether all of `u` is at its server, which it goes from.
const there = (u: Upload) => !!u.blob && u.sent >= u.total && !u.put;

/// Throws while the person hasn't said that they trust who is at `where`.
function mustBeSure(where: string) {
  const held = where.includes("/") ? keyChangeIn(where) : null;
  if (held?.hold) throw new Problem(`${held.name}'s safety number changed. Read the notice above before you send.`);
}

/// Sends message `key`, whose row is `row`, or has it wait here for what it
/// needs first. Throws where it can't go.
function enqueueMessage(row: PendingMessage, key: string) {
  const sent = outgoing.get(key)!;
  for (const u of sent.files ?? []) {
    u.message = key;
    uploads.set(u.id, u);
  }
  if (sent.files) renewUploads(sent.files);
  const waits = waitsFor(row, sent);
  if (!waits) return toEngine(row, sent);
  row.waits = waits;
  queued.add(key);
  keepUnsent(sent.where, row, sent.request);
  // Kept in its place now: what is typed since is another.
  delete sent.request.draft;
  unstored.set(key, unsent.get(key)!);
  wakeFor(waits);
}

function toEngine(row: PendingMessage, { request, where, files }: { request: SendRequest; where: string; files: Upload[] | null }) {
  delete row.waits;
  row.files = files!.map(unplaced);
  deliverMessage(row, request, where, files!);
  for (const u of files!) uploads.delete(u.id);
}

/// What a message waits for before the engine can have it, null for nothing.
function waitsFor(row: PendingMessage, { request, where, files }: { request: SendRequest; where: string; files: Upload[] | null }): PendingMessage["waits"] | null {
  const stuck = files!.filter((u) => u.hidden === "stuck" && u.clean).map(({ id, name }) => ({ id, name }));
  if (stuck.length) return { stuck };
  if (!files!.every(there)) {
    return { files: { sent: files!.reduce((sum, u) => sum + u.sent, 0), total: files!.reduce((sum, u) => sum + u.total, 0) } };
  }
  const channel = placeKnown(where)?.screen.view?.community?.channels.find((c) => c.id === request.channel);
  const at = sessionOf(where);
  if (!at) return null;
  const now = Date.now();
  const until = now + 1000 * at.session.slow_wait(request.channel, now);
  if (until === now && !channel?.slowmode) return null;
  // The server counts from when it stored the last one, so each goes once the
  // one before it is there, in the order they were written.
  const { pending } = at.screen;
  const place = pending.indexOf(row);
  const before = pending.some((p, i) => p !== row && p.channel === row.channel && !p.failed && (!p.waits || (bySlowMode(p) && (place < 0 || i < place))));
  if (before && !channel?.slowmodeExempt) return {};
  if (until === now) return null;
  // The same time, told in whole seconds, stays the same.
  return { until: row.waits?.until && Math.abs(row.waits.until - until) < 1500 ? row.waits.until : until };
}

/// The longest until what waits for slow mode is looked at again: a clock set
/// anew, here or at the server, may end a wait at once.
const SLOW_LOOK_MS = 3600_000;

/// Looks again once slow mode is over where it ends first; all others are
/// looked at then, and wake it anew.
function wakeFor(waits: PendingMessage["waits"]) {
  if (!waits?.until) return;
  const at = Math.min(Math.max(Date.now() + 500, waits.until), Date.now() + SLOW_LOOK_MS);
  if (slowTimer) {
    if (slowAt <= at) return;
    clearTimeout(slowTimer);
  }
  slowAt = at;
  slowTimer = setTimeout(() => {
    slowTimer = null;
    push();
  }, at - Date.now());
}

/// How long a file uploaded can wait for its message: a server takes none
/// that is 23 hours old (crates/server/src/media.rs).
const UPLOADED_FOR_MS = 22 * 3600_000;

const tooOld = (u: Upload) => there(u) && Date.now() - (u.uploadedAt ?? Date.now()) >= UPLOADED_FOR_MS;

/// Uploads anew those of `files` that waited too long. Throws where one isn't
/// on this device any more.
function renewUploads(files: Upload[]) {
  if (files.some((u) => tooOld(u) && !u.bytes)) throw new FilesGone("A message wasn't sent: it waited so long that its files have to be chosen again.");
  for (const u of files) {
    if (!tooOld(u)) continue;
    removeBlob(u);
    Object.assign(u, { blob: null, sent: 0, waits: true });
    void upload(u);
  }
}

/// Files of a message can't be had any more.
class FilesGone extends Problem {
  constructor(message: string) {
    super(message, FILES_GONE);
  }
}

/// The words of `row`, which has no place here any more, and what its files
/// were called, for the page to show as it does those of a deleted channel
/// (MachineNotices.tsx). Answers what they are kept as.
function leaveWords(where: string, row: PendingMessage): Record<string, Draft> {
  const text = unsentWords(row);
  if (!text && !row.title) return {};
  const drafts = { [`${where}\u0000${row.channel}\u0000unsent ${row.key}`]: { text, ...(row.title ? { title: row.title } : {}) } };
  postMessage({ type: "drafts", drafts } satisfies Push);
  return drafts;
}

/// Sends those that waited here and don't have to any more. One that can't go
/// by now is given back with the reason: nobody may be at its channel.
function sendWaiting() {
  for (const key of [...queued]) {
    const sent = outgoing.get(key);
    const at = sent && sessionOf(sent.where);
    // Its place isn't open yet.
    if (sent && !at && unsent.has(key)) continue;
    const row = at?.screen.pending.find((p) => p.key === key);
    if (!sent?.files || !row || row.failed) {
      queued.delete(key);
      if (!row) filesOf(key).forEach(dropUpload);
      continue;
    }
    try {
      const { request, where, files } = sent;
      const view = placeKnown(where)?.screen.view;
      const c = conns.get(where);
      const out = c && outOf(c);
      if (out && out !== "never" && out !== "waiting") {
        // Nobody may ever look there again, so it is said wherever they are.
        void keepDrafts(leaveWords(where, row));
        forgetUnsent(key);
        continue;
      }
      if (!c && view?.removed) throw new Problem("A message wasn't sent: you were removed from this conversation.");
      mustBeSure(where);
      const community = view?.community;
      const channel = community?.channels.find((c) => c.id === request.channel);
      if (community && !channel && !request.conversation) throw new Problem("A message wasn't sent: its channel is gone.");
      if (channel?.canSend === false) throw new Problem("A message wasn't sent: you can't write there any more.");
      if (channel?.canAttach === false && files.length) throw new Problem("A message wasn't sent: you can't attach files there any more.");
      renewUploads(files);
      const waits = waitsFor(row, sent);
      if (waits) {
        row.waits = waits;
        // Uploaded by now, or being uploaded anew.
        const at = (list: { blob: string | null }[] | null | undefined) => (list ?? []).map((f) => f.blob).join();
        if (at(unsent.get(key)?.files) !== at(keptFiles(row))) keepUnsent(where, row, request);
        wakeFor(waits);
        continue;
      }
      queued.delete(key);
      // It goes after all that went since it was written.
      const { screen } = at!;
      screen.pending = [...screen.pending.filter((p) => p !== row), row];
      toEngine(row, sent);
    } catch (e) {
      notGoing(key, e);
    }
  }
}

/// Message `key`, which waited here, isn't sent for `error`. What its server
/// has of its files stays for another try, or for the person to take it back.
function notGoing(key: string, error: unknown) {
  const why = error instanceof Error ? error.message : String(error);
  queued.delete(key);
  const sent = outgoing.get(key);
  const screen = sent && sessionOf(sent.where)?.screen;
  const row = screen?.pending.find((p) => p.key === key);
  if (!row) return filesOf(key).forEach(dropUpload);
  delete row.waits;
  row.failed = true;
  if (error instanceof FilesGone) lose(row, sent!);
  else if (sent!.files) sent!.files = settledFiles(sent!.files);
  keepUnsent(sent!.where, row, sent!.request);
  screen!.notice = why;
}

/// `files` of a message that isn't on its way any more: those not at the server
/// yet are given up, to begin anew with the next try.
function settledFiles(files: Upload[]): Upload[] {
  return files.map((u) => {
    if (there(u)) {
      letGoOf(u);
      return u;
    }
    dropUpload(u);
    return u.bytes ? anew(u) : u;
  });
}

/// `u` from what was chosen: its hidden data may not have been taken out yet.
const anew = (u: Upload): Upload => ({
  ...newUpload(u.where, u.channel, u.root, u.bytes!.chosen, u.pixels, u.clean),
  ...(u.message ? { message: u.message } : {}),
  ...(u.asIs ? { asIs: true } : {}),
});

/// Hands a message to the engine, its files uploaded.
function deliverMessage(pending: PendingMessage, request: SendRequest, where: string, files: Upload[]) {
  const target = sessionOf(where);
  if (!target) throw new Problem("Not connected yet.");
  const k = placeKnown(where);
  if (k && request.thread) {
    const { id, hash } = request.thread;
    mustBeSettled(k, request.channel, id);
    // Written before a failover: no one would find it under another message.
    const root = k.screen.messages[request.channel]?.find((m) => m.id === id);
    if (root?.hash && root.hash !== hash) throw new Problem("The message this thread is under is no longer on the server. Send this in the channel instead.");
  }
  if (k && request.replyTo) {
    const { id, ref } = request.replyTo;
    mustBeSettled(k, request.channel, id);
    // Written before a failover, it may name one by a number that isn't its
    // own any more, or that went with the server before.
    const list = k.screen.messages[request.channel] ?? [];
    const at = list.find((m) => m.id === id);
    const its = at && at.ref !== ref ? list.find((m) => m.ref === ref) : at;
    if (its && Number.isInteger(its.id)) request.replyTo = { id: its.id, ref };
    else if (at || its) delete request.replyTo;
  }
  // One tried before may have reached the server all the same.
  const again = request.sendId !== undefined;
  request.disappearsAfter ??= timerToSet(saved?.spaces[where]);
  request.sendId ??= b64(crypto.getRandomValues(new Uint8Array(16)));
  const message = {
    kind: "text",
    sendId: request.sendId,
    again,
    text: request.text.trim(),
    attachments: files.map((u) => ({
      blob: u.blob,
      readSecret: u.secret,
      key: u.key,
      name: u.name,
      type: u.type,
      size: u.size,
      paddedSize: paddedSize(u.size),
      ...(u.attachSecret ? { attachSecret: u.attachSecret } : {}),
      ...(u.pixels ?? {}),
    })),
    replyTo: request.replyTo?.id,
    targetRef: request.replyTo?.ref,
    emoji: request.emoji ?? [],
    previews: request.previews ?? [],
    thread: request.thread ? { id: request.thread.id, hash: request.thread.hash } : null,
    title: request.title?.trim() ?? "",
    disappearsAfter: request.disappearsAfter,
  };
  // Tried again, it stays as long as it was to at first.
  request.disappearsAfter ??= placeKnown(where)?.screen.view?.community?.messageTimer;
  pending.ref = target.session.send_content(request.channel, JSON.stringify(message), Date.now());
  // The engine has it: it is no draft any more, and is kept as on its way
  // in the same write.
  keepUnsent(where, pending, request);
  unstored.set(pending.key, unsent.get(pending.key)!);
  delete request.draft;
  target.flush();
}

/// The same for one that its server has perhaps, but not all beside it: its
/// room there is given up.
const instead = (u: Upload): Upload => (dropUpload(u), anew(u));

/// Sends a message that failed once more, with its files as its server has
/// them, or once they are uploaded again.
async function retrySend(key: string) {
  // Another tab sent it again or removed it first: its row is gone here.
  if (elsewhere.has(key)) return push();
  const sent = outgoing.get(key);
  const screen = sent && sessionOf(sent.where)?.screen;
  const pending = screen?.pending.find((p) => p.key === key);
  // A press is always answered: by sending, or by saying why not.
  if (!sent || !pending) throw new Problem("This message is no longer here to send. Write it again.");
  if (!sent.files) throw new Problem("Its files are no longer here. Write it again, with them.");
  // On its way already: shown so.
  if (!pending.failed) return push();
  pending.failed = false;
  push();
  if (!(await claim(key))) {
    drop(key);
    return push();
  }
  // It arrived meanwhile, or was removed.
  if (outgoing.get(key) !== sent) return push();
  sent.files = settledFiles(sent.files);
  try {
    const begin = sent.files.filter((u) => !there(u));
    enqueueMessage(pending, key);
    for (const u of begin) void upload(u);
  } catch (e) {
    notGoing(key, e);
  }
  push();
}

/// A file in a composer: `where` is the server's host or the
/// conversation's key.
interface Upload {
  id: string;
  where: string;
  channel: number;
  /// The thread it was added in.
  root?: number;
  name: string;
  type: string;
  size: number;
  /// What is sent (`chosen` until its hidden data is taken out) and what was
  /// chosen; null for one of an earlier run, which only its server has.
  bytes: { file: File; chosen: File } | null;
  /// Whether the person wants its hidden data taken out.
  clean: boolean;
  hidden?: UploadChip["hidden"];
  asIs?: boolean;
  song?: boolean;
  /// The message it goes with, by its key, once that was sent: it is no longer
  /// in the composer.
  message?: string;
  /// Those chosen, or cleaned, at once with it.
  batch: string;
  /// How many were before it.
  nth: number;
  /// Whether it was looked into for hidden data yet.
  known: boolean;
  /// A picture's or video's width and height.
  pixels?: { width: number; height: number };
  key: string;
  secret: string;
  readHash: string;
  /// What attaches or removes it, where it was uploaded without saying whose.
  attachSecret?: string;
  /// Its blob id, once the server made room for it.
  blob: string | null;
  sent: number;
  total: number;
  /// When all of it was there (Unix ms).
  uploadedAt?: number;
  /// Ends the cleaning or the PUT under way.
  put: (() => void) | null;
  /// Whether it was uploaded once more by itself, as its server had lost it.
  again?: true;
  /// Whether it waits for the connection, on which it is asked for again.
  waits?: boolean;
  /// How often it was lost on its way while the connection seemed to stay.
  lost?: number;
}

/// How long a file lost on its way waits, and how often it is sent again,
/// where no new sign-in comes first.
const PUT_AGAIN_MS = 5_000;
const PUT_TRIES = 5;

/// The connection was gone before the server made room for a file.
class NotReached extends Problem {}

const uploads = new Map<string, Upload>();
/// Uploads waiting for the server's answer, by `${where}#${handle}`; `lost`
/// where none can come any more, as the connection is gone.
const uploadWaits = new Map<string, (answer: { blob: string; token: string; attachSecret?: string } | { message: string; lost: boolean }) => void>();
let progressTimer: ReturnType<typeof setTimeout> | null = null;

/// An upload as the page is told of it, before a message carries it.
function unplaced(u: Upload): Omit<FileInfo, "blob"> {
  const { blob: _, ...file } = shownFile({ ...u, blob: "", ...(u.pixels ?? {}) });
  return file;
}

function uploadsFor(where: string): UploadChip[] {
  return [...uploads.values()]
    .filter((u) => u.where === where && !u.message)
    .map((u) => ({
      id: u.id,
      channel: u.channel,
      ...(u.root !== undefined ? { root: u.root } : {}),
      ...unplaced(u),
      sent: u.sent,
      total: u.total,
      ...(u.hidden ? { hidden: u.hidden } : {}),
      ...(u.asIs ? { asIs: true } : {}),
      ...(u.song ? { song: true } : {}),
      clean: u.clean,
      ...(!u.bytes && u.clean && u.hidden === "goes" ? { cleaned: true } : {}),
      ready: there(u),
    }));
}

/// Whether what the session of `where` asks for now gets to its server.
function reaches(where: string): boolean {
  const s = findSpace(where);
  const c = s ? connOf(s) : conns.get(where);
  return !!c?.signedIn && (!s || s.signedInOn === null || s.signedInOn === c.socket);
}

/// Asks again for the files that waited in a composer of `where`, signed in
/// there again.
function uploadWaiting(where: string) {
  for (const u of uploads.values()) if (u.where === where && u.waits) void upload(u);
}

/// The session that sends for `where`, with what runs after a call on it.
function sessionOf(where: string): {
  session: Session;
  conn: Conn;
  host: string;
  screen: { pending: PendingMessage[]; notice: string | null; failures: number };
  flush(): void;
} | null {
  if (where.includes("/")) {
    const s = findSpace(where);
    const c = s && connOf(s);
    if (!s?.session || !c) return null;
    return { session: s.session, conn: c, host: hubOf(s).host, screen: s.screen, flush: () => afterSpace(c, s) };
  }
  const c = conns.get(where);
  const session = c && engineOf(c);
  if (!c || !session) return null;
  const conn = (c.community && connOf(c.community)) ?? c;
  return { session, conn, host: c.community?.host ?? c.host, screen: c.screen, flush: () => flush(c) };
}

function uploadAnswered(
  where: string,
  event: Extract<EngineEvent, { type: "uploadReady" }> | Extract<EngineEvent, { type: "uploadRefused" }>,
) {
  const key = `${where}#${event.handle}`;
  const answer = uploadWaits.get(key);
  uploadWaits.delete(key);
  answer?.(event.type === "uploadReady" ? { blob: event.blob, token: event.token, attachSecret: event.attachSecret } : { message: event.message, lost: !reaches(where) });
}

/// The names of the files that wait in the same field or message as `u`.
const besides = (u: Upload) =>
  [...uploads.values()].filter((o) => o !== u && o.message === u.message && o.where === u.where && o.channel === u.channel && o.root === u.root).map((o) => o.name);

let uploadsBegun = 0;

function newUpload(where: string, channel: number, root: number | undefined, file: File, pixels?: Upload["pixels"], clean = false, batch: string = crypto.randomUUID()): Upload {
  const keys = JSON.parse(attachment_keys()) as { key: string; secret: string; readHash: string };
  return {
    id: crypto.randomUUID(),
    where,
    channel,
    ...(root !== undefined ? { root } : {}),
    name: file.name || "file",
    type: file.type,
    size: file.size,
    bytes: { file, chosen: file },
    clean,
    batch,
    nth: uploadsBegun++,
    known: false,
    ...(pixels ? { pixels } : {}),
    ...keys,
    blob: null,
    sent: 0,
    total: sealedSize(file.size),
    put: null,
  };
}

const sealedSize = (size: number) => attachment_sealed_len(paddedSize(size));

/// Whether `u` is over what its server takes, where that has said it.
function tooLarge(u: Upload): boolean {
  const most = placeKnown(u.where)?.screen.view?.maxFile;
  return !!most && u.total > attachment_sealed_len(paddedSize(most));
}

async function mayShrink(file: File): Promise<boolean> {
  const found = file.size > MOST_CLEANED ? null : await lookInto(file);
  return found !== null && typeof found !== "string";
}

class TooLarge extends Problem {}
/// Those too large of the batch last refused one of, by upload.
let large = { batch: "", names: new Map<string, { nth: number; name: string }>() };

/// Why `u` isn't taken, which names those refused with it too, as they were
/// chosen: the cleaning of a later one may end first.
function refused(u: Upload): TooLarge {
  if (large.batch !== u.batch) large = { batch: u.batch, names: new Map() };
  large.names.set(u.id, { nth: u.nth, name: u.bytes?.chosen.name || u.name || "A file" });
  const names = [...large.names.values()].sort((a, b) => a.nth - b.nth).map((one) => one.name);
  const last = names.pop();
  const all = names.length ? `${names.join(", ")} and ${last} are` : `${last} is`;
  return new TooLarge(`${all} too large. Files can be up to ${Math.floor(placeKnown(u.where)!.screen.view!.maxFile! / 1_000_000)} MB here.`);
}

/// Starts sealing and uploading `file`, without its hidden data where `clean`;
/// answers its id at once, `id` where the page gave it one.
async function attach(id: string | undefined, where: string, channel: number, root: number | undefined, file: File, pixels: Upload["pixels"], clean: boolean, batch?: string): Promise<string> {
  if (!sessionOf(where)) throw new Problem("Not connected yet.");
  const u = { ...newUpload(where, channel, root, file, pixels, clean, batch), ...(id ? { id } : {}) };
  // Said at once, before minutes go into reading all of it: not of one that
  // may be small enough once its hidden data is out.
  if (tooLarge(u) && (!clean || !(await mayShrink(file)))) throw refused(u);
  uploads.set(u.id, u);
  push();
  void upload(u);
  return u.id;
}

/// Uploads the file `id` in a composer again, now with or without its hidden
/// data, where that changes what is sent.
function cleanUpload(id: string, clean: boolean, batch?: string) {
  const was = uploads.get(id);
  if (!was || was.clean === clean || was.asIs) return;
  // Of one that only its server has, nothing can be taken out or put back.
  if (!was.bytes) {
    if (!was.hidden) was.clean = clean;
    return push();
  }
  const { chosen } = was.bytes;
  // Nothing can be taken out of it: the same file goes.
  if (was.known && was.hidden !== "goes" && was.hidden !== "stuck") {
    was.clean = clean;
    if (was.hidden === "stays-camera") {
      was.name = clean ? plainName(chosen, cameraKind(chosen), besides(was)) : chosen.name;
    }
    return push();
  }
  // Its place in the message stays.
  const u = { ...newUpload(was.where, was.channel, was.root, chosen, was.pixels, clean, batch), id, ...(was.message ? { message: was.message } : {}), ...(was.hidden ? { hidden: "goes" as const } : {}) };
  uploads.set(id, u);
  abandon(was);
  push();
  void upload(u);
}

/// Sends the file `id` in a composer as it is, whatever goes for the others.
function uploadAsIs(id: string) {
  cleanUpload(id, false);
  const u = uploads.get(id);
  if (u) u.asIs = true;
  push();
}

const cleanings = new Cleanings((call) => postMessage(call satisfies Push));

/// Looks for hidden data in `u`, and takes it out where that is wanted.
/// Answers false where it can't be, so that nothing is sent.
async function prepare(u: Upload, gone: () => boolean): Promise<boolean> {
  const { chosen } = u.bytes!;
  const found = await lookInto(chosen);
  if (gone()) return true;
  u.known = true;
  if (found === null) return true;
  if (typeof found === "string") {
    u.hidden = found === "author" ? "stays-author" : "stays-camera";
    // Its name goes at least: it often is the time.
    if (found === "camera" && u.clean) u.name = plainName(chosen, cameraKind(chosen), besides(u));
    return true;
  }
  u.hidden = "goes";
  if (!u.clean) return true;
  u.name = plainName(chosen, found, besides(u));
  push();
  let file: File;
  try {
    const cleaning = cleanings.clean({ file: chosen, name: u.name, songs: !strict("stripMusic") });
    u.put = cleaning.stop;
    file = await cleaning.done.finally(() => (u.put = null));
    if (await isSong(file)) {
      u.song = true;
      u.name = chosen.name;
    }
  } catch (e) {
    if (!(e instanceof Uncleanable)) throw e;
    u.hidden = "stuck";
    u.name = chosen.name;
    return false;
  }
  Object.assign(u, { bytes: { file, chosen }, size: file.size, total: sealedSize(file.size) });
  return true;
}

/// Seals and uploads `u`; `gone` tells that it is no longer wanted.
async function putUpload(u: Upload, gone = () => false): Promise<void> {
  const target = sessionOf(u.where);
  // What is asked for now would get nowhere, and never be answered.
  if (!target || !reaches(u.where)) throw new NotReached("Not connected yet.");
  const handle = target.session.create_upload(u.channel, u.total, u.readHash, Date.now());
  const answered = new Promise<{ blob: string; token: string; attachSecret?: string } | { message: string; lost: boolean }>((resolve) =>
    uploadWaits.set(`${u.where}#${handle}`, resolve),
  );
  target.flush();
  // Sealed only once the server takes it, so a file over the limit is
  // refused before that work.
  const answer = await answered;
  if ("message" in answer) throw answer.lost ? new NotReached(answer.message) : new Error(answer.message);
  Object.assign(u, { blob: answer.blob, attachSecret: answer.attachSecret });
  // Removed while the server made room for it.
  if (gone()) return removeBlob(u);
  const sealed = await sealFile(padFile(u.bytes!.file, paddedSize(u.size)), u.key);
  if (gone()) return removeBlob(u);
  const url = await reach(`${originOf(target.host)}/v1/media/${hexOf(answer.blob)}`);
  const put = putSealed(url, answer.token, sealed, (sent) => {
    u.sent = Math.min(sent, u.total);
    progressTimer ??= setTimeout(() => {
      progressTimer = null;
      push();
    }, 200);
  });
  u.put = put.abort;
  await put.done;
  u.put = null;
  u.sent = u.total;
  u.uploadedAt = Date.now();
}

async function upload(u: Upload) {
  // Removed, or uploaded again in another form.
  const gone = () => uploads.get(u.id) !== u;
  try {
    // First, as the server makes room for the size that is sent. One that
    // waited went through it before.
    if ((u.waits || (await prepare(u, gone))) && !gone()) {
      u.waits = false;
      if (tooLarge(u)) throw refused(u);
      await putUpload(u, gone);
    }
    push();
  } catch (e) {
    // All of it may have been sent: it is there once the server says so.
    Object.assign(u, { put: null, sent: 0 });
    if (gone()) return;
    // It stays in the message, and is asked for once signed in again: a phone
    // loses the connection while a second file is looked for.
    if (e instanceof NotReached) {
      u.waits = true;
      return push();
    }
    // So does one lost on its way. The server may answer here all the while,
    // when no sign-in would send it again.
    if (e instanceof PutLost && (u.lost = (u.lost ?? 0) + (reaches(u.where) ? 1 : 0)) < PUT_TRIES) {
      removeBlob(u);
      Object.assign(u, { blob: null, sent: 0, waits: true });
      setTimeout(() => !gone() && u.waits && reaches(u.where) && void upload(u), PUT_AGAIN_MS);
      return push();
    }
    // A failed upload says why and leaves the composer. A message that waited
    // for it doesn't go without it.
    const why = e instanceof TooLarge ? e.message : `${u.name}: ${e instanceof Error ? e.message : String(e)}`;
    if (u.message && queued.has(u.message)) notGoing(u.message, new Problem(why));
    else {
      dropUpload(u);
      const target = sessionOf(u.where);
      if (target) target.screen.notice = why;
    }
    push();
  }
}

/// Has `u` go on without this tab's doing: nothing here waits for it, and its
/// room at the server stays.
const letGoOf = (u: Upload) => void uploads.delete(u.id);

/// Takes an upload out of the composer, giving up its room at the server.
function dropUpload(u: Upload) {
  uploads.delete(u.id);
  abandon(u);
}

function abandon(u: Upload) {
  if (u.put) {
    u.put();
    u.put = null;
  }
  if (u.blob) removeBlob(u);
}

function removeBlob(u: Upload) {
  const target = sessionOf(u.where);
  if (!target || !u.blob) return;
  target.session.remove_upload(u.blob, u.attachSecret, Date.now());
  target.flush();
}

/// Fetches and opens file `index` of message `message` shown at `where`.
/// The server's answer must be the sealed size of the size the sender
/// gave (padded, where the message says so), so a file can't be larger
/// than its message says (an image shown unasked is at most 20 MB), and
/// no more than that is read. Padding is cut off after opening.
async function fetchFile(where: string, channel: number, message: number, index: number): Promise<Blob> {
  const f = fileSecrets.get(where, channel, message, index);
  // A community that moved has its files at the server it is at now.
  const moved = where.includes("/") ? null : conns.get(where)?.community;
  const host = where.includes("/") ? hostOf(where) : (moved?.host ?? where);
  // Its server may keep another conversation's file of the same id too.
  const space = where.includes("/") ? spaceOf(where) : moved && moved.space !== "0" ? moved.space : null;
  const named = space === null ? "" : `?space=${space}`;
  if (!f) throw new Problem(UNOPENABLE);
  let expected: number;
  try {
    expected = attachment_fetch_len(f.size, f.paddedSize ?? 0);
  } catch {
    throw new Problem(UNOPENABLE);
  }
  const opens = (sealed: Uint8Array) => {
    const type = shownInline(f.type, f.size) || SOUND_TYPES.includes(f.type) || VIDEO_TYPES.includes(f.type) ? f.type : "application/octet-stream";
    return cutToSize(openFile(sealed, f.key, type), f.size, type);
  };
  // Only pictures: they show by themselves, at each start.
  const k = shownInline(f.type, f.size) ? placeKnown(where) : null;
  const place = k && placeOf(where, k);
  const keep = async (sealed: Uint8Array) => {
    if (!place || !(await roomForPictures())) return;
    // With the message that has this file, wherever it is kept meanwhile.
    for (const at of [place, ...sidesOf(where, k, channel, place)]) await history?.keepFile(at, channel, numberOf({ id: message }), index, f.blob, sealed);
  };
  const unkept = (error: unknown) => console.warn(`moose: a picture isn't kept: ${error instanceof Error ? error.name : typeof error}`);
  if (f.sent) {
    const { sent } = f;
    delete f.sent;
    try {
      // Sealed as it was for the server: a file's key seals the same bytes
      // the same way.
      const sealed = new Uint8Array(await (await sealFile(padFile(sent, f.paddedSize ?? 0), f.key)).arrayBuffer());
      if (sealed.length === expected) {
        const opened = opens(sealed);
        void keep(sealed).catch(unkept);
        return opened;
      }
    } catch {
      // Changed or gone on this device since: the server has it.
    }
  }
  if (place) {
    let kept: Uint8Array | null | undefined = null;
    for (const at of [place, ...sidesOf(where, k, channel, place)]) kept ??= await history?.file(at, channel, numberOf({ id: message }), index, f.blob).catch(() => null);
    try {
      if (kept?.length === expected) return opens(kept);
    } catch {
      // Damaged here: fetched again.
    }
  }
  let sealed: Uint8Array;
  let began = false;
  try {
    sealed = await fetchSealed(async (from) => {
      const response = await fetch(`${originOf(host)}/v1/media/${hexOf(f.blob)}${named}`, {
        headers: { authorization: `Bearer ${f.readSecret}`, ...(from > 0 ? { range: `bytes=${from}-` } : {}) },
        cache: "no-store",
      });
      began = true;
      return response;
    }, expected);
  } catch (e) {
    if (e instanceof Refused) {
      if (e.response.status !== 404) throw new Problem(await refusalOf(e.response, "The server"));
      letGo(e.response);
      throw new Problem("This file is no longer available.");
    }
    if (e instanceof WrongLength) throw new Problem(UNOPENABLE);
    if (e instanceof FileTooLarge) throw new Problem("This file is too large for the memory this device has free. Close other apps and try again, or open it on a computer.");
    throw new Problem(began ? "The download was cut off. Try again." : "Can't reach the server. Check your connection and try again.");
  }
  try {
    const opened = opens(sealed);
    void keep(sealed).catch(unkept);
    return opened;
  } catch {
    throw new Problem(UNOPENABLE);
  }
}

/// How long after the start what another version left here is looked through.
const TIDY_AFTER_MS = 30_000;
/// Less room than this, and no pictures are kept.
const PICTURES_SPARE = 1_000_000_000;

/// Rids the files of a key from before the lock, on a computer with room
/// for it. Android's browser keeps such bytes all the same, and a website
/// can't tell how much room there is.
async function wipeTraces() {
  if (!store || !(await store.hasTraces())) return;
  // Up to 100 MB of an earlier start may take the room that is asked for.
  await store.dropFiller();
  const { kind } = await askSystem("keyStore");
  const free = await freeBytes();
  if (kind === "android" || typeof free !== "number" || free < PICTURES_SPARE) return;
  await store.wipeTraces();
}

/// Whether this device has room to spare for pictures, as far as it says.
async function roomForPictures(): Promise<boolean> {
  const free = await freeBytes();
  if (typeof free === "number" && free < PICTURES_SPARE) return false;
  const { usage = 0, quota = Infinity } = (await navigator.storage?.estimate?.()) ?? {};
  return quota - usage >= PICTURES_SPARE / 2;
}

// -- Conversations --------------------------------------------------------------

function spaceKey(host: string, space: string): string {
  return `${host}/${space}`;
}

function findSpace(key: string): Space | null {
  // A community hosted at another server is kept by its tab's key.
  if (!key.includes("/")) return conns.get(key)?.community ?? null;
  const replica = saved?.spaces[key]?.replica;
  const copy = readCopies.get(key);
  return (
    spaceConn(hostOf(key))?.spaces.get(key) ??
    (replica && spaceConn(replica.host)?.spaces.get(key)) ??
    (copy && spaceConn(copy.host)?.spaces.get(key)) ??
    null
  );
}

/// Starts the session of conversation `key` from what this device keeps.
function openSpace(key: string) {
  if (!saved || findSpace(key)) return;
  const kept = saved.spaces[key];
  if (!kept) return;
  const host = hostOf(key);
  const space = spaceOf(key);
  const c = connFor(host);
  const s: Space = {
    key,
    host,
    space,
    session: null,
    restored: false,
    wakeTimer: null,
    screen: {
      key,
      view: null,
      messages: {},
      pending: [],
      uploads: [],
      ready: [],
      waiting: [],
      awaits: {},
      lacking: [],
      earlier: [],
    spans: {},
      notice: null,
      failures: 0,
    },
    keptFor: null,
    dropped: new Set(),
    began: null,
    inIt: null,
    signedInOn: null,
    inviting: [],
    uninvited: [],
    doubt: null,
    opens: 0,
    races: 0,
    acted: false,
    noted: "",
    refused: false,
    leaving: false,
    renamable: false,
    timing: false,
    moving: null,
    of: null,
    reading: null,
    relayed: false,
    relayFailedAt: 0,
    placementFailed: new Set(),
  };
  c.spaces.set(key, s);
  startSpace(c, s, kept.snapshot ? restore(key, kept.snapshot, host) : null, kept.intent);
}

/// A session restored from `snapshot`, given the account's saved document
/// where it is newer than the one the snapshot holds (a move, say, taken
/// from another server's log after this snapshot was saved), so it signs
/// in with that one and the server stores it. The texts queued at `place`
/// since go on from where they were.
///
/// A text too old for the server to know again (`waitedLong`) isn't sent by
/// itself any more: the person decides.
function restore(place: string, snapshot: string, host: string, document = keysOf(saved!).document): Session {
  const session = Session.restore(unb64(snapshot), serverName(host));
  for (const text of saver.queuedAt(place)) session.queue_again(unb64(text));
  for (const id of gone.keys()) {
    const done = session.forget_queued(unb64(id));
    if (done) saver.found([{ place, text: b64(done) }]);
  }
  for (const { where, pending, request } of [...unsent.values()]) {
    if (where !== place || pending.failed || !request.sendId || !waitedLong(pending.at)) continue;
    const done = session.forget_queued(unb64(request.sendId));
    if (!done) continue;
    saver.found([{ place, text: b64(done) }]);
    keepUnsent(where, { ...pending, failed: true }, request);
  }
  for (const { channel, target, targetRef, text, sendId, queuedAt } of editsIn(session)) {
    if (!waitedLong(queuedAt)) continue;
    const done = session.forget_queued(unb64(sendId));
    if (!done) continue;
    saver.found([{ place, text: b64(done) }]);
    const key = editKey(place, channel, target);
    const kept = keptEdits.get(key);
    // Not in place of a later one.
    if (!kept || (kept.ref === targetRef && (kept.sendId ?? sendId) === sendId)) keepEdit(key, notSent({ ...kept, text, ref: targetRef }));
  }
  session.set_document(document, Date.now());
  return session;
}

function startSpace(c: Conn, s: Space, restored: Session | null, intent: string | null) {
  end(s);
  const waits = saved?.spaces[s.key];
  if (waits?.timer && !timerToSet(waits)) intent = waits.intent;
  const keyed = keyedOf(s);
  if (restored) {
    s.session = restored;
  } else {
    const keys = keyed === null ? saved!.identity : communityKeys(keyed).identity;
    s.session = Session.in_space(keys, serverName(c.host), s.space, intent ?? "{}");
    // Keys held before a key change, until the session is in.
    inherits(s.session, saved!.spaces[s.key]);
  }
  s.session.set_sealed_sending(true);
  if (saved?.profileKey) s.session.set_profile_key(saved.profileKey);
  if (keyed !== null) tellProfile(s.session, communityKeys(keyed));
  if (viewing.place === (s.of ?? s.key)) s.session.set_open_channel(viewing.channel ?? undefined);
  s.session.stop_while_away(strict("ownerAway"));
  statuses.begin(s.session);
  s.restored = restored !== null;
  s.began = restored ? null : intent;
  s.inIt = null;
  s.signedInOn = null;
  // A founding adds the invites its intent names.
  s.inviting = !restored && intent?.includes('"start"') ? (saved!.spaces[s.key]?.invites ?? []).map((i) => i.code) : [];
  s.uninvited = [];
  s.doubt = null;
  s.opens = 0;
  s.noted = "";
  s.refused = false;
  s.screen.messages = {};
  s.screen.ready = [];
  s.screen.waiting = [];
  s.screen.awaits = {};
  s.screen.changesLost = lostIn(s.key);
  s.screen.lacking = [];
  s.screen.earlier = [];
  s.screen.spans = {};
  s.screen.view = viewOf(s.session);
  notePeople(s);
  const screen = s.of === null ? s.screen : (conns.get(s.of)?.screen ?? s.screen);
  takeUp(s.of ?? s.key, s.session);
  showUnsent(s.key, screen, s.session);
  showEdits(s.key, screen, s.session);
  showKept(s.key, s);
  // The place a community of another server is followed from has its thread.
  const seen = s.of === null ? c : conns.get(s.of);
  if (seen?.community === s) void fetchThread(seen);
  if (c.signedIn) {
    s.session.open_space(Date.now());
    afterSpace(c, s);
  }
}

/// As `after`, for a conversation's session.
function afterSpace(c: Conn, s: Space) {
  if (!s.session || !apart(keptAs(s), s.session, (session) => spaceGave(c, s, session))) return;
  if (s.wakeTimer) clearTimeout(s.wakeTimer);
  s.wakeTimer = null;
  const at = s.session?.next_wakeup();
  if (at !== undefined && at !== null && !c.closed) {
    s.wakeTimer = setTimeout(
      () => {
        if (s.session) apart(keptAs(s), s.session, (session) => session.tick(Date.now()));
        afterSpace(c, s);
      },
      Math.min(Math.max(0, at - Date.now()), LONGEST_WAIT_MS),
    );
  }
}

/// Sends, saves and shows what `session`, the engine of `s`, gives.
function spaceGave(c: Conn, s: Space, session: Session) {
  const { frames, sealed, events: json, keep, queued, logMoved, viewMoved } = session.take() as Taken & { sealed: Sealed[] };
  const events = JSON.parse(json) as EngineEvent[];
  views.gave(session, events, viewMoved);
  const ws = c.socket;
  keepWaits(s.of ?? s.key, queued);
  saver.took(
    session,
    s.of ?? s.key,
    () => session === s.session && keepState(s.of ?? s.key, s.of === null ? saved?.spaces[s.key] : saved?.servers[s.of], session),
    logMoved ? "state" : keep,
    queued.map(b64),
    () => {
      if (ws && ws === c.socket && ws.readyState === WebSocket.OPEN) {
        for (const frame of frames) ws.send(frame);
        if (frames.length > 0) c.sentAt = Date.now();
        // A community that another server took over sends sealed there too.
        for (const request of sealed) void postSealed(c, session, request, () => s.session === session && connOf(s) === c && (() => afterSpace(c, s)));
      }
    },
    (error) => unsaved(ws, error),
  );
  showEach(session, events, (events) => handleSpace(c, s, events));
}

function handleSpace(c: Conn, s: Space, events: EngineEvent[]) {
  if (s.session && events.some((e) => e.type === "signedIn")) statuses.signedIn(s.session);
  if (s.of !== null) {
    const owner = conns.get(s.of);
    if (owner?.community === s) handle(owner, events, true);
    return;
  }
  const screen = s.screen;
  const kept = saved?.spaces[s.key];
  let changed = false;
  // Its server refused something of the space's own: perhaps a change, with
  // which the session dropped those behind it, `raced` for certain so.
  let dropped = false;
  let raced = false;
  for (const event of events) {
    reached.set(events, event);
    if (callEvent(s.key, event)) continue;
    if (event.type === "historyRead") for (const heard of [...readers]) heard(s.key, event.channel, event.newest);
    switch (event.type) {
      case "ownDocument":
        void adopt(event.document, "heard");
        break;
      case "deviceRevoked":
        void lookForRemoval();
        break;
      case "keysChanged":
        void keysChangedElsewhere(event.statement);
        break;
      case "memberKeysChanged":
        follow(event.old, event.new, memberName(s.screen.view, event.old, event.new));
        break;
      case "signedIn":
        // A copy may be behind: only its own server's word counts.
        if (!readOnly(s)) {
          if (!event.member && kept?.intent && kept.intent !== s.began) {
            // Saved before the join landed, or invited again since this
            // session began: join with the intent kept, at the group's own
            // server, as the home relays only for members.
            if (s.relayed) {
              unrelay(c, s, true);
              return;
            }
            // Invites a member had still to send ended with that membership.
            if (kept.intent.includes('"join"')) kept.invites = [];
            startSpace(c, s, null, kept.intent);
            return;
          }
          s.inIt = event.member;
          if (event.member) {
            // Another device's join landed, whatever became of this one's.
            s.refused = false;
            if (s.leaving) {
              // The connection dropped with the leave: were it kept, being
              // taken out later would delete the messages kept here.
              s.leaving = false;
              screen.notice = "You're still in this group: the connection dropped before you left it. Leave again to go.";
            }
          }
        }
        if (event.member && kept && kept.invites.length > 0 && !readOnly(s)) {
          if (s.signedInOn !== null && s.signedInOn !== c.socket) {
            // The invite sent when the connection dropped is lost, and the
            // others may wait in the session still, where resuming would
            // add them twice. One restored from what it saves holds none.
            if (s.relayed) {
              unrelay(c, s, true);
              return;
            }
            startSpace(c, s, restore(s.key, b64(s.session!.snapshot()), c.host), kept.intent);
            return;
          }
          if (s.restored && s.inviting.length === 0) resumeSetup(s, kept.invites);
        }
        // What it sent last may be lost with the connection before this one.
        if (s.signedInOn !== c.socket) {
          if (!event.member && s.races >= RACES) {
            // Given up on the last connection, and tried again on this one.
            s.refused = false;
            screen.notice = null;
          }
          s.renamable = false;
          s.timing = false;
          s.opens = 0;
          s.races = 0;
        }
        s.opens = Math.max(0, s.opens - 1);
        s.signedInOn = c.socket;
        setTimeout(uploadWaiting, 0, s.key);
        wakeAgain(s);
        changed = true;
        break;
      case "place":
        screen.waiting = screen.waiting.filter((id) => id !== event.channel);
        if (event.place === "waiting") screen.waiting.push(event.channel);
        if (event.place === "contested") screen.awaits[event.channel] = { by: event.by };
        else if (typeof screen.awaits[event.channel] === "object") delete screen.awaits[event.channel];
        changed = true;
        break;
      case "awaits":
        if (typeof screen.awaits[event.channel] === "object") break;
        if (event.what) screen.awaits[event.channel] = event.what;
        else delete screen.awaits[event.channel];
        changed = true;
        break;
      case "lacksKeys":
        screen.lacking = screen.lacking.filter((id) => id !== event.channel);
        if (event.lacks) screen.lacking.push(event.channel);
        keysCame(s.key, s, event.channel, event.lacks);
        changed = true;
        break;
      case "ready":
        if (!screen.ready.includes(event.channel)) screen.ready.push(event.channel);
        changed = true;
        break;
      case "uploadReady":
      case "uploadRefused":
        uploadAnswered(s.key, event);
        break;
      case "wakeRefused":
        wakeFailed(s.key, s, true, event.again);
        changed = true;
        break;
      case "message":
        {
          const kept = received(s.key, s, event);
          if (kept && !isReadAgain(s, event)) arrived(s.key, s, kept, true);
          if (kept?.call === "declined" && !event.history) {
            const mine = kept.sender === screen.view?.me;
            postMessage({ type: "call", where: s.key, event: { type: "callDeclined", channel: kept.channel, mine, at: kept.serverTime * 1000 } } satisfies Push);
          }
        }
        changed = true;
        break;
      case "readAnew":
        lookAnew(s.key, s);
        changed = true;
        break;
      case "copiedThrough":
        copiedThrough(s.key, s, event.channel, event.id);
        changed = true;
        break;
      case "deleted":
        deleted(s.key, s, event.channel, event.id);
        changed = true;
        break;
      case "deletedRoot":
      case "deletionRefused":
      case "deletionKept":
        deletionEvent(s.key, s, event);
        changed = true;
        break;
      case "stored":
        storedBefore(s.key, s, event.ref);
        changed = true;
        break;
      case "moved":
        followMove(c, s, event.domain, event.space);
        return;
      case "joinMoved":
        if (joinSpaceAt(c, s, event.domain, event.space)) return;
        changed = true;
        break;
      case "superseded":
        giveWay(c, s, event.domain, event.space);
        return;
      case "relayEnded":
        unrelay(c, s, true);
        return;
      case "moveRefused":
        s.moving?.({ message: event.message, again: event.again });
        s.moving = null;
        break;
      case "editRefused":
        editRefused(s.key, s, event.edit, (isGroup(s) && groupWords(event.message, false)) || event.message);
        changed = true;
        break;
      case "timeUnheard":
        if (c.socket?.readyState === WebSocket.OPEN) {
          closedAnew.add(c.socket);
          hangUp(c.socket);
        }
        break;
      case "takenOut":
      case "broken":
        breaking(screen, event);
        changed = true;
        break;
      case "changeLost":
        keepLost(s.key, event.message);
        screen.changesLost = lostIn(s.key);
        screen.failures += 1;
        changed = true;
        break;
      case "failed":
      case "admissionRefused":
        if (event.type === "admissionRefused" && JOIN_AGAIN.test(event.message) && joinAgain(c, s)) break;
        // Neither full nor closed to this account: it goes on waiting.
        if (event.type === "admissionRefused" && COLLECTS.test(event.message) && joinAgain(c, s, COLLECTS_WAITS_MS)) break;
        if (event.type === "failed" && event.unsent && waitsAgain(s.key, screen, event.unsent)) {
          changed = true;
          break;
        }
        if (s.leaving && COLLECTS.test(event.message)) heldLeaves.set(s.key, event.message);
        screen.notice = HIDING.test(event.message) ? hidingWords(c.host) : isGroup(s) ? groupWords(event.message, event.type === "admissionRefused") : event.message;
        screen.failures += 1;
        if (event.type === "admissionRefused") s.refused = true;
        if (event.type === "failed" && event.unsent) sendFailed(s.key, screen, event.unsent);
        if (event.type === "failed" && event.channel === null && !acting) {
          if (RACED.test(event.message)) raced = true;
          else dropped = true;
        }
        changed = true;
        break;
      case "notice":
        notice(screen, event, c.host);
        if (event.notice === "invalidState") keepAgain(s.key, s, event.channel, event.id);
        changed = true;
        break;
      case "changed":
      case "statusesChanged":
        changed = true;
        break;
      default:
        break;
    }
  }
  reached.delete(events);
  if (!changed && s.marked && markQueued(s.key, s)) push();
  if (!changed || !s.session || !saved || !kept) return;
  const wasOut = screen.view?.removed === true;
  screen.view = views.after(s.session, screen.view);
  if (screen.view.removed && !wasOut) s.inIt = false;
  notePeople(s);
  wakeDue(s.key, s, true);
  showKept(s.key, s);
  sweepOnceKnown(s.key, s);
  tellTime(s.host, screen.view.serverAhead);
  judgeHeld(s);
  markQueued(s.key, s);
  askReplica(s);
  learnAddresses(screen.view.community?.members ?? []);
  // Kept until the server has answered: an invite that came while it
  // couldn't be reached may follow a removal this device hasn't seen.
  if (screen.view.member && kept.intent && s.inIt !== null) {
    kept.intent = null;
    delete kept.inherit;
    delete kept.inheritNames;
    void persist();
  }
  if (raced && !screen.view.removed) {
    // Others' changes landed first, twice over. What the app sends by
    // itself is sent again; what the person did is theirs to do again.
    if (s.races < RACES) {
      s.races += 1;
      if (!s.leaving && !s.acted) screen.notice = null;
      s.inviting = [];
      s.doubt = null;
      s.renamable = false;
      s.timing = false;
    } else {
      dropped = true;
    }
    s.acted = false;
  }
  if ((dropped || raced) && !screen.view.removed) s.leaving = false;
  if (s.leaving && screen.view.removed) {
    s.leaving = false;
    if (leftNow(s.session, screen.view.me)) {
      dropConversation(s.key);
      return;
    }
  }
  const root = screen.view.community?.root;
  const entry = present(saved.conversations).find((e) => e.conversation === s.key);
  if (entry?.kind === "group") {
    // The page says so itself, in a group's words.
    if (screen.view.removed) screen.notice = null;
  }
  if (screen.view.member && root && entry && !entry.root) {
    // Kept with the account, so its other devices join only this one.
    const { addedAt: _a, removedAt: _r, ...listed } = entry;
    listConversation({ ...listed, root });
  }
  // A group's name is sealed in its log, and invites carry none: it is
  // learnt once the log's names key opens it.
  const shownName = screen.view.community?.name ?? "";
  if (entry?.kind === "group" && shownName && !SEALED_PLACEHOLDERS.includes(shownName) && shownName !== entry.name) {
    const { addedAt: _a, removedAt: _r, ...listed } = entry;
    listConversation({ ...listed, root: listed.root ?? root, name: shownName });
  }
  // Judged by its code: someone added again has an older invite there too.
  const landed = (i: SavedSpace["invites"][number]) =>
    s.session!.is_set_up(JSON.stringify(startWith(entry?.kind ?? "direct", "", [i])));
  const ready = kept.invites.filter(landed);
  if (screen.view.member && root && ready.length > 0) {
    // Founded, and the log holds their invites: invite each person it was
    // started with, through their home inboxes. Told sooner, they could
    // try to join before their invite is there, which the server refuses.
    if (entry?.kind === "group") carryName(s);
    for (const invite of ready) {
      // Taken out again before this landed: it wouldn't let them in.
      if (screen.view.community?.bans.some((b) => b.id === hexOf(invite.identity))) continue;
      enqueue(invite.address, invite.identity, {
        type: "conversationInvite",
        host: hubOf(s).host,
        space: hubOf(s).space,
        root,
        inviteCode: invite.code,
        kind: entry?.kind ?? "direct",
        // A group's name stays out (the invitee's home server would read
        // it), as the placeholder every app takes: the invitee learns it
        // from the log once a message brings its key. A direct
        // conversation's is the same word for everyone.
        name: entry?.kind === "group" ? SEALED_PLACEHOLDERS[0] : (entry?.name ?? ""),
      });
    }
    kept.invites = kept.invites.filter((i) => !ready.includes(i));
    s.races = 0;
    void persist();
  }
  checkInvites(s, dropped);
  sendInvites(s);
  // In a direct conversation, for how long messages stay, which only a
  // server that clears them by it needs.
  if (screen.view && (entry?.kind === "group" || (entry && screen.view.hubClears))) letMembersRename(s, screen.view);
  if (timerToSet(kept) && screen.view) setTimerOnce(s, kept, screen.view);
  statuses.settle();
  push();
}

/// Puts the key of group `s`'s names where those invited can read it: in a
/// sealed message, as an invite would show it to the invited person's
/// server. A group nobody wrote in has none, so this takes back a reaction
/// nobody made to a message that isn't there, which no app shows and no
/// device is woken for.
function carryName(s: Space) {
  const community = s.screen.view?.community;
  const channel = community?.channels.find((c) => c.kind === "text" && c.canView);
  if (!community?.namesKey || !channel?.canSend) return;
  if ((s.screen.messages[channel.id]?.length ?? 0) > 0) return;
  const nothing = { kind: "reaction", target: 1, targetRef: b64(new Uint8Array(16)), emoji: "👋", remove: true, quiet: true };
  s.session!.send_content(channel.id, JSON.stringify(nothing), Date.now());
  // Within `handleSpace`, so what it made goes out with the next turn.
  queueMicrotask(() => {
    const c = connOf(s);
    if (c) afterSpace(c, s);
  });
}

/// What the engine calls someone, and how certain that is.
function calledIn(engine: Session | null | undefined, id: string): Pick<Member, "name" | "keysChanged"> | null {
  const said = engine?.name_of(id);
  return said == null ? null : (JSON.parse(said) as Pick<Member, "name" | "keysChanged">);
}

/// What someone in a log is called, members of before included.
function nameOf(engine: Session | null | undefined, id: string): string | null {
  const called = calledIn(engine, id);
  if (!called) return null;
  const { name, keysChanged } = called;
  return shownName({ name: personName(name), nickname: "", keysChanged: isQuiet(id) ? "checking" : keysChanged });
}

function isGroup(s: Space): boolean {
  return saved?.conversations.find((e) => e.conversation === s.key)?.kind === "group";
}

/// What a group says where its server or the engine refuses something in a
/// community's words. The server's and the engine's own texts are matched,
/// as a refusal carries nothing else that tells one from another.
const GROUP_WORDS: [RegExp, string][] = [
  [/^Someone on your network was banned/, "Someone on your network was taken out of this group. Ask to be added again."],
  [/^You're banned|: banned\.$/, "Its owner took you out of this group."],
  [/limit was reached: members/, "This group is full."],
  [/^You're not a member|the author is not a member|^Join the community first|no longer a member/, "You're not in this group."],
  [/^You don't have permission|lacks the permission/, "You don't have permission to do that in this group."],
  [/^Your highest role|highest role is not above/, "Only this group's owner can do that."],
  [/server can't be reached/, "This group can't be reached right now. Try again in a moment."],
  [/^Something went wrong on this server/, "Something went wrong. Try again in a moment."],
  [
    /^Many changes reached this server.*joining/,
    "Others were changing this group at the same moment. The app tries again when it next connects.",
  ],
  [/^Many changes reached this server/, "Others changed this group at the same moment. Try again."],
  [/^The server has newer changes/, "Others changed this group at the same moment. Try again."],
  [/^This server isn't serving/, "This isn't the group your invite is for. Ask to be added again."],
];

/// `message`, a refusal, in a group's words. Null for a join refused for a
/// reason only a community has: the page says the group wasn't joined, and
/// what to do. A text that matches none and refuses no change passes as it
/// is: it may warn of what the server did.
function groupWords(message: string, join: boolean): string | null {
  if (/^The server sent a change that doesn't follow/.test(message)) return message;
  const said = GROUP_WORDS.find(([theirs]) => theirs.test(message))?.[1];
  if (said) return said;
  if (join && /\binvite\b/i.test(message)) return "Your invite to this group no longer works.";
  if (join) return /server|banned|community/i.test(message) ? null : message;
  return /^(The server refused this change|That change can't be made)/.test(message)
    ? "This group didn't take that change. Try again in a moment."
    : message;
}

/// A server's answer to a change made after another that landed first, which
/// the engine passes on once it met a second.
const RACED = /^The server has newer changes/;
/// How often in a row the app makes such a change or join again by itself.
const RACES = 8;

/// As `RACED`, for a join, in the engine's words; or another device of this
/// account got it in, which signing in again finds.
const JOIN_AGAIN = /^Many changes reached this server|: already a member\.$/;

/// Tries the join of `s` again after a wait, random so that those who join
/// as a group starts don't keep meeting; or after `later`, as often as it
/// takes. Answers whether it will. The space is opened again by a fresh
/// session, so the refused join's keys aren't kept, and it joins only if its
/// server says this account isn't in.
function joinAgain(c: Conn, s: Space, later = 0): boolean {
  const { session } = s;
  const { socket } = c;
  if (!saved?.spaces[s.key]?.intent?.includes('"join"') || (!later && s.races >= RACES)) return false;
  if (!later) s.races += 1;
  setTimeout(
    () => {
      // A new connection or a newer invite joins by itself.
      if (s.session !== session || c.socket !== socket || !c.signedIn || s.signedInOn !== socket) return;
      if (c.spaces.get(s.key) !== s || s.screen.view?.member) return;
      startSpace(c, s, null, saved?.spaces[s.key]?.intent ?? null);
      s.signedInOn = socket;
    },
    later + 200 + Math.random() * 800,
  );
  return true;
}

/// Finds out, after a refusal (`dropped`), whether it was an invite's, as
/// the refusal doesn't say what was refused. A server answers in order: an
/// entry on its way is taken or refused before a later opening is answered,
/// and the engine fetches the log and sends a refused one once more, so it
/// is settled by the third. With none of this account's in the log by then,
/// the session dropped them all.
function checkInvites(s: Space, dropped: boolean) {
  const c = connOf(s);
  const refused = saved?.spaces[s.key]?.invites.find((i) => s.inviting.includes(i.code));
  if (!refused || !s.session || !c?.signedIn || s.signedInOn !== c.socket) {
    s.doubt = null;
    return;
  }
  // A refused opening is never answered by a sign-in.
  if (dropped) s.opens = 0;
  if (s.doubt && dropped) s.doubt.more = true;
  if (s.doubt ? s.opens > 0 : !dropped) return;
  const own = (JSON.parse(s.session.audit()) as AuditEntry[]).find((e) => e.author === s.screen.view?.me)?.sequence ?? -1;
  if (!s.doubt) {
    s.doubt = { own, left: 3, more: false };
  } else if (--s.doubt.left === 0) {
    if (own === s.doubt.own) {
      // They go in order, so the refused one is the first not landed, or
      // was a change made before it. Left out the second time, it can't
      // hold up the others.
      s.uninvited.push(refused.code);
      s.inviting = [];
      s.doubt = null;
      return;
    }
    s.doubt = s.doubt.more ? { own, left: 3, more: false } : null;
  }
  if (s.doubt) openAgain(c, s);
}

/// Opens `s`'s space again, which reads its log to the end and adds what is
/// missing (`resumeSetup`).
function openAgain(c: Conn, s: Space) {
  s.opens += 1;
  s.session!.open_space(Date.now());
  afterSpace(c, s);
}

/// Gives conversation `s`'s session the invites its log still lacks, once
/// those it was last given are settled: given one still on its way, it would
/// send it twice, and the refusal drops whatever waits behind it.
function sendInvites(s: Space) {
  const c = connOf(s);
  const kept = saved?.spaces[s.key];
  if (!c?.signedIn || s.signedInOn !== c.socket || !s.session || !kept || readOnly(s) || !s.screen.view?.member) return;
  if (kept.invites.some((i) => s.inviting.includes(i.code))) return;
  const next = kept.invites.filter((i) => s.uninvited.filter((code) => code === i.code).length < 2);
  if (next.length === 0) return;
  resumeSetup(s, next);
  openAgain(c, s);
}

/// Started or added to here, and its session restored before its log held
/// every invite: what a restart or a dropped connection cut off after the
/// founding landed (its channel, the invites) is added, as the start that
/// founded it asked.
function resumeSetup(s: Space, invites: SavedSpace["invites"]) {
  const entry = saved?.conversations.find((e) => e.conversation === s.key);
  if (!entry) return;
  s.inviting = invites.map((i) => i.code);
  s.session?.resume_setup(JSON.stringify(startWith(entry.kind, entry.name, invites, timerToSet(saved?.spaces[s.key]))));
}

/// The intent that founds a conversation and invites people to it.
function startWith(kind: "direct" | "group", name: string, invites: SavedSpace["invites"], timer = 0) {
  return { start: { kind, name, ...(timer ? { timer } : {}), invitees: invites.map((i) => ({ identity: i.identity, inviteCode: i.code })) } };
}

/// An invite to a conversation for friend `f` alone.
function inviteFor(f: FriendEntry): SavedSpace["invites"][number] {
  return { identity: f.identity, address: f.address, code: b64(crypto.getRandomValues(new Uint8Array(16))) };
}

// -- Changing a group ---------------------------------------------------------

/// Group `key`'s session, to change the group in while its server can take
/// the change: one made offline would be told done, and lost.
function groupOf(key: string): Space {
  if (saved?.conversations.find((e) => e.conversation === key)?.kind !== "group") throw new Problem("This group can't be changed right now.");
  return changeable(key, "group");
}

/// Conversation `key`, where something of it can be changed now.
function changeable(key: string, what: "group" | "conversation"): Space {
  const entry = present(saved?.conversations ?? []).find((e) => e.conversation === key);
  const s = findSpace(key);
  if (!entry || !s?.session || readOnly(s) || isGone(entry) || !s.screen.view?.member) {
    throw new Problem(`This ${what} can't be changed right now.`);
  }
  if (!connOf(s)?.signedIn) throw new Problem(`This ${what} can't be reached right now. Try again in a moment.`);
  return s;
}

/// Whether no server can take a change of the community of `c` now, which
/// its screen then says as it says a refusal: one made offline would look
/// done, and be lost. While a copy is read, the engine says why not.
function cantTake(c: Conn): boolean {
  // The screen says "offline" only once that is kept.
  const signedIn = (c.community ? connOf(c.community) : c)?.signedIn;
  if ((c.screen.connection === "online" && signedIn) || c.screen.view?.reading) return false;
  c.screen.notice = "This community can't be reached right now. Try again in a moment.";
  c.screen.failures += 1;
  push();
  return true;
}

/// While `actIn` runs: a change refused then was refused by this device's
/// engine, which keeps those it already holds.
let acting = false;

/// Makes `action` in conversation `s`, or says why it was refused here.
function actIn(s: Space, action: Action | { kind: "leave" }) {
  const before = s.screen.failures;
  s.screen.notice = null;
  acting = true;
  // `letMembersRename` is the app's own.
  if (action.kind !== "editRole") s.acted = true;
  try {
    s.session!.act(JSON.stringify(action), Date.now());
    afterSpace(connOf(s)!, s);
  } finally {
    acting = false;
  }
  if (s.screen.failures === before) return;
  const why = s.screen.notice;
  s.screen.notice = null;
  throw new Problem(why ?? "The change couldn't be made.");
}

/// Who last changed how long messages stay in `s`, as its log's newest
/// entries tell it (crates/wasm/src/audit.rs words them).
function timerSet(s: Space | null | undefined): TimerSet | null {
  if (!s?.session) return null;
  const { entries } = JSON.parse(s.session.audit_log(undefined, "community", 200)) as AuditPage;
  const tells = (p: AuditPart) => typeof p === "string" && /^set messages to disappear after |^turned off disappearing messages/.test(p);
  const last = entries.find((e) => e.parts.some(tells));
  if (!last) return null;
  const name = nameOf(s.session, last.author) ?? saved?.spaces[s.key]?.people?.[last.author]?.name ?? "Someone";
  return { name, mine: last.author === s.screen.view?.me, time: last.time };
}

/// A log lets only its owner name it, and in a direct conversation set how
/// long messages stay, unless @everyone holds Manage server.
/// In a conversation that right covers its name and revoking invites to it,
/// not roles nor who is in it, so a group's owner gives it to all: here once
/// the owner's device sees a group without it, new or old. A server from
/// before its check_new refused them also takes how long messages are kept,
/// who may join, an icon and automod rules from whoever holds it.
function letMembersRename(s: Space, view: View) {
  const everyone = view.community?.roles.find((r) => r.everyone);
  const mine = view.community?.members.find((m) => m.id === view.me);
  if (s.renamable || readOnly(s) || !view.member || !mine?.owner || !everyone) return;
  if (!connOf(s)?.signedIn || saved?.spaces[s.key]?.invites.length) return;
  s.renamable = true;
  if ((BigInt(everyone.permissions) & MANAGE_SERVER) !== 0n) return;
  const permissions = Number(BigInt(everyone.permissions) | MANAGE_SERVER);
  try {
    actIn(s, { kind: "editRole", role: everyone.id, permissions });
  } catch (e) {
    console.warn("moose: a group's members couldn't be let rename it:", e);
  }
}

/// How long messages of a new direct conversation stay where this account
/// wants each to start with a timer: a month.
const NEW_TIMER = 30 * 86_400;
const timerForNew = (): Pick<SavedSpace, "timer"> => (strict("vanishing") ? { timer: NEW_TIMER } : {});

/// The timer that waits to be set in the conversation `kept`; dropped once
/// that isn't chosen any more.
function timerToSet(kept: SavedSpace | undefined): number | undefined {
  if (kept?.timer && !strict("vanishing")) {
    delete kept.timer;
    // Not founded yet, it would be with it.
    const intent = kept.intent && JSON.parse(kept.intent);
    if (intent?.start?.timer) {
      delete intent.start.timer;
      kept.intent = JSON.stringify(intent);
    }
    void persist();
  }
  return kept?.timer;
}

/// Whether another device of the account opened `e` since that was chosen.
const newSinceChosen = (e: ConversationEntry) =>
  e.kind === "direct" && e.addedAt >= (saved?.strict?.find((c) => c.choice === "vanishing")?.addedAt ?? Infinity);

/// Sets the timer a new direct conversation is to start with, where its
/// founding here or the friend it was founded by didn't: once this account
/// may. What is written before that carries it by itself (`deliverMessage`).
function setTimerOnce(s: Space, kept: SavedSpace, view: View) {
  if (view.community?.messageTimer || timerSet(s)) {
    // Whoever changes it from here on means to, as does who turned it off.
    delete kept.timer;
    void persist();
    return;
  }
  if (s.timing || readOnly(s) || !view.member || !view.hubClears || !view.community?.mayChangeTimer || !connOf(s)?.signedIn) return;
  s.timing = true;
  // The app's own: where another change came first, it is tried again.
  const { acted } = s;
  try {
    actIn(s, { kind: "setMessageTimer", seconds: kept.timer! });
  } catch (e) {
    console.warn("moose: a new conversation's timer couldn't be set:", e);
  }
  s.acted = acted;
}

/// Keeps who is in conversation `s` with it, and whom its log's newest
/// entries name, so those who leave are still named by their messages.
function notePeople(s: Space) {
  const kept = saved?.spaces[s.key];
  const members = s.screen.view?.community?.members.map(({ id, name, address }) => ({ id, name, address })) ?? [];
  const noted = JSON.stringify(members);
  if (!kept || !s.session || members.length === 0 || s.noted === noted) return;
  s.noted = noted;
  const people = { ...kept.people };
  const log = JSON.parse(s.session.audit()) as AuditEntry[];
  for (const id of new Set(log.flatMap((e) => (e.target ? [e.author, e.target] : [e.author])))) {
    // Kept for good, so only what is certain.
    const called = calledIn(s.session, id);
    if (called && !called.keysChanged) people[id] = { ...people[id], name: called.name };
  }
  for (const { id, name, address } of members) people[id] = { name, address };
  if (JSON.stringify(people) === JSON.stringify(kept.people)) return;
  kept.people = people;
  void persist();
}

/// Names for whoever wrote in conversation `key`, as this device knows them
/// now: those it keeps, every friend of this account by their name, in it
/// or not, and this account. So it doesn't tell who was in it.
function peopleOf(key: string): ConversationScreen["people"] {
  const own = info(keysOf(saved!).document);
  return {
    ...saved!.spaces[key]?.people,
    ...Object.fromEntries(present(saved!.friends).map((f) => [hexOf(f.identity), { name: f.name, address: f.address }])),
    ...(me ? { [me.hex]: { name: own.displayName, address: own.address } } : {}),
  };
}

/// Who was invited to group `s` and isn't in it yet, by hex identity. Its
/// log holds an invite still after the person joined, so someone counts only
/// while the log shows no join of theirs since they were last let in: the
/// group's start, their ban's end, or this device adding them. Left out where
/// the entries read don't reach back that far.
function invitedTo(s: Space): string[] {
  const community = s.screen.view?.community;
  if (!community || !s.session) return [];
  const { invites = [], added = {} } = saved?.spaces[s.key] ?? {};
  const waiting = new Set(invites.map((i) => hexOf(i.identity)));
  const settled = new Set([...community.members, ...community.bans].map((m) => m.id));
  const named = [...new Set(community.invited)].filter((id) => !waiting.has(id) && !settled.has(id));
  if (named.length > 0) {
    // Newest first, its kinds as moose-wasm's `manage::audit` words them.
    const log = JSON.parse(s.session.audit()) as { sequence: number; author: string; kind: string; target?: string }[];
    const oldest = log.at(-1)?.sequence ?? 0;
    for (const id of named) {
      const unbanned = log.find((e) => e.kind === "unbanned" && e.target === id)?.sequence ?? -1;
      const since = Math.max(unbanned, added[id] ?? -1);
      const joined = log.some((e) => e.kind === "joined" && e.author === id && e.sequence > since);
      if (oldest <= since + 1 && !joined) waiting.add(id);
    }
  }
  return [...waiting].filter((id) => !settled.has(id));
}

/// Where this account's join of `s` stands, for a group it was added to and
/// isn't in: null once it is, which its server says before the log is read
/// here, for one it was taken out of, and while it is founded or its
/// membership moves to new keys.
function joiningOf(s: Space): "waiting" | "refused" | null {
  const view = s.screen.view;
  const intent = saved?.spaces[s.key]?.intent ?? "";
  if (!view || view.member || s.inIt || view.removed || /"(start|rotate)"/.test(intent)) return null;
  if (intent.includes('"join"')) return s.refused ? "refused" : "waiting";
  // Listed by another device, with no invite here to join by.
  return s.inIt === false ? "refused" : null;
}

/// Invites `friends` to group `s`. Their invites are added to its log as
/// those it was founded with are, after any still on their way, and each is
/// told once theirs is there.
async function addToGroup(s: Space, friends: FriendEntry[]) {
  const community = s.screen.view!.community!;
  const adding = friends.map((f) => hexOf(f.identity));
  const waiting = invitedTo(s).filter((id) => !adding.includes(id));
  if (community.members.length + waiting.length + friends.length > GROUP_SIZE) {
    throw new Problem(`A group holds up to ${GROUP_SIZE} people, with you and those invited included.`);
  }
  const owner = community.members.find((m) => m.owner);
  for (const f of friends) {
    if (!community.bans.some((b) => b.id === hexOf(f.identity))) continue;
    if (owner?.id !== me?.hex) {
      throw new Problem(`${f.name} was removed from this group. Only ${owner?.name ?? "its owner"} can add them again.`);
    }
    actIn(s, { kind: "unban", member: hexOf(f.identity) });
  }
  const kept = saved!.spaces[s.key];
  kept.invites = [...kept.invites.filter((i) => !friends.some((f) => f.identity === i.identity)), ...friends.map(inviteFor)];
  const head = (JSON.parse(s.session!.audit()) as { sequence: number }[])[0]?.sequence ?? -1;
  kept.added = { ...kept.added, ...Object.fromEntries(adding.map((id) => [id, head])) };
  await persist();
  s.uninvited = [];
  s.races = 0;
  sendInvites(s);
}

/// An identity's key as hex, as views name members.
function hexOf(identity: string): string {
  return [...unb64(identity)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function present<T extends { addedAt: number; removedAt?: number }>(list: T[]): T[] {
  return list.filter((e) => e.addedAt > (e.removedAt ?? 0));
}

/// Adds (or updates) the conversation `entry` in the shared list.
function listConversation(entry: Omit<ConversationEntry, "addedAt" | "removedAt">) {
  if (!saved) return;
  const { conversation, ...extra } = entry;
  saved.conversations = JSON.parse(
    mark_entry(JSON.stringify(saved.conversations), "conversation", conversation, true, Date.now(), JSON.stringify(extra)),
  ) as ConversationEntry[];
  void persist();
  void syncVault("conversations");
}

/// Asks this account's server for a new space and founds a conversation
/// of `kind` in it with `friends`, who are invited once it is founded.
/// `instead`, a direct conversation it takes the place of, is marked in the
/// same save, so that no cut leaves one without the other.
async function startConversation(kind: "direct" | "group", friends: FriendEntry[], name: string, instead?: string): Promise<string> {
  if (!saved) throw new Problem("Make an account first.");
  // The old home of an account that moved hosts nothing new of it.
  const moved = movedTo();
  if (moved) throw new Problem(`Your account moved to ${moved.address}. Sign in there to keep using it on this device.`);
  const c = connFor(saved.home);
  if (!c?.session || !c.signedIn) throw new Problem("Can't reach your server right now. Try again in a moment.");
  const space = await new Promise<string>((resolve, reject) => {
    const waiting = { resolve, reject };
    c.creating.push(waiting);
    c.session!.create_space(kind, Date.now());
    after(c);
    setTimeout(() => {
      const i = c.creating.indexOf(waiting);
      if (i >= 0) {
        c.creating.splice(i, 1);
        reject(new Problem("Your server didn't answer. Try again in a moment."));
      }
    }, 30_000);
  });
  const key = spaceKey(saved.home, space);
  // A number in use is no new conversation's: nothing takes the place of
  // what this device has there, and nobody is invited into it.
  if (saved.spaces[key] || present(saved.conversations).some((e) => e.conversation === key)) {
    throw new Problem("Your server gave the new conversation the place of one you have already. Try again in a moment.");
  }
  const invites = friends.map(inviteFor);
  const timer = kind === "direct" ? timerForNew() : {};
  const intent = startWith(kind, name, invites, timer.timer);
  saved.spaces[key] = { snapshot: null, intent: JSON.stringify(intent), invites, ...timer };
  listConversation({ conversation: key, host: saved.home, space, kind, name });
  if (instead) replaceDirect(instead, friends[0]);
  if (kind === "direct") {
    // One left here before counts no longer: this one is newer than that.
    const homes = saved.friends.find((f) => f.identity === friends[0].identity)?.homes?.filter((h) => h !== serverName(saved!.home));
    setFriend(friends[0].identity, { dm: key, ...(instead && { again: key, homes }) });
  }
  await persist();
  openSpace(key);
  return key;
}

/// This account's friends among `identities`, at least one.
function chosenFriends(identities: string[]): FriendEntry[] {
  const chosen = present(saved?.friends ?? []).filter((f) => identities.includes(f.identity));
  if (chosen.length === 0) throw new Problem("Choose at least one friend.");
  return chosen;
}

/// The root of the log conversation `key` has, while it is listed or kept
/// here: null where this device doesn't know it.
function rootKnown(key: string): string | null {
  const listed = present(saved!.conversations).find((e) => e.conversation === key)?.root;
  if (listed) return listed;
  const kept = saved!.spaces[key];
  if (!kept) return null;
  return findSpace(key)?.screen.view?.community?.root ?? (kept.intent ? ((JSON.parse(kept.intent) as { root?: string }).root ?? null) : null);
}

/// Joins a conversation a friend invited this account to. A direct one is
/// the one with them from then on, but for one that is replaced already.
/// `sentAt`: when the invite was sent, by their clock.
function joinConversation(from: FriendEntry, invite: Record<string, unknown>, sentAt: number) {
  if (!saved) return;
  const host = parseHost(String(invite.host));
  const space = String(invite.space);
  if (!host || !/^\d+$/.test(space)) return;
  const key = spaceKey(host, space);
  const kind = invite.kind === "group" ? "group" : "direct";
  // An invite handled again, after a newer one: that one stands. And a group
  // is never one with a friend alone, whoever says so.
  if (kind === "direct" && saved.conversations.some((e) => e.conversation === key && (e.kind === "group" || (e.replaced && e.addedAt > (e.removedAt ?? 0))))) return;
  // Nor does an invite put another log in the place of the one known there,
  // or make the conversation with somebody else the one with them.
  const known = rootKnown(key);
  if (known && known !== invite.root) return;
  if (kind === "direct" && present(saved.friends).some((f) => f.identity !== from.identity && f.dm === key)) return;
  const stays = kind === "direct" && settleDirect(from.identity, key, sentAt);
  const intent = JSON.stringify({ join: { inviteCode: invite.inviteCode }, root: invite.root });
  const kept = saved.spaces[key];
  // One being founded here, or whose membership moves to new keys, goes on
  // with that: the invite would take the place of what only it can finish.
  if (kept && kept.intent !== intent && !/"(start|rotate)"/.test(kept.intent ?? "")) {
    // Added again to a group this device knows, perhaps before it learnt of
    // being taken out. The group's server settles it: it is joined anew,
    // keeping the messages this device has, unless it answers that this
    // account is in it, which ends the intent.
    kept.intent = intent;
    const there = findSpace(key);
    // An answer already asked for comes after the invite, and will do.
    const ask = there?.session && there.inIt !== null && connOf(there)?.signedIn;
    if (there) there.inIt = null;
    if (ask) {
      there.session!.open_space(Date.now());
      afterSpace(connOf(there)!, there);
    }
  }
  if (!kept) {
    saved.spaces[key] = { snapshot: null, intent, invites: [], ...(kind === "direct" ? timerForNew() : {}) };
    listConversation({ conversation: key, host, space, kind, name: listedName(invite.name), root: String(invite.root) });
  }
  if (stays) replaceDirect(key, from);
  else if (kind === "direct") setFriend(from.identity, { dm: key, invitedAt: sentAt });
  void persist();
  openSpace(key);
}

/// Decides between the direct conversation this account has with a friend
/// and `next`, which they invite it to. Theirs is taken, and the one before
/// marked as replaced where they started it again after moving home: it
/// is hosted at a home they left, this account's own included, or at
/// neither's home. Where both moved from the same home, not knowing of each
/// other, both started it again: the one of the lower identity key stands,
/// on both sides. An invite older than the one last taken, which waited
/// longer, changes nothing. Returns whether the one before stays the one.
function settleDirect(identity: string, next: string, sentAt: number): boolean {
  const friend = present(saved!.friends).find((f) => f.identity === identity);
  const was = friend?.dm;
  if (!friend || !was || was === next) return false;
  if (sentAt < (friend.invitedAt ?? 0)) return true;
  const at = serverName(hostOf(was));
  const theirs = domainOf(friend.address);
  const left = at !== theirs && (friend.homes ?? []).includes(at);
  const crossed = !left && friend.again === was;
  if (crossed && me!.hex < hexOf(identity)) {
    // The invite to it may lie at the home they left: they get another.
    inviteAgain(was, friend);
    return true;
  }
  if (left || crossed || (at !== serverName(saved!.home) && at !== theirs)) replaceDirect(was, friend);
  return false;
}

/// Marks a direct conversation with `friend` as replaced. What an invite
/// names is theirs to write: a group, or the conversation with somebody
/// else, stays as it is.
function replaceDirect(key: string, friend: FriendEntry) {
  if (saved!.conversations.some((e) => e.conversation === key && e.kind === "group")) return;
  if (present(saved!.friends).some((f) => f.identity !== friend.identity && f.dm === key)) return;
  replaceConversation(key, friend.name);
}

/// Invites `friend` once more to conversation `key`, which this account
/// started, unless an invite still waits here.
function inviteAgain(key: string, friend: FriendEntry) {
  const kept = saved?.spaces[key];
  if (!kept || kept.invites.length > 0) return;
  const { host, space } = { host: hostOf(key), space: spaceOf(key) };
  if (saved!.outbox.some((o) => o.recipient === friend.identity && o.kind.host === host && o.kind.space === space)) return;
  kept.invites = [inviteFor(friend)];
  const s = findSpace(key);
  if (s) sendInvites(s);
}

/// The name an invite gives a conversation: none for a sealed placeholder,
/// so its title comes from its members until the log's name opens.
function listedName(name: unknown): string {
  const text = String(name ?? "");
  return SEALED_PLACEHOLDERS.includes(text) ? "" : text;
}

/// The title a conversation is shown by: the friend's name for a direct
/// one, else its name or its members'.
function title(entry: ConversationEntry, s: Space | null): string {
  if (entry.kind === "direct") {
    const friend = present(saved!.friends).find((f) => f.dm === entry.conversation);
    if (friend) return friend.name;
  }
  const others = (s?.screen.view?.community?.members ?? []).filter((m) => m.id !== me?.hex).map((m) => m.name);
  // With someone no longer a friend: still by their name.
  if (entry.kind === "direct" && others.length > 0) return others.join(", ");
  if (entry.name) return entry.name;
  return entry.kind === "group" ? unnamedGroup(others) : "Conversation";
}

/// A conversation's call, from its view: the server's word on who is in
/// its text channel's call.
function conversationCall(view: View | null): ConversationCall | null {
  const community = view?.community;
  const channel = community?.channels.find((c) => c.kind === "text" && c.canView);
  if (!view || !community || !channel || channel.voice.length === 0) return null;
  const names = new Map(community.members.map((m) => [m.id, shownName(m)]));
  // Those blocked come last, and a call with no one else doesn't ring.
  const ignored = (id: string) => Number(blocked().has(id));
  const others = [...new Set(channel.voice.map((p) => p.identity))]
    .filter((id) => id !== view.me)
    .sort((a, b) => ignored(a) - ignored(b));
  return {
    channel: channel.id,
    names: others.map((id) => names.get(id) ?? "Someone"),
    address: community.members.find((m) => m.id === others[0])?.address,
    mine: channel.voice.some((p) => p.identity === view.me),
    startedAt: others.length > 0 && others.every(ignored) ? null : channel.callStarted,
    canConnect: channel.canConnect,
    canSpeak: channel.canSpeak,
    canVideo: channel.canVideo,
    canShareScreen: channel.canShareScreen,
  };
}

/// How long a call rings (docs/design/0001).
const RINGS_MS = 60_000;

/// Whether a call goes on that a move of its conversation would part: two are
/// in it, or it still rings. Somebody who stays in one alone holds up no move.
function callHolds(view: View | null): boolean {
  const call = conversationCall(view);
  if (!call) return false;
  const rings = call.startedAt !== null && Math.abs(Date.now() - call.startedAt) < RINGS_MS;
  return call.names.length + Number(call.mine) > 1 || rings;
}

/// When `e` was last written in, else when it came on the list, in Unix
/// seconds.
function lastWritten(e: ConversationEntry): number {
  const lists = Object.values(findSpace(e.conversation)?.screen.messages ?? {});
  return Math.max(e.addedAt / 1000, ...lists.map((l) => l.at(-1)?.serverTime ?? 0));
}

/// The other person in the direct conversation of `s`, while it is known
/// whether they are online.
function presenceIn(s: Space | null): Presence | null {
  const { view } = s?.screen ?? {};
  const other = s && connOf(s)?.signedIn ? view?.community?.members.find((m) => m.id !== view.me) : null;
  return other ? { online: other.online, ...(other.status ? { status: other.status } : {}) } : null;
}

/// How often the owner's app asks how its server's machine is doing, and
/// after how long at the soonest once it signed in again.
const HOST_STATE_MS = 3_600_000;
const HOST_STATE_AGAIN_MS = 60_000;

/// Asks this account's own server how its machine is doing, once this
/// account owns the community there and it is time.
function askHostState() {
  const c = saved?.home ? conns.get(saved.home) : undefined;
  if (!(ownsServer(c) || administersServer(c)) || !c.signedIn || !c.session || Date.now() - (c.hostStateAsked ?? 0) < (c.hostStateDue ? HOST_STATE_AGAIN_MS : HOST_STATE_MS)) return;
  c.hostStateAsked = Date.now();
  c.hostStateDue = false;
  c.session.fetch_host_state(Date.now());
  flush(c);
}

setInterval(askHostState, 60_000);

/// Whether this account owns the community of `c`'s own server.
function ownsServer(c: Conn | undefined): c is Conn {
  const view = !c || c.community ? null : c.screen.view;
  return !!view?.community?.members.some((m) => m.id === view.me && m.owner);
}

/// Whether this account is another administrator of that community.
function administersServer(c: Conn | undefined): c is Conn {
  const community = !c || c.community ? null : c.screen.view?.community;
  return !!community && !ownsServer(c) && (BigInt(community.permissions) & P.administrator) !== 0n;
}

/// Has the machine of this account's own server do `wish`, or say anew how it
/// is. Fails with what the server says to it.
async function askHost(wish?: "backup" | "update") {
  const c = saved?.home ? conns.get(saved.home) : undefined;
  if (!ownsServer(c)) return;
  if (!c.signedIn || !c.session) throw new Problem("Your server can't be reached right now.");
  c.hostStateAsked = Date.now();
  if (!wish) {
    c.session.fetch_host_state(Date.now());
    flush(c);
    return;
  }
  const { session } = c;
  const refused = await new Promise<string | null>((done) => {
    const late = setTimeout(() => c.hostWish?.("Your server didn't answer. Look again in a moment."), 15_000);
    c.hostWish = (why) => {
      clearTimeout(late);
      c.hostWish = undefined;
      done(why);
    };
    session.ask_host(wish === "update", Date.now());
    flush(c);
  });
  if (refused) throw new Problem(refused);
}

function homeScreen(): HomeScreen | null {
  if (!saved) return null;
  const home = saved.home ? conns.get(saved.home) : undefined;
  const waiting = new Set(saved.outbox.map((o) => o.recipient));
  // A direct conversation with someone blocked is off the list, once it is
  // no longer the one shown.
  const conversations = present(saved.conversations).filter(
    (e) => saved!.spaces[e.conversation] && ((atHome && e.conversation === selected) || !blockedIn(e)),
  );
  // The one last written in first, as this device knows them.
  const wrote = new Map(conversations.map((e) => [e, lastWritten(e)]));
  conversations.sort((a, b) => wrote.get(b)! - wrote.get(a)!);
  const shown = selected ? conversations.find((e) => e.conversation === selected) : undefined;
  const s = shown ? findSpace(shown.conversation) : null;
  let conversation: ConversationScreen | null = null;
  if (shown && s) {
    const { failures: _, ...screen } = s.screen;
    conversation = {
      ...screen,
      uploads: uploadsFor(s.key),
      name: title(shown, s),
      kind: shown.kind,
      blocked: blockedIn(shown),
      connection: connOf(s)?.screen.connection ?? "offline",
      replaced: shown.replaced === true,
      gone: isGone(shown),
      host: serverName(hubOf(s).host),
      moveTo: readOnly(s) ? [] : otherHomes(s),
      homes: readOnly(s) ? [] : otherHomes(s),
      keptAtHome: saved.spaces[s.key]?.replica !== undefined,
      network: readOnly(s) ? [] : networkOf(hubOf(s).host),
      reading: readOnly(s) ? serverName(hubOf(s).host) : null,
      keyChange: keyChangeIn(shown.conversation),
      readFrom: readOnly(s) && s.host !== saved.home ? serverName(s.host) : null,
      joining: shown.kind === "group" ? joiningOf(s) : null,
      invited: shown.kind === "group" ? invitedTo(s) : [],
      people: peopleOf(s.key),
    };
  }
  return {
    friends: shownFriends().map((f) => ({
      identity: f.identity,
      hex: hexOf(f.identity),
      address: f.address,
      name: f.name,
      conversation: f.dm ?? null,
      waiting: waiting.has(f.identity),
    })),
    requests: requests.filter((r) => !blocked().has(r.hex) && (!strict("noStrangers") || isMet(r.hex))),
    // An ask kept after a friend's group invite waits only for their
    // answer: they are listed as a friend, not as a request to cancel.
    asked: Object.entries(saved.asked)
      .filter(([identity]) => !present(saved!.friends).some((f) => f.identity === identity))
      .map(([identity, a]) => ({
      identity,
      address: a.address,
      name: a.name,
      waiting: waiting.has(identity),
    })),
    keyDoubts: (saved.keyDoubts ?? [])
      .filter((d) => d.shown && !d.done)
      .map(({ address, name, held, seen, from }) => ({
        ...{ address, name, from, held: hexOf(held.key), seen: hexOf(seen.key) },
        friend: present(saved!.friends).find((f) => f.identity === held.key)?.identity ?? null,
      })),
    conversations: conversations.map((e) => {
      const space = findSpace(e.conversation);
      return {
        key: e.conversation,
        name: title(e, space),
        kind: e.kind,
        replaced: e.replaced === true,
        ...conversationBadge(e.conversation, space),
        call: conversationCall(space?.screen.view ?? null),
        other: e.kind === "direct" ? presenceIn(space) : null,
      };
    }),
    conversation,
    dmsAtHome: saved.dmsAtHome,
    devices: devices(saved),
    address: info(keysOf(saved).document).address,
    displayName: info(keysOf(saved).document).displayName,
    moved: movedScreen(),
    passwordChanged: accountChange(saved, "password"),
    newSignIns: accountChange(saved, "sign-in"),
    passkeyAdded: accountChange(saved, "passkey-added"),
    passkeyRemoved: accountChange(saved, "passkey-removed"),
    passwordWaiting: waitingScreen(saved),
    heardMove: heardScreen(),
    listsChangedAt,
    listsFrom: saved.listsFrom ?? null,
    ...(saved.lockLeft && !store?.asksProof() ? { lockLeft: true } : {}),
    lacking: listsLacking.length > 0 ? { items: listsLacking, names: itemNames(listsLacking) } : null,
    heardKeys: saved.heardKeys === true,
    // One listed again since it was signed out is shown as listed only.
    ...(ownsServer(home) && home.hostState ? { hostState: named(home, home.hostState) } : {}),
    ...(administersServer(home) && home.needsOwner ? { needsOwner: { owner: home.screen.view!.community!.members.find((m) => m.owner)?.name ?? "" } } : {}),
    ...(passwordKnown === false && !movedTo() ? { noPassword: true } : {}),
    signedOut: signedOut.filter((d) => !info(keysOf(saved!).document).devices.some((l) => l.device === d.device)),
    helpers: helpers.screen(),
    notice: homeNotice,
  };
}

/// How long a conversation's server is out of reach before it is shown as
/// gone: read-only, and for a group, with a way to start it again.
const GONE_AFTER_MS = 7 * 24 * 3600 * 1000;

/// Whether conversation `e` is shown as gone: replaced, or its server out
/// of reach a week.
function isGone(e: ConversationEntry): boolean {
  if (e.replaced) return true;
  if (!saved) return false;
  const home = spaceConn(saved.home);
  return (
    // Judged only while this device reaches its home, so a device that
    // was itself offline a week doesn't count every conversation gone,
    home?.signedIn === true &&
    // and has failed to reach the conversation's server since, so a
    // week's outage of this device's own network doesn't show it gone
    // before that server had its chance.
    (spaceConn(hostOf(e.conversation))?.failedAt ?? 0) > home.signedInAt &&
    Date.now() - (saved.unreachable?.[hostOf(e.conversation)] ?? Infinity) >= GONE_AFTER_MS
  );
}

/// Where this account moved, when its newest document names another
/// server than this device's home, with the host this device reaches that
/// server at.
function movedTo(): { address: string; host: string } | null {
  if (!saved) return null;
  const address = info(keysOf(saved).document).address;
  const domain = domainOf(address);
  if (!domain || domain === serverName(saved.home)) return null;
  const host = hostNaming(present(saved.list).map((e) => e.server), domain) ?? domain;
  return { address, host };
}

function movedScreen(): HomeScreen["moved"] {
  const moved = movedTo();
  return moved && { ...moved, untold: homeUntold };
}

function heardScreen(): HomeScreen["heardMove"] {
  if (!saved?.heardMove || !moveAsked) return null;
  const { document, deviceSeed } = keysOf(saved);
  const heard = info(saved.heardMove);
  const device = public_key_of(deviceSeed);
  return {
    address: heard.address === info(document).address ? null : heard.address,
    removed: !heard.devices.some((d) => d.device === device),
  };
}

// -- Friends and the inbox ------------------------------------------------------

/// Calls this account's own server's account API.
async function account(method: string, path: string, body?: unknown, headers: Record<string, string> = {}): Promise<Response> {
  const token = saved?.token;
  if (!token) throw new Problem("Sign in again on this device to use friends.");
  // The old home of an account that moved keeps nothing new of it.
  const moved = movedTo();
  if (moved && method !== "GET") {
    throw new Problem(`Your account moved to ${moved.address}. Sign in there to keep using it on this device.`);
  }
  return authed(token, method, path, body, headers);
}

/// A host of `domain`'s that this device deals with anyway: a server in its
/// list, or a private one whose door it has, of a friend or somebody it asked
/// to be one. Null for one that others named, which would learn this device's
/// network address from being asked anything.
function knownHost(domain: string): string | null {
  const joined = hostNaming(conns.keys(), domain);
  if (joined) return joined;
  return anyDoorOf(domain) && (homeOfFriend(domain) || homeOfAsked(domain)) ? domain : null;
}

function homeOfFriend(domain: string): boolean {
  return present(saved?.friends ?? []).some((f) => domainOf(f.address) === domain);
}

function homeOfAsked(domain: string): boolean {
  return Object.values(saved?.asked ?? {}).some((a) => domainOf(a.address) === domain);
}

/// Reads under way through the home, and those waiting for a place: a
/// community's profiles are all wanted at once.
let viaHome = 0;
const viaHomeNext: (() => void)[] = [];
const VIA_HOME_AT_ONCE = 6;
/// Whether the home says that a server is away, or gives or denies what was
/// asked of it.
async function answerOfHome(response: Response): Promise<"away" | "answer"> {
  const type = response.headers.get("content-type") ?? "";
  // Only its own 404 says that nobody has the name.
  if (response.ok || (response.status === 404 ? type.startsWith("application/json") : response.status < 500)) return "answer";
  // Caddy answers so too while the home itself is away.
  const said = (await response
    .clone()
    .json()
    .catch(() => null)) as { code?: string } | null;
  if (response.status === 502 && said?.code === "UNAVAILABLE") return "away";
  throw new Problem("Your server can't be reached right now. Try again in a moment.");
}

/// What `domain`'s server publishes of `name`: from it, where this device
/// deals with it, else through the home. Null where that server is away.
/// Throws where the one asked doesn't answer.
/// `fresh`: past every cache.
async function published(domain: string, what: "id" | "profile" | "rotation", name: string, fresh = false): Promise<Response | null> {
  const path = `${what}/${encodeURIComponent(name)}`;
  const from = (host: string) =>
    fetch(`${host && originOf(host)}/.well-known/moose/${path}`, {
      cache: what !== "id" ? "no-store" : fresh ? "reload" : "default",
      signal: AbortSignal.timeout(HOME_TIMEOUT_MS),
    });
  const known = domain === serverName(saved!.home) ? "" : knownHost(domain);
  if (known !== null) return from(known);
  if (viaHome >= VIA_HOME_AT_ONCE) await new Promise<void>((next) => viaHomeNext.push(next));
  else viaHome++;
  try {
    // Whoever asks from a private server gave its door along, which the home
    // needs to get in there.
    const door = anyDoorOf(domain);
    const response = await account("GET", `/v1/account/elsewhere/${domain}/${path}`, undefined, door ? { "moose-door-there": door } : {});
    if (what === "rotation") return response.status === 200 || response.status === 204 ? response : null;
    return (await answerOfHome(response)) === "away" ? null : response;
  } finally {
    const next = viaHomeNext.shift();
    if (next) next();
    else viaHome--;
  }
}

/// A home's answer to a lookup that names nobody, as against none.
class Unknown extends Problem {}

type Found = { identity: string; hex: string; address: string; name: string; version: number; held: HeldKey };

/// The identity an address names, read from its home server.
async function lookUp(address: string): Promise<Found> {
  const text = address.trim().toLowerCase();
  const found = await documentAt(text);
  if (found.address !== text) throw new Unknown(`${domainOf(text)} gave a different person for ${text}.`);
  return found;
}

/// The identity document the server `address` names keeps under its name,
/// which names another address once the person moved home.
async function documentAt(address: string): Promise<Found> {
  const found = await answerOf(address);
  // Every answer is held against what this account knows already.
  void keyChecks.look(address.trim().toLowerCase(), found.held, { kind: "home" });
  return found;
}

async function answerOf(address: string, fresh = false): Promise<Found> {
  const text = address.trim().toLowerCase();
  const at = text.lastIndexOf("@");
  const domain = domainOf(text);
  const name = text.slice(0, at);
  if (at <= 0 || !domain) throw new Problem("Enter an address such as ada@chat.example.");
  const away = () =>
    new Problem(
      `${domain} can't be reached right now. Check the address, or try again later. If it's a private server, ask them to add you, or paste its link under "Add a server" first.`,
      "UNREACHABLE",
    );
  let response: Response | null;
  try {
    response = await published(domain, "id", name, fresh);
  } catch (error) {
    // The home's own words, where it is the one that can't be asked.
    throw error instanceof Problem ? error : away();
  }
  if (!response) throw away();
  if (response.status === 404) throw new Unknown(`No one has the address ${text}.`);
  if (!response.ok) {
    const said = await refusalOf(response, domain);
    throw response.status === 429 || response.status >= 500 ? new Problem(said, undefined, response.status) : new Unknown(said);
  }
  const found = JSON.parse(identity_of(new Uint8Array(await response.arrayBuffer()))) as Found;
  heldBy.set(found.identity, found.held);
  return { ...found, name: personName(found.name) };
}

/// What the answers read since the app started named with each key.
const heldBy = new Map<string, HeldKey>();
const knownHeld = (identity: string): Pick<FriendEntry, "held"> => (heldBy.has(identity) ? { held: heldBy.get(identity) } : {});

/// Senders whose homes confirmed them, as `identity address`, and those
/// whose homes didn't, with when to ask again.
const confirmed = new Set<string>();
/// The document version each confirmation saw, by the same key.
const confirmedVersions = new Map<string, number>();
const unconfirmed = new Map<string, number>();
const unreachable = new Map<string, number>();
/// Those of `unconfirmed` whose home gave no answer about them.
const unanswered = new Map<string, number>();
const ASK_AGAIN_MS = 5 * 60 * 1000;

function confirmedNow(address: string, identity: string): boolean {
  return confirmed.has(`${identity} ${address}`);
}

/// Whether `address`'s home names `identity` for it: an item's sender is
/// only trusted once it does. A home that can't be reached, or answers
/// otherwise, confirms nothing, and is asked again only after a while, so
/// the item waits for a later look.
function verified(address: string, identity: string): Promise<boolean> {
  const key = `${identity} ${address}`;
  // One question at a time, however many wait for its answer.
  const asking = askingHomes.get(key) ?? askHome(key, address, identity).finally(() => askingHomes.delete(key));
  askingHomes.set(key, asking);
  return asking;
}
const askingHomes = new Map<string, Promise<boolean>>();

async function askHome(key: string, address: string, identity: string): Promise<boolean> {
  if (confirmed.has(key)) return true;
  // A home that couldn't be reached is asked about no one for a while.
  const domain = domainOf(address) ?? "";
  if ((unconfirmed.get(key) ?? 0) > Date.now() || (unreachable.get(domain) ?? 0) > Date.now()) return false;
  let ok = false;
  try {
    const found = await lookUp(address);
    ok = found.identity === identity;
    if (ok) confirmedVersions.set(key, found.version);
  } catch (e) {
    // Unreachable or unknown: not confirmed.
    if (!(e instanceof Unknown)) unanswered.set(key, Date.now() + ASK_AGAIN_MS);
    if (e instanceof Problem && e.code === "UNREACHABLE") unreachable.set(domain, Date.now() + ASK_AGAIN_MS);
  }
  if (ok) confirmed.add(key);
  else unconfirmed.set(key, Date.now() + ASK_AGAIN_MS);
  return ok;
}

/// The document version whose home confirmed `who`'s address, so a
/// friend's address is never later taken from an older one.
function confirmedVersion(who: { identity: string; address: string }): number | undefined {
  return confirmedVersions.get(`${who.identity} ${who.address}`);
}

/// How long a home is given to answer a lookup or take an item.
const HOME_TIMEOUT_MS = 10_000;
/// How often the home before this one is asked whether the account is back.
const LOOK_BACK_MS = 3_600_000;
/// How long a request of the account's may take, its answer included.
const ACCOUNT_TIMEOUT_MS = 30_000;
/// Those that can carry megabytes: the vault, read or sent with changed
/// keys or a new account, which a move fills, and an inbox. They take as
/// long as the connection needs, once the vault has begun to come (`begun`).
const LARGE = /^\/v1\/(inbox$|account\/(vault|rotate\/finish$|(passkey|password)\/register\/finish$))/;

/// The answer to a request of the account's, which has to begin in time:
/// where one never does, all that waits for the vault would wait with it.
async function begun(ask: (signal: AbortSignal) => Promise<Response>): Promise<Response> {
  const late = new AbortController();
  const timer = setTimeout(() => late.abort(), ACCOUNT_TIMEOUT_MS);
  try {
    return await ask(late.signal);
  } finally {
    clearTimeout(timer);
  }
}

/// What limits the time a request to `path` takes.
function limitOf(path: string): { signal?: AbortSignal } {
  return LARGE.test(path) ? {} : { signal: AbortSignal.timeout(ACCOUNT_TIMEOUT_MS) };
}

/// Lets `identity` send this account answers and invites: for good as a
/// friend, else for a while as someone asked.
async function allow(identity: string, friend: boolean) {
  await refusal(await account("PUT", `/v1/inbox/contacts/${identity}`, { friend }));
}

/// Throws what the server said when it didn't take a change.
async function refusal(response: Response) {
  if (response.ok) return;
  throw new Problem(await refusalOf(response, "Your server"));
}

/// Stops `identity` sending this account answers and invites; refused
/// changes nothing here, so the person can try again.
async function forgetContact(identity: string) {
  await refusal(await account("DELETE", `/v1/inbox/contacts/${identity}`));
}

type FriendFields = Partial<Omit<FriendEntry, "identity" | "addedAt" | "removedAt">>;

/// Changes what is kept of a friend, just after its last change: another
/// device that took them off the list meanwhile wins.
function noteFriend(identity: string, fields: FriendFields) {
  setFriend(identity, fields, 0);
}

function setFriend(identity: string, fields: FriendFields, at = Date.now()) {
  if (!saved) return;
  // A friend removed and added again keeps the conversation they had.
  const current = saved.friends.find((f) => f.identity === identity);
  const { identity: _, addedAt: _a, removedAt: _r, ...kept } = current ?? ({} as Partial<FriendEntry>);
  saved.friends = JSON.parse(
    mark_entry(JSON.stringify(saved.friends), "identity", identity, true, at, JSON.stringify({ ...kept, ...fields })),
  ) as FriendEntry[];
  void keepChoice();
  void syncVault("friends");
}

// -- Blocking people -------------------------------------------------------------
//
// What someone blocked sends still arrives, as a shared place gives every
// member what is sent there; this account's apps then keep it out of sight.
// Nothing is asked of any server, whose refusal would tell them.

let blockedNow: { list: BlockedEntry[] | undefined; keys: Set<string> } = { list: undefined, keys: new Set() };

/// Every key blocked, hex.
function blocked(): Set<string> {
  const list = saved?.blocked;
  if (blockedNow.list !== list) blockedNow = { list, keys: blockedKeys(present(list ?? [])) };
  return blockedNow.keys;
}

/// The friends shown: none blocked, who stay friends behind it.
function shownFriends(): FriendEntry[] {
  const friends = present(saved?.friends ?? []);
  return blocked().size === 0 ? friends : friends.filter((f) => !blocked().has(hexOf(f.identity)));
}

/// The key of the person blocked that direct conversation `entry` is with,
/// hex, or null.
function blockedIn(entry: ConversationEntry): string | null {
  if (entry.kind !== "direct" || blocked().size === 0) return null;
  const people = [
    ...saved!.friends.filter((f) => f.dm === entry.conversation).map((f) => hexOf(f.identity)),
    ...(findSpace(entry.conversation)?.screen.view?.community?.members ?? []).map((m) => m.id),
  ];
  return people.find((id) => blocked().has(id)) ?? null;
}

type BlockedFields = Pick<BlockedEntry, "name" | "address" | "also">;

function markBlocked(identity: string, on: boolean, fields: BlockedFields | null, at = Date.now()) {
  if (!saved) return;
  saved.blocked = JSON.parse(
    mark_entry(JSON.stringify(saved.blocked), "identity", identity, on, at, JSON.stringify(fields ?? {})),
  ) as BlockedEntry[];
}

/// Changes what is known of someone blocked, stamped just past their entry
/// (`mark_entry` never stamps earlier): nobody chose anything now, so an
/// unblock made on another device since they were blocked still stands.
function describeBlocked(identity: string, fields: BlockedFields) {
  markBlocked(identity, true, fields, 0);
}

/// Keeps the keys `view` shows someone blocked to have besides those known.
function learnBlocked(view: View) {
  if (blocked().size === 0 || !view.community) return;
  const learnt = learnKeys(present(saved!.blocked), view.community.members);
  if (learnt.length === 0) return;
  for (const { identity, name, address, also } of learnt) describeBlocked(identity, { name, address, also });
  void persist();
  void syncVault("blocked");
}

/// After who is blocked changed from `before`: what they share shows or
/// hides, and their direct conversations wake this device or no longer do.
function blockedChanged(before: Set<string>) {
  const now = blocked();
  if (before.size === now.size && [...now].every((k) => before.has(k))) return;
  for (const s of allSpaces()) if (s.screen.view?.community) learnBlocked(s.screen.view);
  for (const c of allConns()) if (c.screen.view?.community) learnBlocked(c.screen.view);
  pushProfiles();
  statuses.settle();
  for (const e of present(saved!.conversations)) {
    const s = e.kind === "direct" ? findSpace(e.conversation) : null;
    if (s?.screen.view?.member) void wake(s.key, s, true);
  }
}

async function block(identity: string, name: string, address?: string) {
  if (!saved || !me) throw new Problem("Make an account first.");
  if (!/^[0-9a-f]{64}$/.test(identity)) throw new Problem("That person can't be blocked.");
  const own = [me.hex, ...allConns().map((c) => c.screen.view?.me)];
  if (own.includes(identity)) throw new Problem("That's you.");
  const before = blocked();
  const also = saved.blocked.find((e) => e.identity === identity)?.also;
  markBlocked(identity, true, { name, address, ...(also ? { also } : {}) });
  blockedChanged(before);
  // What was asked of them, or by them, is over: an answer of theirs that
  // comes later finds nothing asked.
  const theirs = (key: string) => blocked().has(hexOf(key));
  for (const asked of Object.keys(saved.asked)) if (theirs(asked)) delete saved.asked[asked];
  saved.outbox = saved.outbox.filter((o) => !theirs(o.recipient));
  const dropped = requests.filter((r) => theirs(r.identity));
  requests = requests.filter((r) => !dropped.includes(r));
  const kept = keepChoice();
  push();
  await kept;
  void syncVault("blocked");
  for (const r of dropped) void account("DELETE", `/v1/inbox/${r.id}`).catch(() => null);
}

async function unblock(identity: string) {
  if (!saved) return;
  const before = blocked();
  for (const e of entriesOf(present(saved.blocked), [identity])) markBlocked(e.identity, false, null);
  blockedChanged(before);
  const kept = keepChoice();
  push();
  await kept;
  void syncVault("blocked");
}

// -- Verifying contacts --------------------------------------------------------

/// A hex identity key as base64url, or null if it isn't one.
function b64OfHex(hex: string): string | null {
  if (!/^[0-9a-f]{64}$/.test(hex)) return null;
  return b64(Uint8Array.from(hex.match(/../g)!.map((h) => parseInt(h, 16))));
}

/// The name a community view shows for whichever of `identities`
/// (base64url) is a member of it.
function memberName(view: View | null, ...identities: string[]): string | null {
  const hexes = identities.map(hexOf);
  const m = view?.community?.members.find((m) => hexes.includes(m.id));
  return m ? m.nickname || m.name : null;
}

function isVerified(identity: string): boolean {
  return present(saved?.verified ?? []).some((v) => v.identity === identity && !v.changedTo);
}

/// Whether `old` was verified until a log moved it to `next`, as any
/// device of the account recorded.
function verifiedUntil(old: string, next: string): boolean {
  return present(saved?.verified ?? []).some((v) => v.identity === old && v.changedTo === next);
}

/// Marks `identity` verified or not, on every device of the account.
function setVerified(identity: string, verified: boolean) {
  if (!saved) return;
  // A new check clears what an earlier key change recorded.
  const extra = verified ? JSON.stringify({ changedTo: null }) : "{}";
  saved.verified = JSON.parse(
    mark_entry(JSON.stringify(saved.verified), "identity", identity, verified, Date.now(), extra),
  ) as VerifiedEntry[];
  // Checking the number again settles any notice that it changed.
  if (verified) for (const n of saved.keyNotices) if (n.next === identity) n.seen = true;
  void keepChoice();
  void syncVault("verified");
  push();
}

/// Records that a log moved `old`'s identity to `next`, for a friend or a
/// person this account verified: a notice shown until acknowledged, and
/// the verified mark dropped, since the number checked was the old key's.
/// For someone verified, sending in their direct conversation waits until
/// the notice is acknowledged. Each change is noted once: every log the
/// person shares reports it, and an acknowledged notice is kept, hidden,
/// a while for that. The mark is not removed but records the key it moved
/// to, so another device of the account that hears of the change after
/// the vault told it holds the conversation too.
function noteKeyChange(old: string, next: string, name: string | null) {
  if (!saved || old === me?.identity) return;
  // The account already checked the key it moved to: settled, as when a
  // device linked later replays the change from the log's start.
  if (isVerified(next)) return;
  const now = Date.now();
  saved.keyNotices = saved.keyNotices.filter((n) => !n.seen || now - n.at < FOLLOW_FOR_MS);
  if (saved.keyNotices.some((n) => n.next === next)) return;
  const friend = present(saved.friends).find((f) => f.identity === old);
  const verified = isVerified(old) || verifiedUntil(old, next);
  // A change in a row with one not yet acknowledged replaces it.
  const earlier = saved.keyNotices.find((n) => n.next === old && !n.seen);
  if (!friend && !verified && !earlier) return;
  saved.keyNotices = [
    ...saved.keyNotices.filter((n) => n !== earlier),
    {
      old: earlier?.old ?? old,
      next,
      name: friend?.name ?? name ?? earlier?.name ?? "Someone",
      at: now,
      hold: verified || earlier?.hold === true,
    },
  ];
  if (verified && !verifiedUntil(old, next)) {
    saved.verified = JSON.parse(
      mark_entry(JSON.stringify(saved.verified), "identity", old, true, now, JSON.stringify({ changedTo: next })),
    ) as VerifiedEntry[];
    void syncVault("verified");
  }
  void persist();
  push();
}

/// Holds the conversation of each person the vault says is verified
/// whose key this device already heard move: a log can report the change
/// before the vault brings the mark, which the notice made then didn't
/// hold for.
function holdForKnownChanges() {
  if (!saved) return;
  for (const v of present(saved.verified)) {
    const next =
      v.changedTo ??
      saved.follows?.find((f) => f.old === v.identity)?.next ??
      saved.keyNotices.find((n) => n.old === v.identity)?.next;
    if (!next) continue;
    // One of a later change in a row stands for this one too.
    const notice = saved.keyNotices.find((n) => n.next === next) ?? saved.keyNotices.find((n) => n.old === v.identity && !n.seen);
    if (!notice) {
      // Only a change this device heard and still follows: a mark alone
      // may be for a change another device acknowledged long ago.
      if (saved.follows?.some((f) => f.old === v.identity && f.next === next)) noteKeyChange(v.identity, next, null);
      continue;
    }
    if (!notice.seen) notice.hold = true;
    if (v.changedTo !== next) {
      saved.verified = JSON.parse(
        mark_entry(JSON.stringify(saved.verified), "identity", v.identity, true, Date.now(), JSON.stringify({ changedTo: next })),
      ) as VerifiedEntry[];
      void syncVault("verified");
    }
  }
}

/// Acknowledges the notice that `identity`'s key changed.
function keyChangeSeen(identity: string) {
  if (!saved) return;
  for (const n of saved.keyNotices) if (n.next === identity) n.seen = true;
  void keepChoice();
  void tellFriends();
  push();
}

function unseen(): Saved["keyNotices"] {
  return saved?.keyNotices.filter((n) => !n.seen) ?? [];
}

/// Whether nothing is sent to them until the person answered `n`: they were
/// verified before, or the person chose so for every friend.
const holdsBack = (n: Saved["keyNotices"][number]) => n.hold || strict("anyKeyChange");

function shownChange(n: Saved["keyNotices"][number]): KeyChange {
  return { identity: hexOf(n.next), old: hexOf(n.old), name: n.name, hold: holdsBack(n), verified: n.hold };
}

function contacts(): Contacts {
  if (!saved) return { verified: [], changed: [] };
  return {
    verified: present(saved.verified)
      .filter((v) => !v.changedTo)
      .map((v) => hexOf(v.identity)),
    changed: unseen().map(shownChange),
  };
}

/// The key change not yet acknowledged of the other person in direct
/// conversation `key`: the friend whose conversation it is, or a member
/// its log lists.
function keyChangeIn(key: string): KeyChange | null {
  if (!saved || !present(saved.conversations).some((e) => e.conversation === key && e.kind === "direct")) return null;
  const people = new Set(saved.friends.filter((f) => f.dm === key).map((f) => f.identity));
  for (const m of findSpace(key)?.screen.view?.community?.members ?? []) {
    const id = b64OfHex(m.id);
    if (id && id !== me?.identity) people.add(id);
  }
  const n = unseen().find((n) => people.has(n.old) || people.has(n.next));
  return n ? shownChange(n) : null;
}

/// The other person's identity key, base64url, for a contact check.
function contactKey(hex: string): string {
  const identity = b64OfHex(hex);
  if (!identity || !me) throw new Problem("That person can't be checked.");
  if (identity === me.identity) throw new Problem("That's you.");
  return identity;
}

/// A log moved `old`'s identity to the key `next`. A log checks that
/// against the recovery key it first saw with `old`, which whoever held
/// `old` then chose: a thief with a friend's stolen key could found a log
/// of their own. So the friend is followed only once their home, which
/// takes a new key only by their own recovery key, names `next` for them.
/// Kept until then, so a home that can't be reached is asked again.
function follow(old: string, next: string, name: string | null) {
  if (!saved) return;
  if (blocked().has(hexOf(old)) && !blocked().has(hexOf(next))) {
    const before = blocked();
    for (const e of entriesOf(present(saved.blocked), [hexOf(old)])) {
      describeBlocked(e.identity, { name: e.name, address: e.address, also: [...(e.also ?? []), hexOf(next)] });
    }
    blockedChanged(before);
    void persist();
    void syncVault("blocked");
  }
  noteKeyChange(old, next, name);
  const follows = (saved.follows ??= []);
  if (!follows.some((f) => f.old === old && f.next === next)) {
    follows.push({ old, next, at: Date.now() });
    void persist();
  }
  void syncInbox();
}

/// The member keys beside whose name the list says in this run of the app that
/// they changed; `Saved.keysTold` has those of every run.
const tellingKeys = new Set<string>();
const KEYS_TOLD_KEPT = 1000;

/// `view`, each member marked whose changed keys the list told of in an earlier
/// run: somebody who never writes isn't to carry that for ever.
function withKeysTold(view: View): View {
  const told = new Set(saved?.keysTold);
  for (const m of view.community?.members ?? []) {
    if (m.keysChanged === "unread" && told.has(m.id) && !tellingKeys.has(m.id)) m.keysTold = true;
  }
  return view;
}

/// Follows each member of `view` whose community moved them to a new key
/// behind which another identity stands: a log tells only of the keys made for it, not of the identity a
/// friend or a verified person is known by.
function learnChanged(view: View) {
  checkKeysSoon();
  for (const m of view.community?.members ?? []) {
    if (!saved || !m.was?.length) continue;
    const next = b64OfHex(m.identity);
    for (const old of m.was.map(b64OfHex)) {
      if (!old || !next) continue;
      const known = isVerified(old) || present(saved.friends).some((f) => f.identity === old) || unseen().some((n) => n.next === old);
      if (!known || saved.follows?.some((f) => f.old === old && f.next === next) || saved.keyNotices.some((n) => n.next === next)) continue;
      // A view is read while the screen is being sent.
      queueMicrotask(() => follow(old, next, m.nickname || m.name));
    }
  }
}

/// Until when each two names under one member key aren't asked about again: a
/// home may have what tells later (Unix ms).
const doubtsAsked = new Map<string, number>();
const DOUBT_AGAIN_MS = 3_600_000;
/// Until when a member, by their key, isn't doubted aloud, as their home may yet
/// say that they changed their keys. Once for each until that is settled, so
/// whoever names one identity after another can't keep it quiet; and only where
/// the doubt arose since the app started: an old one is told at once.
const doubtQuiet = new Map<string, number>();
const DOUBT_QUIET_MS = 15_000;
const isQuiet = (id: string) => (doubtQuiet.get(id) ?? 0) > Date.now();

/// Where something under a member's key named another identity than theirs, asks
/// their home whether they changed their keys: only what their recovery key
/// signed makes the two one person.
function settleDoubts(session: Session, view: View) {
  for (const { id, doubt } of view.community?.members ?? []) {
    if (!doubt) {
      if (doubtQuiet.size > 0) doubtQuiet.delete(id);
      continue;
    }
    const { held, fresh } = doubt;
    const shows = () => {
      // It may have closed, or been read again, while the home answered.
      const c = [...conns.values()].find((one) => engineOf(one) === session);
      if (!c) return;
      flush(c);
      // Nothing the engine tells of changed where only the wait is over.
      if (engineOf(c) === session) c.screen.view = viewOf(session);
      if (c.community) c.community.screen.view = c.screen.view;
      push();
    };
    const aloud = () => {
      if (!isQuiet(id)) return;
      doubtQuiet.set(id, 0);
      shows();
    };
    if (!doubtQuiet.has(id)) {
      doubtQuiet.set(id, fresh ? Date.now() + DOUBT_QUIET_MS : 0);
      if (fresh) setTimeout(shows, DOUBT_QUIET_MS);
    }
    const named = ({ key, recovery }: typeof held): HeldKey => ({ key, recovery });
    for (const seen of doubt.seen) {
      const pair = `${id} ${held.key} ${seen.key}`;
      if ((doubtsAsked.get(pair) ?? 0) > Date.now()) continue;
      doubtsAsked.set(pair, Date.now() + DOUBT_AGAIN_MS);
      void keyChecks
        .judge(held.address, named(held), named(seen), [domainOf(held.address) ?? held.address])
        .then((verdict) => {
          // It holds between these two. Where another counts by now, the engine
          // takes nothing from it, and that one's view asks for itself.
          if (verdict !== "same" && verdict !== "moved") return aloud();
          // Freed with its connection, it would throw.
          if (![...conns.values()].some((c) => engineOf(c) === session)) return;
          if (session.settle_doubt(id, held.key, seen.key, verdict === "moved")) shows();
        })
        .catch((e: unknown) => {
          console.warn("moose: a member's keys weren't compared:", e);
          aloud();
        });
    }
  }
  for (const m of view.community?.members ?? []) if (m.doubt && isQuiet(m.id)) m.keysChanged = "checking";
}

// -- Keys that differ (keyChecks.ts, decision record 0016) ----------------------

const keyChecks = new KeyChecks({
  now: () => Date.now(),
  compare: (held, seen, statements, none) =>
    JSON.parse(compare_keys(JSON.stringify(held), JSON.stringify(seen), JSON.stringify(statements), JSON.stringify(none))) as Compared,
  async statement(domain, key) {
    const response = await published(domain, "rotation", key);
    if (response && (response.status === 204 || response.status === 404)) return null;
    if (!response?.ok) throw new Error(`${domain} doesn't say what replaced a key`);
    return b64(new Uint8Array(await response.arrayBuffer()));
  },
  answer: (address) => answerOf(address, true),
  pins: () => {
    const friends = shownFriends().map(({ identity, address, name, held, homes }): Pin => ({ identity, address, name, homes, ...(held?.key === identity && { held }) }));
    // A friend counts before anyone else.
    return [...friends, ...otherPins.filter((p) => !friends.some((f) => f.address === p.address || f.identity === p.identity))];
  },
  learnt: (identity, held) => noteFriend(identity, { held }),
  doubts: () => saved?.keyDoubts ?? [],
  keep(doubts) {
    if (!saved) return;
    saved.keyDoubts = doubts;
    void keepChoice();
    push();
  },
});

/// What the members of every place open here who are in `who`, addresses or
/// hex keys, say of themselves; those of the place `only`, where given.
function claimsOf(who: string[], only?: string): Claim[] {
  if (who.length === 0) return [];
  const claims: Claim[] = [];
  for (const { key, place } of sharedPlaces()) {
    const community = place.screen.view?.community;
    if (!community || !place.session || (only && key !== only)) continue;
    const entry = present(saved!.conversations).find((e) => e.conversation === key);
    const placeName = entry ? title(entry, findSpace(key)) : community.name;
    const said = JSON.parse(place.session.claims(JSON.stringify(who))) as Omit<Claim, "place" | "root" | "placeName">[];
    for (const c of said) {
      if (c.held.key !== me?.identity) claims.push({ ...c, name: personName(c.name), place: key, root: community.root, placeName });
    }
  }
  return claims;
}

/// Those this account goes by a key of who are no friends: the other person in
/// each direct chat, and the one being verified.
let otherPins: Pin[] = [];
let verifying: Pin | null = null;

function findOtherPins() {
  const pinOf = ({ held, address, name }: Claim): Pin => ({ identity: held.key, address, name, held, notFriend: true });
  otherPins = verifying ? [verifying] : [];
  for (const { key, place } of sharedPlaces()) {
    if (!present(saved!.conversations).some((e) => e.conversation === key && e.kind === "direct")) continue;
    const them = place.screen.view!.community!.members.map((m) => m.id);
    otherPins.push(...claimsOf(them, key).map(pinOf).filter((p) => !blocked().has(hexOf(p.identity))));
  }
}

/// Holds whoever is about to be verified, known by `identity`, against what
/// the places here show for their address.
async function checkVerifying(identity: string) {
  const hex = hexOf(identity);
  let address = shownFriends().find((f) => f.identity === identity)?.address;
  if (!address) {
    const members = sharedPlaces().flatMap(({ place }) => place.screen.view!.community!.members);
    address = members.find((m) => m.identity === hex)?.address;
    const own = address && claimsOf([address]).find((c) => c.held.key === identity);
    if (!address || !own) return;
    verifying = { identity, address, name: own.name, held: own.held, notFriend: true };
    findOtherPins();
  }
  await keyChecks.claims(claimsOf([address]));
}

/// The communities and conversations open here that this account is in now.
function sharedPlaces(): { key: string; place: { screen: { view: View | null }; session: Session | null } }[] {
  const own = allConns().map((c) => ({ key: c.host, place: { screen: c.screen, session: c.session } }));
  const spaces = allSpaces().map((s) => ({ key: s.key, place: { screen: s.screen, session: s.session } }));
  return [...own, ...spaces].filter(({ place }) => place.screen.view?.community && !place.screen.view.removed);
}

let checkingKeys: ReturnType<typeof setTimeout> | null = null;
let keysCheckedAt = 0;
/// Views change with every message, and people's keys hardly ever.
const CHECK_KEYS_EVERY_MS = 10_000;

/// Holds the keys people are known by against what the places open here show,
/// soon.
function checkKeysSoon() {
  if (checkingKeys || !saved || movedTo()) return;
  checkingKeys = setTimeout(
    () => {
      keysCheckedAt = Date.now();
      checkKeys()
        .catch((error: unknown) => console.warn("moose: the keys friends are known by weren't compared:", error))
        .finally(() => (checkingKeys = null));
    },
    Math.max(500, keysCheckedAt + CHECK_KEYS_EVERY_MS - Date.now()),
  );
}

async function checkKeys() {
  if (!saved) return;
  findOtherPins();
  await keyChecks.claims(claimsOf([...new Set([...shownFriends(), ...otherPins].map((p) => p.address))]));
  await keyChecks.again();
}

/// Stops an adding whose answer names another key than this account's friend
/// or a member somewhere shows for that address, unless the person goes on
/// `anyway`. Nothing is sent before.
async function nobodyElse(who: Found, anyway: boolean) {
  let against = await keyChecks.against(who.address, who.held, claimsOf([who.address]));
  if (!against) return;
  if (anyway) return keyChecks.goneOn(who, against);
  // What was answered may be from before they changed their keys.
  const now = await answerOf(who.address, true);
  if (now.identity !== who.identity) throw new Problem(`${who.address} has just changed. Try again.`);
  against = await keyChecks.against(who.address, now.held, claimsOf([who.address]));
  if (!against) return;
  const { shows, sure } = against;
  const home = domainOf(who.address);
  const problem = new Problem(
    `${home} gives another key for ${who.address} than ${shows}${sure ? "" : ", and doesn't say whether they changed it"}. Someone may be posing as ${who.name}. Ask them another way before you go on.`,
    "KEYS_DIFFER",
  );
  problem.identity = who.hex;
  throw problem;
}

/// The person a friend link names. It holds their key, so no other will do.
async function friendAt({ host, name, key, door }: FriendLink): Promise<Found> {
  const domain = serverName(host);
  const address = `${name}@${domain}`;
  if (door && domain !== serverName(saved!.home)) spare(domain, door, true);
  let found = await answerOf(address, true);
  // From before they moved: their own document says where to.
  if (found.identity === key && found.address !== address) found = await answerOf(found.address, true);
  if (found.identity !== key) {
    throw new Problem(`This link doesn't match the key ${domainOf(found.address)} gives for ${found.address}. Ask for a new link another way, not through that server.`);
  }
  return found;
}

/// How long a key change heard of is checked with the friend's home.
const FOLLOW_FOR_MS = 30 * 24 * 60 * 60 * 1000;
let followTimer: ReturnType<typeof setTimeout> | null = null;

/// The address a place open here shows for `identity`, if another than
/// `address`.
function shownAddress(identity: string, address: string): string | undefined {
  const hex = hexOf(identity);
  const members = sharedPlaces().flatMap(({ place }) => place.screen.view!.community!.members);
  return members.find((m) => m.identity === hex && m.address !== address)?.address;
}

/// Moves each friend (or someone asked) whose home now names a key that
/// logs moved them to: the friend entry, their direct conversation and
/// the inbox gate follow, and the old key loses its way in. Changes kept
/// in a row (old to next, next to a later key) are followed together, to
/// the latest key the home names. Runs in the inbox's chain, before items
/// from the new key are read.
async function followKeyChanges() {
  if (!saved?.follows?.length) return;
  const follows = saved.follows;
  const done = new Set<(typeof follows)[number]>();
  const now = Date.now();
  const lapsed = (change: (typeof follows)[number]) => now - change.at >= FOLLOW_FOR_MS;
  for (const change of [...follows]) {
    if (done.has(change)) continue;
    if (change.followed) {
      // Followed; only the old key's way into the inbox is left to close.
      try {
        await forgetContact(change.old);
        done.add(change);
      } catch (error) {
        console.warn("moose: a friend's old key still reaches this inbox:", error);
        if (lapsed(change)) done.add(change);
      }
      continue;
    }
    const friend = present(saved.friends).find((f) => f.identity === change.old);
    const ask = saved.asked[change.old];
    if (!friend && !ask) {
      // A later step of a change still waiting waits with it.
      const waiting = follows.some((f) => !f.followed && !done.has(f) && f.next === change.old);
      if (!waiting || lapsed(change)) done.add(change);
      continue;
    }
    const chain = [change];
    for (;;) {
      const last = chain[chain.length - 1];
      const step = follows.find((f) => !f.followed && !done.has(f) && f.old === last.next && !chain.includes(f));
      if (!step) break;
      chain.push(step);
    }
    const known = friend?.held?.key === friend?.identity ? friend?.held : undefined;
    let reached = -1;
    let newHome: string | null = null;
    for (let i = chain.length - 1; i >= 0 && reached < 0; i--) {
      if (await verified((friend ?? ask)!.address, chain[i].next)) reached = i;
      // They moved home too, and their old one knows nothing of the new key:
      // the one they say they live at does. Whether it is theirs, only their
      // recovery key tells, below.
      const elsewhere = reached < 0 && known && shownAddress(chain[i].next, friend!.address);
      if (elsewhere && (await verified(elsewhere, chain[i].next))) [reached, newHome] = [i, elsewhere];
    }
    if (reached < 0) {
      // A chain lapses as a whole, timed from its newest step.
      if (lapsed(chain[chain.length - 1])) for (const step of chain) done.add(step);
      continue;
    }
    const next = chain[reached].next;
    // Their community and their home say so, but not their recovery key: the
    // person is asked, and the friend stays as they are.
    const { held: theirs } = knownHeld(next);
    if (friend && known) {
      const homes = [...(friend.homes ?? []), ...(newHome ? [domainOf(newHome)!] : [])];
      if (!theirs || !(await keyChecks.followable({ ...friend, held: known, homes }, theirs, newHome === null))) {
        if (lapsed(chain[chain.length - 1])) for (const step of chain) done.add(step);
        continue;
      }
    }
    try {
      await allow(next, friend !== undefined);
    } catch (error) {
      console.warn("moose: a friend's new key isn't allowed to reach this inbox yet:", error);
      continue;
    }
    if (friend) {
      // What was told was sealed to the old key.
      const { identity: _i, addedAt: _a, removedAt: _r, toldDoor: _t, held: _h, ...fields } = friend;
      saved.friends = JSON.parse(
        mark_entry(JSON.stringify(saved.friends), "identity", change.old, false, Date.now(), "{}"),
      ) as FriendEntry[];
      setFriend(next, { ...fields, ...knownHeld(next) });
      saved.dmsToStart = saved.dmsToStart.map((i) => (i === change.old ? next : i));
      if (newHome) await friendMoved(next, newHome);
    }
    if (ask) {
      delete saved.asked[change.old];
      const { toldDoor: _t, ...kept } = ask;
      saved.asked[next] = kept;
    }
    for (const step of chain.slice(1, reached + 1)) done.add(step);
    change.followed = true;
    try {
      await forgetContact(change.old);
      done.add(change);
    } catch (error) {
      console.warn("moose: a friend's old key still reaches this inbox:", error);
    }
  }
  const left = saved.follows.filter((f) => !done.has(f));
  saved.follows = left;
  await persist();
  push();
  if (followTimer) clearTimeout(followTimer);
  followTimer = left.length > 0 ? setTimeout(() => void syncInbox(), ASK_AGAIN_MS + 100) : null;
}

/// Makes `who` a friend. When the two asked each other, or one answered
/// the other, the direct conversation goes on the home of whoever
/// accepted, unless only the one who asked wanted it on theirs; with
/// crossed requests the lower identity key counts as the one who asked.
async function befriend(
  who: { identity: string; hex: string; address: string; name: string },
  requester: { hex: string; dmsAtHome: boolean },
  accepter: { dmsAtHome: boolean },
) {
  if (!saved || !me) return;
  await allow(who.identity, true);
  const { toldDoor } = saved.asked[who.identity] ?? {};
  setFriend(who.identity, {
    ...{ address: who.address, name: who.name, addressVersion: confirmedVersion(who) },
    ...(toldDoor && { toldDoor }),
    ...knownDoor(who.address),
    ...knownHeld(who.identity),
  });
  delete saved.asked[who.identity];
  await persist();
  const iAsked = requester.hex === me.hex;
  const hostIsRequester = requester.dmsAtHome && !accepter.dmsAtHome;
  if (iAsked === hostIsRequester && !saved.dmsToStart.includes(who.identity)) {
    saved.dmsToStart.push(who.identity);
    await persist();
  }
  await startDms();
}

/// How long an unanswered request is kept, as the server keeps the ask.
const ASK_KEPT_MS = 44 * 24 * 3600 * 1000;

function pruneAsked() {
  if (!saved) return;
  for (const [identity, a] of Object.entries(saved.asked)) {
    if (Date.now() - a.at > ASK_KEPT_MS) delete saved.asked[identity];
  }
}

let startingDms: Promise<void> = Promise.resolve();

/// Starts the direct conversations this side is to host and hasn't yet:
/// after befriending, and again each time the home server is reached.
function startDms(): Promise<void> {
  const done = startingDms.then(async () => {
    if (!saved || movedTo()) return;
    await settleMove();
    for (const identity of [...saved.dmsToStart]) {
      const friend = present(saved.friends).find((f) => f.identity === identity);
      if (friend && !friend.dm) {
        try {
          await startConversation("direct", [friend], "chat");
          if (homeNotice?.startsWith(`Messages with ${friend.name} `)) homeNotice = null;
        } catch (e) {
          // Tried again each time the home server is reached.
          homeNotice = `Messages with ${friend.name} couldn't be set up yet: ${
            e instanceof Problem ? e.message : "your server didn't answer."
          }`;
          push();
          continue;
        }
      }
      saved.dmsToStart = saved.dmsToStart.filter((x) => x !== identity);
      await persist();
    }
  });
  // One that fails, as a save does while the storage is full, holds up none
  // after it; whoever asked for it hears of it.
  startingDms = done.catch(() => undefined);
  return done;
}

/// On a move's new home's device, once signed in there: lets every friend
/// reach this account here, and starts each direct conversation the old
/// home hosted again here, as the old home may be gone, which the friend's
/// app takes in place of the old one. One with a friend whose own home that
/// still is goes on there instead. Kept until all of it is done, so what
/// fails is tried again each time the home is reached.
async function settleMove() {
  if (!saved?.movedFrom || !saved.token) return;
  // The friends and conversations the old page handed over: nothing is
  // judged on lists that didn't arrive.
  for (const item of ["friends", "conversations"] as const) {
    if (!(await syncVault(item)) || !(vault.hasNewest(item) || saved?.listsAnyway)) return;
  }
  const old = saved.movedFrom;
  let left = false;
  for (const friend of present(saved.friends)) {
    try {
      await allow(friend.identity, true);
    } catch {
      left = true;
      continue;
    }
    const was = friend.dm;
    if (was && hostOf(was) === old) {
      try {
        if (await livesAt(friend, serverName(old))) continue;
        // Where they moved too, by the address just learnt.
        const now = present(saved.friends).find((f) => f.identity === friend.identity);
        if (now?.dm !== was) continue;
        await startConversation("direct", [now], "chat", was);
      } catch {
        left = true;
      }
    }
  }
  // A direct conversation on the old home that no friend's entry names
  // any longer was replaced, though a reload came before it was marked.
  for (const e of present(saved.conversations)) {
    if (e.kind === "direct" && hostOf(e.conversation) === old && !saved.friends.some((f) => f.dm === e.conversation)) {
      replaceConversation(e.conversation);
    }
  }
  if (!left) {
    delete saved.movedFrom;
    await persist();
  }
}

/// Whether server `home` answers that it is `friend`'s home now. Where it
/// says that they moved, their new address is followed; while that can't
/// be, it throws, as nobody reads at the old one what is sent there.
async function livesAt(friend: FriendEntry, home: string): Promise<boolean> {
  if (domainOf(friend.address) !== home || (unreachable.get(home) ?? 0) > Date.now()) return false;
  let found: Found;
  try {
    found = await documentAt(friend.address);
  } catch (e) {
    // Unreachable, so not asked once for each friend, or it knows them no
    // longer.
    if (e instanceof Problem && e.code === "UNREACHABLE") unreachable.set(home, Date.now() + ASK_AGAIN_MS);
    // Asked too often: it says so later.
    if (e instanceof Problem && e.status === 429) throw e;
    return false;
  }
  if (found.identity !== friend.identity) return false;
  if (found.address === friend.address) return true;
  await friendMoved(friend.identity, found.address);
  if (present(saved!.friends).find((f) => f.identity === friend.identity)?.address === friend.address) {
    throw new Problem(`${found.address} can't be reached right now.`);
  }
  return false;
}

// -- Moving a conversation to another server ---------------------------------------

/// How long a move may take, from asking for the copy to the move landing.
const MOVE_TIMEOUT_MS = 120_000;
/// How long one ask for a copy waits for the server's answer.
const ASK_TIMEOUT_MS = 15_000;
/// What keeps a move from being made while `to` can't be signed in to.
const unreached = (to: string) => `${to} can't be reached right now.`;
/// Why each move under way waits, by the server it goes to, as the page
/// shows it (`Screen.moveWaits`).
const moveWaits = new Map<string, string>();
/// Says why the move to `to` waits while it is tried again; null, that
/// nothing holds it up.
function moveWaitsFor(to: string, why: string | null) {
  const said = why === null ? undefined : `${why} Trying again…`;
  if (moveWaits.get(to) === said) return;
  if (said === undefined) moveWaits.delete(to);
  else moveWaits.set(to, said);
  push();
}
/// That a move wasn't made, and why: a server's words without its promise
/// that the app goes on trying, as it has stopped.
const notMoved = (what: "community" | "conversation", why: string) =>
  new Problem(`This ${what} didn't move. ${why.replace(/ The app will try again\.$/, "")}`);

/// `promise`'s value, or `otherwise` if it hasn't settled within `ms`.
function within<T, U = null>(promise: Promise<T>, ms: number, otherwise: U = null as U): Promise<T | U> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<U>((done) => (timer = setTimeout(() => done(otherwise), ms)));
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

/// The homes of conversation `s`'s members but the server it is on: where it
/// may move to by hand.
function otherHomes(s: Space): string[] {
  const members = s.screen.view?.community?.members ?? [];
  const here = serverName(hubOf(s).host);
  const homes = members.map((m) => domainOf(m.address)).filter((d): d is string => d !== null && d !== here);
  return [...new Set(homes)].sort();
}

/// The host this app reaches server `domain` at: one it already uses for
/// that server (a development server answers at a port), else the domain.
/// A community key naming a community hosted there is no such host.
function hostFor(domain: string): string | null {
  return hostNaming([...conns.keys(), ...Object.keys(saved?.servers ?? {})], domain) ?? parseHost(domain);
}

/// Follows conversation `s`, whose log names `domain` as its hub now, as
/// `space` there: its session goes to that server's connection, its key
/// stays.
function followMove(from: Conn, s: Space, domain: string, space: string) {
  const host = hostFor(domain);
  const kept = saved?.spaces[s.key];
  if (!host || !s.session || !kept) return;
  if (s.relayed && s.session.back_to_hub()) {
    // The relay's end goes to the home before the session leaves it.
    afterSpace(from, s);
    if (s.wakeTimer) clearTimeout(s.wakeTimer);
    s.wakeTimer = null;
    s.relayed = false;
  }
  try {
    s.session.move_to(domain, space);
  } catch (e) {
    console.error("moose: couldn't follow a conversation's move:", e);
    return;
  }
  kept.at = { host, space };
  kept.snapshot = b64(s.session.snapshot());
  lookAnew(s.key, s);
  void persist();
  from.spaces.delete(s.key);
  s.host = host;
  s.space = space;
  s.reading = null;
  const to = connAt(s, host);
  to.spaces.set(s.key, s);
  s.moving?.(null);
  s.moving = null;
  if (to.signedIn) {
    s.session.open_space(Date.now());
    afterSpace(to, s);
  }
  push();
}

/// The conversation `s` moved before this device was in it: it joins where it
/// is now, by the same invite. False where it was sent on from there before.
function joinSpaceAt(from: Conn, s: Space, domain: string, space: string): boolean {
  const host = hostFor(domain);
  const kept = saved?.spaces[s.key];
  if (!host || !kept?.intent) return true;
  if (!sentOn(kept, { host: s.host, space: s.space }, { host, space })) {
    s.screen.notice = eachSaysTheOther(s.host, host, "conversation");
    s.screen.failures += 1;
    s.refused = true;
    void persist();
    return false;
  }
  kept.at = { host, space };
  void persist();
  from.spaces.delete(s.key);
  if (s.wakeTimer) clearTimeout(s.wakeTimer);
  s.wakeTimer = null;
  s.host = host;
  s.space = space;
  const to = connAt(s, host);
  to.spaces.set(s.key, s);
  startSpace(to, s, null, kept.intent);
  push();
  return true;
}

/// Follows conversation `s` to the side of a split that won against the
/// server it was followed at (the session, rebuilt on that side's log,
/// follows `domain`'s space `space` already), dropping what the losing
/// side showed: its history is read again from the winner.
function giveWay(from: Conn, s: Space, domain: string, space: string) {
  const host = hostFor(domain);
  const kept = saved?.spaces[s.key];
  if (!host || !s.session || !kept) return;
  kept.at = { host, space };
  kept.snapshot = b64(s.session.snapshot());
  lookAnew(s.key, s);
  // What is kept here shows again.
  s.keptFor = null;
  void persist();
  from.spaces.delete(s.key);
  if (s.wakeTimer) clearTimeout(s.wakeTimer);
  s.wakeTimer = null;
  s.host = host;
  s.space = space;
  s.reading = null;
  s.relayed = false;
  s.screen.messages = {};
  s.screen.ready = [];
  s.screen.waiting = [];
  s.screen.awaits = {};
  s.screen.changesLost = lostIn(s.key);
  s.screen.lacking = [];
  s.screen.earlier = [];
  s.screen.spans = {};
  s.moving?.(null);
  s.moving = null;
  const to = connAt(s, host);
  to.spaces.set(s.key, s);
  if (to.signedIn) {
    s.session.open_space(Date.now());
    afterSpace(to, s);
  }
  push();
}

/// Moves conversation `key` to `to`: asks that server for a copy until it
/// is complete, then signs the move at the conversation's server, and
/// settles once the move lands there, so this device follows it. A move
/// by `placement` may go to any of `placementCandidates`.
async function moveConversation(key: string, to: string, placement = false) {
  const s = findSpace(key);
  const root = s?.session?.root_hash();
  if (!s || !root) throw new Problem("Open the conversation first.");
  // It would stay where it is, and who joins it later would be in another.
  if (callHolds(s.screen.view)) throw new Problem("There's a call here now. Move the conversation once the call is over.");
  const allowed = placement ? placementCandidates(s) : otherHomes(s);
  if (!allowed.includes(to)) throw new Problem("A conversation moves only to the home of one of its members.");
  const from = serverName(hubOf(s).host);
  const fromSpace = hubOf(s).space;
  const host = hostFor(to);
  if (!host) throw new Problem(`${to} isn't a server's name.`);
  const target = connFor(host);
  const deadline = Date.now() + MOVE_TIMEOUT_MS;
  const later = (ms: number) => new Promise((done) => setTimeout(done, ms));
  let why = unreached(to);
  const started = Date.now();
  target.movesHere++;
  try {
    for (let signed = 0; ; signed++) {
      // The copy, asked for until it is complete.
      let copy: string | null = null;
      while (copy === null) {
        if (Date.now() > deadline) throw notMoved("conversation", why);
        if (!target.signedIn || !target.session) {
          // Said once a try to reach it failed, not while it is first reached.
          if (target.failedAt >= started) moveWaitsFor(to, unreached(to));
          await later(500);
          continue;
        }
        moveWaitsFor(to, null);
        // An answer lost with a dropped connection is asked for again.
        let answered: ((answer: MoveAnswer) => void) | null = null;
        const answer = await within(
          new Promise<MoveAnswer>((done) => {
            answered = done;
            target.moving.push(done);
            target.session!.ask_move(from, fromSpace, root, Date.now());
            after(target);
          }),
          Math.min(ASK_TIMEOUT_MS, deadline - Date.now()),
        );
        if (answer === null) {
          why = `${to} didn't answer in time.`;
          moveWaitsFor(to, why);
          target.moving = target.moving.filter((waiting) => waiting !== answered);
          continue;
        }
        if (answer.type === "moveRefused") throw notMoved("conversation", answer.message);
        if (answer.stage === "moved") return;
        if (answer.stage === "ready") copy = answer.to;
        else {
          why = `${to} hasn't finished its copy yet.`;
          await later(1000);
        }
      }
      // The move, signed on the conversation's log at its server.
      const at = findSpace(key);
      if (!at?.session) throw new Problem("The conversation closed. Try again.");
      if (serverName(hubOf(at).host) === to) return;
      const refused = await within(
        new Promise<{ message: string; again: boolean } | null>((done) => {
          at.moving = done;
          if (!at.session!.move_hub(to, copy!, placement, Date.now())) {
            at.moving = null;
            done({ message: at.screen.notice ?? "The move couldn't be signed.", again: false });
            return;
          }
          afterSpace(connOf(at)!, at);
        }),
        Math.max(0, deadline - Date.now()),
        "late" as const,
      );
      if (refused === "late") {
        at.moving = null;
        throw new Problem(
          `${serverName(hubOf(at).host)} hasn't said yet whether this conversation moved. If it did, the app follows it there by itself.`,
          "UNSURE",
        );
      }
      if (refused === null) return;
      if (!refused.again || signed >= 5 || Date.now() > deadline) throw notMoved("conversation", refused.message);
      await later(1000);
    }
  } finally {
    moveWaitsFor(to, null);
    target.movesHere--;
    closeIfIdle(target);
  }
}

// -- Placing conversations by their members' round trips --------------------------

// The app moves a conversation to the server nearest its members by itself: it
// shares this device's round trips with the conversation's members, and the
// device whose turn it is moves the conversation once placement (moose-core
// `placement`) names a server.

/// How often the app looks whether a conversation is due a measurement or
/// a move: often, so a device back from sleep measures within seconds.
/// Each look that isn't due costs no request.
const PLACEMENT_TICK_MS = 10_000;
/// Only a conversation with a message in the last week is measured.
const ACTIVE_FOR_MS = 7 * 24 * 3600 * 1000;
/// How long a server's load card is used before it is read again: as long
/// as the server says it may be cached.
const LOAD_KEPT_MS = 60_000;

type Load = { domain: string; at: number; cpuSparePct: number };
/// Load cards read, by server name, with when they were read.
const loads = new Map<string, { readAt: number; load: Load | null }>();
/// A round of placement is under way.
let placing = false;

/// Whether this device times its round trips to `domain`'s server, which
/// shows that server its network address: this account's own home, a
/// friend's, or one this device deals with. A group's other members named
/// theirs themselves.
function mayTime(domain: string): boolean {
  return domain === serverName(saved!.home) || homeOfFriend(domain) || knownHost(domain) !== null;
}

/// The servers conversation `s` may move to by placement: its members'
/// homes that `mayTime` allows, and each server whose own community, still
/// hosted there, every member belongs to, as this device's copy of its log
/// says; but the one it is on. A server of the second kind takes it only if its card says
/// it hosts for its community's members.
function placementCandidates(s: Space): string[] {
  const members = s.screen.view?.community?.members ?? [];
  const here = serverName(hubOf(s).host);
  const homes = members.map((m) => domainOf(m.address)).filter((d): d is string => d !== null);
  const shared = [...conns.values()]
    .filter((c) => {
      // A community key names a community hosted there, not the server's
      // own; a server's own community that moved away admits nobody.
      if (c.host.includes("!") || saved?.servers[c.host]?.at) return false;
      const community = c.screen.view?.community;
      return community && members.every((m) => community.members.some((n) => n.id === m.id));
    })
    .map((c) => serverName(c.host));
  return [...new Set([...homes.filter(mayTime), ...shared])].filter((d) => d !== here).sort();
}

/// Whether `domain` is the home of a member of conversation `s`.
function isMemberHome(s: Space, domain: string): boolean {
  return (s.screen.view?.community?.members ?? []).some((m) => domainOf(m.address) === domain);
}

/// `domain`'s load card, checked against its server card, if it takes the
/// conversation (`home`: it is a member's home; else its card must say it
/// hosts for its community's members); null when it can't be read or
/// doesn't. Read at most once a minute.
async function loadOf(domain: string, home: boolean): Promise<Load | null> {
  const kept = loads.get(domain);
  if (kept && Math.abs(Date.now() - kept.readAt) < LOAD_KEPT_MS) return kept.load;
  let load: Load | null = null;
  const host = hostFor(domain);
  if (host) {
    try {
      const signal = AbortSignal.timeout(CALL_SERVER_TIMEOUT_MS);
      const [card, loadCard] = await Promise.all([
        fetch(`${originOf(host)}/.well-known/moose/server`, { signal }),
        fetch(`${originOf(host)}/.well-known/moose/load`, { signal, cache: "no-store" }),
      ]);
      if (card.ok && loadCard.ok) {
        const serverCard = new Uint8Array(await card.arrayBuffer());
        const read = JSON.parse(server_card(serverCard)) as { domain: string; members: boolean };
        if (read.domain === domain && (home || read.members)) {
          load = JSON.parse(load_card(new Uint8Array(await loadCard.arrayBuffer()), serverCard)) as Load;
        }
      }
    } catch (e) {
      console.warn(`moose: couldn't read ${domain}'s load card:`, e);
    }
  }
  loads.set(domain, { readAt: Date.now(), load });
  return load;
}

/// One round of placement over every conversation this device has open:
/// each servers' round trips are timed once a round.
async function placeConversations() {
  if (placing || !saved) return;
  placing = true;
  const timed = new Map<string, ReturnType<typeof timeServer>>();
  const time = (domain: string) => {
    let t = timed.get(domain);
    if (!t) {
      const host = hostFor(domain);
      t = host ? timeServer(originOf(host), domain) : Promise.resolve(null);
      timed.set(domain, t);
    }
    return t;
  };
  try {
    for (const c of allConns()) {
      for (const s of [...c.spaces.values()]) await placeConversation(c, s, time);
    }
  } catch (e) {
    console.error("moose: placing conversations failed:", e);
  } finally {
    placing = false;
  }
}

/// Shares this device's round trips with conversation `s`'s members when
/// due, and moves it when placement names a server and it is this
/// device's turn.
async function placeConversation(c: Conn, s: Space, time: (domain: string) => ReturnType<typeof timeServer>) {
  if (!s.session || !c.signedIn || s.moving || readOnly(s) || !s.screen.view?.community) return;
  const now = Date.now();
  const active = Object.values(s.screen.messages).some((list) => list.some((m) => now - m.serverTime * 1000 < ACTIVE_FOR_MS));
  if (!active) return;
  const hub = serverName(hubOf(s).host);
  const candidates = placementCandidates(s);
  if (s.session.measure_due(now)) {
    const servers = [hub, ...candidates];
    const results = await Promise.all(servers.map(time));
    const roundTrips: [string, number][] = [];
    servers.forEach((domain, i) => {
      const r = results[i];
      if (!r || (i > 0 && !isMemberHome(s, domain) && !r.members)) return;
      roundTrips.push([domain, Math.round(r.ms)]);
    });
    if (!s.session || serverName(hubOf(s).host) !== hub) return;
    s.session.measure(JSON.stringify(roundTrips), Date.now());
    s.placementFailed.clear();
    afterSpace(c, s);
  }
  const contenders = (JSON.parse(s.session.hub_contenders(JSON.stringify(candidates), Date.now())) as string[]).filter(
    (domain) => !s.placementFailed.has(domain),
  );
  if (contenders.length === 0 || callHolds(s.screen.view)) return;
  const cards = await Promise.all(contenders.map((domain) => loadOf(domain, isMemberHome(s, domain))));
  if (!s.session || s.moving || serverName(hubOf(s).host) !== hub) return;
  const to = s.session.hub_choice(
    JSON.stringify(candidates),
    JSON.stringify(cards.filter((l): l is Load => l !== null)),
    Date.now(),
  );
  if (!to) return;
  try {
    await moveConversation(s.key, to, true);
  } catch (e) {
    s.placementFailed.add(to);
    console.warn(`moose: couldn't move a conversation to ${to}, nearer its members; not trying it again before the next measurement:`, e);
  }
}

setInterval(() => void placeConversations(), PLACEMENT_TICK_MS);

/// The host of conversation `key` now: the one its key names, or the one
/// its log moved it to.
function hostOf(key: string): string {
  return saved?.spaces[key]?.at?.host ?? key.slice(0, key.lastIndexOf("/"));
}

/// The id conversation `key` has at its host.
function spaceOf(key: string): string {
  return saved?.spaces[key]?.at?.space ?? key.slice(key.lastIndexOf("/") + 1);
}

// -- Replicas on members' homes -----------------------------------------------------

/// How often this account's home is asked again to keep a conversation's
/// replica: asking again restarts one it dropped (its setting turned off
/// and on again, say).
const REPLICA_ASK_MS = 10 * 60 * 1000;
/// How long a conversation's server stays unreachable before its history
/// is read from the replica: a dropped connection is usually back sooner.
const READ_REPLICA_AFTER_MS = 5_000;
/// When each conversation's replica was last asked for, by key.
const replicaAsked = new Map<string, number>();

/// Asks this account's home to keep a replica of conversation `s` while
/// it is hosted on another server and its log keeps copies on homes;
/// forgets the replica once the log turns them off.
function askReplica(s: Space, again = false) {
  const kept = saved?.spaces[s.key];
  const view = s.screen.view;
  const root = view?.community?.root;
  const hub = hubOf(s);
  if (!saved || !kept || !root || !view.member || readOnly(s) || hub.host === saved.home) return;
  if (!view.community!.replicasOnHomes) {
    if (kept.replica) {
      delete kept.replica;
      void persist();
    }
    if (s.relayed) unrelay(connOf(s)!, s, false);
    return;
  }
  const home = spaceConn(saved.home);
  const asked = replicaAsked.get(s.key);
  if (!home?.signedIn || !home.session || (!again && asked !== undefined && Date.now() - asked < REPLICA_ASK_MS)) return;
  replicaAsked.set(s.key, Date.now());
  home.session.ask_replica(serverName(hub.host), hub.space, root, Date.now());
  after(home);
}

/// The home's answer to `askReplica`: the replica is kept once complete,
/// asked for again while it is copied, and forgotten if refused.
function replicaAnswered(home: Conn, event: Extract<EngineEvent, { type: "replicaProgress" | "replicaRefused" }>) {
  if (!saved) return;
  const s = allConns()
    .flatMap((c) => [...c.spaces.values()])
    .find((x) => !readOnly(x) && serverName(hubOf(x).host) === event.from && hubOf(x).space === event.space);
  const kept = s && saved.spaces[s.key];
  if (!s || !kept) return;
  if (event.type === "replicaRefused" || event.stage === "hub") {
    if (kept.replica) {
      delete kept.replica;
      void persist();
    }
    if (s.relayed) unrelay(connOf(s)!, s, false);
  } else if (event.stage === "copying") {
    setTimeout(() => askReplica(s, true), 2_000);
  } else {
    if (kept.replica?.host !== home.host || kept.replica.space !== event.to) {
      kept.replica = { host: home.host, space: event.to };
      void persist();
      push();
    }
    relay(s);
  }
}

/// How long a conversation's server stays out of reach before the app
/// fails it over to the copy it reads, as that copy's server itself
/// waits.
const FAILOVER_AFTER_MS = 15 * 60 * 1000;
/// How long after a failover was signed it is signed again, if it didn't
/// land (the home may not yet have waited as long).
const FAILOVER_AGAIN_MS = 5 * 60 * 1000;
/// When each conversation's failover was last signed, by key.
const failedOver = new Map<string, number>();
/// How often a device reading a copy leaves its member's report with the
/// copy's server again: each is kept there an hour.
const REPORT_AGAIN_MS = 5 * 60 * 1000;
/// When this device last left its member's report of each conversation's
/// hub out of reach, by key.
const reportsLeft = new Map<string, number>();

/// Fails each conversation or community read from a copy (its home's
/// replica, or one a server keeps for the hub's network) over to that copy
/// once its server has been out of reach for 15 minutes, so its members
/// can send again; from then on, leaves this member's report of it with
/// that copy's server every 5 minutes, for a failover signed elsewhere to
/// carry.
function failOver() {
  if (!saved) return;
  const now = Date.now();
  for (const c of allConns()) {
    if (!c.signedIn) continue;
    for (const s of [...c.spaces.values()]) {
      const since = s.reading && saved.unreachable?.[s.reading.host];
      if (!s.session || !readOnly(s) || s.moving || since === undefined || since === null) continue;
      if (now - since < FAILOVER_AFTER_MS) continue;
      // Left first, so a member failing over elsewhere meanwhile counts it.
      if (now - (reportsLeft.get(s.key) ?? 0) >= REPORT_AGAIN_MS && s.session.leave_report(since, now)) {
        reportsLeft.set(s.key, now);
        afterSpace(c, s);
      }
      // A community fails over only by a member who may manage its server.
      if (s.of !== null) {
        const community = conns.get(s.of)?.screen.view?.community;
        if (!community || (BigInt(community.permissions) & MANAGE_SERVER) === 0n) continue;
      }
      if (now - (failedOver.get(s.key) ?? 0) < FAILOVER_AGAIN_MS) continue;
      if (!s.session.fail_over(since, now)) continue;
      failedOver.set(s.key, now);
      afterSpace(c, s);
    }
  }
}

setInterval(failOver, PLACEMENT_TICK_MS);

/// How long a connection may send nothing before the app asks its server
/// something only to keep it open: the server closes one silent for 120
/// seconds (crates/server/src/config.rs, `idle_timeout`), and a browser
/// can't send a WebSocket ping.
const KEEP_OPEN_MS = 60_000;

/// Keeps open each signed-in connection that has sent nothing for
/// `KEEP_OPEN_MS`, while the page is hidden too: its server closes a silent
/// one all the same. One that heard nothing for as long is asked as well, or
/// somebody who goes on writing would never learn that it is dead.
function keepOpen() {
  const now = Date.now();
  // One in the future is from before this device's clock was put back.
  const ago = (...times: number[]) => now - Math.max(...times.filter((at) => at <= now));
  sayWhere((c) => ago(0, c.sentAt, c.signedInAt) >= KEEP_OPEN_MS || ago(0, c.heardAt, c.askedAt, c.signedInAt) >= KEEP_OPEN_MS);
}

function sayWhere(due: (c: Conn) => boolean, within: (c: Conn) => number = () => ANSWER_MS) {
  const now = Date.now();
  for (const c of allConns()) {
    if (!c.signedIn || !c.session || c.socket?.readyState !== WebSocket.OPEN || !due(c)) continue;
    c.sentAt = c.askedAt = now;
    c.asks = within(c);
    apart(c.host, c.session, (session) => session.keep_open(now));
    after(c);
  }
}

/// How long a server may take to answer that question, and how long after the
/// network changed, when the connection is likely gone. The answer comes behind
/// what is on its way already, up to a frame of 16 MiB, for which the server
/// itself allows 158 seconds; and the question goes behind what is still to be
/// sent, looked at each `DRAIN_MS`.
const ANSWER_MS = 160_000;
const ANSWER_BACK_MS = 10_000;
/// The same where a call's own connection was just made again: the network
/// carries, and without its new keys the call is silent.
const ANSWER_CALL_MS = 4_000;
/// The waits where an answer is due that may be large, each after one that
/// wasn't enough.
const ANSWER_LARGE_MS = [ANSWER_BACK_MS, 30_000, 90_000, ANSWER_MS];
const DRAIN_MS = 5_000;

const awaitsMuch = (c: Conn) => sessionsOf(c).some((session) => session.awaits_much());

/// How long `c`, which should answer within `ms`, is given: `ANSWER_BACK_MS`
/// where that wasn't enough the last time. Longer only where something large
/// may be on its way, which counts only once it is here: a slow line would
/// bring the same again and again, and never to its end.
function patienceWith(c: Conn, ms: number): number {
  if (!awaitsMuch(c)) return c.gaveUpAfter > 0 ? ANSWER_BACK_MS : ms;
  return ANSWER_LARGE_MS.find((after) => after > c.gaveUpAfter) ?? ANSWER_MS;
}

/// Done once `c`'s server says anything over a connection that is signed in.
const answered = (c: Conn) => new Promise<void>((done) => c.waiting.push(done));

/// Closes `ws`, just asked something, unless anything comes over it in time,
/// or what waits to be sent still gets less.
/// After sleep or on another network it may be dead without the browser
/// noticing for many minutes, in which nothing arrives.
function expectAnswer(c: Conn, ws: WebSocket) {
  if (c.asks === null) return;
  const { heard, asks: within } = c;
  c.asks = null;
  const look = (before: number) => {
    if (c.socket !== ws) return;
    if (c.heard !== heard) {
      c.gaveUpAfter = 0;
      return;
    }
    const left = ws.bufferedAmount;
    if (left >= before || (left === 0 && before === Infinity)) {
      // Only what may have been large needed longer than that.
      if (within < ANSWER_MS) c.gaveUpAfter = awaitsMuch(c) ? within : Math.min(within, ANSWER_CALL_MS);
      return hangUp(ws);
    }
    // All of it sent, the answer may take its time from here.
    setTimeout(() => look(left), left > 0 ? DRAIN_MS : within);
  };
  setTimeout(() => look(Infinity), within);
}

/// The network is back, or the device awake: connects at once where a wait
/// is left from before, and asks whether the open connections still work.
/// `call` is the one whose call was just connected again.
function networkBack(call?: Conn) {
  const now = Date.now();
  for (const c of allConns()) {
    const { socket } = c;
    if (socket) {
      if (socket.readyState !== WebSocket.CONNECTING) continue;
      // Begun on the network that is gone, it could take minutes to fail;
      // one begun since then is given its time.
      const anew = () => {
        c.begunAnewAt = Date.now();
        c.backoff = 1000;
        closedAnew.add(socket);
        hangUp(socket);
      };
      if (now < c.begunAnewAt || now - c.begunAnewAt >= ANSWER_BACK_MS) anew();
      // The network may have changed once more since.
      else if (c === call) setTimeout(() => c.socket === socket && socket.readyState === WebSocket.CONNECTING && anew(), ANSWER_BACK_MS);
      continue;
    }
    if (!c.retryTimer || c.closed || c.halted || c.awayUntil > Date.now()) continue;
    clearTimeout(c.retryTimer);
    c.backoff = 1000;
    connect(c);
  }
  sayWhere(() => true, (c) => patienceWith(c, c === call ? ANSWER_CALL_MS : ANSWER_BACK_MS));
}
addEventListener("online", () => networkBack());

/// A server wakes a device whose connection ends before its app said
/// something after a message (crates/server/src/missed.rs), so the app does,
/// once for all that came within this time. Signing in tells the server that
/// it will (`Auth.says_got`).
const SPEAK_AFTER_MS = 1000;
let speakTimer: ReturnType<typeof setTimeout> | undefined;

/// Whether this device has a wake set at `c`'s server: others needn't know
/// that its app runs. For a conversation relayed through `c` it is set at
/// that one's own server.
const wokenOver = (c: Conn) =>
  [c, ...[...c.spaces.values()].filter((s) => !s.relayed)].some(
    (k) => k.wakeAsked && !["due", "failed", "none"].includes(k.wakeAsked),
  );

function speak() {
  speakTimer = undefined;
  sayWhere((c) => c.gotAt >= c.sentAt);
}

/// Whether a ServerFrame (gateway.proto) is the event of a message. One
/// passed on from a conversation's own server isn't: no wake waits for it.
function tellsOfMessage(frame: Uint8Array): boolean {
  if (frame[0] !== 0x1a) return false; // event
  let at = 1;
  // Past the length.
  while (frame[at]! >= 0x80) at++;
  return frame[at + 1] === 0x32; // message
}

/// A tick this late means that the device slept.
const SLEPT_MS = 90_000;
let tickedAt = Date.now();
setInterval(() => {
  const slept = Date.now() - tickedAt > SLEPT_MS;
  tickedAt = Date.now();
  if (slept) networkBack();
  else keepOpen();
}, PLACEMENT_TICK_MS);

/// Once `c` has stayed unreachable a while, reads each conversation it
/// hosts from a copy of it, read-only (`readReplica`).
function readReplicasLater(c: Conn) {
  setTimeout(() => {
    if (c.signedIn || c.closed) return;
    for (const s of [...c.spaces.values()]) readReplica(c, s);
    readCommunityFromCopy(c);
  }, READ_REPLICA_AFTER_MS);
}

/// Reads `c`'s own community, which it hosts, from a copy a server its
/// log names keeps (`seekCopy`), while `c` can't be reached: its session
/// becomes `c.community`, on `c` as its hub, and `c` signs in only, so
/// that `backToHub` hands it back once `c` is reached.
function readCommunityFromCopy(c: Conn) {
  const engine = c.session;
  const community = c.screen.view?.community;
  if (!engine || c.community || !c.screen.view?.member || !community || !saved?.servers[c.host]) return;
  if (!community.replicaServers.some((d) => d !== serverName(c.host))) return;
  c.session = null;
  hostCommunity(c, { host: c.host, space: "0" }, null, null, engine);
  seekCopy(c.community!);
}

/// Whether `s` is `c`'s own community, handed over to be read from a copy
/// (`readCommunityFromCopy`) with none read yet. Its session signs in by
/// itself, so it can do nothing on `c`, which is signed in already.
function onItsOwn(c: Conn, s: Space): boolean {
  return c.community === s && s.host === c.host && s.space === "0";
}

/// `c` is reached again while its community was read from a copy, or one
/// was looked for: its session goes back to `c`, signing in there as
/// before.
function returnCommunity(c: Conn, s: Space) {
  if (c.community !== s || !s.session || c.closed) return;
  c.spaces.delete(s.key);
  c.community = null;
  const engine = s.session;
  s.session = null;
  end(c);
  start(c, engine);
}

/// Reads conversation `s`, whose hub `hub` can't be reached, from this
/// account's home's replica of it; where the home keeps none, or can't be
/// reached either, from the first server its log names to keep copies
/// that serves one.
function readReplica(hub: Conn, s: Space) {
  if (!s.session || s.reading || s.moving) return;
  const replica = saved?.spaces[s.key]?.replica;
  const onHomes = s.screen.view?.community?.replicasOnHomes !== false;
  if (replica && onHomes && saved?.unreachable?.[replica.host] === undefined) {
    readFrom(hub, s, replica);
  } else {
    seekCopy(s);
  }
}

/// Reads conversation `s` from the copy `copy` (a server's host, and the
/// copy's space there) in place of its hub `hub`, read-only.
function readFrom(hub: Conn, s: Space, copy: { host: string; space: string }) {
  if (!s.session) return;
  try {
    s.session.read_at(serverName(copy.host), copy.space);
  } catch {
    return;
  }
  hub.spaces.delete(s.key);
  s.reading = { host: s.host, space: s.space };
  s.host = copy.host;
  s.space = copy.space;
  const at = connAt(s, copy.host);
  at.spaces.set(s.key, s);
  if (at.signedIn) {
    s.session.open_space(Date.now());
    afterSpace(at, s);
  }
  push();
}

// -- Copies kept for the hub's network ----------------------------------------------

/// Looks for a copy of conversation `s` on the servers its log names to
/// keep copies, in the log's order (past the hub, and the home where it
/// can't be reached): asks each in turn, by a connection that only signs
/// in, to keep one (`KeepReplica`), which a server keeping one for the
/// network answers with where it is.
function seekCopy(s: Space) {
  if (!saved || seeking.has(s.key)) return;
  const hub = serverName(s.host);
  const left = (s.screen.view?.community?.replicaServers ?? [])
    .filter((d) => d !== hub)
    .map(hostFor)
    .filter((h): h is string => h !== null && !(h === saved!.home && saved!.unreachable?.[h] !== undefined));
  nextCopy(s.key, left);
}

/// Asks the next of `left` for conversation `key`'s copy; stops looking
/// once none is left.
function nextCopy(key: string, left: string[]) {
  const [at, ...rest] = left;
  if (at === undefined) {
    seeking.delete(key);
    return;
  }
  seeking.set(key, { at, left: rest });
  const s = findSpace(key);
  // A community known by a member key asks with that key.
  if (s && keyedOf(s) !== null) {
    const c = connAt(s, at);
    if (c.signedIn) askForCopies(c);
    return;
  }
  if (!conns.has(at)) copyConns.add(at);
  const c = connFor(at);
  if (c.signedIn) askForCopies(c);
}

/// `c`'s connection closed before it signed in: each conversation whose
/// copy was looked for there, while its hub still can't be reached, is
/// looked for on the next server instead. Once none is left the search
/// ends, and the hub's next failed reconnect starts it again from the
/// first (`readReplicasLater`). `c` closes if it was opened only for that.
function copyUnreached(c: Conn) {
  for (const [key, sought] of [...seeking]) {
    if (sought.at !== c.host) continue;
    const s = findSpace(key);
    if (s && !serves(c, s)) continue;
    const hub = s && connOf(s);
    if (s && hub && !hub.signedIn && !s.reading) {
      nextCopy(key, sought.left);
    } else {
      seeking.delete(key);
    }
  }
  closeIfIdle(c);
}

/// Asks `c`, signed in, for the copy of each conversation looked for
/// there.
function askForCopies(c: Conn) {
  for (const [key, sought] of seeking) {
    const s = sought.at === c.host ? findSpace(key) : null;
    const root = s?.screen.view?.community?.root;
    if (!s || !root || !c.session || s.reading || !serves(c, s)) continue;
    c.session.ask_replica(serverName(s.host), s.space, root, Date.now());
  }
  // Sent once the events being shown, the sign-in among them, are done.
  queueMicrotask(() => after(c));
}

/// Closes `c` once nothing uses it, if it was opened only to look for,
/// read or move to a copy.
function closeIfIdle(c: Conn) {
  if (neededFor(c)) return;
  if (c.via === null) {
    if (!copyConns.has(c.host) || c.host === saved?.home || saved?.servers[c.host]) return;
    copyConns.delete(c.host);
  }
  close(c);
}

/// Whether `c` carries something, or something waits on it, besides the
/// community of `c`'s own: a conversation on it, a move there, a copy
/// looked for there, or a conversation read from a copy until `c`, its
/// hub, is reached again. Asked before `c` closes as unused.
function neededFor(c: Conn): boolean {
  return (
    c.spaces.size > 0 ||
    c.movesHere > 0 ||
    [...seeking].some(([key, x]) => x.at === c.host && (c.via === null || key === c.via)) ||
    allConns().some((at) => [...at.spaces.values()].some((s) => readOnly(s) && s.reading!.host === c.host && serves(c, s)))
  );
}

/// A server asked for a copy answered: the conversation is read there
/// when it keeps a complete one, and the next server is asked otherwise.
/// False when the answer is to no question of this kind.
function copyAnswered(c: Conn, event: Extract<EngineEvent, { type: "replicaProgress" | "replicaRefused" }>): boolean {
  const entry = [...seeking].find(([key]) => {
    const s = findSpace(key);
    return (
      s &&
      !s.reading &&
      seeking.get(key)!.at === c.host &&
      serves(c, s) &&
      serverName(s.host) === event.from &&
      s.space === event.space
    );
  });
  if (!entry) return false;
  const [key, sought] = entry;
  const s = findSpace(key)!;
  const hub = connOf(s);
  if (event.type === "replicaProgress" && event.stage === "ready" && hub && !hub.signedIn) {
    seeking.delete(key);
    readCopies.set(key, { host: c.host, space: event.to });
    readFrom(hub, s, { host: c.host, space: event.to });
  } else if (hub && !hub.signedIn) {
    nextCopy(key, sought.left);
  } else {
    seeking.delete(key);
  }
  closeIfIdle(c);
  return true;
}

/// `hub` signed in again: the conversations read from replicas meanwhile
/// return to it, as does its own community if no copy was found yet.
function backToHub(hub: Conn) {
  const own = hub.community;
  if (own && onItsOwn(hub, own)) {
    seeking.delete(own.key);
    queueMicrotask(() => returnCommunity(hub, own));
  }
  for (const c of allConns()) {
    for (const s of [...c.spaces.values()]) {
      if (s.reading?.host !== hub.host || s.relayed || !serves(hub, s) || !s.session?.back_to_hub()) continue;
      c.spaces.delete(s.key);
      readCopies.delete(s.key);
      s.host = s.reading.host;
      s.space = s.reading.space;
      s.reading = null;
      hub.spaces.set(s.key, s);
      if (s.of === hub.host && s.space === "0") {
        // Its own community, signed in on `hub`'s connection itself, once
        // the sign-in being shown is done.
        queueMicrotask(() => returnCommunity(hub, s));
        continue;
      }
      s.session.open_space(Date.now());
      afterSpace(hub, s);
    }
    if (c !== hub) closeIfIdle(c);
  }
  push();
}

// -- Relaying through the home ------------------------------------------------------

/// How long after relaying a conversation failed it is tried again.
const RELAY_AGAIN_MS = 10 * 60 * 1000;

/// Where conversation `s`'s hub is: the server and space of its
/// connection, unless it is read from or relayed through the home.
function hubOf(s: Space): { host: string; space: string } {
  return s.reading ?? { host: s.host, space: s.space };
}

/// Whether conversation `s` is read from a replica, and sends nothing.
function readOnly(s: Space): boolean {
  return s.reading !== null && !s.relayed;
}

/// Reaches conversation `s` through this account's home, which keeps its
/// replica, rather than at its hub: unless the device keeps a connection
/// to the hub for its community anyway, or relaying it failed lately.
/// The hub's connection closes once nothing else uses it.
function relay(s: Space) {
  const replica = saved?.spaces[s.key]?.replica;
  const home = saved && spaceConn(saved.home);
  if (
    !saved ||
    !replica ||
    !home?.signedIn ||
    replica.host !== saved.home ||
    !s.session ||
    s.reading ||
    s.moving ||
    s.host === saved.home ||
    saved.servers[s.host] ||
    Date.now() - s.relayFailedAt < RELAY_AGAIN_MS
  ) {
    return;
  }
  try {
    s.session.relay_through(serverName(replica.host), replica.space);
  } catch {
    return;
  }
  const hub = connOf(s);
  hub?.spaces.delete(s.key);
  if (s.wakeTimer) clearTimeout(s.wakeTimer);
  s.wakeTimer = null;
  s.reading = { host: s.host, space: s.space };
  s.relayed = true;
  s.host = replica.host;
  s.space = replica.space;
  home.spaces.set(s.key, s);
  s.session.open_space(Date.now());
  afterSpace(home, s);
  if (hub && !neededFor(hub) && !saved.servers[hub.host]) close(hub);
  push();
}

/// Relays every conversation that can be, once the home signed in.
function relayAll() {
  for (const c of allConns()) {
    for (const s of [...c.spaces.values()]) relay(s);
  }
}

/// Stops relaying conversation `s` through the home `home`, and reaches
/// its hub directly: after the relay ended (`failed`, so it isn't tried
/// again for a while), or once the home keeps no replica of it.
function unrelay(home: Conn, s: Space, failed: boolean) {
  if (!s.relayed || !s.session?.back_to_hub()) return;
  // The relay's end goes to the home before the session leaves it.
  afterSpace(home, s);
  if (s.wakeTimer) clearTimeout(s.wakeTimer);
  s.wakeTimer = null;
  home.spaces.delete(s.key);
  const hub = s.reading!;
  s.host = hub.host;
  s.space = hub.space;
  s.reading = null;
  s.relayed = false;
  if (failed) s.relayFailedAt = Date.now();
  const to = connAt(s, hub.host);
  to.spaces.set(s.key, s);
  if (to.signedIn) {
    s.session.open_space(Date.now());
    afterSpace(to, s);
  }
  push();
}

/// Once the home `c` has stayed unreachable a while, reaches each
/// conversation relayed through it at its hub directly.
function unrelayLater(c: Conn) {
  if (c.host !== saved?.home) return;
  setTimeout(() => {
    if (c.signedIn || c.closed) return;
    for (const s of [...c.spaces.values()]) if (s.relayed) unrelay(c, s, true);
  }, READ_REPLICA_AFTER_MS);
}

/// Turns copies of conversation `key` on its members' homes on or off.
function setReplicas(key: string, on: boolean) {
  const s = findSpace(key);
  if (!s?.session || readOnly(s)) throw new Problem("Open the conversation first.");
  if (!s.session.set_replicas_on_homes(on, Date.now())) {
    throw new Problem(s.screen.notice ?? "The change couldn't be signed.");
  }
  afterSpace(connOf(s)!, s);
}

/// How long a server's network peers, as it lists them, are shown
/// before it is asked again: a server it can't read the card of yet is
/// left out for a minute.
const NETWORK_KEPT_MS = 60 * 1000;
/// How many servers of one network are looked at.
const NETWORK_MOST = 256;
/// Each server's network peers as it last listed them (`/v1/network`), by
/// its connection's host, and when; asked once at a time.
const networks = new Map<string, { at: number; servers: string[] }>();
const networksAsked = new Set<string>();

/// The servers in a network with `host`, as it last listed them; asks it
/// again, showing the answer once it comes, when that is over a minute old.
function networkOf(host: string): string[] {
  const kept = networks.get(host);
  if ((!kept || Date.now() - kept.at > NETWORK_KEPT_MS) && !networksAsked.has(host)) {
    networksAsked.add(host);
    void (async () => {
      let servers = kept?.servers ?? [];
      try {
        const response = await fetch(`${originOf(host)}/v1/network`, {
          cache: "no-store",
          signal: AbortSignal.timeout(CALL_SERVER_TIMEOUT_MS),
        });
        if (response.ok) {
          const { servers: said } = (await response.json()) as { servers?: unknown };
          servers = (Array.isArray(said) ? said : []).filter((d): d is string => typeof d === "string" && parseHost(d) !== null).slice(0, NETWORK_MOST);
        }
      } catch (e) {
        console.warn(`moose: couldn't read ${host}'s network:`, e);
      }
      networks.set(host, { at: Date.now(), servers });
      networksAsked.delete(host);
      push();
    })();
  }
  return kept?.servers ?? [];
}

/// Names the servers in a network with conversation `key`'s server in its
/// log to keep copies of it (`on`), up to 16 named in all, or stops naming
/// every server named.
function setNetworkCopies(key: string, on: boolean) {
  const s = findSpace(key);
  if (!s?.session || readOnly(s)) throw new Problem("Open the conversation first.");
  const named = s.screen.view?.community?.replicaServers ?? [];
  const add = on ? networkOf(hubOf(s).host).filter((d) => !named.includes(d)).slice(0, 16 - named.length) : [];
  const remove = on ? [] : named;
  if (add.length === 0 && remove.length === 0) {
    throw new Problem(on ? "No other server is in a network with this one now." : "No copies are kept on other servers.");
  }
  if (!s.session.set_replica_servers(add, remove, Date.now())) {
    throw new Problem(s.screen.notice ?? "The change couldn't be signed.");
  }
  afterSpace(connOf(s)!, s);
}

/// Takes conversation `key` off the shared list, and off this device with
/// the messages it kept of it.
function dropConversation(key: string) {
  if (!saved) return;
  saved.conversations = JSON.parse(
    mark_entry(JSON.stringify(saved.conversations), "conversation", key, false, Date.now(), "{}"),
  ) as ConversationEntry[];
  stopConversation(key);
  void keepChoice();
  void syncVault("conversations");
  push();
}

/// Stops conversation `key` on this device and deletes what it kept of it.
function stopConversation(key: string) {
  if (!saved) return;
  delete saved.spaces[key];
  forgetKept(key);
  const s = findSpace(key);
  if (s) {
    if (s.wakeTimer) clearTimeout(s.wakeTimer);
    end(s);
    connOf(s)?.spaces.delete(key);
  }
  if (selected === key) selected = null;
}

/// Marks conversation `key`, which another one took the place of, as
/// replaced: it stays listed, read-only, so the messages each device kept
/// of it can still be read until it is removed. Shown by `name` when given
/// (a direct one's friend's, as their entry names the new one now). With
/// the app flag off this device keeps nothing to read, so it is dropped.
function replaceConversation(key: string, name?: string) {
  if (!saved) return;
  if (!history) {
    dropConversation(key);
    return;
  }
  const entry = present(saved.conversations).find((e) => e.conversation === key);
  if (!entry || entry.replaced) return;
  const { addedAt: _added, removedAt: _removed, ...kept } = entry;
  listConversation({ ...kept, ...(name ? { name } : {}), replaced: true });
  push();
}

/// Takes the address a friend's own signed item or a log's member list
/// gives for them once that address's home names their key for it with a
/// newer document than the one last taken: a friend who moved home. A log
/// left on an old home that came back without the move keeps the old
/// address, and its home an older document, so it never moves them back.
/// Returns whether it changed.
async function friendMoved(identity: string, address: string): Promise<boolean> {
  const friend = present(saved?.friends ?? []).find((f) => f.identity === identity);
  if (!friend || friend.address === address) return false;
  const key = `${identity} ${address}`;
  if ((unconfirmed.get(key) ?? 0) > Date.now()) return false;
  let found: Awaited<ReturnType<typeof lookUp>> | null = null;
  try {
    found = await lookUp(address);
  } catch (e) {
    // Unreachable or unknown: asked again later.
    if (!(e instanceof Unknown)) unanswered.set(key, Date.now() + ASK_AGAIN_MS);
  }
  if (!found || found.identity !== identity || found.version <= (friend.addressVersion ?? 0)) {
    unconfirmed.set(key, Date.now() + ASK_AGAIN_MS);
    return false;
  }
  const now = domainOf(address);
  const left = domainOf(friend.address);
  const homes = [...new Set([...(friend.homes ?? []), ...(left ? [left] : [])])].filter((h) => h !== now);
  setFriend(identity, { address, addressVersion: found.version, homes, ...knownDoor(address) });
  // What still waits to go to the home they left goes to the new one.
  for (const o of saved?.outbox ?? []) {
    if (o.recipient === identity && o.address === friend.address) Object.assign(o, { address, nextAt: Date.now(), tries: 0 });
  }
  for (const { invites } of Object.values(saved?.spaces ?? {})) {
    for (const i of invites) if (i.identity === identity) i.address = address;
  }
  // One taken there after they left is read by nobody: where they aren't
  // in the conversation this account started again, they are invited anew.
  const moved = present(saved!.friends).find((f) => f.identity === identity);
  if (moved?.dm && moved.dm === moved.again) {
    const members = findSpace(moved.dm)?.screen.view?.community?.members ?? [];
    if (!members.some((m) => m.id === hexOf(identity))) inviteAgain(moved.dm, moved);
  }
  void persist();
  void flushOutbox();
  return true;
}

/// Members whose address differs from the one kept for them as a friend:
/// each is looked up (at most once at a time) and followed.
const followingAddress = new Set<string>();
function learnAddresses(members: { identity: string; address: string }[]) {
  if (!saved) return;
  for (const friend of present(saved.friends)) {
    const member = members.find((m) => m.identity === hexOf(friend.identity));
    if (!member || member.address === friend.address || followingAddress.has(friend.identity)) continue;
    followingAddress.add(friend.identity);
    void friendMoved(friend.identity, member.address)
      .then((moved) => moved && push())
      .finally(() => followingAddress.delete(friend.identity));
  }
}

let inboxing: Promise<void> = Promise.resolve();

/// Reads this account's inbox and handles what can be handled at once:
/// answers to requests, invites from friends and crossed requests.
/// Requests from others wait to be answered.
function syncInbox(): Promise<void> {
  inboxing = inboxing.then(() =>
    inboxOnce().catch((error: unknown) => console.warn("moose: the inbox didn't sync:", error)),
  );
  return inboxing;
}

async function inboxOnce() {
  if (!saved?.token || !me || movedTo()) return;
  await followKeyChanges();
  const response = await account("GET", "/v1/inbox");
  if (!response.ok) return;
  const { items } = (await response.json()) as { items: { id: number; item: string }[] };
  pruneAsked();
  // Those done with, deleted together at the end: what they changed here is
  // saved first, as the home has the only copy, and once for all of them.
  const done: number[] = [];
  let changed = false;
  const drop = (id: number, changes: boolean) => {
    done.push(id);
    changed ||= changes;
  };
  type Opened = {
    sender: string;
    senderHex: string;
    address: string;
    name: string;
    sentAt: number;
    recipient: string;
    kind: Record<string, unknown> & { type: string };
    door: string | null;
  };
  // Answers and invites from people this account knows come first;
  // strangers' requests, whose homes must be asked about them, after.
  const strangers: { id: number; opened: Opened }[] = [];
  try {
    for (const { id, item } of items) {
      let opened: Opened;
      try {
        opened = JSON.parse(open_inbox_item(saved.identity, item)) as Opened;
      } catch {
        drop(id, false);
        continue;
      }
      if (opened.recipient !== me.identity) {
        drop(id, false);
        continue;
      }
      const who = { identity: opened.sender, hex: opened.senderHex, address: opened.address, name: personName(opened.name) };
      const friend = present(saved.friends).find((f) => f.identity === who.identity);
      const asked = saved.asked[who.identity];
      const dms = opened.kind.dmsAtHome === true;
      // From someone blocked: gone unseen. Only a friend's direct conversation
      // is still joined, hidden, so it is there if they are unblocked.
      if (blocked().has(who.hex) && !(friend && opened.kind.type === "conversationInvite" && opened.kind.kind !== "group")) {
        drop(id, false);
        continue;
      }
      doorFrom(opened);
      switch (opened.kind.type) {
        case "friendRequest":
          if (asked || friend) {
            // Asked each other, or asked again by a friend: answer it.
            if (await verified(who.address, who.identity)) {
              enqueue(who.address, who.identity, { type: "friendAccept", dmsAtHome: saved.dmsAtHome });
              if (!friend) {
                const theyAsk = who.hex < me.hex;
                await befriend(
                  who,
                  theyAsk ? { hex: who.hex, dmsAtHome: dms } : { hex: me.hex, dmsAtHome: saved.dmsAtHome },
                  { dmsAtHome: theyAsk ? saved.dmsAtHome : dms },
                );
              }
              drop(id, true);
            }
          } else {
            strangers.push({ id, opened });
          }
          break;
        case "friendAccept":
          if (asked && (await verified(who.address, who.identity))) {
            await befriend(who, { hex: me.hex, dmsAtHome: saved.dmsAtHome }, { dmsAtHome: dms });
          }
          // From a friend, it may have been taken before and not saved.
          if (!asked || confirmedNow(who.address, who.identity)) drop(id, !!(asked || friend));
          break;
        case "conversationInvite":
          if (friend) {
            await friendMoved(who.identity, who.address);
            // Their new home, which can't be asked yet, hosts what it invites
            // to: both wait for it.
            const now = present(saved.friends).find((f) => f.identity === who.identity) ?? friend;
            const away = (unanswered.get(`${who.identity} ${who.address}`) ?? 0) > Date.now();
            if (opened.kind.kind !== "group" && now.address !== who.address && away) break;
            joinConversation(now, opened.kind, opened.sentAt);
            drop(id, true);
          } else if (asked) {
            // Someone asked, whose invite overtook their answer: the invite
            // answers too.
            if (await verified(who.address, who.identity)) {
              await allow(who.identity, true);
              setFriend(who.identity, { address: who.address, name: who.name, addressVersion: confirmedVersion(who), ...knownHeld(who.identity) });
              // A direct invite settles who hosts; after a group invite the
              // answer still decides it, so the ask is kept for it.
              if (opened.kind.kind !== "group") delete saved.asked[who.identity];
              await persist();
              joinConversation(present(saved.friends).find((f) => f.identity === who.identity)!, opened.kind, opened.sentAt);
              drop(id, true);
            }
          } else {
            // Only a friend's invite is taken.
            drop(id, false);
          }
          break;
        default:
          drop(id, false);
      }
    }
  } finally {
    // Also where one of them failed: the others are done with.
    if (changed) await persist();
    for (const id of done) await account("DELETE", `/v1/inbox/${id}`);
  }
  const here = (inboxStrangers = new Set(strangers.map(({ id }) => id)));
  requests = requests.filter((r) => here.has(r.id));
  requestHosts = new Map(strangers.map(({ id, opened }) => [id, opened.kind.dmsAtHome === true]));
  push();
  // Shown only once the sender's home confirms the address it claims; until
  // then it waits, unseen. Each is asked about by itself, and nothing waits
  // for all of them: a home that never answers holds only its own people up.
  const asked = strangers.map(async ({ id, opened }) => {
    if (!(await verified(opened.address, opened.sender))) return false;
    // Answered, or gone from the inbox, meanwhile; or shown already.
    if (inboxStrangers.has(id) && !requests.some((r) => r.id === id)) {
      const request = { id, identity: opened.sender, hex: opened.senderHex, address: opened.address, name: personName(opened.name), sentAt: opened.sentAt };
      requests = [...requests, request].sort((a, b) => a.id - b.id);
      push();
    }
    return true;
  });
  // Items left for a home that didn't confirm are looked at again once
  // it may be asked again. A later pass sees to its own.
  void Promise.all(asked).then((shown) => {
    if (inboxStrangers !== here) return;
    const left = items.length - done.length - shown.filter(Boolean).length;
    if (inboxTimer) clearTimeout(inboxTimer);
    inboxTimer = null;
    const again = Math.min(...[...unconfirmed.values()].filter((t) => t > Date.now()));
    if (left > 0 && Number.isFinite(again)) {
      inboxTimer = setTimeout(() => void syncInbox(), Math.min(again - Date.now() + 100, LONGEST_WAIT_MS));
    }
  });
}

/// The strangers' requests that the inbox held when last read, by its ids,
/// without those answered since.
let inboxStrangers = new Set<number>();
let inboxTimer: ReturnType<typeof setTimeout> | null = null;

// -- The outbox -----------------------------------------------------------------

const OUTBOX_KEPT_MS = 7 * 24 * 3600 * 1000;
let outboxTimer: ReturnType<typeof setTimeout> | null = null;
let flushing: Promise<void> = Promise.resolve();

/// The wait before try `tries` + 1: 10 seconds, a minute, then every 5
/// minutes.
function retryAfter(tries: number): number {
  return tries <= 1 ? 10_000 : tries === 2 ? 60_000 : 300_000;
}

/// Keeps an item for `address`'s home inbox until it is delivered.
function enqueue(address: string, recipient: string, kind: Record<string, unknown>, unasked = false) {
  if (!saved) return;
  const now = Date.now();
  saved.outbox.push({
    id: b64(crypto.getRandomValues(new Uint8Array(16))),
    address,
    recipient,
    kind,
    firstAt: now,
    nextAt: now,
    tries: 0,
    ...(unasked && { unasked }),
  });
  void persist();
  void flushOutbox();
}

function flushOutbox(): Promise<void> {
  flushing = flushing.then(() =>
    flushOnce().catch((error: unknown) => console.warn("moose: the outbox didn't flush:", error)),
  );
  return flushing;
}

async function flushOnce() {
  if (!saved || keysUnsettled) return;
  if (outboxTimer) clearTimeout(outboxTimer);
  outboxTimer = null;
  // Items to one person go in the order they were queued: an invite
  // never overtakes the answer it follows.
  const held = new Set<string>();
  // Read once, and only where a door is to be given.
  let known: Promise<boolean> | null = null;
  const knows = () => (known ??= knowsFriends(saved?.listsAnyway === true));
  for (const item of [...saved.outbox]) {
    const now = Date.now();
    if (held.has(item.recipient) || item.nextAt > now) {
      held.add(item.recipient);
      continue;
    }
    const { address } = item;
    const outcome = await deliver(item, knows);
    // They moved meanwhile, and nobody reads what went to their old home.
    if (item.address !== address && outcome !== "dropped") {
      item.nextAt = Date.now();
      held.add(item.recipient);
      continue;
    }
    if (outcome === "retry" && now - item.firstAt < OUTBOX_KEPT_MS) {
      item.tries += 1;
      item.nextAt = Date.now() + retryAfter(item.tries);
      held.add(item.recipient);
      continue;
    }
    saved.outbox = saved.outbox.filter((o) => o !== item);
    if (outcome !== "delivered" && outcome !== "dropped" && !item.unasked) {
      homeNotice =
        outcome === "retry"
          ? `Nothing could be delivered to ${item.address} for a week, so ${APP} stopped trying.`
          : `Couldn't deliver to ${item.address}: ${outcome.refused}`;
    }
  }
  await persist();
  const next = Math.min(...saved.outbox.map((o) => o.nextAt));
  if (Number.isFinite(next)) outboxTimer = setTimeout(() => void flushOutbox(), Math.min(Math.max(0, next - Date.now()), LONGEST_WAIT_MS));
  push();
}

/// Sends `item`, unless its recipient hears from this account no longer:
/// then it is dropped, however long it waited. `knows` finds out whom the
/// account's other devices removed or blocked.
async function deliver(
  item: Saved["outbox"][number],
  knows: () => Promise<boolean>,
): Promise<"delivered" | "dropped" | "retry" | { refused: string }> {
  const at = item.address.lastIndexOf("@");
  const domain = domainOf(item.address);
  if (at <= 0 || !domain) return { refused: "that isn't an address." };
  const gives = domain !== serverName(saved!.home) && (await givesDoor());
  if (gives && hears(item.recipient) && !(await knows())) return "retry";
  // From here to the sealing nothing waits: who may have the door, and which
  // it is, is settled as it is sealed.
  if (!saved || !hears(item.recipient)) return "dropped";
  const door = gives ? doorFor(item.recipient, item.address) : null;
  if (item.unasked && !door) return "dropped";
  const body = {
    item: inbox_item(saved!.identity, item.id, item.recipient, Date.now(), JSON.stringify(item.kind), door),
  };
  let response: Response;
  try {
    response = await fetch(`${originOf(domain)}/v1/inbox/${encodeURIComponent(item.address.slice(0, at))}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(HOME_TIMEOUT_MS),
    });
  } catch {
    return "retry";
  }
  if (response.ok) {
    if (door && (await takesDoors(domain))) toldDoor(item.recipient, door);
    return "delivered";
  }
  const error = (await response.json().catch(() => null)) as { code?: string; message?: string } | null;
  // Their home lets this account's new keys through only once they follow
  // them, after a change.
  const { keysChangedAt } = saved!;
  const changed = keysChangedAt !== undefined && Date.now() - keysChangedAt < OUTBOX_KEPT_MS;
  // Who no longer has this account as a friend isn't told again at each
  // start.
  if (door && item.unasked && !changed && error?.code === "NOT_PERMITTED") toldDoor(item.recipient, door);
  // A full inbox, a limit, a clock out of step or a server in trouble
  // may pass; anything else won't.
  if (response.status === 429 || response.status >= 500 || error?.code === "CLOCK") return "retry";
  // A friend's home lets an invite through only once they follow this
  // account's new keys, after a key change: until then it is tried again.
  // Otherwise a refusal (unfriended, say) is told at once.
  if (
    response.status === 403 &&
    changed &&
    item.kind.type === "conversationInvite" &&
    present(saved!.friends).some((f) => f.identity === item.recipient)
  ) {
    return "retry";
  }
  return { refused: error?.message ?? noAnswer(domain, response.status) };
}

// -- Getting back in through friends -------------------------------------------

/// Whether `f` runs this account's home, as far as its community says.
function runsHome(f: FriendEntry): boolean {
  const community = saved?.home ? conns.get(saved.home)?.screen.view?.community : null;
  const them = community?.members.find((m) => m.identity === hexOf(f.identity));
  if (!community || !them) return false;
  const held = community.roles.filter((r) => r.everyone || them.roles.includes(r.id));
  return them.owner || held.some((r) => (BigInt(r.permissions) & P.administrator) !== 0n);
}

/// The direct conversation with the friend `identity`, and its channel.
function chatWith(identity: string) {
  const dm = present(saved?.friends ?? []).find((f) => f.identity === identity)?.dm;
  const space = dm ? findSpace(dm) : null;
  const channel = conversationChannel(space?.screen.view ?? null);
  return space && channel ? { space, channel: channel.id } : null;
}

const helpers = new Helpers({
  me() {
    if (!saved?.token || movedTo()) return null;
    const { identitySeed, document } = keysOf(saved);
    const { identity, address } = info(document);
    return { seed: identitySeed, identity, address };
  },
  list: () => saved?.helpers ?? [],
  async mark(id, on, fields) {
    if (!saved) return;
    saved.helpers = JSON.parse(mark_entry(JSON.stringify(saved.helpers ?? []), "id", id, on, Date.now(), JSON.stringify(fields))) as HelperEntry[];
    await persist();
    void syncVault("helpers");
  },
  account: (method, path, body) => account(method, path, body),
  refusal: async (response) => void (await refusal(response)),
  async post(domain, path, body) {
    const own = domain === null || (saved && domain === serverName(saved.home));
    try {
      return await fetch(`${own ? "" : originOf(domain)}${path}`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
        signal: AbortSignal.timeout(HOME_TIMEOUT_MS),
      });
    } catch {
      throw new Problem(own ? "Can't reach your server. Check your connection and try again." : `${domain} can't be reached right now. Try again in a moment.`);
    }
  },
  order: (recovery, order, digest) => recovery_order(recovery, location.hostname, order, digest, saved!.token!),
  unsaved: unsavedRecovery,
  friends: shownFriends,
  trouble(f) {
    if (!isVerified(f.identity)) return present(saved?.verified ?? []).some((v) => v.changedTo === f.identity) ? "changed" : "unverified";
    return runsHome(f) ? "runs" : null;
  },
  ownServer() {
    const c = saved?.home ? conns.get(saved.home) : undefined;
    return c?.signedIn && c.screen.view?.community ? ownsServer(c) : null;
  },
  async follow(identity) {
    const friend = present(saved?.friends ?? []).find((f) => f.identity === identity);
    if (!friend || !saved?.follows?.some((change) => !change.followed)) return;
    // Past the copy kept of an earlier answer.
    const now = await answerOf(friend.address, true).catch(() => null);
    if (!now || now.identity === identity) return;
    unconfirmed.delete(`${now.identity} ${friend.address}`);
    unreachable.delete(domainOf(friend.address) ?? "");
    await syncInbox();
  },
  settled: async () => (await syncVault("helpers")) && (vault.hasNewest("helpers") || null),
  async wroteSince(identity, since) {
    const chat = chatWith(identity);
    if (!chat) return null;
    const { space, channel } = chat;
    const { me, community } = space.screen.view!;
    const messages = space.screen.messages[channel] ?? [];
    if (messages.some((m) => m.sender !== me && Math.max(m.sentAt, m.serverTime) * 1000 > since)) return true;
    // Whether that is all there is to read. One that disappeared, or lies
    // further back than what is shown, isn't among them.
    const timer = community?.messageTimer;
    const newest = !!space.session?.has_newest(channel) && !!connOf(space)?.signedIn && !readOnly(space);
    const shut = space.screen.lacking.includes(channel) || space.screen.waiting.includes(channel) || !!space.screen.awaits[channel];
    const further = messages.length >= KEPT_FIRST && messages[0].serverTime * 1000 > since;
    return !newest || shut || further || (!!timer && since < Date.now() - timer * 1000) ? null : false;
  },
  async write(identity, text, key) {
    const waits = () => chatWith(identity)?.space.screen.pending.find((p) => p.key === key);
    const chat = chatWith(identity);
    if (!chat || readOnly(chat.space)) return false;
    try {
      if (!waits() || waits()!.failed) await serve({ op: "send", key, channel: chat.channel, conversation: chat.space.key, text });
    } catch (error) {
      console.warn("moose: the friend who asks for help wasn't written to:", error);
      return false;
    }
    for (let i = 0; i < 20 && waits() && !waits()!.failed; i++) await new Promise((done) => setTimeout(done, 500));
    return !!chatWith(identity) && !waits();
  },
  notices: (kind) => accountNotices.filter((n) => n.kind === kind && !answeredNotices.has(n.id)).map((n) => n.id),
  async homeTime() {
    const response = await fetch("/.well-known/moose/server", { cache: "no-store", signal: AbortSignal.timeout(HOME_TIMEOUT_MS) }).catch(() => null);
    if (!response) throw new Problem("Can't reach your server. Check your connection and try again.");
    await refusal(response);
    const said = Date.parse(response.headers.get("date") ?? "");
    // It may be a second behind.
    return Math.floor((said || Date.now()) / 1000) + 1;
  },
  loadRequest: async () => store?.loadAsking(),
  async saveRequest(request) {
    if (!store) throw new Problem("This browser can't save anything for this site. Allow site data and try again.");
    await store.saveAsking(request);
  },
  alone: (change) => navigator.locks.request("moose-asking", change),
  nameHere: (typed) => namesHere(typed)[0] ?? "",
  signIn: (name, recovery, password, identity) => signInRecovery(name, recovery, password, undefined, identity),
  isOtherKey: (error) => error instanceof Problem && error.code === NO_MATCH,
  replaceKeys: replaceAfterFriends,
  finishing: () => !!saved?.cameBack && saved.cameBack.identity === info(keysOf(saved).document).identity,
  push,
  problem: (message) => new Problem(message),
});

/// After friends gave the account back: a new recovery key first, as the old
/// one opened what they held, then new keys, which signs every other device
/// out. Goes on where it stopped.
async function replaceAfterFriends(password: string): Promise<string | null> {
  if (!saved?.cameBack) return null;
  const { recovery } = saved.cameBack;
  await settleRecoveryChange();
  if (isRecoveryKey(recovery)) await changeRecovery(recovery);
  const fresh = unsavedRecovery();
  if (!fresh) throw new Problem("Change your keys under Settings › Privacy and security, with the recovery key you saved.");
  await serve({ op: "changeKeysStart", recovery: fresh, passkey: false, password, anyway: true });
  const left = (await serve({ op: "changeKeysFinish", passkey: null })) as string | null;
  if (saved) delete saved.cameBack;
  await persist();
  push();
  return left;
}

// -- The shared server list ---------------------------------------------------

let syncing: Promise<void> = Promise.resolve();
/// Why the list isn't reaching the account: this device holds no session
/// for the account API, or it lapsed. Signing in on a device (S11's
/// device sign-in) gives a new one.
let listWarning: string | null = null;
/// Why messages received aren't in the kept history.
let keepWarning: string | null = null;
const KEEP_FAILS = "New messages can't be stored on this device right now. Free some space on it, then open the app again.";
const KEEPS_NONE =
  "Messages can't be stored on this device right now. They are kept until the app is opened again; close it everywhere on this device, then open it again.";
/// What is wrong with the kept messages, where that is damage, which only
/// the person mends (`repairMessages`).
let damage: Damage | null = null;
let looksForDamage = false;
const KEPT_DAMAGED = "The messages kept on this device are damaged, and new ones can't be added. Repair them to go on.";

/// Looks whether using the kept messages failed with `error` because they
/// are damaged, and then says so.
async function lookForDamage(error: unknown) {
  if (damage || looksForDamage || !store) return;
  looksForDamage = true;
  try {
    damage = await store.damage(error);
  } catch (e) {
    if (e instanceof StaleKey) stale();
    else console.error("moose: couldn't tell whether the kept messages are damaged:", e);
  } finally {
    looksForDamage = false;
  }
  if (!damage) return;
  keepWarning = KEPT_DAMAGED;
  push();
}

/// Makes the kept messages anew with what can still be read of them, as the
/// person asked. The page starts again after it, and what comes meanwhile
/// waits beside the account until then. Answers how many were saved; null
/// where nothing was damaged after all.
async function repairMessages(): Promise<number | null> {
  if (!damage || !saved) throw new Problem("There's nothing to repair. Reload the page to see how things stand.");
  if (await othersRun()) throw new Problem("Moose is open elsewhere on this device. Close it there, then try again. Nothing was deleted.");
  // What can be read is written once more before the old goes. A browser can't
  // tell the room, and goes on.
  const room = await roomToSeal();
  if (room === "later") throw new Problem(ROOM_UNKNOWN);
  if (room !== "none" && room.short > 0) throw new Problem(`${freeUp(room.short)} on this device first. Nothing was changed.`);
  if (history) {
    await history.idle();
    held = globalStore().holdInstead();
    history = null;
  }
  return globalStore().repairHistory(othersRun);
}

/// The kept messages, for a change of the device's lock, which seals them
/// again: that can't end while they are damaged.
function keptForLock(): History | boolean {
  if (damage) throw new Problem("The messages kept on this device are damaged. Repair them first: Moose shows how in the notice at the top.");
  return history ?? KEEP_HISTORY;
}

/// The drafts and messages not sent that were set aside and the person
/// hasn't read of.
let asideNames: string[] = [];
let asideTold = false;
const ASIDE_SAID = "Some drafts and unsent messages from before couldn't be opened on this device.";
/// Whether the home has no account of this identity any more.
let accountLost = false;
/// Whether that is because the home was set up anew.
let startedOver = false;
/// Whether the home refused the join this device keeps trying there, as when
/// it serves another community than the one to join.
let homeRefused = false;
const LIST_UNSAVED =
  "You're signed out on this device. Sign in again, so your other devices see changes to your server list.";
const ACCOUNT_LOST =
  "Your server doesn't have your account any more, as when it's put back to a day before you signed up or changed your keys. Your account's keys are still on this device, so don't clear its data.";
const STARTED_OVER = `${serverName(location.host)} was started over, so your account isn't on it any more.`;

const ACCOUNT_CLOSED =
  "Your account was deleted on your server and can't be made there again. What this device has stays until you clear it.";
/// Whether the home deleted the account.
let accountClosed = false;

/// The home gave this device an older copy of the account's lists, or left
/// one out. The first where the newer ones are back there.
const OLDER_BACK =
  "Your server had an old copy of your lists of friends and blocked people. This device put the new one back. That's normal after the server was restored from a backup. If it wasn't, ask whoever runs it.";
const OLDER_THERE =
  "Your server has an old copy of your lists of friends and blocked people. Open Moose on your other devices: they may have the new one. If you see this again, ask whoever runs your server.";
const OLDER_KEPT =
  "Your server lost the new copy of your lists of friends and blocked people. Check that no one you blocked is missing here: this device's lists count now. If you see this again, ask whoever runs your server.";

/// The same as another device, which calls itself `name`, signed in.
const olderElsewhere = (name: string) =>
  `Your server gave ${claimedName(name) ? `your device "${claimedName(name)}"` : "another device of yours"} an old copy of your lists of friends and blocked people. Open Moose on both, and check that no one you blocked is missing. That's normal after the server was restored from a backup. If it wasn't, ask whoever runs it.`;

function olderWarning(): string | null {
  const told = saved?.olderLists;
  if (told?.device !== undefined && !told.done) return olderElsewhere(told.device);
  return told && !told.done ? (told.kept ? OLDER_KEPT : told.back ? OLDER_BACK : OLDER_THERE) : null;
}

/// How the person gets the account's session back, where this device can
/// offer it.
function signInAgain(): "again" | "anew" | null {
  return listWarning && saved?.vaultKey && !accountClosed ? (accountLost ? "anew" : "again") : null;
}

/// That what is stored here went back as the app mended it, when the copy of
/// what was there was made, which tells one time from another, where it is and,
/// where that is known, until when at least: until the person has read it.
interface GoneBack {
  made: number;
  kept?: string;
  until?: number;
}
let wentBack: GoneBack | null = null;
/// The same whether read or not.
let goneBack: GoneBack | null = null;
/// Whether what is stored here was opened though it was damaged, as the app
/// couldn't mend it.
let openedDamaged = false;
const WENT_BACK = "What Moose stored on this device was damaged, so it went back to how it was before that.";
const wentBackWarning = () =>
  saved && wentBack
    ? `${WENT_BACK} What came since is fetched again from your server where it can be. Look whether the last messages you wrote are there. If you had just blocked or unblocked somebody, or changed how this device unlocks, do that again.${
        wentBack.kept
          ? ` A copy of what was damaged is in ${wentBack.kept}. It is deleted ${wentBack.until ? `after ${dayOf(wentBack.until / 1000)}` : "once your account has been open here for 30 days"}, and sooner if you sign out here or your account's keys are changed.`
          : ""
      }`
    : null;

/// Notes what the app says of having gone back. Known before anything kept is
/// shown: what was deleted or is over since is there again.
async function noteBack(is: GoneBack): Promise<void> {
  goneBack = is;
  const unread = await store!.wentBack(is.made).catch((error: unknown) => {
    console.warn("moose: that what is stored went back isn't noted yet; the next start does:", error);
    return true;
  });
  wentBack = unread ? is : null;
}

/// The account's standing problem. First the one the person can end by
/// signing in again, since the others may stay for as long as the app is
/// open and would hide the way back in.
function accountWarning(): string | null {
  return storageWarning ?? (signInAgain() ? listWarning : null) ?? keepWarning ?? wentBackWarning() ?? (asideNames.length > 0 ? ASIDE_SAID : null) ?? listWarning ?? olderWarning() ?? clockWarning();
}

async function lookForAside() {
  try {
    const names = await store!.untold();
    if (names.length === 0) return;
    asideNames = names;
    asideTold = false;
    push();
  } catch (error) {
    console.error("moose: couldn't look for what was set aside:", error);
  }
}

/// The person has `warning` on screen. That of what was set aside stays
/// until the app closes, and isn't said again at the next start.
function warningSeen(warning: string) {
  if (asideTold || warning !== ASIDE_SAID) return;
  asideTold = true;
  void store?.tell(asideNames).catch((error: unknown) => console.error("moose: couldn't note what was said:", error));
}

/// Merges this device's server list with the vault's, saves the merge to
/// both, and starts or stops servers another device added or left. Runs
/// one at a time; failures leave the local list to merge next time.
function syncList(): Promise<void> {
  syncing = syncing.then(() =>
    syncOnce().catch((error: unknown) => {
      console.warn("moose: the server list didn't sync:", error);
      // What changed here may be missing there: the next reading syncs it.
      vault.forget("servers");
    }),
  );
  return syncing;
}

async function syncOnce() {
  if (!saved || keysUnsettled || movedTo()) return;
  if (!saved.vaultKey || !saved.token) {
    await warnSignedOut();
    return;
  }
  const { token } = saved;
  const listing = await vault.list(async () => {
    const listed = await authed(token, "GET", "/v1/account/vault");
    if (listed.status === 401) return null;
    if (!listed.ok) throw new Error(`listing the vault answered ${listed.status}`);
    return noteVault(((await listed.json()) as { items: VaultItem[] }).items);
  });
  if (!saved?.token || saved.token !== signInsHere.current(token)) return;
  if (!listing) {
    // This device was taken off the account, or wasn't used for 180 days, or
    // a key change on another device ended its sign-in.
    void lookForKeyChange();
    await warnSignedOut();
    return;
  }
  listWarning = null;
  void learnHomeKey();
  // Member keys first, so a server another device joined under one opens
  // with it here.
  await syncVault("members");
  await syncVault("servers", listing);
}

type VaultList = "servers" | "friends" | "conversations" | "verified" | "blocked" | "places" | "members" | "status" | "strict" | "helpers";

/// `items`, the account's vault as its home gave it just now.
function noteVault(items: VaultItem[]): VaultItem[] {
  const has = items.some((i) => i.item === "wrap/password");
  if (has !== passwordKnown) {
    passwordKnown = has;
    push();
  }
  return items;
}

/// In the order a reading takes them: the keys communities open with, then
/// the conversations, as one another device took off the list is deleted
/// here however soon this page closes again.
const VAULT_LISTS: Exclude<VaultList, "servers">[] = ["members", "conversations", "friends", "verified", "blocked", "places", "status", "strict", "helpers"];

const ENTRY_KEY: Record<Exclude<VaultList, "servers">, string> = {
  friends: "identity",
  verified: "identity",
  blocked: "identity",
  conversations: "conversation",
  members: "root",
  places: "place",
  status: "kind",
  strict: "choice",
  helpers: "id",
};

/// Two copies of a list in one.
const mergeLists = (item: VaultList, one: string, other: string) =>
  item === "servers" ? merge_servers(one, other) : merge_entries(one, other, ENTRY_KEY[item]);

const ownList = (item: VaultList) => JSON.stringify((item === "servers" ? saved!.list : saved![item]) ?? []);

/// When the reading of the vault that the home last answered began.
let vaultGiven = -1;

const vault = new VaultSync<VaultList>({
  names: [...VAULT_LISTS, "servers"],
  async read() {
    const began = performance.now();
    const listed = await account("GET", "/v1/account/vault");
    if (listed.ok) vaultGiven = began;
    return listed.ok ? noteVault(((await listed.json()) as { items: VaultItem[] }).items) : null;
  },
  async save(item, text, over) {
    const ciphertext = vault_seal(saved!.vaultKey!, item, new TextEncoder().encode(text));
    const put = await account("PUT", `/v1/account/vault/${item}`, { ciphertext, version: over });
    if (put.ok) return { item, ciphertext, version: ((await put.json()) as { version: number }).version };
    if (put.status !== 409) throw new Error(`saving ${item} answered ${put.status}`);
    return null;
  },
  open: (item, ciphertext) => new TextDecoder().decode(vault_open(saved!.vaultKey!, item, ciphertext)),
  merge: mergeLists,
  own: ownList,
  take: takeList,
  kept: {
    // The vault's only copy of the account's seed: what is there stays, and
    // nothing is written while the keys may have changed.
    identity(held) {
      if (!saved || keysUnsettled || saved.keyChange) return null;
      const { identitySeed, document } = keysOf(saved);
      if (held && held.identitySeed !== identitySeed) return null;
      return { ...cameFrom(saved), ...(saved.keysChangedAt ? { changedAt: saved.keysChangedAt } : {}), document, ...held, identitySeed };
    },
    // Another one there was made after this device's was given up.
    profile(held) {
      if (typeof held?.key === "string" && saved?.profileKey && held.key !== saved.profileKey) {
        setProfileKey(held.key);
        void persist();
      }
      return held ?? (saved?.profileKey ? { key: saved.profileKey } : null);
    },
  },
  me: () => saved && vaultDevice(saved),
  seen: vaultSeen,
  async keepSeen() {
    if (saved?.vaultSeen) saved.vaultSeen.rises = risen(saved.vaultSeen.rises, saved.vaultSeen.n, Date.now());
    void lookAtStarts();
    const seen = JSON.stringify(saved?.vaultSeen);
    if (seen === seenKept) return;
    seenKept = seen;
    await persist();
  },
  async older(back) {
    if (!saved) return;
    const told = saved.olderLists;
    if (told && Date.now() - told.at < OLDER_TOLD_MS) {
      if (told.done || back || !told.back) return;
      told.back = false;
    } else {
      saved.olderLists = { at: Date.now(), back };
    }
    await persist();
    push();
  },
  olderStarts(told) {
    if (!saved) return told;
    const own = public_key_of(keysOf(saved).deviceSeed);
    // Another device found that this one was given older lists.
    if (told.includes(own) && !saved.olderStarts?.includes(own)) {
      (saved.olderStarts ??= []).push(own);
      saved.olderLists = { at: Date.now(), back: true };
      void persist();
      push();
    }
    return [...new Set([...told, ...(saved.olderStarts ?? [])])].sort();
  },
  async whole() {
    const told = saved?.olderLists;
    const there = told && !told.done && !told.back && !told.kept;
    if (!there && !saved?.listsAnyway) return;
    if (there) told.back = true;
    delete saved!.listsAnyway;
    await persist();
    push();
  },
  // A change of keys gives the account another identity.
  current: async () => !!saved && (await accountHere()) === true,
  anyway: () => saved?.listsAnyway === true,
  missing(items) {
    if (items.join() === listsLacking.join()) return;
    listsLacking = items;
    push();
  },
  async alone(item) {
    await goOnWith(item);
    // Told already by whoever went on without them.
    if (!saved || saved.listsAnyway) return;
    saved.olderLists = { at: Date.now(), back: false, kept: true };
    await persist();
    push();
  },
  made(item) {
    if (item !== "profile") return JSON.stringify({ v: 1, gone: true });
    return JSON.stringify({ key: saved?.profileKey ?? vault_key() });
  },
  changed(at) {
    if (at === listsChangedAt) return;
    listsChangedAt = at;
    push();
  },
});

/// Looks whether a device that signed in to the account since was given
/// older lists than this one had seen by then. It says so here and, by the
/// index, there; reading the vault anew puts back what is missing in it.
async function lookAtStarts() {
  if (!saved) return;
  const { document, deviceSeed } = keysOf(saved);
  const own = public_key_of(deviceSeed);
  const { vaultKey, vaultSeen: seen } = saved;
  const devices = info(document).devices.filter(({ device }) => device !== own);
  const starts = () => (vaultKey ? (JSON.parse(device_starts(document, vaultKey)) as Record<string, number>) : {});
  const before = saved.startsJudged ?? [];
  const { older, judged } = judgeStarts(starts, devices, before, seen?.rises, Date.now());
  if (judged.join() === before.join()) return;
  saved.startsJudged = judged;
  if (older.length > 0) {
    saved.olderStarts = [...new Set([...(saved.olderStarts ?? []), ...older])];
    saved.olderLists = { at: Date.now(), back: false, device: devices.find(({ device }) => device === older.at(-1))!.label };
  }
  await persist();
  if (older.length === 0) return;
  push();
  for (const item of [...VAULT_LISTS, "servers"] as const) vault.forget(item);
  void vault.readAll();
}

/// What this device saw of the vault, as last kept.
let seenKept: string | undefined;
/// When the account's lists last changed, by the vault's index as last read.
let listsChangedAt: number | null = null;
/// The vault's items that neither it nor this device has the newest copy of.
let listsLacking: string[] = [];

/// Goes on with `item`, now that what this device had of it counts.
async function goOnWith(item: string) {
  if (item === "members") openWaiting();
  if (item === "profile") await ownProfileKey(false);
}
/// How long the person isn't told again that their server gave an older copy.
const OLDER_TOLD_MS = 24 * 60 * 60_000;

/// What this device saw of the vault it has the key of.
async function vaultSeen(): Promise<VaultSeen> {
  const vaultKey = saved?.vaultKey;
  if (!vaultKey) throw new Error("this device's account is gone");
  const of = await vaultKeyHash(vaultKey);
  if (saved?.vaultKey !== vaultKey) throw new Error("the account's keys were changed");
  if (saved.vaultSeen?.of !== of) saved.vaultSeen = { of, n: 0, items: {} };
  return saved.vaultSeen;
}

/// What says which vault key counters are of, without saying the key.
async function vaultKeyHash(vaultKey: string): Promise<string> {
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`moose vault ${vaultKey}`));
  return b64(new Uint8Array(hash)).slice(0, 16);
}

function vaultDevice(state: Saved): VaultDevice {
  const { deviceSeed, document } = keysOf(state);
  const { version, devices } = info(document);
  return { device: public_key_of(deviceSeed), version, devices: devices.map((d) => d.device) };
}

/// Merges this device's friends, conversations, verified people, blocked
/// people, choices, member keys or servers with the vault's. Resolves
/// whether this device's list now holds the vault's.
function syncVault(item: VaultList, read?: Listing): Promise<boolean> {
  if (!saved?.vaultKey || !saved.token || movedTo()) return Promise.resolve(false);
  const synced = vault.sync(item, read);
  if (item !== "members") return synced;
  return synced.then((done) => {
    openWaiting();
    return done;
  });
}

/// The communities of the shared list that wait for their member key.
const waiting = new Set<string>();

/// Whether the community of `e`, new on this device, has a member key this
/// device doesn't, or may have one it doesn't know of: opened now, it would
/// learn which account is this one's. Only the latter ends as the person goes
/// on without the lists. One listed without its root has none: a member key is made
/// only when joining by an invite that names the root, and what is joined so
/// is listed with it (`addToList`). The entries without one are from before
/// there were member keys, or of a home, which knows the account anyway.
function waitsForKey(e: ListEntry): boolean {
  if (!saved || !e.root || memberOf(e.server)) return false;
  return e.member ?? !(vault.hasNewest("members") || saved.listsAnyway);
}

/// Says in the list that the account takes part under a member key, for each
/// community this device holds one of and which an app up to 0.9.x listed:
/// a device without the key then waits for it.
function markMembers() {
  if (!saved) return;
  let list = saved.list;
  for (const { server, addedAt: _added, removedAt: _removed, ...kept } of present(list)) {
    if (kept.member !== undefined || !kept.root || !memberOf(server)) continue;
    // As the next change after the last one, so that leaving, on another
    // device meanwhile, counts.
    list = JSON.parse(mark_entry(JSON.stringify(list), "server", server, true, 0, JSON.stringify({ ...kept, member: true }))) as ListEntry[];
  }
  if (list === saved.list) return;
  saved.list = list;
  void persist();
  void syncList();
}

/// Opens those that needn't wait any more.
function openWaiting() {
  if (saved?.list.some((e) => waiting.has(e.server) && !waitsForKey(e))) apply(saved.list);
}

let vaultRead: Promise<void> | null = null;
let vaultAgain = false;
/// When the home last said what the vault holds, and it was read.
let vaultReadAt = 0;

/// Reads the vault and takes each list another device changed since this
/// one last did, or that this one couldn't save: at the start, when the
/// home says something of the account's changed, and after a time away
/// from it.
function readVault(): Promise<void> {
  if (vaultRead) {
    vaultAgain = true;
    return vaultRead;
  }
  const once = async () => {
    if (!saved?.vaultKey || !saved.token || keysUnsettled || movedTo()) return;
    if (await vault.readAll()) vaultReadAt = Date.now();
    openWaiting();
    markMembers();
    if (saved && vaultGiven >= 0) statuses.read(vaultGiven);
  };
  vaultRead = once()
    .catch((error: unknown) => console.warn("moose: the vault wasn't read:", error))
    .finally(() => {
      vaultRead = null;
      if (vaultAgain) {
        vaultAgain = false;
        void readVault();
      }
    });
  return vaultRead;
}

/// Takes `merged`, this device's list `item` with the vault's, and does
/// what another device's changes ask for. Where nothing changed, nothing
/// is stored or shown again: `same` says the vault holds no less, and an
/// own change it lacks may not be stored here yet either.
async function takeList(item: VaultList, merged: string, same: boolean) {
  if (!saved) throw new Error("this device's account is gone");
  const state = () =>
    JSON.stringify([
      saved![item],
      saved!.asked,
      saved!.keyNotices,
      Object.keys(saved!.spaces),
      saved!.read,
      saved!.notify?.tokens,
    ]);
  // Not with the servers' states, which are megabytes.
  if (item === "servers") {
    apply(JSON.parse(merged) as ListEntry[]);
    return;
  }
  const before = state();
  let reopened = false;
  if (item === "members") {
    saved.members = JSON.parse(merged) as MemberEntry[];
    // A community this device opened with the identity before the vault
    // brought its member key (a new device signing in) opens again
    // under the key, from nothing: what the identity's session kept
    // there is no member's.
    for (const c of [...conns.values()]) {
      const kept = saved.servers[c.host];
      if (!c.member && kept && memberOf(c.host)) {
        kept.snapshot = null;
        reopened = true;
        open(c.host);
      }
    }
  } else if (item === "friends") {
    saved.friends = JSON.parse(merged) as FriendEntry[];
    doorsOfFriends();
    // A removal made on another device also drops an ask kept here from
    // before it, so the removed person's next request is shown, not
    // accepted on its own.
    for (const f of saved.friends) {
      const ask = saved.asked[f.identity];
      if (ask && f.removedAt !== undefined && f.removedAt >= f.addedAt && ask.at <= f.removedAt) {
        delete saved.asked[f.identity];
      }
    }
  } else if (item === "verified") {
    saved.verified = JSON.parse(merged) as VerifiedEntry[];
    holdForKnownChanges();
  } else if (item === "blocked") {
    const keys = blocked();
    saved.blocked = JSON.parse(merged) as BlockedEntry[];
    blockedChanged(keys);
  } else if (item === "places") {
    const places = JSON.stringify(saved.places);
    saved.places = JSON.parse(merged) as PlaceEntry[];
    if (merged !== places) placesChanged();
  } else if (item === "status") {
    saved.status = JSON.parse(merged) as StatusEntry[];
    statuses.settle();
  } else if (item === "strict") {
    const before = strictOf(saved.strict);
    saved.strict = JSON.parse(merged) as StrictEntry[];
    strictChanged(before);
  } else if (item === "helpers") {
    saved.helpers = JSON.parse(merged) as HelperEntry[];
  } else {
    saved.conversations = JSON.parse(merged) as ConversationEntry[];
    // One another device took off the list goes from this one too, with
    // what it kept of it. What is kept of each one off the list is
    // deleted again at every merge, as a page closed before a deletion
    // landed would otherwise keep it.
    const listed = new Set(present(saved.conversations).map((e) => e.conversation));
    for (const key of Object.keys(saved.spaces)) if (!listed.has(key)) stopConversation(key);
    for (const e of saved.conversations) if (!listed.has(e.conversation)) forgetKept(e.conversation);
    openListed();
  }
  if (same && !reopened && state() === before) return;
  await persist();
  push();
}

/// Takes `list` as this device's, opening servers it adds and closing
/// those it removes.
function apply(list: ListEntry[]) {
  if (!saved) return;
  saved.list = list;
  waiting.clear();
  const home = conns.get(saved.home);
  if (home) forgetLeft(home);
  for (const e of list) {
    const present = e.addedAt > (e.removedAt ?? 0);
    const named = parseCommunityKey(e.server);
    if (present && named && e.door) spare(named.host, e.door);
    if (e.server === saved.home || !named) continue;
    const c = conns.get(e.server);
    if (present && !saved.servers[e.server]) {
      if (waitsForKey(e)) {
        waiting.add(e.server);
        continue;
      }
      // Signed in only, and only to the community the list names.
      const intent = e.root ? JSON.stringify({ root: e.root }) : null;
      saved.servers[e.server] = {
        snapshot: null,
        intent,
        inviteLink: null,
        ...(named.space === "0" ? {} : { at: named }),
      };
      open(e.server);
    } else if (!present && saved.servers[e.server] && !saved.servers[e.server].intent && !c?.joining) {
      if (c) dropCommunity(c);
      else forgetKept(e.server);
      delete saved.servers[e.server];
    }
  }
  void persist();
  push();
}

/// Opens each conversation the shared list holds and this device doesn't
/// yet, as a device signed in afresh finds them: signed in only, and only
/// to the conversation the list names.
function openListed() {
  if (!saved) return;
  for (const e of present(saved.conversations)) {
    const key = spaceKey(e.host, e.space);
    if (saved.spaces[key] || parseHost(e.host) !== e.host) continue;
    saved.spaces[key] = { snapshot: null, intent: JSON.stringify(e.root ? { root: e.root } : {}), invites: [], ...(newSinceChosen(e) ? timerForNew() : {}) };
    openSpace(key);
  }
}

// -- This identity's document ------------------------------------------------

interface Keys {
  identitySeed: string;
  deviceSeed: string;
  document: string;
  certificate: string;
}

function devices(state: Saved): HomeScreen["devices"] {
  const keys = keysOf(state);
  const mine = public_key_of(keys.deviceSeed);
  return info(keys.document)
    .devices.map((d) => ({ ...d, current: d.device === mine }))
    .sort((a, b) => a.issuedAt - b.issuedAt);
}

function keysOf(state: Saved): Keys {
  return JSON.parse(state.identity) as Keys;
}

/// The address of this account, as its document says: asked for each member
/// shown, each time something is.
let ownAddress = { by: "", address: "" };
function addressOf(state: Saved): string {
  if (ownAddress.by !== state.identity) ownAddress = { by: state.identity, address: info(keysOf(state).document).address };
  return ownAddress.address;
}

/// Shared by all who ask (`info`), so nobody changes it.
interface DocumentInfo {
  readonly identity: string;
  readonly version: number;
  readonly address: string;
  readonly displayName: string;
  readonly devices: readonly Readonly<{ device: string; label: string; issuedAt: number }>[];
  readonly revoked: readonly string[];
  /// The recovery key it pins: its public signing key.
  readonly recovery: string;
}

/// What the documents asked for last say, by their text, the last used at
/// the end. Reading one checks all its signatures, and each push asks for
/// this account's own once for every member shown.
const infos = new Map<string, DocumentInfo>();
const INFOS_KEPT = 32;

function info(document: string): DocumentInfo {
  // The names of this account's own devices are only for those that have
  // its key.
  const seed = saved ? keysOf(saved).identitySeed : undefined;
  const of = `${seed ?? ""} ${document}`;
  let known = infos.get(of);
  if (known) infos.delete(of);
  else {
    const read = JSON.parse(document_info(document, seed)) as DocumentInfo;
    known = { ...read, displayName: legible(read.displayName) };
  }
  infos.set(of, known);
  if (infos.size > INFOS_KEPT) infos.delete(infos.keys().next().value!);
  return known;
}

/// The sessions of communities whose names no key on this device opens
/// (`openNames`).
const namesClosedIn = new WeakSet<Session>();

/// `view` with what `session`'s members say of themselves, as it may be shown.
function withStatuses(view: View, session: Session): View {
  const said = JSON.parse(session.statuses()) as Record<string, MemberStatus>;
  for (const m of view.community?.members ?? []) {
    const status = said[m.id];
    if (status) m.status = { ...status, text: visible(oneLine(status.text)), emoji: isEmoji(status.emoji) ? status.emoji : "" };
  }
  return view;
}

/// What `session` shows, its names as they may be shown.
function viewOf(session: Session): View {
  const view = withKeysTold(withStatuses(cleaned(readable(JSON.parse(session.view(Date.now())) as View, namesClosedIn.has(session))), session));
  learnBlocked(view);
  learnChanged(view);
  settleDoubts(session, view);
  return view;
}

/// The home's current document of the account `name`, or null when it
/// can't be read.
async function homeDocument(name: string): Promise<string | null> {
  try {
    const response = await fetch(`/.well-known/moose/id/${encodeURIComponent(name)}`, {
      cache: "no-store",
      signal: AbortSignal.timeout(HOME_TIMEOUT_MS),
    });
    if (!response.ok) return null;
    return b64(new Uint8Array(await response.arrayBuffer()));
  } catch {
    return null;
  }
}

/// Whether the home has an account of this identity under `name`; null
/// when that can't be told now. Another identity under the name isn't it:
/// someone else took the name, or the home has this account from before its
/// keys were changed.
async function accountHere(name = saved && homeName(saved)): Promise<boolean | null> {
  if (!saved || !name) return null;
  const { identity } = info(keysOf(saved).document);
  try {
    const response = await fetch(`/.well-known/moose/id/${encodeURIComponent(name)}`, {
      cache: "no-store",
      signal: AbortSignal.timeout(HOME_TIMEOUT_MS),
    });
    if (response.status === 404) return false;
    if (!response.ok) return null;
    return info(b64(new Uint8Array(await response.arrayBuffer()))).identity === identity;
  } catch {
    return null;
  }
}

async function warnSignedOut() {
  accountLost = (await accountHere()) === false;
  accountClosed = accountLost && !!saved && !!(await accountWord("", public_key_of(keysOf(saved).deviceSeed)))?.closed;
  startedOver = accountLost && !accountClosed && (await homeStartedOver());
  listWarning = accountClosed ? ACCOUNT_CLOSED : startedOver ? STARTED_OVER : accountLost ? ACCOUNT_LOST : LIST_UNSAVED;
  push();
}

/// Whether the account is in the community at its home or on its way in, as
/// far as this device knows: one joined since the home was set up anew has
/// its only keys here.
function inHome(): boolean {
  const c = saved && conns.get(saved.home);
  if (!c || c.halted) return false;
  const joins = !homeRefused && !!saved!.servers[c.host]?.intent?.includes('"join"');
  return !!c.joining || joins || c.screen.view?.member === true;
}

/// Whether the account this device keeps is from before the home was set up
/// anew. A working setup link says so too, where the home's key doesn't
/// speak against it.
async function fromBefore(claim: string | null): Promise<boolean> {
  if (!saved || (!claim && movedTo()) || (await accountHere()) !== false) return false;
  if (claim) {
    if (!(await setupLinkWorks(claim, false))) return false;
    const card = await homeCard();
    return !!card && saved?.homeKey !== card.key;
  }
  await warnSignedOut();
  // What this device kept says "a member" until the home answers.
  const until = Date.now() + HOME_TIMEOUT_MS;
  const home = saved && conns.get(saved.home);
  while (startedOver && home && inHome() && home.inSince === 0 && Date.now() < until) {
    await new Promise((done) => setTimeout(done, 100));
  }
  return startedOver && !inHome();
}

/// The home's card as it serves it now, or null when it can't be read.
async function homeCard(): Promise<{ key: string; keyMadeAt: number } | null> {
  try {
    const response = await fetch("/.well-known/moose/server", {
      cache: "no-store",
      signal: AbortSignal.timeout(HOME_TIMEOUT_MS),
    });
    if (!response.ok) return null;
    return JSON.parse(server_card(new Uint8Array(await response.arrayBuffer()))) as { key: string; keyMadeAt: number };
  } catch {
    return null;
  }
}

/// Keeps the home's key while this device is signed in to the account
/// there, once each time the app runs.
let homeKeyRead = false;
async function learnHomeKey() {
  if (homeKeyRead) return;
  homeKeyRead = true;
  const card = await homeCard();
  if (!card) homeKeyRead = false;
  else if (saved && saved.homeKey !== card.key) {
    saved.homeKey = card.key;
    await persist();
  }
}

/// How far this device's clock may be off the home's.
const CLOCKS_APART_S = 60 * 60;

/// Whether the home, which doesn't have this account, was set up anew since
/// it did: it has another key than then. Its key is in its database, so it
/// is the same one after a backup was put back. Where this device never read
/// it, a key made after this device was added to the account tells. False
/// when that can't be told.
async function homeStartedOver(): Promise<boolean> {
  const card = await homeCard();
  if (!card || !saved) return false;
  if (saved.homeKey) return saved.homeKey !== card.key;
  const keys = keysOf(saved);
  const own = public_key_of(keys.deviceSeed);
  const added = info(keys.document).devices.find((d) => d.device === own)?.issuedAt;
  return added !== undefined && card.keyMadeAt > added + CLOCKS_APART_S;
}

/// This device, which kept its account, is signed in to it again by `token`,
/// as `name`: another than before where it was taken when the account was
/// made again.
async function signedInAgain(token: string, name: string) {
  if (!saved) return;
  saved.token = token;
  listWarning = null;
  accountLost = false;
  startedOver = false;
  // Made again on a server set up anew, it goes by that one's key.
  homeKeyRead = false;
  await persist();
  push();
  void proveSession();
  const newest = await homeDocument(name);
  // A move this device heard of stays asked about: signing in again says
  // nothing of it.
  if (newest) await adopt(newest);
  void syncList();
  void syncVault("friends");
  void syncVault("verified");
  void syncVault("conversations");
  // The recovery key opens the vault again, should a change made while
  // this device was signed out have left that out.
  void lockToRecovery();
  // A move this device made while its sign-in had ended: the old home is
  // told now.
  if (movedTo()) void tellHome();
}

/// Makes this device's account again at its home, which was put back to
/// before it was made: the same identity, vault key and lists, and a new
/// password. The home takes it as it takes a move by a member. Returns the
/// account's new address where its name was taken meanwhile.
async function signUpAgain(password: string): Promise<string | null> {
  const state = saved;
  if (!state?.vaultKey || movedTo()) throw new Problem("Reload the app, then try again.");
  // Made again, the account would take a move or removal no one answered.
  if (state.heardMove) throw new Problem("First answer the question about your account at the top of the app.");
  const here = await accountHere();
  if (here === null) throw new Problem("Can't reach your server. Check your connection and try again.");
  if (here) {
    await warnSignedOut();
    throw new Problem("Your account is on your server. Sign in to it with its password.");
  }
  const problem = await passwordProblem(password, ownNames(state));
  if (problem) throw new Problem(problem);
  const keys = keysOf(state);
  const { vaultKey } = state;
  const profile = profiles.get(info(keys.document).address)?.profile;
  // An account in no community there was made by open sign-up.
  const open = !tabs().some((t) => t.member && (state.servers[t.host]?.at?.host ?? t.host) === state.home) && (await signupOpen());
  const held = { ...state, ...keys };
  const registration = new PasswordRegistration(password);
  try {
    const [name, started] = await withFreeName(
      homeName(state),
      (name) =>
        api<{ ceremony: string; response: string }>("/v1/account/password/register/start", {
          name,
          request: registration.request,
          ...(open ? { open: true } : memberProof(held, name)),
        }),
    );
    const finished = JSON.parse(registration.finish(password, started.response)) as { upload: string; exportKey: string };
    const document = with_address(keys.identitySeed, keys.document, `${name}@${location.hostname}`);
    const session = await api<{ token: string }>("/v1/account/password/register/finish", {
      ceremony: started.ceremony,
      upload: finished.upload,
      account: {
        identity_document: document,
        vault: [
          ...sealedLists(vaultKey, { ...held, document, changedAt: state.keysChangedAt }, keys.deviceSeed, await vaultSeen()),
          { item: "wrap/password", ciphertext: wrap_for_password(vaultKey, finished.exportKey) },
        ],
        device_key: public_key_of(keys.deviceSeed),
      },
    });
    const renamed = name === homeName(state) ? null : `${name}@${location.hostname}`;
    await adopt(document, "own");
    if (profile) state.profileToMove = { ...profile, picture: profile.picture ? b64(profile.picture) : null };
    await signedInAgain(session.token, name);
    // From the plain key; an older copy opened with the password before.
    await tookSignIn({ exportKey: finished.exportKey });
    void lookAtCopies().catch(copyFailed);
    void moveProfile();
    return renamed;
  } catch (error) {
    if (error instanceof Problem && /already have an account here/.test(error.message)) {
      throw new Problem("Your account is on your server again, under another name.", "RENAMED");
    }
    if (!(error instanceof Problem) || !/member of its community/.test(error.message)) throw error;
    throw new Problem(
      "Your server doesn't know yet that you're in its community. It hears that from another member's app: once someone else has opened theirs, or you have joined by an invite link again, try again.",
    );
  } finally {
    registration.free();
  }
}

/// Takes a newer document of this identity, which another device stored
/// at the home (a device added, say): every engine carries it to its
/// server and log. An older one or another identity's is ignored.
///
/// Whoever holds a copy of the identity key can sign one and put it in a
/// log, or bring it to the home. So one from there ("heard" in a log or
/// from a server, or the "home"'s) that leaves this device out, or names a
/// new address, only counts once the home says that a device signed in to
/// the account removed this one, or moved the account. Until then this
/// device goes on as before and asks. The person's "own" change is taken.
async function adopt(document: string, from: "heard" | "home" | "own" = "home") {
  if (!saved) return;
  const keys = keysOf(saved);
  let next: DocumentInfo;
  try {
    next = info(document);
  } catch {
    return;
  }
  const mine = info(keys.document);
  const device = public_key_of(keys.deviceSeed);
  if (next.identity !== mine.identity) {
    // The home's account holds another identity now: perhaps a key
    // change, which only a statement this identity's recovery key signed
    // can show.
    await lookForKeyChange();
    return;
  }
  const listed = next.devices.some((d) => d.device === device);
  if (next.version < mine.version || document === keys.document) return;
  if (!listed) {
    if (await wasRemoved(device)) await removedByOther();
    else await holdMove(document);
    return;
  }
  if (next.address !== mine.address && from !== "own") {
    // A word older than this device's document was said before it.
    const told = (await accountWords(device)).some(
      (w) => w.moved_to === next.address && (w.version ?? 0) >= mine.version,
    );
    if (!told) {
      await holdMove(document);
      return;
    }
    // Another change may have been taken meanwhile.
    if (!saved) return;
    if (keysOf(saved).document !== keys.document) return adopt(document, from);
  }
  if (next.version === mine.version) {
    await mergeFork(keys, document);
    return;
  }
  const name = homeName(saved);
  const out = mine.devices.filter((d) => next.revoked.includes(d.device));
  if (out.length > 0) saved.signedOut = [...(saved.signedOut ?? []), ...out.map(({ device, label }) => ({ device, label }))];
  if (movedTo() === null) saved.documentHere = keys.document;
  keys.document = document;
  saved.identity = JSON.stringify(keys);
  const moved = movedTo() !== null;
  if (moved) saved.nameHere = name;
  else {
    delete saved.nameHere;
    delete saved.documentHere;
    delete saved.moveMine;
  }
  const held = saved.heardMove;
  const settled =
    held !== undefined &&
    (info(held).version < next.version ||
      (info(held).address === next.address && info(held).devices.some((d) => d.device === device)));
  if (settled) delete saved.heardMove;
  // A recovery key shown here for saving that another device has since
  // replaced no longer works: it isn't offered any more.
  if (saved.recovery && recovery_public(saved.recovery) !== next.recovery) saved.recovery = null;
  if (mine.recovery !== next.recovery) void changeCopies((kept) => kept).catch(copyFailed).then(push);
  for (const c of allConns()) {
    if (c.session && c.member) {
      // The member document and profile are made again from this one.
      const keys = communityKeys(c.via ?? c.host);
      c.session.set_document((JSON.parse(keys.identity) as Keys).document, Date.now());
      tellProfile(c.session, keys);
      after(c);
    } else if (c.session) {
      c.session.set_document(document, Date.now());
      after(c);
    }
    for (const s of c.spaces.values()) {
      if (!s.session) continue;
      const keyed = keyedOf(s);
      if (keyed === null) {
        s.session.set_document(document, Date.now());
      } else {
        // A community followed elsewhere runs on its member key there.
        const keys = communityKeys(keyed);
        s.session.set_document((JSON.parse(keys.identity) as Keys).document, Date.now());
        tellProfile(s.session, keys);
      }
      afterSpace(c, s);
    }
  }
  await persist();
  push();
  void lookAtStarts();
  if (next.recovery !== mine.recovery) void sealedAgain();
  if (moved) telling = tellHome();
  // The new home may have had word of a removal before this device followed.
  if (next.address !== mine.address && from !== "own") void lookForRemoval();
  if (out.length > 0) void lookAtSignedOut();
  // What was held may be newer still, or another change at this version.
  if (settled) await adopt(held, "heard");
}

// -- A change this device hears of ----------------------------------------------

/// Whether the person is asked about `saved.heardMove`: once the home has
/// had time to be told by the device that moved the account.
let moveAsked = false;
/// How long after hearing of a move the home is asked about it, each time.
const MOVE_LOOKS_MS = [0, 4_000, 8_000];

/// Keeps a document that moves the account or leaves this device out, and
/// goes on as before: nothing follows it until the home says that a device
/// signed in to the account did so, or the person does.
async function holdMove(document: string) {
  if (!saved || saved.heardMove === document) return;
  if (saved.heardMove && info(saved.heardMove).version > info(document).version) return;
  saved.heardMove = document;
  moveAsked = false;
  await persist();
  for (const wait of MOVE_LOOKS_MS) {
    await new Promise((done) => setTimeout(done, wait));
    if (saved?.heardMove !== document) return;
    await lookForRemoval();
  }
  if (saved?.heardMove !== document) return;
  moveAsked = true;
  push();
}

interface AccountWord {
  removed: boolean;
  /// Where the person moved the account, or kept it, and the version of
  /// the document that did.
  moved_to: string | null;
  version: number | null;
  /// Whether the server deleted the account, so it can't be made again.
  closed?: boolean;
}

/// What devices signed in to the account said of it to the server at
/// `base` ("" for the home): whether they removed `device`, and where the
/// person moved the account. Null where the server can't be reached.
async function accountWord(base: string, device: string): Promise<AccountWord | null> {
  if (!saved) return null;
  const { identity } = info(keysOf(saved).document);
  try {
    const response = await fetch(`${base}/.well-known/moose/word/${identity}/${device}`, {
      cache: "no-store",
      signal: AbortSignal.timeout(HOME_TIMEOUT_MS),
    });
    return response.ok ? await response.json() : null;
  } catch {
    return null;
  }
}

/// The account's homes to ask, as bases for a path: this device's ("") and
/// those it moved on to by a move this device took on that one's word or
/// from the person; with `moved`, also the one that word names. That one is
/// never asked what would make this device delete what it keeps: a server
/// only named as the next home could be anybody's.
function homesOf(moved?: string | null): string[] {
  if (!saved) return [];
  const { home, list } = saved;
  const own = saved.moveMine || saved.documentHere ? movedTo()?.address : null;
  const domains = new Set([moved, own].flatMap((a) => (a ? [domainOf(a) ?? ""] : [])).filter(Boolean));
  domains.delete(serverName(home));
  const hosts = present(list).map((e) => e.server);
  return ["", ...[...domains].map((d) => originOf(hostNaming(hosts, d) ?? d))];
}

/// What devices signed in to the account said of it, and of `device`, to
/// each of its homes that answers.
async function accountWords(device: string): Promise<AccountWord[]> {
  const here = await accountWord("", device);
  const others = await Promise.all(homesOf(here?.moved_to).slice(1).map((base) => accountWord(base, device)));
  return [here, ...others].filter((w) => w !== null);
}

/// Whether the person removed `device`, as another one said to a home of
/// this device's.
async function wasRemoved(device: string): Promise<boolean> {
  return (await Promise.all(homesOf().map((base) => accountWord(base, device)))).some((w) => w?.removed);
}

/// What shows the home that this device holds the key its sign-in names,
/// and whose it is: the token and device it was sent for.
let proof: { of: string; done: Promise<boolean> } | null = null;

/// Shows the home that this device holds the key its sign-in names, which
/// is public: a home asks for that before it takes this device's word on
/// another one, or on a move. Sent once for each sign-in while the app
/// runs, and again after a failure. Never throws.
function proveSession(): Promise<boolean> {
  if (!saved?.token) return Promise.resolve(false);
  const { token } = saved;
  const { deviceSeed } = keysOf(saved);
  const of = `${token} ${public_key_of(deviceSeed)}`;
  if (proof?.of === of) return proof.done;
  const sent = async () => {
    try {
      const signature = session_proof(deviceSeed, location.hostname, token);
      const said = await authed(token, "PUT", PROOF_PATH, { signature });
      // Now it hears of sign-ins from before its own, too.
      if (said.ok) {
        void readNotices();
        void signInsHere.tend().catch(() => undefined);
        return true;
      }
      console.warn(`moose: the home didn't take this device's proof: ${said.status}`);
    } catch (error) {
      console.warn("moose: this device's proof didn't reach the home:", error);
    }
    if (proof?.of === of) proof = null;
    return false;
  };
  proof = { of, done: sent() };
  return proof.done;
}

/// The account's devices as its home knows them: those signed in, and
/// those the person removed; those this device may have delete what they
/// kept; and whether it may move the account. Null where it can't be asked.
async function homeDevices(): Promise<{
  signed_in: string[];
  removed: string[];
  signed_out?: string[];
  erasable?: string[];
  may_move?: boolean;
} | null> {
  if (!saved?.token) return null;
  await proveSession();
  if (!saved?.token) return null;
  try {
    const response = await authed(saved.token, "GET", "/v1/account/devices");
    return response.ok ? await response.json() : null;
  } catch {
    return null;
  }
}

/// The devices taken off the account that the person didn't remove with
/// this app: none of them was told to delete what it kept.
let signedOut: HomeScreen["signedOut"] = [];

async function lookAtSignedOut() {
  if (!saved?.signedOut?.length) return;
  const known = await homeDevices();
  if (!saved?.signedOut || !known) return;
  const listed = info(keysOf(saved).document).devices.map((d) => d.device);
  const kept = new Map(saved.signedOut.map((d) => [d.device, d]));
  for (const device of [...known.removed, ...listed]) kept.delete(device);
  // Only one a device signed in to the account left out: a document signed
  // with the account's keys alone may have left out the person's own.
  const leftOut = new Set(known.signed_out ?? []);
  for (const device of kept.keys()) if (!leftOut.has(device)) kept.delete(device);
  signedOut = [...kept.values()];
  saved.signedOut = signedOut;
  await persist();
  push();
}

/// Tells the home that the person removes `device`, which then deletes
/// what it kept, unless it was on the account before this one: that is
/// only signed out, without the recovery key's order (`typed`). Returns
/// false for that.
async function sayRemoved(token: string, device: string, typed?: string): Promise<boolean> {
  let recovery: string | undefined;
  if (typed?.trim()) {
    try {
      recovery = recovery_order(typed.trim(), location.hostname, "erase", device, token);
    } catch {
      throw new Problem("That isn't your recovery key.");
    }
  }
  await proveSession();
  const said = await authed(token, "POST", "/v1/account/remove-device", { device_key: device, recovery });
  await refusal(said);
  return ((await said.json()) as { erases: boolean }).erases;
}

/// The person removes `device`, another one of theirs. With `recovery`, the
/// recovery key as typed, one that was here before also deletes what it kept.
async function takeOff(device: string, recovery?: string) {
  if (!saved) return;
  const keys = keysOf(saved);
  if (device === public_key_of(keys.deviceSeed)) throw new Problem("This is the device you're using.");
  if (!saved.token) throw new Problem("Sign in again on this device to change your devices.");
  const remove = (current: string) => (info(current).revoked.includes(device) ? null : without_device(keys.identitySeed, current, device));
  // First, so the device deletes what it kept whatever becomes of the
  // rest, or if the account leaves it out already. One only signed out
  // is listed so once it is off the account.
  await sayRemoved(saved.token, device, recovery);
  const current = (await homeDocument(homeName(saved))) ?? keys.document;
  const first = remove(current);
  // Another device may change the account meanwhile: remove it from that.
  await adopt(first === null ? current : await storeDocument(saved.token, first, remove));
  void lockToRecovery();
}

/// Whether this device's sign-in at its home holds: false only once the
/// home says that it has ended.
async function signedInAtHome(): Promise<boolean> {
  if (!saved?.token) return false;
  try {
    return (await authed(saved.token, "GET", "/v1/account/me")).status !== 401;
  } catch {
    // Out of reach, it isn't known to have ended.
    return true;
  }
}

/// The person didn't make the change this device heard of, or followed: a
/// next document, over every copy of it, says again what the account had
/// before. That is the home's own document, or this device's where the
/// home took the change itself. Beyond that one's devices, those signed in
/// to the account stay, since the keys alone sign none in. The others are
/// signed out, and keep what they have.
async function refuseMove() {
  if (!saved) return;
  const host = serverName(saved.home);
  const live = await signedInAtHome();
  const ended = () =>
    new Problem(`This device's sign-in at ${host} has ended. Sign in there in another browser: that brings your account back to it.`);
  if (!saved) return;
  const served = await homeDocument(homeName(saved));
  if (!saved) return;
  if (!served) throw live ? new Problem("Can't reach your server. Check your connection and try again.") : ended();
  const { identitySeed: seed, document: mine, deviceSeed } = keysOf(saved);
  const heard = saved.heardMove;
  const address = heard ? info(mine).address : `${homeName(saved)}@${host}`;
  const lists = (document: string, device: string) => info(document).devices.some((d) => d.device === device);
  const me = public_key_of(deviceSeed);
  const homes = info(served).address === address && lists(served, me);
  const kept = homes ? served : heard ? mine : (saved.documentHere ?? served);
  const version = (document: string) => info(document).version;
  const all = [served, mine, ...(heard ? [heard] : [])];
  const newest = all.reduce((a, b) => (version(b) > version(a) ? b : a));
  const signedIn = live ? (await homeDevices())?.signed_in : undefined;
  const stay = [me];
  for (const device of new Set(all.flatMap((d) => info(d).devices.map((x) => x.device)))) {
    if (device === me || (await wasRemoved(device))) continue;
    const before = lists(kept, device) && (kept === served || lists(newest, device));
    // Where the home can't say, those it lists stay.
    if (before || (signedIn ? signedIn.includes(device) : lists(kept, device) || lists(served, device))) stay.push(device);
  }
  const back = (current: string) => take_back(seed, current, [kept, ...all], stay, address);
  let next = back(newest);
  // Only a sign-in that holds gives the home an address again. Further
  // ahead than one version, the home takes it as this device connects.
  if (!live && info(served).address !== address) throw ended();
  if (live && saved?.token) {
    if (version(next) === version(served) + 1) next = await storeDocument(saved.token, next, back);
    // Those that followed the move come back on this word.
    await authed(saved.token, "PUT", "/v1/account/move", { address, version: version(next) }).catch(() => undefined);
  }
  if (!saved) return;
  delete saved.heardMove;
  await adopt(next, "own");
  await persist();
  push();
}

/// Whether this device's home, which the account left, still names the old
/// address though this device tried to tell it.
let homeUntold = false;
/// The last time this device told it, after a change of its document: whether
/// it then knew.
let telling: Promise<boolean> = Promise.resolve(false);

/// Tells the home the account left where it went, so it sends people there.
/// It takes that only from a device signed in to the account: each server
/// is told as this device connects, and the home here too, by the account's
/// session. Looked at again each time the app starts.
async function tellHome(): Promise<boolean> {
  if (saved?.moveMine && saved.token) {
    await proveSession();
    if (!saved?.token) return false;
    // The account's other devices here follow on this word.
    const { address, version } = info(keysOf(saved).document);
    await authed(saved.token, "PUT", "/v1/account/move", { address, version }).catch(() => undefined);
  }
  const told = async () => {
    const served = saved && (await homeDocument(homeName(saved)));
    if (!served || !saved || !movedTo()) return null;
    const document = keysOf(saved).document;
    return { done: info(served).address === info(document).address, next: info(document).version - info(served).version === 1, document };
  };
  const first = await told();
  if (first && !first.done) {
    if (first.next && saved?.token) {
      await authed(saved.token, "PUT", "/v1/account/identity", { document: first.document }).catch(() => undefined);
    }
    if (!(await told())?.done) await new Promise((done) => setTimeout(done, 10_000));
  }
  const last = await told();
  homeUntold = last !== null && !last.done;
  push();
  return last?.done === true;
}

/// Another document of this identity at this device's own version: two
/// devices changed it apart (a move, and a removal made at the old home
/// before the move was heard of, say). Every device picks the same winner;
/// where it isn't this device's own, this device makes the next version,
/// the winner with its own change applied again, and adopting it publishes
/// it to every server this device is signed in to, its home included, and
/// into every log, so the fork is merged at the next version and a move is
/// never undone.
async function mergeFork(keys: Keys, other: string) {
  if (!saved) return;
  let merged: string;
  try {
    if (fork_winner(keys.document, other) === "a") return;
    merged = merge_fork(keys.identitySeed, other, keys.document);
  } catch (e) {
    console.warn("moose: couldn't merge two documents of this account at one version", e);
    return;
  }
  // The merged document follows the winner, which this device takes first.
  saved.nameHere = homeName(saved);
  if (movedTo() === null) saved.documentHere = keys.document;
  saved.identity = JSON.stringify({ ...keys, document: other });
  await adopt(merged, "own");
}

/// Asks the home whether the person removed this device, reads its document, and
/// looks again at one held, which the home may have had word of since: at
/// each start, where a server refused this device as revoked, and when the
/// home says something of the account changed.
async function lookForRemoval() {
  if (!saved) return;
  // Whatever the versions: a refusal may have put this device's document
  // above the one the person removed it with.
  if (await wasRemoved(public_key_of(keysOf(saved).deviceSeed))) return removedByOther();
  const document = saved && (await homeDocument(homeName(saved)));
  if (document) await adopt(document);
  if (saved?.heardMove) await adopt(saved.heardMove, "heard");
  await hideDeviceNames();
}

/// Up to 0.13 the account's document named its devices, and the second each
/// was added, to anyone who asks for it. It is made anew without, once.
async function hideDeviceNames() {
  if (!saved?.token || saved.heardMove || saved.keyChange || keysUnsettled || accountLost || movedTo()) return;
  const { identitySeed, document } = keysOf(saved);
  const hidden = (current: string) => hide_details(identitySeed, current) ?? null;
  try {
    const first = hidden(document);
    if (first !== null) await adopt(await storeDocument(saved.token, first, hidden));
  } catch (error) {
    // Tried again at the next start.
    console.warn("moose: the names of this account's devices are still in its document:", error);
  }
}

/// The home an account came from, for its other devices: it goes in the
/// vault with the identity. A version before this one leaves it there.
const cameFrom = ({ cameFrom: from }: Pick<Saved, "cameFrom">): Pick<Saved, "cameFrom"> =>
  typeof from?.host === "string" && typeof from.name === "string" ? { cameFrom: { host: from.host, name: from.name } } : {};

/// Asks the home this account moved here from whether it is back there: a
/// sign-in there makes it the home again, and nothing tells this one. What it
/// says counts as heard: the person is asked. Only while this device connects
/// to it anyway, so it learns nothing of this account.
async function lookBack() {
  const from = saved?.cameFrom;
  if (!saved || !from || movedTo() || !conns.has(from.host)) return;
  try {
    const url = await reach(`${originOf(from.host)}/.well-known/moose/id/${encodeURIComponent(from.name)}`);
    const response = await fetch(url, { cache: "no-store", signal: AbortSignal.timeout(HOME_TIMEOUT_MS) });
    if (!response.ok) return;
    const document = b64(new Uint8Array(await response.arrayBuffer()));
    const mine = saved && info(keysOf(saved).document);
    const there = info(document);
    if (!mine || there.identity !== mine.identity || there.version <= mine.version) return;
    if (domainOf(there.address) === serverName(from.host)) await adopt(document, "heard");
  } catch {
    // Asked again later.
  }
}
setInterval(() => void lookBack(), LOOK_BACK_MS);

/// The person removed this device, or changed the account's keys on another
/// one, as a device signed in to the account said: everything it kept goes,
/// and the page says so.
function removed(keysChanged = false): Promise<void> {
  return (removing ??= removeAll(keysChanged).finally(() => (removing = null)));
}

/// As `removed`, once the home says that the account's keys weren't changed
/// from here.
async function removedByOther() {
  if (saved?.keyChange && (await lookForKeyChange())) return;
  await removed();
}

/// `call` to the app, which may not wait long for the answer.
const askApp = (call: KeyStoreCall) =>
  Promise.race([askSystem(call), new Promise<KeyStoreAnswer>((resolve) => setTimeout(resolve, 2_000, { error: "later" }))]);
leavingBy(askApp);
/// The desktop app's second copy of what a full disk broke goes with what is
/// here, and first: nobody would come back for it. `signIn`: whose it is, for
/// the app to note where it couldn't before.
const dropMended = (signIn?: string) => askApp(signIn ? `mendGone ${signIn}` : "mendDrop");

// An account leaves: signed out, erased, deleted, or removed from elsewhere. The
// rule, whoever wants it to and whenever the app ends:
// 1. That it leaves is noted first (`noteLeaves`), before anything that may take
//    long or fail, in every place that outlasts the app: the browser's caches
//    and its `localStorage` (leaving.ts), and in an app beside the databases
//    ("mendLeaves"). Any one of them counts.
// 2. The note says whose leaving it is, by the account's marks. Nothing is
//    deleted without them, and only what has them: one that came since has
//    others. A sign that names nobody only has the person asked.
// 3. It says what it is: "leaving" while the home is asked, "left" once that is
//    decided. As long as it is asked the tab holds `LEAVING_LOCK`, so another
//    can tell that from a sign-out cut short, which counts as decided. The app's
//    file has what is decided alone.
// 4. A leaving that is refused, or that the person denies, is taken back in the
//    account's own database (`Store.stays`): then no note up to that one counts,
//    also one that can't be deleted, or not even read, just now.
// 5. What can't be read is not known: never taken for no account, or no note.
//    What the page notes of an account in its cookie and `localStorage` besides
//    has the first page say something where none is found, and decides nothing.
// What is kept of it then goes while the app runs, or at a later start before
// anything opens. `finishLeaving` does that, and `leaving` says what is to do.

/// An account left, and something of it isn't deleted yet. `of`: which one,
/// null where only what is marked in the store is left. `noted`: the next start
/// knows it too. `gone`: the account itself is deleted. `why`: what stood in
/// the way last, and `free`: the bytes the disk had left then, where that is
/// known.
let leaving: { of: (Leaves & Pick<Leaving, "copyStays">) | null; noted: boolean; gone: boolean; why: unknown; free?: number | null } | null = null;
/// What the page was told of that last.
let toldLeaving: string | null = null;
/// How long after a failure it is tried again, each twice the last, and how
/// long the person waits to hear whether the first of these did it.
const DELETE_AGAIN_MS = [2_000, 30_000] as const;
const DELETED_SOON_MS = 3_000;
/// How long a last write may take before what it writes is deleted regardless.
const LAST_WRITE_MS = 10_000;
const NOTE_AGAIN_MS = 2_000;
/// Held while the home is asked for a sign-out, and how long another tab waits
/// for the end of that.
const LEAVING_LOCK = "moose-leaving";
const LEAVING_WAIT_MS = 10_000;
const LEAVES_ELSEWHERE = "Your account is being signed out in another tab or window. Wait until that is done, then try again. If you close it, this device may be signed out all the same.";

/// What was noted last, until it is over or taken back, and whether that worked.
let noting: { of: Leaving; noted: Promise<boolean> } | null = null;
/// The taking back that still goes on, and the app's note that is to go.
let takingBack: object | null = null;
let appNote: object | null = null;

/// Notes that the account with the marks `whose` leaves; `noted` is false where
/// no place took it.
function noteLeaves(whose: Leaves & Pick<Leaving, "copyStays">, step: Leaving["step"]): { of: Leaving; noted: Promise<boolean> } {
  takingBack = null;
  const was = noting;
  if (was && was.of.step === step && was.of.signIn === whose.signIn && was.of.epoch === whose.epoch && was.of.copyStays === whose.copyStays) {
    return (noting = { of: was.of, noted: was.noted.then((is) => is || putNote(was.of)) });
  }
  const of = { ...whose, step, at: nextNumber(store?.stayed) };
  return (noting = { of, noted: putNote(of) });
}

/// Those numbered by what the store says; it may have kept silent.
const numberedByStore = new WeakSet<Leaving>();
const NUMBER_MS = 3_000;
/// The highest number that `of` has to be above, or its deletion would take the
/// account for one that stays: another tab may have written one since this
/// one opened, and the clock gone back.
async function numberBelow(of: Leaving): Promise<number> {
  const [stayed, { notes }] = await Promise.all([
    within(Store.marks().then((is) => is?.stayed ?? 0, () => null), NUMBER_MS),
    leavingNoted(true),
  ]);
  if (stayed === null) numberedByStore.delete(of);
  else {
    numberedByStore.add(of);
    if (store) store.stayed = Math.max(store.stayed ?? 0, stayed);
  }
  const others = notes.filter((n) => n.signIn === of.signIn && (n.at !== of.at || n.step !== of.step));
  return Math.max(stayed ?? 0, store?.stayed ?? 0, ...others.map(({ at }) => at));
}

async function putNote(of: Leaving): Promise<boolean> {
  // Of one that is damaged the app's copy stays, so it isn't told.
  const told = of.step === "left" && !of.copyStays && !!of.signIn;
  if (told) appNote = null;
  // At once by the number that is known here, as the app may end.
  let [there, inApp, below] = await Promise.all([noteLeaving({ ...of }), told ? askApp(`mendLeaves ${of.signIn}`).then(({ error }) => !error) : false, numberBelow(of)]);
  if (below >= of.at) {
    of.at = nextNumber(below);
    there = await noteLeaving({ ...of });
  }
  return there || inApp;
}

/// Ends the hold of `LEAVING_LOCK`; null while this tab hasn't it.
let askingOver: (() => void) | null = null;
/// Waits for that lock and holds it. False where another tab kept it.
function asksAlone(): Promise<boolean> {
  if (askingOver) return Promise.resolve(true);
  return new Promise((is, reject) => {
    navigator.locks
      .request(LEAVING_LOCK, { signal: AbortSignal.timeout(LEAVING_WAIT_MS) }, () => {
        is(true);
        return new Promise<void>((over) => (askingOver = over));
      })
      .catch((error: unknown) => (error instanceof DOMException && error.name === "TimeoutError" ? is(false) : reject(error)));
  });
}
function askedEnough() {
  askingOver?.();
  askingOver = null;
}

/// Takes back that `of` leaves, as its home refused: goes on until that can't be
/// taken for a sign-out cut short, and holds the lock that long. False where it
/// left all the same, as another tab decided.
async function takeBack(of: Leaving): Promise<boolean> {
  const { notes } = await leavingNoted(true);
  if (notes.some((n) => n.step === "left" && n.signIn === of.signIn && n.at > (store?.stayed ?? 0))) return false;
  noting = null;
  const mine = (takingBack = {});
  const isBack = async () => {
    const stays = Store.stays(of, of.at).then(
      () => {
        if (store) store.stayed = Math.max(store.stayed ?? 0, of.at);
        return true;
      },
      (error: unknown) => {
        console.warn("moose: that the account stays isn't noted yet:", error);
        return false;
      },
    );
    const gone = leavingOver(of, of.at);
    return (await stays) || (await gone);
  };
  const done = (async () => {
    while (!(await isBack())) {
      await new Promise((resolve) => setTimeout(resolve, NOTE_AGAIN_MS));
      if (takingBack !== mine) return;
    }
    if (takingBack === mine) askedEnough();
  })();
  await within(done, DELETED_SOON_MS);
  return true;
}

/// Has the app's file say nothing of an account that leaves. Goes on trying: one
/// that stays may have the marks it names.
function appForgets(): Promise<void> {
  const mine = (appNote = {});
  const done = (async () => {
    while (mendFailed((await askApp("mendStays")).error)) {
      await new Promise((resolve) => setTimeout(resolve, NOTE_AGAIN_MS));
      if (appNote !== mine) return;
    }
  })();
  return within(done, DELETED_SOON_MS);
}

/// What the person can do where a deletion failed with `why`.
function toDelete({ why, free, noted }: { why: unknown; free?: number | null; noted: boolean }): string {
  if (isHeld(why)) return `Close ${APP} everywhere else on this device${ONE_AT_A_TIME ? ", or quit the browser" : ""}`;
  if (isInUse(why) || isUnread(why)) {
    // Without a note of it, only this start of the app can go on with it.
    return `Close ${APP} everywhere else, and other programs that may be using its files, such as a virus scanner${noted ? ", or restart this device" : ""}`;
  }
  if (isFull(why) || saysFull(why)) return `${roomWanted(free ?? null)} on this device`;
  return `Free up some space on this device, and close ${APP} everywhere else on it`;
}

/// Tells the page which way on to offer.
function leftCode(why: unknown): string {
  if (isInUse(why)) return "LEFT_IN_USE";
  if (isUnread(why)) return "LEFT_UNREAD";
  if (isDiskFull(why)) return mendsFull ? "LEFT_MEND_FULL" : "LEFT_FULL";
  return "UNDELETED";
}

function whyLeft(): string | null {
  if (!leaving) return null;
  const again = leaving.noted ? `${APP} tries again by itself, also when it is opened next.` : `Leave ${APP} open until this is done: it tries again by itself.`;
  return `What ${APP} stored on this device couldn't be deleted yet. ${toDelete(leaving)}. ${again}`;
}

/// Tells the page where that stands, and that it is over.
function tellLeaving() {
  const says = whyLeft();
  if (says === toldLeaving) return;
  postMessage({ type: "leaving", says: (toldLeaving = says), stay: !!leaving && !leaving.noted } satisfies Push);
}

/// Tries once with `job` to end what is `leaving`. False where it isn't over.
async function tryLeaving(job: () => Promise<void>): Promise<boolean> {
  const of = leaving?.of;
  try {
    await job();
  } catch (error) {
    if (error instanceof StaleKey) {
      leaving = null;
      // Another account's marks are here, or new keys: what was noted names neither.
      if (of) await Promise.all([leavingOver(of), appForgets()]);
      noting = null;
      throw error;
    }
    const rest = error instanceof Leftover ? error : null;
    const why = rest ? rest.why : error;
    console.error("moose: what is kept of an account that left isn't deleted yet:", why);
    const bytes = await freeBytes();
    if (leaving) leaving = { ...leaving, why, free: typeof bytes === "number" ? bytes : null, gone: leaving.gone || !!rest, noted: leaving.noted || !!rest?.marked };
    return false;
  }
  leaving = null;
  if (noting?.of === of) noting = null;
  if (of) await leavingOver(of);
  return true;
}

/// Tries once more, and then `wait` later where that fails too.
async function finishLeaving(wait: number = DELETE_AGAIN_MS[0]) {
  if (!leaving) return;
  const { of, noted } = leaving;
  // Not in the place of what was noted since.
  if (of && noting?.of === of && (!noted || !numberedByStore.has(noting.of)) && (await putNote(noting.of)) && leaving) leaving.noted = true;
  if (!(await tryLeaving(() => Store.finishLeaving(of)))) leaveLater(wait);
  // Without one that is named, nothing says that any left.
  else if (of) await tellLeft(of);
  tellLeaving();
}

/// Whatever fails after this, none here is no loss.
async function tellLeft(of: Leaves & Pick<Leaving, "copyStays">) {
  // What the page noted has it say where that copy is.
  if (of.copyStays) return;
  const here = await Store.marks().then((is) => !!is?.held, (error: unknown) => {
    console.warn("moose: whether another account is here isn't known:", error);
    return true;
  });
  if (here) return;
  postMessage({ type: "left" } satisfies Push);
  // As this started the app may have made one more copy of what was damaged.
  // Not later: an account may be on its way here.
  if (!store) await dropMended(of.signIn);
}

const leaveLater = (wait: number) => void setTimeout(() => void finishLeaving(Math.min(2 * wait, DELETE_AGAIN_MS[1])), wait);

/// The store whose account left, and the sign-in it has had since: another one
/// is an account that came to it.
let leftFrom: { at: Store; signIn?: string } | null = null;

/// Throws only where another tab put another account in its place. Asked again,
/// it goes on by itself.
async function deleteKept(at: Store, more: Pick<Leaving, "copyStays"> = {}) {
  if (at === leftFrom?.at && at.leaves().signIn === leftFrom.signIn) return;
  const { of, noted } = noteLeaves({ ...at.leaves(), ...more }, "left");
  leaving = { of, noted: await noted, gone: false, why: null };
  // What is damaged goes whole, and makes room for a store of its own.
  const whole = async () => {
    const now = await Store.marks();
    if (now && (now.epoch !== of.epoch || now.signIn !== of.signIn)) throw new StaleKey();
    await Store.finishLeaving(of);
  };
  if (!(await tryLeaving(more.copyStays ? whole : () => at.forget()).catch(staleThrows))) await within(finishLeaving(), DELETED_SOON_MS);
  leftFrom = { at, signIn: at.leaves().signIn };
  tellLeaving();
}

/// The one way an account leaves this device, whoever wants it to: what is kept
/// of it is deleted, now or once that can be, and the other tabs hear of it.
async function leavesHere(more: Pick<Leaving, "copyStays"> = {}) {
  if (!more.copyStays) postMessage({ type: "left" } satisfies Push);
  if (store) await deleteKept(store, more);
  lockChannel.postMessage("signed out");
}

/// Before anything opens: ends what an account that left still has here, by each
/// note of one. Throws while the account itself is, as it isn't to open.
/// `noted`: what the app has noted, told once it has mended. `stays`: the
/// person's word that they didn't sign out, where the browser can't tell.
async function leftBefore(noted: () => string | boolean, stays: boolean): Promise<void> {
  let { notes, unsure } = await leavingNoted();
  if (notes.some((n) => n.step === "leaving")) {
    if (!(await asksAlone())) throw new Problem(LEAVES_ELSEWHERE, "LEAVING");
    // What became of it. Cut short, it says the same still.
    ({ notes, unsure } = await leavingNoted());
    askedEnough();
  }
  for (const of of notes) await endLeaving(of);
  await mayOpen();
  const out = noted();
  // It stays noted until somebody signs in: a damage may bring that one back.
  if (typeof out === "string") await endLeaving({ signIn: out, by: "sign-in" });
  if (!unsure && out !== true) return;
  const is = await Store.marks().catch((error: unknown) => {
    console.error("moose: nor whether one is here:", error);
    return "unknown" as const;
  });
  if (is !== "unknown" && !is?.held) return;
  if (stays && is !== "unknown") {
    const upTo = nextNumber(is!.stayed);
    const full = await Store.stays(is!, upTo).then(() => null, (error: unknown) => {
      console.error("moose: that the account stays can't be noted:", error);
      return { full: isFull(error) || !!saysFull(error) };
    });
    if (full) throw new Problem(`${APP} couldn't note that you didn't sign out, so your account isn't opened yet. ${full.full ? `${roomWanted(null)} on this device` : LET_GO}, then try again. Nothing was deleted.`, "UNSURE");
    void leavingOver(is!, upTo);
    await appForgets();
    return;
  }
  throw new Problem(`${APP} can't tell right now whether the account on this device was signed out, so it isn't opened. ${LET_GO}, then open the app again. Nothing was deleted.`, "UNSURE");
}

async function endLeaving(of: Leaves & Pick<Leaving, "copyStays">): Promise<void> {
  leaving = { of, noted: true, gone: false, why: null };
  if (await tryLeaving(() => Store.finishLeaving(of))) return tellLeft(of);
  const { gone, why, free } = leaving;
  leaveLater(DELETE_AGAIN_MS[0]);
  tellLeaving();
  if (!gone) {
    throw new Problem(`The account that was on this device was signed out or removed, but what is stored of it couldn't be deleted yet. ${toDelete({ why, free, noted: true })}, then open the app again.`, leftCode(why));
  }
  await tellLeft(of);
}

/// The removal under way: whoever asks for another waits for this one.
let removing: Promise<void> | null = null;

/// Notes that the account here leaves, and has nothing more be sent, received or
/// stored for it.
async function stopAll() {
  const noted = store && noteLeaves(store.leaves(), "left").noted;
  saved = null;
  copies = [];
  signedWith = null;
  for (const c of allConns()) close(c);
  if (inboxTimer) clearTimeout(inboxTimer);
  if (outboxTimer) clearTimeout(outboxTimer);
  inboxTimer = null;
  outboxTimer = null;
  saver.forget();
  await within(saver.settled(), LAST_WRITE_MS);
  await noted;
  history = null;
  held = null;
}

async function removeAll(keysChanged: boolean) {
  if (!saved) return;
  await stopAll();
  const { kept, error } = await dropMended(store?.leaves().signIn);
  const copy = !!kept || mendFailed(error);
  try {
    await leavesHere();
  } catch (error) {
    // Another tab changed the keys, or signed in, since this one read the
    // account: that one stays, and this tab opens it.
    if (!(error instanceof StaleKey) || signingOut) {
      signingOut = false;
      throw error;
    }
    return;
  }
  // Signed out from here, the page knows.
  if (!signingOut) postMessage({ type: "removed", keysChanged, copy } satisfies Push);
}

/// The changes of keys made here that `s` holds, whose end isn't known.
function changesOf(s: Saved): KeptKeyChange[] {
  const all: KeptKeyChange[] = [];
  for (let c = s.keyChange; c; c = c.earlier) all.push(c);
  return all;
}

// -- Signing out, and the password --------------------------------------------

/// This device is being signed out from its own page (`signOutHere`).
let signingOut = false;

/// Takes the devices `gone` picks off the account's document, at the home,
/// one after another, as it takes one version at a time.
/// Their sessions end with it, and they delete what they kept once they
/// read it. Returns the document the home then holds.
async function withoutDevices(token: string, gone: (device: string) => boolean): Promise<string> {
  const keys = keysOf(saved!);
  const without = (current: string) => {
    const out = info(current).devices.find((d) => gone(d.device));
    return out ? without_device(keys.identitySeed, current, out.device) : null;
  };
  let current = (await homeDocument(homeName(saved!))) ?? keys.document;
  for (let next = without(current); next !== null; next = without(current)) {
    current = await storeDocument(token, next, without);
  }
  return current;
}

async function signOutHere(anyway: boolean) {
  // Signed out already, but deleting what is kept failed: it goes on.
  if (!saved) {
    await removing;
    await dropMended();
    return sayWhereLeft();
  }
  // Another tab may be asking the same: the account may have left once it has.
  if (!anyway && !(await asksAlone())) throw new Problem(LEAVES_ELSEWHERE, "LEAVING");
  if (!saved) {
    askedEnough();
    return signOutHere(anyway);
  }
  const { token } = saved;
  const own = public_key_of(keysOf(saved).deviceSeed);
  signingOut = true;
  let ordered: Ordered | null = null;
  // Before the home is asked, which may take long: they are to be signed out
  // though the app ends meanwhile.
  // The person's "anyway" decides it.
  const noted = store && noteLeaves(store.leaves(), anyway ? "left" : "leaving");
  await noted?.noted;
  if (anyway) askedEnough();
  try {
    if (!token) throw new Problem("This device's sign-in has lapsed.");
    // The home then knows that this device left by itself.
    await proveSession();
    ordered = await signInsHere.order("sign-out").catch(() => null);
    await withoutDevices(token, (d) => d === own);
  } catch (error) {
    // It may have been removed meanwhile.
    if (!anyway && saved && (!noted || (await takeBack(noted.of))) && saved) {
      signingOut = false;
      if (!noted) askedEnough();
      const why = error instanceof Problem ? error.message : "Your home server can't be reached.";
      throw new Problem(
        `${why} Signed out now, this device stays on your account's list until another one removes it in Settings › Privacy and security.`,
        "STILL_LISTED",
      );
    }
    console.warn("moose: signed out without telling the home:", error);
  }
  // Decided, before anything else that may take long.
  if (store && saved) await noteLeaves(store.leaves(), "left").noted;
  askedEnough();
  if (token) {
    await authed(token, "DELETE", "/v1/push/subscription").catch(() => null);
    await signOut(token, ordered);
  }
  await removed();
  sayWhereLeft();
}

/// The next start deletes what is left, where it knows of it: then nothing need
/// be said.
function sayWhereLeft() {
  if (leaving && !leaving.noted) throw new Problem(whyLeft()!, "UNDELETED");
}

/// Changes the account's password: proves the current one to the home and
/// wraps the vault key, which stays, under the new one. The recovery key's
/// order stands in for a password that was forgotten. Answers the recovery
/// key where nobody saved it and the last copy here ended with this, as none
/// could be kept for the new password.
async function changePassword(
  current: string,
  next: string,
  recovery?: string,
  passkey?: { ceremony: string; credential: unknown; prfOutput: string | null; credentialId: string },
): Promise<string | null> {
  if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device to change your password.");
  const { token, vaultKey } = saved;
  const problem = await passwordProblem(next, ownNames(saved));
  if (problem) throw new Problem(problem);
  if (recovery !== undefined) {
    const typed = recovery.trim();
    if (!isRecoveryKey(typed)) throw new Problem("That isn't your recovery key.");
    // One this device kept a copy of keeps it.
    const shown = showsRecovery();
    const kept = shown && copies.length > 0 ? typed : undefined;
    await setPassword(token, vaultKey, next, (upload) => ({ recovery: recovery_order(typed, location.hostname, "password", upload, token) }), kept);
    await typedRecovery(shown);
    void lockToRecovery(typed);
    return lastSight(kept);
  }
  if (passkey) {
    const { ceremony, credential, prfOutput, credentialId } = passkey;
    await changeCopies((was) => was).catch(copyFailed);
    const kept = (prfOutput === null ? [] : copies).map((c) => openCopy(c, { prfOutput: prfOutput!, credentialId })).find((key) => key !== null);
    await setPassword(token, vaultKey, next, () => ({ passkey: { ceremony, credential } }), kept);
    return lastSight(kept);
  }
  const login = new PasswordLogin(current);
  try {
    const proof = await api<{ ceremony: string; response: string }>("/v1/account/password/login/start", {
      name: homeName(saved),
      request: login.request,
    });
    let proved: { finalization: string; exportKey: string };
    try {
      proved = JSON.parse(login.finish(current, proof.response)) as typeof proved;
    } catch {
      throw new Problem("That isn't your current password.");
    }
    // As another tab may have left them.
    await changeCopies((was) => was).catch(copyFailed);
    const kept = copies.map((c) => openCopy(c, proved)).find((key) => key !== null);
    await setPassword(token, vaultKey, next, () => ({ login_ceremony: proof.ceremony, finalization: proved.finalization }), kept);
    return lastSight(kept);
  } finally {
    login.free();
  }
}

/// What `ask` is answered once the server that has it slow down lets it: tried
/// again a few times after as long as it says. Given up at once, a sign-in
/// that asks for this next would begin anew, and be out of turns here again.
async function inTurn(ask: () => Promise<Response>): Promise<Response> {
  for (let tries = 1; ; tries++) {
    const response = await ask();
    const wait = Number(response.headers.get("retry-after"));
    if (response.status !== 429 || !(wait > 0 && wait <= 15) || tries >= 5) return response;
    await new Promise((done) => setTimeout(done, wait * 1000));
  }
}

/// Puts the password `next` in place of the account's, with the vault key
/// wrapped under it, by what `proof` makes of the password's upload. A copy
/// of the recovery key (`kept`, where it isn't here plain) is there before
/// the home can take the password, beside the one that opens until then.
async function setPassword(token: string, vaultKey: string, next: string, proof: (upload: string) => object, kept?: string) {
  const registration = new PasswordRegistration(next);
  try {
    const response = await inTurn(() => authed(token, "POST", "/v1/account/password/change/start", { request: registration.request }));
    await refusal(response);
    const started = (await response.json()) as { ceremony: string; response: string };
    const made = JSON.parse(registration.finish(next, started.response)) as { upload: string; exportKey: string };
    const wrapped = wrap_for_password(vaultKey, made.exportKey);
    if (saved?.token === token) await tookSignIn({ exportKey: made.exportKey }, { key: kept, wrapped });
    try {
      await refusal(
        await authed(token, "POST", "/v1/account/password/change/finish", {
          ...proof(made.upload),
          ceremony: started.ceremony,
          upload: made.upload,
          wrapped,
        }),
      );
    } catch (error) {
      // The answer may be lost, and the password taken.
      const items = await vaultItems(token).catch(() => []);
      if (!items.some((i) => i.item === "wrap/password" && i.ciphertext === wrapped)) throw error;
    }
    passwordKnown = true;
    if (saved?.token === token) {
      holdSignIn({ exportKey: made.exportKey });
      const by = await passwordOf(wrapped);
      await changeCopies((was) => (was.some((c) => c.by === by) ? was.filter((c) => c.by === by) : was)).catch(copyFailed);
      // One that a passkey opens isn't touched by this.
      copiesOpen = copies.some((c) => c.by === by || !c.by.startsWith("wrap/password"));
      void lookAtCopies().catch(copyFailed);
      push();
    }
  } finally {
    registration.free();
  }
}

/// Deletes the account at its home, and what every device of it kept, by
/// the recovery key as typed. Leaves the communities and groups in reach
/// first, as nobody can for the account afterwards. Communities this device
/// knows nothing of now might be the person's own: it asks, and goes on once
/// all of them are among those `confirmed`, by their servers. Where a server
/// put back to a backup can't take a leave yet, it stops: nobody could take
/// the account off that member list afterwards.
async function deleteAccount(recovery: string, confirmed: string[]): Promise<Deleted> {
  if (!saved?.token || movedTo()) throw new Problem("Sign in again on this device to delete your account.");
  const { token } = saved;
  const { document } = keysOf(saved);
  let known: string | null = null;
  try {
    known = recovery_public(recovery);
  } catch {
    // Not a key at all.
  }
  if (known !== info(document).recovery) throw new Problem("That isn't your recovery key.");
  // The home answers for those on it.
  const unread = present(saved.list)
    .map((e) => e.server)
    .filter((host) => host !== saved?.home && !conns.get(host)?.screen.view?.community);
  const joined = [...conns.values()].filter((c) => c.screen.view?.member);
  const owned = joined.filter((c) => {
    const members = c.screen.view?.community?.members ?? [];
    return members.length > 1 && members.some((m) => m.owner && m.id === c.screen.view?.me);
  });
  if (owned.length > 0) {
    const names = owned.map((c) => c.screen.view?.community?.name ?? c.host).join(", ");
    throw new Problem(`You own ${names}. Hand it over to another member first: without an owner, nobody could manage it.`);
  }
  // Nothing is left for an order that the home wouldn't carry out.
  const order = recovery_order(recovery, location.hostname, "delete", info(document).identity, token);
  const asked = await authed(token, "POST", "/v1/account/delete", { recovery: order, check: true });
  await refusal(asked);
  if (unread.some((host) => !confirmed.includes(host))) return { deleted: false, unread };
  const { stay, held, when } = await leaveAll(joined);
  if (held.length > 0) {
    throw new Problem(
      `Your account isn't deleted yet, as you can't leave ${held.join(", ")} right now: the server was put back to a backup and is still collecting what changed since. You may have left the others already. Try again ${when}.`,
    );
  }
  const listing = [...stay, ...unread];
  signingOut = true;
  try {
    await refusal(await authed(token, "POST", "/v1/account/delete", { recovery: order }));
  } catch (e) {
    signingOut = false;
    throw e;
  }
  await removed();
  return { deleted: true, listing };
}

/// Leaves `joined` and every group, and waits until their servers took it,
/// or for 15 seconds. Answers the names of those that didn't, apart those
/// `held` by a server that collects what changed since a backup, and when
/// to ask those again.
async function leaveAll(joined: Conn[]): Promise<{ stay: string[]; held: string[]; when: string }> {
  heldLeaves.clear();
  const waiting: { key: string; name: string; left: () => boolean }[] = [];
  for (const entry of present(saved?.conversations ?? []).filter((e) => e.kind === "group" && !isGone(e))) {
    const name = title(entry, findSpace(entry.conversation));
    const group = { key: entry.conversation, name, left: () => findSpace(entry.conversation)?.screen.view?.member !== true };
    waiting.push(group);
    try {
      const s = groupOf(entry.conversation);
      s.leaving = true;
      actIn(s, { kind: "leave" });
    } catch (e) {
      group.left = () => false;
      console.warn("moose: a group wasn't left before the account was deleted:", e);
    }
  }
  const members = (c: Conn) => c.screen.view?.community?.members.length ?? 0;
  for (const c of joined.filter((c) => members(c) > 1)) {
    waiting.push({ key: c.host, name: c.screen.view?.community?.name || c.host, left: () => c.screen.view?.member !== true });
    c.leaving = true;
    engineOf(c)?.act(JSON.stringify({ kind: "leave" }), Date.now());
    flush(c);
  }
  const until = Date.now() + 15_000;
  const still = () => waiting.filter((w) => !w.left());
  while (still().some((w) => !heldLeaves.has(w.key)) && Date.now() < until) await new Promise((r) => setTimeout(r, 200));
  const names = (held: boolean) => still().filter((w) => heldLeaves.has(w.key) === held).map((w) => w.name);
  const minutes = [...heldLeaves.values()].every((says) => says.includes("in a few minutes"));
  return { stay: names(false), held: names(true), when: minutes ? "in a few minutes" : "tomorrow" };
}

/// The leaves that servers refused as `COLLECTS` says, by community or
/// conversation, and in what words.
const heldLeaves = new Map<string, string>();

interface AccountNotice {
  id: number;
  kind: string;
  device_key: string | null;
  at: number;
}

/// A new password that a device asked for without the old one (Unix seconds).
interface PasswordRequest {
  at: number;
  due: number;
  device_key: string;
}
let passwordRequest: PasswordRequest | null = null;

/// The password that waits, as a home's answer `said` it. Fails where that is
/// something else, as whatever stands before a home may answer: it is drawn
/// each time the page is, so an odd one would keep the whole app from showing.
function requestIn(said: unknown): PasswordRequest | null {
  const { request } = said as { request?: Partial<PasswordRequest> | null };
  if (!request) return null;
  const { at, due, device_key } = request;
  if (!Number.isFinite(at) || !Number.isFinite(due) || typeof device_key !== "string") throw new Error("the home's answer names no password that waits");
  return { at, due, device_key } as PasswordRequest;
}

/// The same of what was done to the account.
function noticesIn(said: unknown): AccountNotice[] {
  const { notices } = said as { notices?: (Partial<AccountNotice> | null)[] };
  const whole = (n: Partial<AccountNotice> | null) => Number.isFinite(n?.id) && Number.isFinite(n?.at) && typeof n?.kind === "string";
  if (!Array.isArray(notices) || !notices.every(whole)) throw new Error("the home's answer has no list of notices");
  return notices as AccountNotice[];
}

/// While this device asks for one, which the home doesn't know of yet.
let askingPassword = false;

/// Asks the home whether a new password waits, as a device on the account
/// whose own sign-in is over; with `cancel` it is dropped.
async function askWaiting(cancel = false) {
  if (!saved || movedTo()) return;
  try {
    const ordered = await signInsHere.order(cancel ? "cancel" : "waiting");
    if (!saved) return;
    const device_key = public_key_of(keysOf(saved).deviceSeed);
    const response = await unsigned("/v1/account/password/waiting", { device_key, cancel, ...ordered });
    // It isn't on the account any more.
    if (response.status === 401 && !cancel) return;
    await refusal(response);
    passwordRequest = requestIn(await response.json());
    push();
  } catch (error) {
    if (cancel) throw error;
    console.warn("moose: whether a new password waits isn't known:", error);
  }
}

/// Drops the new password that waits.
async function cancelPassword() {
  const response = saved?.token ? await account("DELETE", "/v1/account/password/request") : null;
  if (!response || response.status === 401) return askWaiting(true);
  await refusal(response);
  passwordRequest = null;
  void lookAtCopies().catch(copyFailed);
  push();
}

function waitingScreen(state: Saved): HomeScreen["passwordWaiting"] {
  if (!passwordRequest) return null;
  const { at, due, device_key } = passwordRequest;
  const by = devices(state).find((d) => d.device === device_key);
  return { at, due, mine: by?.current === true, device: by ? claimedName(by.label) : null };
}

/// What other devices did to the account that this one hasn't answered,
/// the newest first, as the home last said.
let accountNotices: AccountNotice[] = [];
/// Answered here, so a reading on its way then doesn't bring them back.
const answeredNotices = new Set<number>();

/// Since the home's connection ended: its next answer to anything has them
/// read, as that connection may take a while to be tried again.
let noticesDue = false;

/// Reads them: at each sign-in, and when the home says something of the
/// account's changed.
async function readNotices() {
  noticesDue = false;
  if (!saved?.token || movedTo()) return;
  try {
    const response = await account("GET", "/v1/account/notices");
    if (!response.ok) {
      // It may have more to say later; not where it refuses, or knows of none.
      if (response.status >= 500 || response.status === 429) noticesDue = true;
      return;
    }
    const told: unknown = await response.json();
    const [notices, request] = [noticesIn(told), requestIn(told)];
    accountNotices = notices;
    tellAnswersKept();
    const waited = passwordRequest !== null;
    passwordRequest = request;
    // It counts now, or was cancelled.
    if (waited && !passwordRequest) void lookAtCopies().catch(copyFailed);
    // The first of that second, should there be more: the others are told.
    const own = accountNotices.filter((n) => n.kind === "sign-in" && !n.device_key && n.at === ownSignIn).at(-1);
    if (own) {
      ownSignIn = null;
      void noticesSeen([own.id]).catch((error: unknown) => console.warn("moose: this device's own sign-in is told of here:", error));
    }
    push();
  } catch (error) {
    noticesDue = true;
    console.warn("moose: the account's notices weren't read:", error);
  }
}

function accountChange(state: Saved, kind: "password" | "sign-in" | "passkey-added" | "passkey-removed"): AccountChange | null {
  let changes = accountNotices.filter((n) => n.kind === kind && !answeredNotices.has(n.id));
  if (changes.length === 0) return null;
  const [last] = changes;
  // Asked of one device at a time: the answer signs it out, or doesn't.
  if (kind === "sign-in") changes = changes.filter((n) => n.device_key === last.device_key);
  const by = devices(state).find((d) => d.device === last.device_key);
  return { ids: changes.map((n) => n.id), at: last.at, device: by ? claimedName(by.label) : null };
}

/// The person answered `ids` here. Signed by this device, that counts for the
/// account's others too where a sign-in came after this one.
async function noticesSeen(ids: number[]) {
  if (!saved) return;
  const answered = accountNotices.filter((n) => ids.includes(n.id)).map(({ id, at }) => ({ id, at }));
  saved.answered = [...(saved.answered ?? []).filter((a) => !ids.includes(a.id)), ...answered];
  for (const id of ids) answeredNotices.add(id);
  // Before the question goes: the app may be closed the moment it has.
  await persist().catch((error: unknown) => console.warn("moose: an answer wasn't kept:", error));
  push();
  await tellAnswers(ids);
}

/// Tells the home what was answered here. Where it can't be reached or can't
/// take it now, the answer stays, and goes at the next reading of the notices;
/// refused for good, it is forgotten, and the question stands again.
async function tellAnswers(ids: number[]) {
  let response: Response;
  try {
    await proveSession();
    const signature = notice_answer(keysOf(saved!).deviceSeed, location.hostname, JSON.stringify(ids));
    response = await account("POST", "/v1/account/notices/seen", { ids, signature });
  } catch (error) {
    console.warn("moose: an answer waits for the home:", error);
    return;
  }
  if (!response.ok && (response.status >= 500 || [401, 408, 429].includes(response.status))) return;
  if (!response.ok) for (const id of ids) answeredNotices.delete(id);
  keepAnswers((saved?.answered ?? []).filter((a) => !ids.includes(a.id)));
  push();
  await refusal(response);
}

function keepAnswers(left: NonNullable<Saved["answered"]>) {
  if (!saved?.answered || left.length === saved.answered.length) return;
  if (left.length > 0) saved.answered = left;
  else delete saved.answered;
  void persist().catch((error: unknown) => console.warn("moose: an answer the home has is still kept:", error));
}

/// Tells the home the answers it doesn't have yet. Those to what it doesn't
/// tell of any more are done with.
function tellAnswersKept() {
  const left = (saved?.answered ?? []).filter((a) => accountNotices.some((n) => n.id === a.id && n.at === a.at));
  keepAnswers(left);
  const ids = left.map((a) => a.id);
  for (const id of ids) answeredNotices.add(id);
  if (ids.length > 0) void tellAnswers(ids).catch((error: unknown) => console.warn("moose: the home refused an answer:", error));
}

/// Signs out what the notices `ids` tell of; false where nothing of it was
/// left. A sign-in only names a device, whose key is public: one that never
/// showed that key is ended alone, so that a stranger who named the person's
/// own device doesn't have it removed.
async function notMine(ids: number[]): Promise<boolean> {
  const told = accountNotices.filter((n) => ids.includes(n.id));
  // It may have been put on the account since this device last heard of it.
  const current = saved && (await homeDocument(homeName(saved)));
  if (!current) throw new Problem("Can't reach your server. Check your connection and try again.");
  await adopt(current);
  const sessions = await homeSessions();
  const ended = new Set<number>();
  const end = async (id: number) => {
    if (ended.has(id)) return;
    await refusal(await account("DELETE", `/v1/account/sessions/${id}`));
    ended.add(id);
  };
  const removing = new Set<string>();
  for (const n of told) {
    // Both were written in one step, at one time.
    const made = sessions.filter((s) => s.created === n.at && s.device_key === n.device_key && !s.current);
    for (const s of made.filter((s) => !s.proved)) await end(s.id);
    const before = sessions.some((s) => s.proved && s.device_key === n.device_key && s.created < n.at);
    if (n.device_key && (made.length > 0 ? made.some((s) => s.proved) : !before)) removing.add(n.device_key);
  }
  let out = 0;
  for (const d of saved ? devices(saved) : []) {
    if (d.current) removing.delete(d.device);
    if (!removing.delete(d.device)) continue;
    await takeOff(d.device);
    out += 1;
  }
  // Not on the account: only signed in.
  for (const s of sessions) if (s.device_key && removing.has(s.device_key) && !s.current) await end(s.id);
  return out + ended.size > 0;
}

/// The account's sign-ins as its home lists them, the last used first.
async function homeSessions() {
  await proveSession();
  const response = await account("GET", "/v1/account/sessions");
  await refusal(response);
  const { sessions } = (await response.json()) as {
    sessions: { id: number; device_key: string | null; proved: boolean; current: boolean; created: number; used: number; linked_by?: string | null }[];
  };
  return sessions;
}

/// Where the account is signed in, the last used first. A device that isn't
/// on the account's list isn't told apart from none.
async function signIns(): Promise<SignedIn[] | null> {
  if (!saved?.token || movedTo()) return null;
  const sessions = await homeSessions();
  const listed = saved ? devices(saved) : [];
  return sessions.map(({ id, device_key, proved, current, created, used, linked_by }) => {
    const device = listed.find((d) => d.device === device_key);
    const shown = device && (proved || current) ? device.device : null;
    return { id, device: shown, claims: device && !shown ? claimedName(device.label) : null, current, created, used, linkedBy: linked_by ?? null };
  });
}

// -- A way in ------------------------------------------------------------------

/// What shows the home that the person has a way into their account, for
/// `order` about `subject` alone (`moose_core::account::RecoveryOrder`).
async function wayShown(way: WayIn, order: "move" | "add-passkey" | "remove-passkey", subject: string) {
  if (!saved?.token) throw new Problem("Sign in again on this device first.");
  if ("passkey" in way) return { passkey: { ceremony: way.ceremony, credential: way.passkey.credential } };
  if ("recovery" in way) {
    if (!isRecoveryKey(way.recovery.trim())) throw new Problem("That isn't your recovery key.");
    return { recovery: recovery_order(way.recovery.trim(), location.hostname, order, subject, saved.token) };
  }
  const login = new PasswordLogin(way.password);
  try {
    const started = await api<{ ceremony: string; response: string }>("/v1/account/password/login/start", {
      name: homeName(saved),
      request: login.request,
    });
    try {
      const { finalization } = JSON.parse(login.finish(way.password, started.response)) as { finalization: string };
      return { password: { ceremony: started.ceremony, finalization } };
    } catch {
      throw new Problem("That isn't your account password.");
    }
  } finally {
    login.free();
  }
}

/// What the recovery key says of the account at the home it moves to, for
/// that home's vault; null where the key isn't at hand.
let saidForMove: string | null = null;

/// Has the home let this device name `host` as the account's next one.
/// Answers false where the home can't be reached: the account then leaves
/// without its word.
async function moveAllow(host: string, way: WayIn): Promise<boolean> {
  saidForMove = null;
  if (!saved?.token) return false;
  const to = new URL(originOf(host)).hostname;
  // The new home's page never has the recovery key.
  const key = "recovery" in way ? way.recovery.trim() : (unsavedRecovery() ?? "");
  const says = () => {
    if (!saved || saved.accountUnsure || !isRecoveryKey(key)) return;
    saidForMove = sayAccount(key, keysOf(saved).document, homeName(saved), null, to);
  };
  says();
  if (!(await fetch("/.well-known/moose/server", { cache: "no-store", signal: AbortSignal.timeout(HOME_TIMEOUT_MS) }).catch(() => null))) return false;
  if ("recovery" in way && saved?.accountUnsure) {
    await lookWhose(key);
    says();
  }
  await proveSession();
  const response = await stillHome("POST", "/v1/account/move/allow", { to, proof: await wayShown(way, "move", to) });
  await refusal(response);
  if (movedTo()) await tellHome();
  return true;
}

/// As `account`, also once the account moved from here.
async function stillHome(method: string, path: string, body?: unknown): Promise<Response> {
  if (!saved?.token) throw new Problem("Sign in again on this device first.");
  return authed(saved.token, method, path, body);
}

/// Asks the home for the password `next` without the old one: it counts in
/// three days, unless somebody objects. `current` opens this device's lock,
/// where it has one, so that an unlocked device left alone isn't enough.
async function askPassword(next: string, current?: { pin: string } | { prf: string }): Promise<{ due: number }> {
  if (!saved?.token || !saved.vaultKey || movedTo()) throw new Problem("Sign in again on this device first.");
  if (store?.asksProof()) {
    if (!current) throw new Problem("Enter this device's PIN or password, or use its passkey.");
    const proof = await lockProof(store, current);
    await store.check(proof, homeLock()).catch((error: unknown) => lockFailure(error, proof));
  }
  const problem = await passwordProblem(next, ownNames(saved));
  if (problem) throw new Problem(problem);
  await proveSession();
  const registration = new PasswordRegistration(next);
  try {
    const response = await account("POST", "/v1/account/password/change/start", { request: registration.request });
    await refusal(response);
    const started = (await response.json()) as { ceremony: string; response: string };
    const { upload, exportKey } = JSON.parse(registration.finish(next, started.response)) as { upload: string; exportKey: string };
    const wrapped = wrap_for_password(saved.vaultKey, exportKey);
    const ordered = await signInsHere.order("password", upload, wrapped);
    // An unsaved recovery key kept here opens with that one too, once it
    // counts. Before the home has it, whose answer may be lost.
    askingPassword = true;
    await tookSignIn({ exportKey }, { wrapped, asked: true });
    const asked = await account("POST", "/v1/account/password/request", { change: started.ceremony, upload, wrapped, ...ordered });
    await refusal(asked);
    passwordRequest = (await asked.json()) as PasswordRequest;
    push();
    return { due: passwordRequest.due };
  } finally {
    if (askingPassword) {
      askingPassword = false;
      void lookAtCopies().catch(copyFailed);
    }
    registration.free();
  }
}

async function ownPasskeys(): Promise<OwnPasskeys> {
  const response = await account("GET", "/v1/account/passkeys");
  await refusal(response);
  return (await response.json()) as OwnPasskeys;
}

async function addPasskeyStart(): Promise<{ ceremony: string; options: unknown }> {
  if (!saved) throw new Problem("Sign in again on this device first.");
  const { displayName, address } = info(keysOf(saved).document);
  const response = await account("POST", "/v1/account/passkeys/start", { display_name: displayName || address });
  await refusal(response);
  return (await response.json()) as { ceremony: string; options: unknown };
}

async function addPasskeyFinish(adding: string, passkey: { credential: unknown; prfOutput: string; credentialId: string }, way: WayIn) {
  if (!saved?.vaultKey) throw new Problem("Sign in again on this device first.");
  const wrapped = wrap_for_passkey(saved.vaultKey, passkey.prfOutput, passkey.credentialId);
  await proveSession();
  const proof = await wayShown(way, "add-passkey", passkey.credentialId);
  const ordered = await signInsHere.order("add-passkey", passkey.credentialId);
  await refusal(await account("POST", "/v1/account/passkeys/finish", { adding, credential: passkey.credential, wrapped, proof, ...ordered }));
}

async function removePasskey(id: string, way: WayIn) {
  await proveSession();
  const proof = await wayShown(way, "remove-passkey", id);
  const ordered = await signInsHere.order("remove-passkey", id);
  await refusal(await account("POST", "/v1/account/passkeys/remove", { id, proof, ...ordered }));
}

// -- Changing keys ------------------------------------------------------------

/// Reads whether the home moved this identity to new keys
/// (`/.well-known/moose/rotation/{key}`). A statement signed by the
/// recovery key this device's own document pins means the account's keys
/// were changed: on another device, so everything here goes; or on this
/// one, by a finish whose answer was lost, so this device takes the new
/// keys it kept. Neither the home nor any server can fake that statement,
/// and a home takes one only from a device signed in to the account.
/// Answers whether the keys were changed.
async function lookForKeyChange(): Promise<boolean> {
  if (!saved) return false;
  const old = info(keysOf(saved).document).identity;
  /// The statement the home at `base` has; null where it has none, or
  /// doesn't say.
  const rotation = async (base: string) => {
    try {
      const response = await fetch(`${base}/.well-known/moose/rotation/${old}`, {
        cache: "no-store",
        signal: AbortSignal.timeout(HOME_TIMEOUT_MS),
      });
      return response.ok ? b64(new Uint8Array(await response.arrayBuffer())) : null;
    } catch {
      return null;
    }
  };
  for (const base of homesOf()) {
    const statement = await rotation(base);
    // A 404 says nothing of this device's own change, if any: the home may
    // still be committing it. It stays kept; a later look, or the next
    // change, settles it.
    if (statement === null) continue;
    if (await keysChangedTo(old, statement, true)) return true;
  }
  return false;
}

/// A log moved this identity to new keys, by `statement`. Whoever holds the
/// recovery key can put it there, signed in to the account or not: this
/// device deletes what it keeps once a home has the statement too, and
/// asks until then.
async function keysChangedElsewhere(statement: string) {
  if (!saved || (await lookForKeyChange()) || !saved) return;
  await keysChangedTo(info(keysOf(saved).document).identity, statement, false);
}

/// `said`: a home gave the statement.
async function keysChangedTo(old: string, statement: string, said: boolean): Promise<boolean> {
  if (!saved || info(keysOf(saved).document).identity !== old) return false;
  // The home's document carries any recovery-key change this device
  // missed, which the statement may be signed by.
  const newer = await homeDocument(homeName(saved));
  if (!saved || info(keysOf(saved).document).identity !== old) return false;
  let away = false;
  try {
    away = rotated_away(keysOf(saved).document, statement, newer ?? "");
  } catch {
    away = false;
  }
  if (!away) return false;
  const mine = changesOf(saved).find((c) => c.statement === statement);
  if (mine) {
    await takeNewKeys(mine);
  } else if (said) {
    await removed(true);
  } else {
    saved.heardKeys = true;
    await persist();
    push();
    return false;
  }
  return true;
}

/// A key change being made here, between its start and its finish.
let keyChange: {
  ceremony: string;
  made: Keys & { statement: string };
  /// Member keys replaced with the identity key, as for `members` and
  /// `memberStatements` in `KeptKeyChange`.
  members: MemberEntry[];
  memberStatements: Record<string, string>;
  passkey: boolean;
  /// Though the home left out something this device doesn't hold either.
  anyway: boolean;
  /// Whether this device could show the recovery key that was typed.
  shown: boolean;
  /// That key, where this device has a copy of it, to be kept for the new
  /// sign-in.
  copied: string | undefined;
  /// The recovery key that signed the change.
  recovery: string;
  password: { registration: PasswordRegistration; password: string; response: string } | null;
} | null = null;

/// Whether the home took a change of keys whose answer didn't come.
const CHANGE_UNKNOWN =
  "Your server can't be reached right now, so Moose doesn't know yet whether it took your new keys. Try again in a moment.";
/// The home had taken an earlier change after all when the next was begun,
/// so there is nothing left to finish. `copied` as above: its copy went with
/// the old keys.
let keysTaken: { copied: string | undefined } | null = null;

/// Where the last change of keys hasn't reached yet, as the person knows
/// them: another one now would leave them behind.
function unfinishedIn(s: Saved): string[] {
  const waits = (kept: { intent: string | null }) => /"rotate"/.test(kept.intent ?? "");
  const servers = Object.entries(s.servers).filter(([, kept]) => waits(kept));
  const names = servers.map(([host]) => conns.get(host)?.screen.view?.community?.name ?? serverName(host));
  const rooms = Object.values(s.spaces).filter(waits).length;
  return [...names, ...(rooms > 0 ? [rooms === 1 ? "one conversation" : `${rooms} conversations`] : [])];
}

/// The places taking the keys of the last change, while they do.
let settling: Promise<void> | null = null;

/// Sends the key change `change` started, with the passkey the page made
/// for it, if any. Runs after any vault sync under way and holds the next
/// ones, since it seals every vault item again under a new vault key: the
/// finish replaces the whole vault. Answers the recovery key where the copy
/// kept here ended with this, as none could be kept for the new sign-in.
async function finishKeyChange(
  change: NonNullable<typeof keyChange>,
  passkey: { credential: unknown; prfOutput: string; credentialId: string } | null,
): Promise<string | null> {
  const run = vault.idle.then(async () => {
    const s = saved;
    // Until its places have the keys too, though this answers before.
    settling = null;
    void navigator.locks.request(KEYS_LOCK, () => run.then(() => settling, () => undefined));
    if (!s?.token || !s.vaultKey) throw new Problem("Sign in again on this device to change keys.");
    const { token, vaultKey: oldKey } = s;
    const listing = await vault.list(() => vaultItems(token));
    const lost = lostFrom(listing!, holdsItem, isVaultList);
    if (lost.length > 0 && !change.anyway) throw new Problem(listsLost(lost), LISTS_OLDER);
    const held = (item: string): string | null => {
      const found = listing!.counts.has(item) && listing!.items.find((i) => i.item === item);
      return found ? new TextDecoder().decode(vault_open(oldKey, item, found.ciphertext)) : null;
    };
    const vaultKey = vault_key();
    const { statement, ...keys } = change.made;
    const texts: Record<string, string> = {
      // When the keys changed, so the account's later devices also retry
      // invites friends refuse until they follow.
      identity: JSON.stringify({ ...cameFrom(s), identitySeed: keys.identitySeed, document: keys.document, changedAt: Date.now() }),
    };
    // This device's lists with the vault's, whatever the home gave.
    for (const item of ["servers", ...VAULT_LISTS] as VaultList[]) {
      if (item === "members") continue;
      const text = held(item);
      const merged = mergeLists(item, ownList(item), text ?? "[]");
      if (text !== null || merged !== "[]") texts[item] = merged;
    }
    if (change.members.length > 0) texts.members = JSON.stringify(change.members);
    const profile = held("profile");
    if (profile || s.profileKey) {
      texts.profile = JSON.stringify({ ...(profile ? (JSON.parse(profile) as object) : {}), ...(s.profileKey ? { key: s.profileKey } : {}) });
    }
    // Under this device's new key: its old one is off the account. The secret
    // is the one in memory (`keepKeys`), or else the one read back from the
    // vault; and the loop below never marks this device's own as gone.
    const own = globalStore().way("account")?.item;
    const there = own ? deviceKeyIn(held(own)) : null;
    const ownSecret = ownKey?.item === own ? ownKey?.secret : there?.device === thisDevice() ? there.secret : null;
    if (own && ownSecret) texts[own] = JSON.stringify({ ...deviceKeyItem(ownSecret), device: public_key_of(keys.deviceSeed) });
    // What this app doesn't know goes along as it is, and the old ways in go.
    const sealed: { item: string; ciphertext: string }[] = [];
    const carried: Record<string, number> = {};
    for (const i of listing!.items) {
      if (i.item === "index" || i.item.startsWith("wrap/") || holdsItem(i.item) || i.item in texts) continue;
      // The other devices are off the account, and theirs open nothing more.
      if (i.item !== own && i.item.startsWith(DEVICE_KEY) && deviceKeyIn(held(i.item))?.secret) {
        texts[i.item] = JSON.stringify({ v: 1, gone: true } satisfies DeviceKeyItem);
        continue;
      }
      if (!listing!.counts.has(i.item)) continue;
      sealed.push({ item: i.item, ciphertext: vault_seal(vaultKey, i.item, vault_open(oldKey, i.item, i.ciphertext)) });
      const n = listing!.counts.get(i.item);
      if (n) carried[i.item] = n;
    }
    const me = { device: public_key_of(keys.deviceSeed), version: info(keys.document).version };
    for (const [item, text] of Object.entries(wholeVault(texts, me, highest(listing!), carried, listing!.index ?? {}))) {
      sealed.push({ item, ciphertext: vault_seal(vaultKey, item, new TextEncoder().encode(text)) });
    }
    sealed.push({ item: "wrap/recovery", ciphertext: wrap_for_recovery(vaultKey, keys.document) });
    await takeItsWord(listing!.items, change.recovery);
    if (!s.accountUnsure) {
      const last = saidOfAccount(listing!.items, change.recovery);
      sealed.push({ item: SAID_OF_ACCOUNT, ciphertext: sayAccount(change.recovery, keys.document, homeName(s), last === "wrong" ? null : last) });
    }
    if (passkey) {
      sealed.push({
        item: await passkeyWrapItem(passkey.credentialId),
        ciphertext: wrap_for_passkey(vaultKey, passkey.prfOutput, passkey.credentialId),
      });
    }
    let upload: string | undefined;
    let signIn: SignInKey | null = passkey;
    let by = passkey && (await passkeyWrapItem(passkey.credentialId));
    if (change.password) {
      const { registration, password, response } = change.password;
      const finished = JSON.parse(registration.finish(password, response)) as { upload: string; exportKey: string };
      upload = finished.upload;
      signIn = { exportKey: finished.exportKey };
      const wrapped = wrap_for_password(vaultKey, finished.exportKey);
      by = await passwordOf(wrapped);
      sealed.push({ item: "wrap/password", ciphertext: wrapped });
    }
    const taken = () => {
      if (signIn) holdSignIn(signIn);
      return lastSight(change.copied);
    };
    const unsaved = change.copied ?? unsavedRecovery();
    // Kept before the home can take it, so a lost answer still ends with
    // this device on the new keys (see lookForKeyChange).
    // An earlier change that may still land (a 5xx it got) stays kept
    // beside this one: whichever the home holds is taken.
    const kept: KeptKeyChange = {
      identity: JSON.stringify(keys),
      statement,
      vaultKey,
      members: change.members,
      memberStatements: change.memberStatements,
      copy: unsaved && signIn && by ? sealCopy(unsaved, recovery_public(unsaved), by, signIn) : undefined,
      earlier: s.keyChange,
    };
    s.keyChange = kept;
    keysAnew = {};
    try {
      await persist();
    } catch (error) {
      // Nothing was asked of the home.
      if (kept.earlier) s.keyChange = kept.earlier;
      else delete s.keyChange;
      throw error;
    }
    let response: Response;
    try {
      response = await authed(token, "POST", "/v1/account/rotate/finish", {
        ceremony: change.ceremony,
        credential: passkey?.credential,
        upload,
        statement,
        document: keys.document,
        vault: sealed,
      });
    } catch {
      // The answer was lost: the home may have taken the change.
      if (await lookForKeyChange()) return taken();
      throw new Problem(CHANGE_UNKNOWN);
    }
    if (response.status >= 500) {
      // A failure that may follow a commit (a proxy losing the answer, say):
      // look for the change, and keep it whatever the look finds.
      if (await lookForKeyChange()) return taken();
      throw new Problem(CHANGE_UNKNOWN);
    }
    if (!response.ok) {
      // Sent twice, as a browser may, only the second is refused.
      if (await lookForKeyChange()) return taken();
      // Refused: nothing of it stands.
      if (kept.earlier) s.keyChange = kept.earlier;
      else delete s.keyChange;
      await persist().catch((error: unknown) => console.error("moose: a refused change of keys is still kept:", error));
      await refusal(response);
    }
    await takeNewKeys(kept);
    return taken();
  });
  const settled = run.then(
    () => undefined,
    () => undefined,
  );
  syncing = settled;
  vault.idle = settled;
  return run;
}

/// Held by the tab that changes the account's keys.
const KEYS_LOCK = "moose-keys";
/// How long other tabs wait for it as they start, and it for its places.
const KEYS_CHANGE_MS = 20_000;

/// Whether every place that is reached has the new keys, and what this
/// device reads there is saved.
async function keysArrived(s: Saved) {
  const until = Date.now() + KEYS_CHANGE_MS;
  const waits = ({ screen }: { screen: Pick<Screen, "view" | "ready" | "waiting"> }, kept?: { intent: string | null }) => {
    const open = (channel: { id: number; kind: string; canView: boolean }) => channel.kind === "voice" || !channel.canView || screen.ready.includes(channel.id) || screen.waiting.includes(channel.id);
    return !!kept && (/"rotate"/.test(kept.intent ?? "") || !screen.view?.community?.channels.every(open));
  };
  while (saved === s && Date.now() < until) {
    const at = [...conns.values()];
    const reached = at.filter((c) => c.screen.connection === "online");
    const left = at.some((c) => c.screen.connection === "connecting") || reached.some((c) => waits(c, keptOf(c)) || [...c.spaces.values()].some((k) => waits(k, s.spaces[k.key])));
    if (!left) break;
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  if (saved === s) await persist();
}

/// Moves this device to the keys of the key change it kept, once its home
/// holds the change: every engine starts afresh with the new keys, and in
/// each community and conversation this identity was a member of, signs
/// the `RotateIdentity` entry that moves the membership to them. The home
/// has them by now, so nothing that fails here stops the rest.
async function takeNewKeys(change: KeptKeyChange) {
  const s = saved;
  if (!s) return;
  // Between two saves: one under way takes the drafts and the messages not
  // sent as the old identity's, and its end would pass for that of the save
  // that hands them to the new one.
  let changed = false;
  await saver.also(async () => {
    if (saved !== s || s.identity === change.identity) return;
    changeKeys(s, change);
    if (mends) s.copyGoes = true;
    // Until the new copy is written (see newCopy).
    if (change.copy || copies.length > 0) copyEnds();
    keysAnew = {};
    changed = true;
  });
  if (!changed) return;
  const edits = [...keptEdits].filter(([, edit]) => edit.tab);
  for (const [key, edit] of edits) keepEdit(key, notSent(edit, EDIT_OLD_KEYS));
  let isSaved = true;
  try {
    await persist();
  } catch (error) {
    // Another tab has them already: this one starts again from there.
    if (error instanceof StaleKey) return;
    // Saved again by itself; until then a start takes the change it kept.
    console.error("moose: the new keys couldn't be saved yet:", error);
    isSaved = false;
  }
  if (saved !== s) return;
  if (isSaved) void dropForKeys();
  const each = (keys: string[], start: (key: string) => unknown) => {
    for (const key of keys) {
      try {
        start(key);
      } catch (error) {
        console.error("moose: a place didn't open under the new keys; the next start tries again:", error);
      }
    }
  };
  each(Object.keys(s.servers), open);
  each(Object.keys(s.spaces), openSpace);
  settling = keysArrived(s).catch((error: unknown) => console.error("moose: the new keys' groups aren't saved yet:", error));
  for (const [key] of edits) {
    const k = placeKnown(placeOfKey(key));
    if (k) k.screen.notice = EDIT_OLD_KEYS;
  }
  push();
  // The home's session names the new device now.
  void proveSession();
  void lockToRecovery();
  await newCopy(change.copy);
  void lookAtCopies().catch(copyFailed);
}

/// The app's copy of what was damaged here has the account's old keys: it goes
/// once the new ones are stored, however often the app ends before it could.
async function dropForKeys() {
  const s = saved;
  if (!s?.copyGoes) return;
  const { kept, error } = await askSystem("mendDrop");
  // The next start does.
  if (kept || mendFailed(error) || saved !== s) return;
  delete s.copyGoes;
  await persist().catch((error: unknown) => console.error("moose: that the old copy is gone isn't saved yet:", error));
}

/// Puts `copy`, made for the keys just taken, in place of those the old keys
/// sealed, which open no more, whether or not they can be written over.
async function newCopy(copy?: RecoveryCopy) {
  copies = [];
  await changeCopies(() => (copy ? [copy] : [])).catch(copyFailed);
  copiesOpen = copies.length > 0;
  if (copiesOpen) delete saved?.copyEnded;
  push();
  await persist().catch(copyFailed);
}

/// Whether `intent` opens a place this account is in already, on a device
/// that hasn't been there yet.
function onlyOpens(intent: string): boolean {
  return Object.keys(JSON.parse(intent) as object).every((k) => k === "root" || k === "names");
}

/// Puts the keys of `change` in `s`, with every engine ended.
function changeKeys(s: Saved, change: KeptKeyChange) {
  const roots = new Map<string, string | undefined>();
  // The epoch keys this browser held, so history it could read stays
  // readable to its new device.
  const keys = new Map<string, string>();
  // The keys that open the communities' names, which the new identity can't
  // derive: with no message read yet, nothing else brings them.
  const names = new Map<string, string>();
  // All of them, where one doesn't open the others.
  const allNames = new Map<string, string>();
  const take = (key: string, session: Session) => {
    try {
      const { community } = JSON.parse(session.view(Date.now())) as View;
      if (community?.namesKey) names.set(key, community.namesKey);
      keys.set(key, session.epoch_keys());
      allNames.set(key, session.names_keys());
    } catch (error) {
      // One that broke off: from what it saved, below.
      console.error("moose: an engine didn't give its keys:", error);
    }
  };
  for (const c of allConns()) {
    // A connection that only signs in (for a member key, or the identity
    // beside one) keeps no community of the server's own.
    const own = keptOf(c) !== undefined;
    if (own) roots.set(c.host, c.screen.view?.community?.root);
    // One whose community is followed elsewhere only signs in: that
    // session (among `spaces`) holds its keys.
    if (own && c.session && !c.community) take(c.host, c.session);
    for (const space of c.spaces.values()) {
      roots.set(space.key, space.screen.view?.community?.root);
      if (space.session) take(space.key, space.session);
    }
  }
  // Not running (the app is starting): from what it saved.
  const fromSnapshot = (key: string, host: string, snapshot: string | null) => {
    if (keys.has(key) || !snapshot) return;
    try {
      const session = Session.restore(unb64(snapshot), serverName(host));
      take(key, session);
      session.free();
    } catch {
      // Unreadable: its history goes with it.
    }
  };
  for (const [host, kept] of Object.entries(s.servers)) fromSnapshot(host, kept.at?.host ?? host, kept.snapshot);
  for (const [key, kept] of Object.entries(s.spaces)) fromSnapshot(key, kept.at?.host ?? key.slice(0, key.lastIndexOf("/")), kept.snapshot);
  for (const c of allConns()) close(c);
  const named = (key: string) => (names.has(key) ? { names: names.get(key) } : {});
  const rotate = (key: string, root: string | undefined) =>
    JSON.stringify({ rotate: { statement: change.statement }, ...(root ? { root } : {}), ...named(key) });
  // Where a community knows this account by a member key, the new member
  // key takes its membership over, by the statement its member recovery
  // key signed.
  const memberRoots = new Map(present(s.members ?? []).map((m) => [m.root, m]));
  for (const [host, kept] of Object.entries(s.servers)) {
    const root = roots.get(host) ?? s.list.find((e) => e.server === host)?.root;
    const member = root ? memberRoots.get(root) : undefined;
    const statement = member && change.memberStatements?.[member.root];
    kept.snapshot = null;
    kept.inherit = keys.get(host);
    kept.inheritNames = allNames.get(host);
    // A join still under way goes on as the new identity's own.
    if (kept.intent === null || onlyOpens(kept.intent)) {
      if (!member) kept.intent = rotate(host, root);
      // One whose member key couldn't be replaced is signed in to under
      // it, as a new device is.
      else kept.intent = JSON.stringify({ ...(statement ? { rotate: { statement } } : {}), root: member.root, ...named(host) });
    }
  }
  if (change.members) s.members = change.members;
  for (const [key, kept] of Object.entries(s.spaces)) {
    kept.snapshot = null;
    kept.inherit = keys.get(key);
    kept.inheritNames = allNames.get(key);
    if (kept.intent === null || onlyOpens(kept.intent)) {
      kept.intent = rotate(key, roots.get(key) ?? s.conversations.find((e) => e.conversation === key)?.root);
    }
  }
  s.identity = change.identity;
  s.vaultKey = change.vaultKey;
  s.keysChangedAt = Date.now();
  delete s.keyChange;
  // These are the keys the way back in was to end with.
  delete s.cameBack;
  const was = me?.identity;
  whoAmI(s);
  confirmed.clear();
  if (was && KEEP_HISTORY) writtenAs = was;
  // Under the old keys, what waited goes no more.
  along.waits = {};
  carried.waits = {};
  owed.clear();
}

/// The account's name at this device's home, from its document until the
/// account moves away.
function homeName(state: Saved): string {
  if (state.nameHere) return state.nameHere;
  const address = info(keysOf(state).document).address;
  return address.slice(0, address.lastIndexOf("@"));
}

/// The account's names a new password mustn't hold: its name at its home
/// and its display name.
function ownNames(state: Saved): string[] {
  return [homeName(state), info(keysOf(state).document).displayName];
}

/// This browser's name in the device list, such as "Chrome on Linux".
function deviceLabel(): string {
  const agent = navigator.userAgent;
  const browser = /Edg\//.test(agent)
    ? "Edge"
    : /Firefox\//.test(agent)
      ? "Firefox"
      : /Chrome\//.test(agent)
        ? "Chrome"
        : /Safari\//.test(agent)
          ? "Safari"
          : "Browser";
  const system = /Android/.test(agent)
    ? "Android"
    : /iPhone|iPad/.test(agent)
      ? "iOS"
      : /Windows/.test(agent)
        ? "Windows"
        : /Mac OS X/.test(agent)
          ? "macOS"
          : /Linux/.test(agent)
            ? "Linux"
            : "";
  return system ? `${browser} on ${system}` : browser;
}

// -- Signing in on another device -------------------------------------------

/// A passkey sign-in in progress: its ceremony.
let signInCeremony: string | null = null;

/// This browser's device while signing in, kept in memory and in the
/// browser's store until a sign-in succeeds: a home that stored it but
/// whose answer was lost already lists it, so a later attempt, after a
/// reload too, reuses it rather than listing a device no one holds.
/// `certified` names the account it was certified for; a device key never
/// serves two accounts.
interface PendingDevice {
  deviceSeed: string;
  deviceKey: string;
  certificate: string | null;
  certified: string | null;
  /** The account a signed-in device sent by linking, kept until this
   * device is signed in to it or the person declines it: its session
   * names this device, so once the home lists the device, only this
   * session can finish the sign-in. */
  linked?: LinkedAccount | null;
}
interface LinkedAccount {
  token: string;
  name: string;
  vaultKey: string;
  /// What that device saw of the vault.
  vaultSeen?: VaultSeen;
}
let signInDevice: PendingDevice | null = null;
/// The account a signed-in device sent to this one, which kept its own and is
/// signed out of it, until the person confirms it.
let sentAgain: LinkedAccount | null = null;

async function pendingDevice(): Promise<PendingDevice> {
  signInDevice ??= (await store?.loadSigningIn<PendingDevice>()) ?? null;
  if (!signInDevice) {
    const made = JSON.parse(new_device()) as { deviceSeed: string; deviceKey: string };
    signInDevice = { ...made, certificate: null, certified: null };
    await keepPending();
  }
  return signInDevice;
}

/// Saves the pending device before the home can learn of it.
async function keepPending() {
  if (!store) throw new Problem("This browser can't save anything for this site. Allow site data and try again.");
  await store.saveSigningIn(signInDevice);
}

/// Forgets a pending device certified for an account other than `name`.
async function dropPendingUnlessFor(name: string) {
  const pending = await pendingDevice();
  if (pending.certified !== null && pending.certified !== name) {
    signInDevice = null;
    await store?.saveSigningIn(null);
  }
}

/// A request to this account's home with `token`; a network failure is
/// a Problem the person can act on.
///
/// Where this device's own sign-in has ended, it is renewed first.
async function authed(token: string, method: string, path: string, body?: unknown, headers: Record<string, string> = {}): Promise<Response> {
  const own = signInsHere.current(token);
  const response = await sentAs(own, method, path, body, headers);
  if (noticesDue && response.ok && own === saved?.token) {
    void readNotices();
    void helpers.read();
  }
  if (response.status !== 401) return response;
  const said = (await response.clone().json().catch(() => null)) as { code?: string } | null;
  // Any other says that a proof was wrong.
  if (said?.code && said.code !== "NOT_AUTHENTICATED") return response;
  // A renewal shows this device's key.
  const again = async (next: string) =>
    path === PROOF_PATH ? new Response(null, { status: 204 }) : sentAs(next, method, path, body, headers);
  if (own !== saved?.token) {
    // Renewed while this was on its way, which ended the one it went with.
    const since = signInsHere.current(own);
    return since !== own && since === saved?.token ? again(since) : response;
  }
  const next = await signInsHere.renew(own);
  if (!next) {
    if (signInsHere.unsure(own)) {
      renewLater(own);
      throw new Problem(NOT_REACHED);
    }
    if (signInsHere.over(own) && Date.now() - waitingAsked > ASK_WAITING_MS) {
      waitingAsked = Date.now();
      void askWaiting();
    }
    return response;
  }
  void syncList();
  return again(next);
}

/// Has the sign-in with `own` renewed in a while, where the home gave no
/// answer: what waits for it may ask for nothing more by itself.
function renewLater(own: string) {
  renewSoon ??= setTimeout(() => {
    renewSoon = null;
    if (saved?.token === own) void authed(own, "GET", "/v1/account/me").then(readNotices, () => undefined);
  }, RENEW_AGAIN_MS);
}

let renewSoon: ReturnType<typeof setTimeout> | null = null;
const RENEW_AGAIN_MS = 30 * 1000;

/// When a signed-out device last asked whether a new password waits, and how
/// often it does: each of its requests is refused.
let waitingAsked = 0;
const ASK_WAITING_MS = 10 * 60 * 1000;

const PROOF_PATH = "/v1/account/session/proof";

/// This device's sign-in, renewed while it is used (signins.ts).
const signInsHere = new SignIns({
  now: () => saved && { token: saved.token, kept: saved.signIn, device: public_key_of(keysOf(saved).deviceSeed) },
  async stored() {
    const kept = (await store?.load().catch(() => null)) as Saved | null | undefined;
    return kept && saved && kept.home === saved.home && keysOf(kept).deviceSeed === keysOf(saved).deviceSeed ? kept.token : null;
  },
  async take(was, kept) {
    // Another account may be signed in to here since.
    if (saved?.token !== was) return;
    saved.token = kept.token;
    saved.signIn = kept;
    await persist();
  },
  sign: (order, subject, wrapped, challenge) => device_order(keysOf(saved!).deviceSeed, location.hostname, order, subject, wrapped, challenge),
  post: unsigned,
  strict: () => strict("password90"),
});

/// A request to this account's home without its sign-in.
function unsigned(path: string, body: unknown): Promise<Response> {
  return fetch(path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body), ...limitOf(path) });
}

/// How often the sign-in's age is looked at while the app runs.
const TEND_MS = 6 * 3600 * 1000;
signInsHere.watch(TEND_MS);

async function sentAs(token: string, method: string, path: string, body: unknown, headers: Record<string, string>): Promise<Response> {
  try {
    // Bytes go as they are; anything else as JSON.
    const raw = body instanceof Uint8Array;
    const send = (limit: { signal?: AbortSignal }) =>
      fetch(path, {
        method,
        headers: {
          authorization: `Bearer ${token}`,
          ...headers,
          ...(body ? { "content-type": raw ? "application/octet-stream" : "application/json" } : {}),
        },
        body: raw ? (body as Uint8Array<ArrayBuffer>) : body ? JSON.stringify(body) : undefined,
        ...limit,
      });
    const reads = method === "GET" && path === "/v1/account/vault";
    // Pictures take as long as the connection needs.
    const response = await (reads ? begun((signal) => send({ signal })) : send(raw ? {} : limitOf(path)));
    // A page is something else's between here and the home.
    if (response.ok && (response.headers.get("content-type") ?? "").startsWith("text/html")) throw new Error("a page answered");
    return response;
  } catch (error) {
    throw new Problem(error instanceof ShutOut ? error.message : NOT_REACHED);
  }
}

const NOT_REACHED = "Can't reach your server. Check your connection and try again.";

/// Stores `document`, the account's next identity document, at its home.
/// When another device stored a version first (409), `again` makes the
/// change on top of the home's newest: a document to store in its place,
/// or null when that one already has the change. Returns what the home
/// holds once done.
async function storeDocument(token: string, document: string, again: (current: string) => string | null): Promise<string> {
  for (let attempt = 0; ; attempt++) {
    const put = await authed(token, "PUT", "/v1/account/identity", { document });
    if (put.ok) return document;
    const answer = (await put.json().catch(() => null)) as { current?: string; message?: string } | null;
    if (put.status !== 409 || !answer?.current || attempt >= 3) {
      throw new Problem(answer?.message ?? noAnswer("Your server", put.status));
    }
    const next = again(answer.current);
    if (next === null) return answer.current;
    document = next;
  }
}

/// Ends a session that unlocked nothing, so the home keeps no session for
/// a device it never lists; or this device's own, by what it `ordered`.
function signOut(token: string, ordered?: Ordered | null): Promise<void> {
  return authed(token, "POST", "/v1/account/sign-out", ordered ?? undefined).then(
    (r) => {
      // Refused: it had ended already, as a removed device's does.
      if (!r.ok && r.status !== 401) console.warn(`signing out an unused session answered ${r.status}; it lapses after 30 days`);
    },
    (e: unknown) => console.warn("signing out an unused session failed; it lapses after 30 days", e),
  );
}

// -- Linking a device ---------------------------------------------------------

/// A link under way on this device: as the new device (`new`), with its
/// one-time key, or as the signed-in device (`signedIn`), with what the new
/// device's link shows of its key, this device's own one-time key, and `peer`,
/// what the new device sent since: its one-time key and its device's.
type Linking =
  | { role: "new"; id: string; secret: string; public: string; signedIn: string | null; ended: boolean }
  | { role: "signedIn"; id: string; shown: string; peer: { key: string; deviceKey: string } | null; secret: string; public: string; tries: number; ended: boolean };
let linking: Linking | null = null;

/// Wrong codes allowed before a link ends. Whoever swapped keys has a 1 in
/// 1,000,000 chance that the one shown is right (core `link`).
const LINK_TRIES = 3;
const LINK_GONE = "This link has expired or was used. Start again on the new device. If it doesn't work, update Moose on the other device first.";
const LINK_GONE_CODE = "LINK_GONE";

function linkEnded(link: Linking) {
  if (link.ended || linking !== link) throw new Problem("Linking was cancelled.");
}

/// Stores relay message `slot`.
async function relayPut(link: Linking, slot: number, data: string) {
  linkEnded(link);
  let response: Response;
  try {
    response = await fetch(`/v1/link/${link.id}/${slot}`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ data }),
      ...limitOf("/v1/link"),
    });
  } catch {
    throw new Problem(NOT_REACHED);
  }
  if (response.status === 404 || response.status === 409) throw new Problem(LINK_GONE, LINK_GONE_CODE);
  if (!response.ok) throw new Problem(noAnswer("Your server", response.status, "Start again on the new device."));
}

/// How long the relay is given to answer: it says after 30 seconds that
/// nothing came.
const RELAY_TIMEOUT_MS = 45_000;

/// Waits for relay message `slot`, asking again each time the relay's
/// 30-second wait ends with nothing.
async function relayGet(link: Linking, slot: number): Promise<string> {
  for (;;) {
    linkEnded(link);
    let response: Response;
    let body: string;
    const asked = Date.now();
    try {
      response = await fetch(`/v1/link/${link.id}/${slot}`, { cache: "no-store", signal: AbortSignal.timeout(RELAY_TIMEOUT_MS) });
      body = await response.text();
    } catch {
      throw new Problem(NOT_REACHED);
    }
    linkEnded(link);
    if (response.status === 204) {
      // One that doesn't wait isn't asked without a pause.
      await new Promise((resolve) => setTimeout(resolve, asked + 1000 - Date.now()));
      continue;
    }
    if (response.status === 404) throw new Problem(LINK_GONE);
    if (!response.ok) throw new Problem(noAnswer("Your server", response.status, "Start again on the new device."));
    return (JSON.parse(body) as { data: string }).data;
  }
}

/// The link a new device shows: `https://{home}/link#{id}.{shown}`.
function parseLink(text: string): { host: string; id: string; shown: string } | null {
  try {
    const url = new URL(splitDoor(text.trim()).url);
    const [id, shown, extra] = url.hash.slice(1).split(".");
    if (url.pathname !== "/link" || !id || !shown || extra !== undefined) return null;
    if (!/^[A-Za-z0-9_-]{22}$/.test(id) || !/^[A-Za-z0-9_-]{43}$/.test(shown)) return null;
    return { host: url.host, id, shown };
  } catch {
    return null;
  }
}

/// As the new device: makes a relay and a one-time key, and returns the
/// link to open on a signed-in device, with its QR code.
async function linkStart(): Promise<{ link: string; qr: string }> {
  if (linking) linking.ended = true;
  linking = null;
  const { id } = await api<{ id: string }>("/v1/link", {});
  const key = JSON.parse(link_key()) as { secret: string; public: string };
  linking = { role: "new", id, secret: key.secret, public: key.public, signedIn: null, ended: false };
  const link = linkFor(`${location.protocol}//${location.host}/link#${id}.${link_shown(key.public)}`);
  return { link, qr: qr_svg(link) };
}

/// As the new device: waits for the signed-in device's key, sends this
/// device's keys sealed to it, and returns the code to type there. Not
/// before: until then the link alone tells of this one's key.
async function linkCode(): Promise<{ code: string }> {
  const link = linking;
  // Under one key only one code is ever shown.
  if (link?.role !== "new" || link.signedIn) throw new Problem("Start linking again.");
  const signedIn = await relayGet(link, 1);
  if (link.signedIn || !/^[A-Za-z0-9_-]{43}$/.test(signedIn)) throw new Problem(LINK_GONE);
  link.signedIn = signedIn;
  // The home makes such a session only for a device it doesn't list, so one
  // that kept its account asks under a key made for this, and names its own
  // once it has the session (`linkAgain`).
  const { deviceKey } = saved ? (JSON.parse(new_device()) as { deviceKey: string }) : await pendingDevice();
  await relayPut(link, 2, link_seal_to_signed_in(signedIn, link.public, JSON.stringify({ deviceKey })));
  return { code: link_code(link.public, signedIn) };
}

/// The address a linked account signs in as.
function linkedAddress(account: LinkedAccount): { address: string } {
  return { address: `${account.name}@${location.host}` };
}

/// As the new device: waits for the account the signed-in device sends
/// once the code matched, and keeps it for the person to confirm: anyone
/// who saw this device's link could answer it with an account of theirs.
async function linkFinish(): Promise<{ address: string }> {
  const link = linking;
  if (link?.role !== "new" || !link.signedIn) throw new Problem("Start linking again.");
  const sealed = await relayGet(link, 3);
  let account: LinkedAccount;
  try {
    account = JSON.parse(link_open_as_new_device(link.secret, sealed)) as LinkedAccount;
  } catch {
    throw new Problem(LINK_GONE);
  }
  linking = null;
  // The name shown is the home's, for the session sent: the sender's own
  // `name` could be any text, made to look like the person's.
  const me = await authed(account.token, "GET", "/v1/account/me");
  if (me.status === 401) throw new Problem(LINK_GONE);
  if (!me.ok) throw new Problem(noAnswer("Your server", me.status, "Start again on the new device."));
  account.name = ((await me.json()) as { name: string }).name;
  if (saved) {
    await onlyOwn(account);
    if (sentAgain) void signOut(sentAgain.token);
    sentAgain = account;
    return linkedAddress(account);
  }
  const device = await pendingDevice();
  if (device.linked) void signOut(device.linked.token);
  device.linked = account;
  await keepPending();
  return linkedAddress(account);
}

/// As the new device: the account a link sent that is still to be signed
/// in to, as after a sign-in whose answer was lost.
async function linkKept(): Promise<{ address: string } | null> {
  if (saved) return sentAgain && linkedAddress(sentAgain);
  signInDevice ??= (await store?.loadSigningIn<PendingDevice>()) ?? null;
  return signInDevice?.linked ? linkedAddress(signInDevice.linked) : null;
}

/// As the new device: signs in to the account a link sent, once the
/// person confirmed it. A failure keeps it, so trying again finishes.
/// `address`: the account they confirmed. An older link may have been
/// answered since, by whoever saw it.
async function linkUse(address: string, inviteCode?: string) {
  if (saved) return linkAgain(address);
  const device = await pendingDevice();
  const account = device.linked;
  if (!account || linkedAddress(account).address !== address) throw new Problem("Start linking again.", account ? "LINK_ENDED" : undefined);
  const listed = await authed(account.token, "GET", "/v1/account/vault");
  if (listed.status === 401) {
    if (device.certificate) {
      // The home may list this device's key, or have removed it: either
      // way a new link must bring a new key.
      signInDevice = null;
      await store?.saveSigningIn(null);
    } else {
      device.linked = null;
      await keepPending();
    }
    throw new Problem("That sign-in has ended. Show a new link and link this device again.", "LINK_ENDED");
  }
  if (!listed.ok) throw new Problem(await refusalOf(listed, "Your server"));
  const items = ((await listed.json()) as { items: VaultItem[] }).items;
  await signInWith({ token: account.token, name: account.name }, device, account.vaultKey, items, { inviteCode, seen: account.vaultSeen });
}

/// As a device that kept its account and is signed out of it: signs in to it
/// again with what a link sent, keeping everything it has.
async function linkAgain(address: string) {
  const account = sentAgain;
  if (!saved || !account || linkedAddress(account).address !== address) throw new Problem("Start linking again.");
  const listed = await authed(account.token, "GET", "/v1/account/vault");
  if (listed.status === 401) {
    sentAgain = null;
    throw new Problem("That sign-in has ended. Show a new link and link this device again.", "LINK_ENDED");
  }
  if (!listed.ok) throw new Problem(await refusalOf(listed, "Your server"));
  // The vault key is the other device's word: taken only where it opens this
  // very account's vault.
  const { identitySeed, deviceSeed } = keysOf(saved);
  const kept = ((await listed.json()) as { items: VaultItem[] }).items.find((i) => i.item === "identity");
  let opens = false;
  try {
    const held = JSON.parse(new TextDecoder().decode(vault_open(account.vaultKey, "identity", kept!.ciphertext))) as { identitySeed: string };
    opens = held.identitySeed === identitySeed;
  } catch {
    // It doesn't.
  }
  if (!opens) {
    void signOut(account.token);
    sentAgain = null;
    throw new Problem("What your other device sent doesn't open your account. Show a new link and link this device again.", "LINK_ENDED");
  }
  const named = await authed(account.token, "PUT", "/v1/account/session", { device_key: public_key_of(deviceSeed) });
  // Refused where this device was taken off the account, which it then hears
  // of as it signs in.
  if (!named.ok && named.status !== 400) throw new Problem(await refusalOf(named, "Your server"));
  sentAgain = null;
  saved.vaultKey = account.vaultKey;
  await signedInAgain(account.token, account.name);
}

/// As the new device: refuses the account a link sent.
async function linkDecline() {
  if (saved) {
    if (sentAgain) void signOut(sentAgain.token);
    sentAgain = null;
    return;
  }
  const device = await pendingDevice();
  if (!device.linked) return;
  void signOut(device.linked.token);
  device.linked = null;
  await keepPending();
}

/// As the signed-in device: takes the new device's link and sends this
/// device's one-time key; answers the address the new device will sign
/// in as.
async function linkAccept(text: string): Promise<{ address: string }> {
  if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device to link another.");
  const parsed = parseLink(text);
  if (!parsed) throw new Problem(`That isn't a link from "Use a signed-in device". They look like ${location.protocol}//${location.host}/link#…`);
  if (parsed.host !== location.host) {
    throw new Problem(
      `That link signs in at ${parsed.host}, but your account is at ${location.host}. On the new device, open Moose at ${location.host} and choose "Use a signed-in device" there.`,
    );
  }
  if (linking) linking.ended = true;
  const key = JSON.parse(link_key()) as { secret: string; public: string };
  const link: Linking = {
    role: "signedIn",
    id: parsed.id,
    shown: parsed.shown,
    peer: null,
    secret: key.secret,
    public: key.public,
    tries: 0,
    ended: false,
  };
  linking = link;
  await relayPut(link, 1, key.public);
  return { address: `${homeName(saved)}@${location.host}` };
}

/// As a browser that is signed in to nothing: takes the link of an app, which
/// can't use passkeys, to sign it in with one here.
async function linkOpen(text: string) {
  const parsed = parseLink(text);
  if (!parsed || parsed.host !== location.host) throw new Problem(LINK_GONE, LINK_GONE_CODE);
  if (linking) linking.ended = true;
  const key = JSON.parse(link_key()) as { secret: string; public: string };
  const link: Linking = { role: "signedIn", id: parsed.id, shown: parsed.shown, peer: null, secret: key.secret, public: key.public, tries: 0, ended: false };
  linking = link;
  await relayPut(link, 1, key.public);
}

/// As that browser: signs the app in to the account of the passkey used,
/// once the code typed from the app's screen matches. The sign-in names the
/// app's device, and nothing of it stays here.
async function linkByPasskey(code: string, ceremony: string, passkey: { credential: unknown; prfOutput: string | null; credentialId: string }) {
  const link = linking;
  if (link?.role !== "signedIn") throw new Problem(LINK_GONE, "LINK_ENDED");
  const deviceKey = await deviceLinked(link, code);
  const session = await api<{ token: string; name: string }>("/v1/account/passkey/login/finish", {
    ceremony,
    credential: passkey.credential,
    device_key: deviceKey,
  });
  const name = await passkeyWrapItem(passkey.credentialId);
  let vaultKey: string;
  try {
    const wrapped = (await vaultItems(session.token)).find((i) => i.item === name);
    vaultKey = unwrap_for_passkey(wrapped!.ciphertext, passkey.prfOutput!, passkey.credentialId);
  } catch {
    void signOut(session.token);
    throw new Problem("This browser can't unlock your account with this passkey. Try one that can, such as Chrome.");
  }
  await sendLinked(link, { token: session.token, name: session.name, vaultKey });
}

/// The key of the device that shows the link. Refuses `code` unless it is the
/// one that device shows.
async function deviceLinked(link: Extract<Linking, { role: "signedIn" }>, code: string): Promise<string> {
  if (!link.peer) {
    const sealed = await relayGet(link, 2);
    try {
      const { key, text } = JSON.parse(link_open_as_signed_in(link.secret, link.shown, sealed)) as { key: string; text: string };
      link.peer = { key, deviceKey: (JSON.parse(text) as { deviceKey: string }).deviceKey };
    } catch {
      link.ended = true;
      linking = null;
      throw new Problem(LINK_GONE, "LINK_ENDED");
    }
  }
  if (code.replace(/\s/g, "") === link_code(link.peer.key, link.public)) return link.peer.deviceKey;
  link.tries += 1;
  if (link.tries >= LINK_TRIES) {
    link.ended = true;
    linking = null;
    throw new Problem("That code doesn't match either. Nothing was sent; start again on the new device.", "LINK_ENDED");
  }
  throw new Problem("That code doesn't match the one on your other device. Check it and type it again.");
}

/// Sends the new device its account, sealed to its one-time key.
async function sendLinked(link: Extract<Linking, { role: "signedIn" }>, account: LinkedAccount) {
  try {
    await relayPut(link, 3, link_seal_to_new_device(link.peer!.key, JSON.stringify(account)));
  } catch (e) {
    // The relay surely kept nothing: end the session no one received. On
    // any other failure it may have, so the session stays for the new
    // device.
    if (e instanceof Problem && e.code === LINK_GONE_CODE) void signOut(account.token);
    throw e;
  }
  linking = null;
}

/// As the signed-in device: checks the code typed from the new device's
/// screen and, when it matches, sends the new device this account: a
/// session naming it and the vault key, sealed to its one-time key.
async function linkConfirm(code: string) {
  const link = linking;
  if (link?.role !== "signedIn") throw new Problem("Open the new device's link again.");
  if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device to link another.");
  const deviceKey = await deviceLinked(link, code);
  const seen = await vaultSeen();
  await proveSession();
  const ordered = await signInsHere.order("link", deviceKey);
  if (!saved?.token) throw new Problem("Sign in again on this device to link another.");
  const minted = await authed(saved.token, "POST", "/v1/account/sessions", { device_key: deviceKey, ...ordered });
  await refusal(minted);
  const session = (await minted.json()) as { token: string; name: string };
  await sendLinked(link, { token: session.token, name: session.name, vaultKey: saved.vaultKey!, vaultSeen: seen });
}

/// The device a sign-in is for: the one that kept its account here, or else
/// a new one (null).
async function signingIn(): Promise<{ deviceKey: string; pending: PendingDevice | null }> {
  if (saved) return { deviceKey: public_key_of(keysOf(saved).deviceSeed), pending: null };
  const pending = await pendingDevice();
  return { deviceKey: pending.deviceKey, pending };
}

/// Signs in to the account `name` here by its password, for the device `of`
/// gives, asked once the password is known to be right, or for none.
async function signInByPassword(name: string, password: string, of?: (name: string) => ReturnType<typeof signingIn>) {
  const login = new PasswordLogin(password);
  try {
    const started = await api<{ ceremony: string; response: string }>("/v1/account/password/login/start", { name, request: login.request });
    let finished: { finalization: string; exportKey: string };
    try {
      finished = JSON.parse(login.finish(password, started.response)) as typeof finished;
    } catch {
      throw new Problem("That name and password don't match an account here.", NO_MATCH);
    }
    const device = await of?.(name);
    const session = await api<{ token: string; name: string }>("/v1/account/password/login/finish", {
      ceremony: started.ceremony,
      finalization: finished.finalization,
      ...(device ? { device_key: device.deviceKey } : {}),
    });
    return { session, exportKey: finished.exportKey, device };
  } finally {
    login.free();
  }
}

/// Ends a sign-in for `device`, once its session and vault key are at hand.
async function signedInBy(
  session: { token: string; name: string },
  device: { pending: PendingDevice | null },
  vaultKey: string,
  items: VaultItem[],
  how: SignInWays,
) {
  if (device.pending) return signInWith(session, device.pending, vaultKey, items, how);
  await onlyOwn(session);
  if (!saved) return;
  if (how.cameBack) saved.cameBack = how.cameBack;
  if (how.known) delete saved.accountUnsure;
  saved.vaultKey = vaultKey;
  await signedInAgain(session.token, session.name);
}

/// Ends `session` and throws, unless it is of the account this device kept.
async function onlyOwn(session: { token: string; name: string }) {
  const here = await accountHere(session.name);
  if (here) return;
  void signOut(session.token);
  throw new Problem(
    here === null
      ? "Can't reach your server. Check your connection and try again."
      : "That's another account than the one on this device.",
  );
}

/// A sign-in stopped before this device joined the account, as its home
/// didn't give all of the vault.
let stopped: { session: { token: string; name: string }; device: PendingDevice; vaultKey: string; how: SignInWays } | null = null;

interface SignInWays {
  inviteCode?: string;
  /// What the device that linked this one saw of the vault.
  seen?: VaultSeen;
  /// Whatever the home left out.
  anyway?: boolean;
  /// The person gave the account's password here.
  byPassword?: true;
  /// The recovery key that friends gave back, and the account it is of.
  cameBack?: Saved["cameBack"];
  /// The recovery key itself, or friends, showed whose account it is.
  known?: boolean;
}

/// Goes on with the sign-in that was stopped, after reading the vault again.
async function signInGoOn(anyway: boolean) {
  if (!stopped) throw new Problem("Start again: the sign-in was interrupted.");
  const { session, device, vaultKey, how } = stopped;
  await signInWith(session, device, vaultKey, await vaultItems(session.token), { ...how, anyway });
}

/// Gives up the sign-in that was stopped. One by linking stays offered.
function signInStop() {
  if (stopped && stopped.session.token !== stopped.device.linked?.token) void signOut(stopped.session.token);
  stopped = null;
}

/// Finishes signing this browser in to an account, once its session and
/// vault key are at hand: reads the identity from the vault, adds this
/// device to the home's newest document (applying it again on top of
/// another device's change), and starts from the saved list.
async function signInWith(
  session: { token: string; name: string },
  device: PendingDevice,
  vaultKey: string,
  items: VaultItem[],
  how: SignInWays,
) {
  const { inviteCode, seen, anyway, byPassword, cameBack, known } = how;
  const open = (item: string, ciphertext: string) => new TextDecoder().decode(vault_open(vaultKey, item, ciphertext));
  /// What `item` holds; null where the home left it out, or gave something
  /// that doesn't open.
  const held = <T>(item: string): T | null => {
    try {
      return JSON.parse(open(item, items.find((i) => i.item === item)!.ciphertext)) as T;
    } catch {
      return null;
    }
  };
  const kept = held<{ identitySeed: string; document: string; changedAt?: number } & Pick<Saved, "cameFrom">>("identity");
  if (!kept) throw new Problem("This account has no identity saved. Sign in on the device that made it.");
  const newest = await homeDocument(session.name);
  let current = newest ?? kept.document;
  if (cameBack && info(current).identity !== cameBack.identity) throw new Problem(OTHER_ACCOUNT);
  const pending = device;
  if (!anyway) {
    const { version, devices } = info(current);
    // Whether the document is as new as the saved lists shows only in the
    // home's own.
    const me = newest ? { device: device.deviceKey, version, devices: devices.map((d) => d.device) } : null;
    const older = olderIn(listingOf(items, open, seen ?? { of: "", n: 0, items: {} }, me));
    if (older.length > 0) {
      if (stopped?.session.token !== session.token) signInStop();
      stopped = { session, device, vaultKey, how };
      throw new Problem(listsMissing(older), LISTS_OLDER);
    }
  }
  // The account moved elsewhere and is signing in at its old home: a
  // move back, which makes this home its home again.
  const address = `${session.name}@${location.hostname}`;
  if (info(current).address !== address) {
    const seed = kept.identitySeed;
    current = await storeDocument(session.token, with_address(seed, current, address), (newest) =>
      info(newest).address === address ? null : with_address(seed, newest, address),
    );
  }
  if (pending.certified !== null && pending.certified !== session.name) {
    // A passkey named another account than the device was certified for:
    // this session names that device, so start over with a new one.
    void signOut(session.token);
    if (pending.linked && pending.linked.token !== session.token) void signOut(pending.linked.token);
    signInDevice = null;
    await store?.saveSigningIn(null);
    throw new Problem("Sign in again: an earlier sign-in on this browser was for another account.");
  }
  const listed = (d: string) => info(d).devices.some((x) => x.device === device.deviceKey);
  await readyForAccount();
  let document: string;
  if (pending.certificate && listed(current)) {
    // An earlier attempt was stored, though its answer was lost.
    document = current;
  } else {
    if (pending.certificate) {
      document = with_device(kept.identitySeed, current, pending.certificate);
    } else {
      const added = JSON.parse(
        add_this_device(kept.identitySeed, device.deviceSeed, current, deviceLabel(), Date.now(), vaultKey, indexOf(JSON.stringify(held("index")))?.n ?? 0),
      ) as { certificate: string; document: string };
      pending.certificate = added.certificate;
      pending.certified = session.name;
      await keepPending();
      document = added.document;
    }
    // Another device may change the account meanwhile: add this one to that.
    const issued = pending.certificate;
    document = await storeDocument(session.token, document, (newest) =>
      listed(newest) ? null : with_device(kept.identitySeed, newest, issued),
    );
  }
  const certificate = pending.certificate;
  const host = location.host;
  const list = held<ListEntry[]>("servers");
  const entries = (list ?? []).filter((e) => e.server);
  const root = entries.find((e) => e.server === host)?.root;
  const profileKey = held<{ key: string }>("profile")?.key;
  const members = held<MemberEntry[]>("members");
  // Another device, which has seen newer lists than these, says so itself
  // (`lookAtStarts`): the person is asked only where there is none.
  const alone = info(document).devices.length < 2;
  const listsFrom = seen || !alone ? 0 : (indexOf(JSON.stringify(held("index")))?.at ?? 0);
  // An invite to a community hosted here that isn't its own.
  const hosted = inviteCode ? hostedJoin(host, inviteCode) : null;
  const state: Saved = {
    ...(profileKey ? { profileKey } : {}),
    home: host,
    identity: JSON.stringify({
      identitySeed: kept.identitySeed,
      deviceSeed: device.deviceSeed,
      document,
      certificate,
    }),
    servers:
      inviteCode || !list || present(entries).some((e) => e.server === host)
        ? {
            [host]: {
              snapshot: null,
              // Signed in only, to the community the list names; or, from
              // this server's invite page, joining with that invite.
              intent: JSON.stringify(inviteCode && !hosted ? joinIntent(inviteCode) : root ? { root } : {}),
              inviteLink: null,
            },
            ...(hosted && !entries.some((e) => e.server === hosted[0]) ? Object.fromEntries([hosted]) : {}),
          }
        : {},
    // Which member key this server's community takes, should the page be
    // opened again before the lists are merged.
    list: entries.filter((e) => e.server === host),
    vaultKey,
    token: session.token,
    keysChangedAt: kept.changedAt,
    ...cameFrom(kept),
    recovery: null,
    recoveryMadeAt: 0,
    ...socialDefaults(),
    // The first community opens before the lists are merged.
    ...(members ? { members: JSON.parse(merge_entries(JSON.stringify(members), "[]", ENTRY_KEY.members)) as MemberEntry[] } : {}),
    // What the other one saw, this one doesn't hold yet.
    ...(seen ? { vaultSeen: { ...seen, lacks: lacksAll(seen) } } : {}),
    ...(listsFrom ? { listsFrom } : {}),
    ...(byPassword ? { keyStore: byPassword } : {}),
    ...(cameBack ? { cameBack } : {}),
    ...(known ? {} : { accountUnsure: true }),
    // The person was told just now.
    ...(anyway ? { olderLists: { at: Date.now(), back: false, done: true }, listsAnyway: true } : {}),
  };
  await finishAccount(state, session);
  if (stopped?.session.token === session.token) stopped = null;
  else signInStop();
  // A linked account kept but not used has a session nothing will hold.
  if (signInDevice?.linked && signInDevice.linked.token !== session.token) void signOut(signInDevice.linked.token);
  signInDevice = null;
  await store?.saveSigningIn(null);
  void syncList();
  void syncVault("friends");
  void syncVault("verified");
  void syncVault("blocked");
  void syncVault("places");
  void syncVault("status");
  void syncVault("strict");
  void syncVault("helpers");
  void syncVault("conversations");
}

/// The names the account may have here of what someone typed to sign in with,
/// which may be what they are called: the likeliest first.
function namesHere(asTyped: string): string[] {
  const typed = asTyped.trim().toLowerCase();
  const at = typed.lastIndexOf("@");
  if (at >= 0 && typed.slice(at + 1) !== location.hostname) throw new Problem(`That account is on ${typed.slice(at + 1)}. Sign in there.`);
  return JSON.parse(names_meant(at < 0 ? typed : typed.slice(0, at))) as string[];
}

/// The code of a problem with a name and what was given with it: together
/// they are no account's here, whichever of the two is wrong.
const NO_MATCH = "NO_MATCH";
/// The longest wait, in seconds, for the server to take the next name.
const NEXT_NAME_WAIT_S = 10;

/// Signs in by `signIn` under what was typed, and only where that is no
/// account's, under the next name it may mean. Each is a try of its own to
/// the server, which is waited for where it asks for that.
async function underItsName<T>(asTyped: string, signIn: (name: string) => Promise<T>, names = namesHere(asTyped)): Promise<T> {
  let refused: Problem | null = null;
  for (const name of names) {
    const again = async (error: unknown) => {
      if (!refused || !(error instanceof Problem) || !error.wait || error.wait > NEXT_NAME_WAIT_S) throw error;
      await new Promise((done) => setTimeout(done, error.wait! * 1000));
      return signIn(name);
    };
    try {
      return await signIn(name).catch(again);
    } catch (error) {
      if (!(error instanceof Problem) || error.code !== NO_MATCH) throw error;
      refused = error;
    }
  }
  throw new Problem(
    `${refused!.message} If your name was taken when you joined, yours has a number at its end. Someone in your community can look it up under your name there.`,
    NO_MATCH,
  );
}

/// Signs in with the recovery key to the account whose name was typed, for
/// someone who has no other way in, and sets `password` as one. `identity`:
/// the key that the friends who gave the recovery key back know the account
/// by, as a home could have made up another of that name. `anyway`: the
/// warning that the person goes on from, where nothing shows whose it is.
async function signInRecovery(asTyped: string, recovery: string, password: string, inviteCode?: string, identity?: string, anyway?: string) {
  const problem = await passwordProblem(password, [asTyped]);
  if (problem) throw new Problem(problem);
  try {
    recovery_public(recovery);
  } catch {
    throw new Problem("That isn't a recovery key. Check it for a missing or mistyped character.");
  }
  // A device that an earlier try put on the account goes on with that name.
  const { certified } = saved ? { certified: null } : await pendingDevice();
  const names = namesHere(asTyped);
  if (certified && names.includes(certified)) names.sort((a, b) => Number(b === certified) - Number(a === certified));
  const { session, device } = await underItsName(asTyped, (name) => signInByRecovery(name, recovery), names);
  try {
    const items = await vaultItems(session.token);
    const sealed = items.find((i) => i.item === "wrap/recovery");
    let vaultKey: string;
    try {
      vaultKey = unwrap_for_recovery(sealed?.ciphertext ?? "", recovery);
    } catch {
      throw new Problem("This is your recovery key, but the server didn't store what it opens. Sign in another way.");
    }
    const own = items.find((i) => i.item === "identity");
    const held = own && (JSON.parse(new TextDecoder().decode(vault_open(vaultKey, "identity", own.ciphertext))) as { identitySeed: string });
    const given = held ? public_key_of(held.identitySeed) : null;
    if (identity && given !== identity) throw new Problem(OTHER_ACCOUNT);
    // That it opens doesn't say whose account it is. Friends do, or else
    // the key's own word. Nothing here is refused for good: whoever changed
    // that word would shut the person out.
    const doubt = identity ? null : doubtOf(saidOfAccount(items, recovery), session.name, given);
    if (doubt && doubt !== anyway) throw new Problem(doubt, UNCONFIRMED);
    await setPassword(session.token, vaultKey, password, (upload) => ({
      recovery: recovery_order(recovery, location.hostname, "password", upload, session.token),
    }));
    await signedInBy(session, device, vaultKey, items, { inviteCode, byPassword: true, known: !doubt, ...(identity ? { cameBack: { recovery, identity } } : {}) });
    await typedRecovery();
    void lockToRecovery(recovery);
  } catch (e) {
    if (!(e instanceof Problem && e.code === LISTS_OLDER)) void signOut(session.token);
    throw e;
  }
}

/// A session of the account `name` for this device, by its recovery key.
async function signInByRecovery(name: string, recovery: string) {
  const at = "/v1/account/recovery/login";
  const started = await api<{ ceremony: string; challenge: string }>(`${at}/start`, { name });
  const signature = recovery_order(recovery, location.hostname, "sign-in", started.challenge, name);
  await dropPendingUnlessFor(name);
  const device = await signingIn();
  const session = await api<{ token: string; name: string }>(`${at}/finish`, {
    ceremony: started.ceremony,
    signature,
    device_key: device.deviceKey,
  }).catch((e: unknown) => {
    throw e instanceof Problem && e.status === 401 ? new Problem("That name and recovery key don't match an account here.", NO_MATCH) : e;
  });
  return { session, device };
}

/// The account's vault items, read with a new session.
async function vaultItems(token: string): Promise<VaultItem[]> {
  const listed = await authed(token, "GET", "/v1/account/vault");
  if (!listed.ok) throw new Problem(await refusalOf(listed, "Your server", "Try signing in again in a moment."));
  return ((await listed.json()) as { items: VaultItem[] }).items;
}

const OTHER_ACCOUNT = "Your server gave another account than the one your friends know. Don't go on, and tell them.";

/// The code of a sign-in with the recovery key that nothing shows to be to
/// the key's account, which the person can go on with.
const UNCONFIRMED = "UNCONFIRMED";
const HOW_TO_BE_SURE =
  "compare safety numbers with a friend before you write anything private. Then \"Check…\" beside your recovery key, under Settings › Privacy and security, settles it for the next time.";
const UNCONFIRMED_SAYS = `Your server has nothing that shows that this is the account your recovery key was made for. If you go on, ${HOW_TO_BE_SURE}`;
const CHANGED_SAYS = `What your server keeps to show whose account this is wasn't written with your recovery key: somebody changed it. If you go on, ${HOW_TO_BE_SURE}`;
const ANOTHER_SAYS = `Your recovery key says that it was made for another account than the one your server gave. It may be a made-up one, to read what you write. Go on only if you are sure of your server, and ${HOW_TO_BE_SURE}`;

/// Why what the recovery key `said` doesn't show that the account `name`
/// here, of the identity `given`, is the key's; null where it does.
function doubtOf(said: SaidOfAccount | null | "wrong", name: string, given: string | null): string | null {
  if (said === "wrong") return CHANGED_SAYS;
  if (said?.home !== location.hostname || said.name !== name) return UNCONFIRMED_SAYS;
  return said.identity === given ? null : ANOTHER_SAYS;
}

/// Ends the mark that nothing showed whose account this is where, by what the
/// vault holds (`items`), its recovery key `recovery` says that it is this.
async function takeItsWord(items: { item: string; ciphertext: string }[], recovery: string) {
  if (!saved?.accountUnsure || !isRecoveryKey(recovery)) return;
  const { identity } = info(keysOf(saved).document);
  if (doubtOf(saidOfAccount(items, recovery), homeName(saved), identity) !== null) return;
  delete saved.accountUnsure;
  await persist();
  push();
}

/// Whether nothing shows whose account this is, now that its recovery key was
/// `typed` in.
async function askCompared(typed: string): Promise<boolean> {
  const recovery = typed.trim();
  if (!saved?.accountUnsure || !saved.token || !isRecoveryKey(recovery)) return false;
  await takeItsWord(await vaultItems(saved.token), recovery);
  return !!saved?.accountUnsure;
}

/// As `askCompared`, for what goes on without the answer: where the home
/// doesn't give the vault, or takes long, the mark stays.
const lookWhose = (typed: string): Promise<boolean> =>
  within(
    askCompared(typed).catch((error: unknown) => {
      console.warn("moose: whose account the recovery key is for wasn't read:", error);
      return false;
    }),
    HOME_TIMEOUT_MS,
    false,
  );

/// The person says that they compared safety numbers.
async function sureOfAccount(compared?: boolean) {
  if (!compared || !saved?.accountUnsure) return;
  delete saved.accountUnsure;
  await persist();
  push();
}

/// The code of a problem with what the home left out of the vault, which the
/// person can go on in spite of.
const LISTS_OLDER = "LISTS_OLDER";

/// Whether this device has its own copy of the vault's `item`.
function holdsItem(item: string): boolean {
  if (item === "profile") return !!saved?.profileKey;
  if (item === ownKey?.item) return true;
  return item === "identity" || isVaultList(item);
}

const isVaultList = (item: string) => item === "servers" || (VAULT_LISTS as string[]).includes(item);

/// What the person knows the vault's items as.
const ITEM_NAMES: Record<string, string> = {
  blocked: "blocked people",
  members: "community keys",
  friends: "friends",
  verified: "verified people",
  servers: "servers",
  conversations: "conversations",
  places: "notification choices",
  status: "your status",
  strict: "stricter choices",
  helpers: "the friends who can get you back in",
  profile: "your profile's key",
};

function itemNames(items: string[]): string {
  const known = Object.keys(ITEM_NAMES).filter((item) => items.includes(item));
  const names = known.map((item) => ITEM_NAMES[item]);
  if (items.some((item) => !(item in ITEM_NAMES))) names.push("other saved data");
  return names.join(", ");
}

/// `older` of the vault's items weren't given to a device signing in.
function listsMissing(older: string[]): string {
  // Without the index, or the document that says which devices count, any of
  // them may be.
  const devices = older.every((item) => item === "document");
  const items = older.includes("index") || devices ? ["blocked", "members", "friends"] : older.filter((item) => item !== "document");
  const risks = [
    ...(items.includes("blocked") ? ["people you blocked may reach you here"] : []),
    ...(items.includes("members") ? ["communities may learn which account is yours"] : []),
  ];
  const said = risks.length > 0 ? risks.join(", and ") : "they may be missing or out of date here";
  const what = devices
    ? "Your server didn't give your account's list of devices, or gave an older one, so this device can't tell whether your saved lists are all there."
    : `Your server didn't give all of your account's saved lists: ${itemNames(items)}.`;
  return `${what} Open Moose on a device you already use, then try again. If you go on, ${said}. If no device has them any more, you can settle that afterwards under Settings › Privacy and security.`;
}

/// `lost` of the vault's items would be gone with a change of keys.
const listsLost = (lost: string[]) =>
  `Your server didn't give all of your account's saved lists: ${itemNames(lost)}. Open Moose on another of your devices, then try again. If you go on, what's missing is gone for good.`;

// -- Making an account ------------------------------------------------------

/// 32 bytes in unpadded base64url: 43 characters, the last of which
/// leaves its two spare bits zero.
const KEY32 = /^[\w-]{42}[AEIMQUYcgkosw048]$/;

/// An invite link's secret: its code, then after a dot the community's
/// root (its founding entry's hash), which links made before roots were
/// pinned don't carry (`namesRoot`), then after another the community's
/// space at the server the link names, for a community hosted there that it
/// didn't found (none for space 0), then after another dot the key its names
/// are sealed with (`withNames`), where the app that made it held one.
function splitInvite(secret: string): {
  code: string;
  root: string | null;
  space: string | null;
  names: string | null;
} {
  const [code, root, ...more] = secret.split(".");
  const space = more[0] !== undefined && /^[1-9]\d{0,18}$/.test(more[0]) ? more.shift() : undefined;
  const [names, ...rest] = more;
  if (
    !code ||
    rest.length > 0 ||
    (root !== undefined && !KEY32.test(root)) ||
    (names !== undefined && !KEY32.test(names))
  ) {
    throw new Problem("That invite link is incomplete. Copy the whole link and try again.", "MALFORMED");
  }
  return { code, root: root ?? null, space: space ?? null, names: names ?? null };
}

/// Whether the invite `link` names its community's root: one that doesn't is
/// of use at the person's own home only (`join`), so none is shown.
function namesRoot(link: string): boolean {
  try {
    return splitInvite(new URL(link).hash.slice(1)).root !== null;
  } catch {
    return false;
  }
}

const LINK_WITHOUT_ROOT = "This link is from an old version of Moose, or its end was cut off. Ask for a new one.";

/// The saved state of a community joined at `host` by `secret`, hosted
/// there as another space than its own community's, by its key; null
/// for `host`'s own community.
function hostedJoin(host: string, secret: string): [string, SavedServer] | null {
  const { space } = splitInvite(secret);
  if (space === null) return null;
  return [
    communityKey(host, space),
    { snapshot: null, intent: JSON.stringify(joinIntent(secret)), inviteLink: null, at: { host, space } },
  ];
}

/// The invite link at `domain`'s space `space`, where the community the
/// invite `secret` is for moved, with the same code.
function movedInvite(secret: string, moved: { domain: string; space: string }): string | null {
  const host = hostFor(moved.domain);
  const { code, root, names } = splitInvite(secret);
  if (!host || !root) return null;
  return `${originOf(host)}/invite#${code}.${root}${moved.space === "0" ? "" : `.${moved.space}`}${names ? `.${names}` : ""}`;
}

/// The intent that joins with `secret`, pinned to its root when it names
/// one, offering its names key when it carries one.
function joinIntent(secret: string) {
  const { code, root, names } = splitInvite(secret);
  return { join: { inviteCode: code }, ...(root ? { root } : {}), ...(names ? { names } : {}) };
}

/// The joins that wait for a member key, by community.
const joinAsked = new Map<string, object>();
/// How long to wait before each further try at saving a new member key.
const KEY_SAVE_WAITS_MS = [1000, 3000];
/// The member keys being made, by their communities' roots.
const making = new Map<string, Promise<void>>();

/// Makes a member key for the community whose root is `root`, unless the
/// account holds one that can be replaced: kept only once the vault holds
/// it, so every device of the account takes part under the same key. While
/// the vault can't be saved to there is none, and the community isn't
/// joined: it would learn which account this is.
function makeMemberKey(root: string): Promise<void> {
  const made = making.get(root) ?? newMemberKey(root).finally(() => making.delete(root));
  making.set(root, made);
  return made;
}

async function newMemberKey(root: string) {
  // One the recovery key can't replace goes when joining again.
  const has = () => present(saved?.members ?? []).some((m) => m.root === root && !isStuck(m));
  if (!saved || has()) return;
  const signedOut = () => !saved?.token || !saved.vaultKey || signInAgain() !== null;
  const again = () => new Problem("You're signed out on this device. Sign in again, then join this community.", "JOIN_WAITED");
  if (signedOut()) throw again();
  const moved = movedTo();
  if (moved) throw new Problem(`Your account moved to ${moved.address}. Sign in there to join this community.`);
  const { home } = saved;
  const before = (saved.members ?? []).filter((m) => m.root === root);
  const { document } = keysOf(saved);
  const made = { ...JSON.parse(new_member_keys(document)), sealedTo: info(document).recovery } as Omit<MemberEntry, "root" | "addedAt">;
  const members = JSON.stringify(saved.members ?? []);
  saved.members = JSON.parse(mark_entry(members, "root", root, true, Date.now(), JSON.stringify(made))) as MemberEntry[];
  for (const wait of [...KEY_SAVE_WAITS_MS, null]) {
    if ((await syncVault("members")) && has()) return;
    if (wait === null || signedOut()) break;
    await new Promise((resolve) => setTimeout(resolve, wait));
  }
  if (saved) saved.members = [...(saved.members ?? []).filter((m) => m.root !== root), ...before];
  if (signedOut()) throw again();
  throw new Problem(
    `You haven't joined yet: your account's own server, ${serverName(home)}, didn't save a change that joining needs. Try again in a moment.`,
    "JOIN_WAITED",
  );
}

/// What admits a member's identity to an account named `name` here.
function memberProof(
  { identitySeed, document, list, members }: Pick<Handover, "identitySeed" | "document" | "list" | "members">,
  name: string,
) {
  const time = Math.floor(Date.now() / 1000);
  // Where the account took part under a member key, that key shows the
  // link to it.
  const root = list.find((e) => e.server === location.host)?.root;
  const member = root && present(members ?? []).find((m) => m.root === root);
  const memberPart = member
    ? (JSON.parse(member_move_proof(member.seed, identitySeed, document, location.hostname, name, time * 1000)) as {
        profile: string;
        signature: string;
      })
    : null;
  return {
    member_proof: {
      document,
      signature: move_proof(identitySeed, location.hostname, name, time * 1000),
      time,
      ...(memberPart ? { member_profile: memberPart.profile, member_signature: memberPart.signature } : {}),
    },
  };
}

/// What admits an account named `name` here: a move's proof is signed
/// for that name.
function admissionBody(admission: Admission, name: string) {
  if ("move" in admission) return memberProof(movingHandover(), name);
  if ("open" in admission) return { open: true };
  return "claimToken" in admission
    ? { claim_token: admission.claimToken }
    : { invite_code: splitInvite(admission.inviteCode).code };
}

/// The name a new account here starts from: for a move, the account's
/// name at its current home, so a move back finds its old account's name.
function baseName(admission: Admission, displayName: string): string {
  return "move" in admission ? info(movingHandover().document).address.split("@")[0] : displayName;
}

/// Tries `start` with the user name `from` is or suggests, then with numbered
/// variants while the name is taken: not one the person `chose`, who picks
/// another.
async function withFreeName<T>(from: string, start: (name: string) => Promise<T>, chose = false): Promise<[string, T]> {
  const first = user_name(from);
  const base = first.slice(0, 26).replace(/[._-]+$/, "");
  for (let attempt = 0; attempt < 6; attempt++) {
    const name = attempt === 0 ? first : `${base}${Math.floor(1000 + Math.random() * 9000)}`;
    try {
      return [name, await start(name)];
    } catch (error) {
      // 409 is a taken name; the same code with 403 is an invite that no
      // longer works, which no other name fixes.
      if (!(error instanceof Problem) || error.status !== 409) throw error;
      if (chose) throw new Problem(`Someone here already signs in as ${name}. Choose another name.`);
    }
  }
  throw new Problem("Couldn't find a free user name. Try a different name.");
}

interface NewIdentity {
  identitySeed: string;
  deviceSeed: string;
  recovery: string;
  document: string;
  certificate: string;
}

/// The identity, its first vault items and the saved state for a new
/// account named `name`.
function newAccount(
  displayName: string,
  name: string,
  admission: Exclude<Admission, { move: true }>,
  communityName?: string,
) {
  const host = location.host;
  const identityJson = new_identity(displayName, name, location.hostname, deviceLabel(), Date.now());
  const identity = JSON.parse(identityJson) as NewIdentity;
  const vaultKey = vault_key();
  const addedAt = Date.now();
  // Beside what is sealed: what the recovery key is for.
  const said = { item: SAID_OF_ACCOUNT, ciphertext: sayAccount(identity.recovery, identity.document, name) };
  const items = sealedVault(
    vaultKey,
    {
      identity: { identitySeed: identity.identitySeed, document: identity.document },
      // An open sign-up joins no community, so its list starts empty.
      servers: "open" in admission ? [] : [{ server: host, addedAt }],
    },
    identity,
  ).concat(said);
  let intent: unknown = {};
  let inviteLink: string | null = null;
  let setup: string | undefined;
  let hosted: [string, SavedServer] | null = null;
  if ("claimToken" in admission) {
    const code = new_invite_code();
    const found = { name: communityName || "My community", inviteCode: code };
    intent = { found: { claimToken: admission.claimToken, ...found } };
    setup = JSON.stringify({ found });
    inviteLink = `${location.origin}/invite#${code}`;
  } else if (!("open" in admission)) {
    hosted = hostedJoin(host, admission.inviteCode);
    intent = hosted ? {} : joinIntent(admission.inviteCode);
  }
  const keys = {
    identitySeed: identity.identitySeed,
    deviceSeed: identity.deviceSeed,
    document: identity.document,
    certificate: identity.certificate,
  };
  const state: Saved = {
    home: host,
    identity: JSON.stringify(keys),
    // Without a community, the home is only signed in to, for the inbox
    // and the conversations it hosts, and has no tab of its own.
    servers:
      "open" in admission
        ? {}
        : {
            [host]: {
              snapshot: null,
              intent: JSON.stringify(intent),
              inviteLink,
              ...("claimToken" in admission ? { callCheck: true, setup } : {}),
            },
            ...(hosted ? Object.fromEntries([hosted]) : {}),
          },
    list: "open" in admission ? [] : [{ server: host, addedAt }, ...(hosted ? [{ server: hosted[0], addedAt }] : [])],
    vaultKey,
    token: null,
    recovery: identity.recovery,
    recoveryMadeAt: Date.now(),
    wrote: false,
    ...socialDefaults(),
  };
  return { identity, vaultKey, items, state };
}

// -- Profiles ----------------------------------------------------------------

/// Every profile is sealed padded to this size, so its length tells the
/// server nothing of what it holds.
const PROFILE_PADDED = 48 * 1024;
/// A profile is read again after this long, when it is still wanted.
const PROFILE_FRESH_MS = 10 * 60_000;
/// How long after one reading a new key has a profile read again.
const PROFILE_AGAIN_MS = 60_000;
/// How long the first of several profiles read waits for the others.
const PROFILES_TOGETHER_MS = 100;
/// People whose profile keys are kept at most; past it, the oldest go.
const PROFILE_KEYS_KEPT = 5000;

/// Profiles read and opened (null: none, or it didn't open), by address.
const profiles = new Map<string, { at: number; profile: Profile | null }>();
const profileReads = new Set<string>();

/// What a profile is sealed for: the address it belongs to, so one
/// account's sealed profile never opens as another's.
function profileLabel(address: string): string {
  return `profile ${address}`;
}

function sealProfile(key: string, address: string, profile: Profile): Uint8Array {
  const body = new TextEncoder().encode(
    JSON.stringify({
      status: profile.status,
      about: profile.about,
      picture: profile.picture ? b64(profile.picture) : null,
      pictureType: profile.picture ? profile.pictureType : null,
    }),
  );
  if (body.length > PROFILE_PADDED) throw new Problem("This profile is too large. Use a smaller picture.");
  const padded = new Uint8Array(PROFILE_PADDED);
  padded.set(body);
  return unb64(vault_seal(key, profileLabel(address), padded));
}

/// A sealed profile opened with `key`, keeping only what the app shows:
/// text within its limits and a picture of an allowed type and size.
function openProfile(key: string, address: string, sealed: Uint8Array): Profile | null {
  let opened: Uint8Array;
  try {
    opened = vault_open(key, profileLabel(address), b64(sealed));
  } catch {
    return null;
  }
  let end = opened.length;
  while (end > 0 && opened[end - 1] === 0) end--;
  let parsed: { status?: unknown; about?: unknown; picture?: unknown; pictureType?: unknown };
  try {
    parsed = JSON.parse(new TextDecoder().decode(opened.subarray(0, end))) as typeof parsed;
  } catch {
    return null;
  }
  const text = (value: unknown, max: number) => (typeof value === "string" ? value.slice(0, max) : "");
  let picture: Uint8Array | null = null;
  let pictureType: string | null = null;
  if (typeof parsed.picture === "string" && PROFILE_PICTURE_TYPES.includes(parsed.pictureType as string)) {
    try {
      const bytes = unb64(parsed.picture);
      if (bytes.length <= PROFILE_PICTURE_MAX) {
        picture = bytes;
        pictureType = parsed.pictureType as string;
      }
    } catch {
      // Not base64: no picture.
    }
  }
  return {
    status: text(parsed.status, PROFILE_STATUS_MAX),
    about: text(parsed.about, PROFILE_ABOUT_MAX),
    picture,
    pictureType,
  };
}

/// The key that opens `address`'s profile: this account's own, or one
/// their messages carried.
function profileKeyOf(address: string): string | null {
  if (!saved) return null;
  if (address === addressOf(saved)) return saved.profileKey ?? null;
  return saved.profileKeys?.[address] ?? null;
}

/// Keeps the profile key a message from `identity` (hex), who says to have
/// `address`, carried, once that address's home says so too: anyone may claim
/// another's. Their profile is read again when the key is new, though not
/// for each of many keys in a row.
async function learnProfileKey(address: string, identity: string, key: string) {
  const news = () => saved && address !== info(keysOf(saved).document).address && saved.profileKeys?.[address] !== key;
  const who = b64OfHex(identity);
  if (!who || !news() || !(await verified(address, who)) || !saved || !news()) return;
  const keys = (saved.profileKeys ??= {});
  delete keys[address];
  keys[address] = key;
  const addresses = Object.keys(keys);
  for (const old of addresses.slice(0, Math.max(0, addresses.length - PROFILE_KEYS_KEPT))) delete keys[old];
  void persist();
  const read = profiles.get(address);
  if (read && Date.now() - read.at < PROFILE_AGAIN_MS) {
    // Due once that long has passed.
    profiles.set(address, { at: read.at - PROFILE_FRESH_MS + PROFILE_AGAIN_MS, profile: null });
    return;
  }
  profiles.delete(address);
  void readProfile(address);
}

/// Reads the profiles of the people shown (this account, friends, the
/// members of `view` and of the open conversation) that aren't fresh.
function wantProfiles(view: View | null) {
  if (!saved) return;
  const wanted = new Set<string>([info(keysOf(saved).document).address]);
  for (const f of present(saved.friends)) wanted.add(f.address);
  for (const m of view?.community?.members ?? []) wanted.add(m.address);
  const open = selected ? findSpace(selected) : null;
  for (const m of open?.screen.view?.community?.members ?? []) wanted.add(m.address);
  const now = Date.now();
  for (const address of wanted) {
    const known = profiles.get(address);
    if (known && now - known.at < PROFILE_FRESH_MS) continue;
    if (profileKeyOf(address)) void readProfile(address);
  }
}

async function readProfile(address: string) {
  const key = profileKeyOf(address);
  if (!key || profileReads.has(address)) return;
  const at = address.lastIndexOf("@");
  const domain = domainOf(address);
  if (at <= 0 || !domain) return;
  if ((unreachable.get(domain) ?? 0) > Date.now()) return;
  profileReads.add(address);
  const before = profiles.get(address);
  try {
    const response = await published(domain, "profile", address.slice(0, at));
    if (!response || (response.status >= 500 && domain !== serverName(saved!.home))) {
      unreachable.set(domain, Date.now() + ASK_AGAIN_MS);
      return;
    }
    if (response.status !== 200 && response.status !== 404) return;
    const profile =
      response.status === 200 ? openProfile(key, address, new Uint8Array(await response.arrayBuffer())) : null;
    // Saved, or its key replaced, since this was asked: the answer is older.
    if (profiles.get(address) !== before) return;
    profiles.set(address, { at: Date.now(), profile });
    profilesCome();
  } catch {
    // Unreachable for now: asked again when next wanted.
  } finally {
    profileReads.delete(address);
  }
}

/// Tells the page of the profiles read lately, all in one go: a large
/// community has a thousand, each push holds every one of them with its
/// picture, and the page draws all their places again for each.
let comingProfiles: ReturnType<typeof setTimeout> | null = null;
function profilesCome() {
  comingProfiles ??= setTimeout(() => {
    comingProfiles = null;
    if (saved) pushProfiles();
  }, PROFILES_TOGETHER_MS);
}

function pushProfiles() {
  const shown: Record<string, Profile> = {};
  const hidden = new Set(
    blocked().size === 0
      ? []
      : [
          ...present(saved!.blocked).map((e) => e.address),
          ...[...allConns(), ...allSpaces()]
            .flatMap((k) => k.screen.view?.community?.members ?? [])
            .filter((m) => blocked().has(m.id))
            .map((m) => m.address),
        ],
  );
  for (const [address, { profile }] of profiles) if (profile && !hidden.has(address)) shown[address] = profile;
  postMessage({ type: "profiles", profiles: shown } satisfies Push);
}

/// This account's profile key, from this device or the vault; made and
/// saved to the vault when `make` and the account has none yet.
async function ownProfileKey(make: boolean): Promise<string | null> {
  if (!saved) return null;
  if (saved.profileKey) return saved.profileKey;
  if (!saved.vaultKey || !saved.token) return null;
  const { vaultKey } = saved;
  const read = async () => {
    const listing = await vault.list();
    if (!listing) throw new Problem("Your server didn't give your profile's key. Try again in a moment.");
    const item = listing.counts.has("profile") && listing.items.find((i) => i.item === "profile");
    return { listing, text: item && new TextDecoder().decode(vault_open(vaultKey, "profile", item.ciphertext)) };
  };
  let { listing, text } = await read();
  if (!text && make) {
    // A second key would hide the profile from those who hold the first.
    if (olderIn(listing).some((item) => item === "profile" || item === "index")) {
      throw new Problem("Your server didn't give your profile's key, which it should have. Try again in a moment.");
    }
    // Where another device made one first, that is used.
    await vault.make("profile", JSON.stringify({ key: vault_key() }));
    ({ text } = await read());
    if (!text) throw new Problem("Your server didn't keep your profile's key. Try again in a moment.");
  }
  if (text) setProfileKey((JSON.parse(text) as { key: string }).key);
  await persist();
  return saved.profileKey ?? null;
}

function setProfileKey(key: string) {
  if (!saved) return;
  saved.profileKey = key;
  for (const c of allConns()) {
    c.session?.set_profile_key(key);
    for (const s of c.spaces.values()) s.session?.set_profile_key(key);
  }
}

/// Saves this account's profile, sealed, at its home, and its display
/// name in its identity document.
async function saveProfile(request: Extract<Request, { op: "saveProfile" }>) {
  if (!saved?.token) throw new Problem("Sign in again on this device to change your profile.");
  const status = request.status.trim();
  const about = request.about.trim();
  if (status.length > PROFILE_STATUS_MAX) throw new Problem(`A status has at most ${PROFILE_STATUS_MAX} characters.`);
  if (about.length > PROFILE_ABOUT_MAX) throw new Problem(`A description has at most ${PROFILE_ABOUT_MAX} characters.`);
  const picture = request.picture;
  if (picture && (picture.length > PROFILE_PICTURE_MAX || !PROFILE_PICTURE_TYPES.includes(request.pictureType ?? ""))) {
    throw new Problem("Use a smaller picture.");
  }
  const keys = keysOf(saved);
  const displayName = request.displayName.trim();
  if (displayName !== info(keys.document).displayName) {
    const rename = (current: string) =>
      info(current).displayName === displayName ? null : with_display_name(keys.identitySeed, current, displayName);
    const current = (await homeDocument(homeName(saved))) ?? keys.document;
    const first = rename(current);
    await adopt(first === null ? current : await storeDocument(saved.token, first, rename));
  }
  // A newer profile replaces one a move handed over and hasn't stored yet.
  if (saved.profileToMove) {
    delete saved.profileToMove;
    await persist();
  }
  await storeProfile({ status, about, picture, pictureType: picture ? request.pictureType : null });
  push();
}

/// Stores the profile a move handed over at the new home, once.
async function moveProfile() {
  const kept = saved?.profileToMove;
  if (!kept || !saved) return;
  try {
    // One the new home already holds (saved on another device since) is
    // newer: the handed-over one goes.
    const held = await fetch(`/.well-known/moose/profile/${encodeURIComponent(homeName(saved))}`, {
      cache: "no-store",
    });
    if (held.status !== 200 && held.status !== 404) throw new Error(`reading the profile answered ${held.status}`);
    if (held.status === 404 && saved?.profileToMove === kept) {
      await storeProfile({ ...kept, picture: kept.picture ? unb64(kept.picture) : null });
    }
  } catch (error) {
    console.warn("moose: the profile didn't move yet:", error);
    return;
  }
  if (saved?.profileToMove === kept) {
    delete saved.profileToMove;
    await persist();
  }
}

/// Seals `profile` for this account's address and stores it at its home.
async function storeProfile(profile: Profile) {
  const key = await ownProfileKey(true);
  if (!key || !saved?.token) throw new Problem("Sign in again on this device to change your profile.");
  const address = info(keysOf(saved).document).address;
  const response = await authed(saved.token, "PUT", "/v1/account/profile", sealProfile(key, address, profile));
  if (!response.ok) throw new Problem(await refusalOf(response, "Your server"));
  profiles.set(address, { at: Date.now(), profile });
  pushProfiles();
}

// -- Recovery key --------------------------------------------------------------

/// The recovery key this device made and nobody has saved, while it is kept.
function unsavedRecovery(): string | null {
  return saved?.recovery && Date.now() - saved.recoveryMadeAt <= RECOVERY_KEPT_MS ? saved.recovery : null;
}

/// The copies of it that only the account's sign-in opens, as last read, and
/// whether a sign-in the account has opens one (null: not known yet).
let copies: RecoveryCopy[] = [];
let copiesOpen: boolean | null = null;

/// Whether a copy here is seen to open by the account's password.
const passwordCopied = () => copiesOpen === true && copies.some((c) => c.by.startsWith("wrap/password"));

/// The sign-in given last here.
let signedWith: { key: SignInKey; at: number } | null = null;

/// Holds `key`, the sign-in just given, for GIVEN_MS.
function holdSignIn(key: SignInKey) {
  const held = { key, at: Date.now() };
  signedWith = held;
  setTimeout(() => {
    if (signedWith === held) signedWith = null;
  }, GIVEN_MS);
}

/// What this device has or knows of the account's recovery key.
function recoveryState(): Screen["recoveryState"] {
  if (unsavedRecovery()) return "plain";
  if (copies.length > 0 && copiesOpen !== false) return "copy";
  const says = recoverySays();
  if (says === "held") return "held";
  // They may have it, or have typed what this device showed.
  if (says === "typed") return "unknown";
  if (copies.length > 0) return "shut";
  return saved?.recovery || copyEnded() ? "gone" : (says ?? "unknown");
}

/// That the last copy of the account's recovery key ended here, if it did.
function copyEnded() {
  const ended = saved?.copyEnded;
  return ended && ended.of === info(keysOf(saved!).document).recovery ? ended : null;
}

/// Notes that the last copy ended, unless that is known.
function copyEnds(told = false) {
  if (saved && (told || !copyEnded())) saved.copyEnded = { of: info(keysOf(saved).document).recovery, told };
}

function copyEndUntold(): boolean {
  return copyEnded()?.told === false && !showsRecovery() && recoverySays() !== "held";
}

/// What is known of the account's recovery key (`Saved.recoverySaid`).
function recoverySays() {
  const said = saved?.recoverySaid;
  return said && said.of === info(keysOf(saved!).document).recovery ? said.is : null;
}

/// Whether this device can show the recovery key. Typed here then, it may
/// come from here, which says nothing of whether the person keeps it.
function showsRecovery(): boolean {
  return ["plain", "copy"].includes(recoveryState());
}

/// Whether `typed` is the account's recovery key.
function isRecoveryKey(typed: string): boolean {
  try {
    return !!saved && recovery_public(typed) === info(keysOf(saved).document).recovery;
  } catch {
    // Not a key at all.
    return false;
  }
}

/// `kept`, the recovery key a copy here held, where nothing here opens to it
/// any more and nobody said that they saved it: it is to be shown once more,
/// which tells of its end.
function lastSight(kept: string | undefined): string | null {
  if (!kept || showsRecovery() || recoverySays() === "held") return null;
  copyEnds(true);
  push();
  void persist().catch(copyFailed);
  return kept;
}

const copyFailed = (error: unknown) => console.warn("moose: the copy of the recovery key:", error);

/// Changes the copies kept by `change`, one tab at a time. Those of another
/// recovery key go, all of one that was saved, and so does what another
/// account or an app that knew nothing of them left here. Fails where
/// another tab keeps it waiting.
async function changeCopies(change: (kept: RecoveryCopy[]) => RecoveryCopy[]): Promise<void> {
  const was = saved;
  const at = store;
  if (!was || !at) return;
  await navigator.locks.request("moose-recovery-copy", { signal: AbortSignal.timeout(COPIES_WAIT_MS) }, async () => {
    const kept = await at.recoveryCopies();
    const { document, deviceSeed } = keysOf(was);
    const { recovery } = info(document);
    const held = kept && (await openCopies(kept, deviceSeed));
    if (saved !== was) return;
    // An app that knows nothing of this may have made another key since.
    if (was.recoverySaid && was.recoverySaid.of !== recovery) delete was.recoverySaid;
    const next = recoverySays() === "held" ? [] : change((held ?? []).filter((c) => c.recovery === recovery));
    if (next.length === 0) {
      if (kept) await at.keepRecoveryCopies(null);
    } else if (JSON.stringify(next) !== JSON.stringify(held)) await at.keepRecoveryCopies(await sealCopies(next, deviceSeed));
    copies = next;
  });
}

/// Reads the copies, for what is shown before the home is asked of them.
async function copiesHere(): Promise<void> {
  const { document, deviceSeed } = keysOf(saved!);
  const { recovery } = info(document);
  const kept = recoverySays() === "held" ? null : await globalStore().recoveryCopies();
  copies = ((kept && (await openCopies(kept, deviceSeed))) ?? []).filter((c) => c.recovery === recovery);
}

/// The password that waits at the home: null for none, undefined where the
/// home doesn't say.
async function waitingPassword(token: string): Promise<PasswordRequest | null | undefined> {
  const response = await authed(token, "GET", "/v1/account/notices");
  if (!response.ok) return undefined;
  return ((await response.json()) as { request?: PasswordRequest | null }).request ?? null;
}

/// Reads the copies, and asks the home which sign-in the account has: the
/// one that opens with it is kept alone. Where none does, none is deleted.
async function lookAtCopies(): Promise<void> {
  await changeCopies((kept) => kept);
  push();
  const token = saved?.token;
  if (!token || copies.length === 0) return;
  // Asked first: one that counts by now is among the sign-ins then. Unknown,
  // as at a home that doesn't answer, it stands.
  const stands = askingPassword || (copies.some((c) => c.asked) && (await waitingPassword(token)) !== null);
  const now = await signInsIn(await vaultItems(token));
  const fits = (c: RecoveryCopy) => now.includes(c.by);
  await changeCopies((kept) => (kept.some(fits) ? kept.filter((c) => fits(c) || copyWaits(c, stands)) : kept));
  copiesOpen = copies.some(fits);
  const ended = copyEnded();
  if (copiesOpen) delete saved?.copyEnded;
  else if (copies.length > 0) copyEnds();
  push();
  if (copyEnded() !== ended) await persist();
}

/// The password or passkey was given here, which gave `key`: a recovery key
/// still unsaved gets a copy that this opens. `how.key`: the recovery key
/// where it isn't kept here. `how.wrapped`: the vault key as the password
/// wraps it, where the home is only about to take that; copies that open
/// with what it has now stay beside it. `how.asked`: that only counts in some
/// days. Saved meanwhile, none is made.
async function tookSignIn(key: SignInKey, how: { key?: string; wrapped?: string; asked?: boolean } = {}): Promise<void> {
  if (!how.wrapped) holdSignIn(key);
  const kept = how.key ?? unsavedRecovery();
  if (!saved?.token || !kept) return;
  try {
    const recovery = recovery_public(kept);
    if (recovery !== info(keysOf(saved).document).recovery) return;
    let by: string;
    if ("credentialId" in key) by = await passkeyWrapItem(key.credentialId);
    else {
      const wrapped = how.wrapped ?? (await vaultItems(saved.token)).find((i) => i.item === "wrap/password")?.ciphertext ?? "";
      // The home may have another password by now.
      if (unwrap_for_password(wrapped, key.exportKey) !== saved.vaultKey) return;
      by = await passwordOf(wrapped);
    }
    const copy = sealCopy(kept, recovery, by, key, how.asked);
    let made = false;
    await changeCopies(
      (was) => {
        made = !!how.key || unsavedRecovery() === kept;
        return made ? [...(how.wrapped ? was.filter((c) => c.by !== by) : []), copy] : was;
      },
    );
    if (made && !how.wrapped) copiesOpen = true;
    // That copy may be all the system's key store waited for.
    if (made) void tendKey();
  } catch (error) {
    copyFailed(error);
  }
  push();
}

/// Shows the recovery key kept here, by the sign-in given: a copy of one
/// still kept plain is made on the way.
async function openRecovery(by: { password: string } | { prfOutput: string; credentialId: string }): Promise<string> {
  const key = "password" in by ? await provePassword(by.password) : await provePasskey(by);
  const plain = unsavedRecovery();
  if (plain) {
    if (!copies.some((c) => openCopy(c, key) !== null)) throw new Problem("The copy couldn't be kept on this device. Save the key somewhere else.");
    return plain;
  }
  await lookAtCopies().catch(copyFailed);
  for (const copy of copies) {
    const opened = openCopy(copy, key);
    if (opened) return opened;
  }
  copiesOpen = false;
  push();
  throw new Problem(
    copies.length === 0
      ? "Your recovery key isn't on this device any more."
      : "This copy can't be opened any more, as your password or passkey changed since it was made.",
  );
}

/// Other tabs hear that the recovery key with this public half is saved, so
/// that none writes it back.
const recoveryChannel = new BroadcastChannel("moose-recovery");
recoveryChannel.onmessage = ({ data }: MessageEvent<string>) => {
  if (!saved || info(keysOf(saved).document).recovery !== data) return;
  dropRecovery();
  push();
  // This tab may have written it since the other one didn't.
  void persist().catch(copyFailed);
  void changeCopies(() => []).catch(copyFailed);
};

function dropRecovery() {
  copies = [];
  if (!saved) return;
  saved.recovery = null;
  saidHeld();
}

function saidHeld() {
  if (saved) saved.recoverySaid = { of: info(keysOf(saved).document).recovery, is: "held" };
}

/// The person says that they saved the recovery key: nothing of it stays.
async function recoverySaved(key: string) {
  if (!saved) return;
  // Changed since it was shown: the one they saved opens nothing any more.
  let is: string | null = null;
  try {
    is = recovery_public(key.trim());
  } catch {
    // Not a key at all.
  }
  if (is !== info(keysOf(saved).document).recovery) {
    throw new Problem("This isn't your recovery key any more: it was changed since. Close this and save the new one.");
  }
  dropRecovery();
  recoveryChannel.postMessage(info(keysOf(saved).document).recovery);
  try {
    await persist();
  } finally {
    // What another tab holds on to goes at the next start.
    await changeCopies(() => []).catch(copyFailed);
  }
  void tendKey();
}

/// The person typed the account's recovery key, so they have it, unless this
/// device could show it (`shown`): then only "I've saved it" says so.
async function typedRecovery(shown = showsRecovery()) {
  if (!saved) return;
  if (!shown) {
    if (!unsavedRecovery()) saved.recovery = null;
    saidHeld();
    await changeCopies(() => []).catch(copyFailed);
  } else if (recoverySays() !== "held") saved.recoverySaid = { of: info(keysOf(saved).document).recovery, is: "typed" };
  await persist();
  push();
}

/// The recovery key (its public signing key) this device last saw the
/// home's copy of the vault key sealed to, by its own write.
let lockedTo: string | null = null;

/// Whether the account's recovery key is known not to open `m`'s member
/// recovery key, so a key change can't replace that member key.
function isStuck(m: MemberEntry): boolean {
  return !!saved && m.sealedTo !== undefined && m.sealedTo !== info(keysOf(saved).document).recovery;
}

/// The communities with such a member key, as the person knows them.
function stuckIn(): string[] {
  const roots = new Set(present(saved?.members ?? []).filter(isStuck).map((m) => m.root));
  return present(saved?.list ?? [])
    .filter((e) => e.root && roots.has(e.root))
    .map((e) => conns.get(e.server)?.screen.view?.community?.name ?? serverName(e.server));
}

/// The communities where somebody else may be using this account's member key.
function keyTakenIn(): Screen["keyTakenIn"] {
  return [...conns.values()].flatMap(({ host, screen }) => {
    const community = screen.view?.community;
    if (!community?.keyTaken) return [];
    const m = memberOf(host);
    return [{ name: community.name || serverName(host), stays: !!m && isStuck(m) }];
  });
}

/// `list` with the member key of the community `root` changed by `change`,
/// as the newest change to it.
function withMember(list: MemberEntry[], root: string, change: Partial<MemberEntry>): MemberEntry[] {
  const { root: _root, addedAt: _added, removedAt: _removed, ...kept } = list.find((m) => m.root === root)!;
  return JSON.parse(
    mark_entry(JSON.stringify(list), "root", root, true, Date.now(), JSON.stringify({ ...kept, ...change })),
  ) as MemberEntry[];
}

/// What `sealedTo` says of one sealed to a recovery key nobody here knows.
const SEALED_TO_ANOTHER = "another";

/// Whether this device stored the vault key sealed to the recovery key the
/// account has now.
function isLocked(): boolean {
  return !!saved && !movedTo() && lockedTo === info(keysOf(saved).document).recovery;
}

/// Stores the vault key sealed to the account's recovery key as the vault
/// item `wrap/recovery`, so that key alone opens the vault. Written each
/// time without looking at what is there: an app from before this change
/// replaces the recovery key or the vault key without it, a device since
/// removed may have written anything, and only the recovery key's holder
/// could tell. Runs among the vault syncs, so a key change under way ends
/// first. Resolves whether it is stored.
///
/// Where this device has that key, or it was just `typed`, the key also says
/// which account it is for, unless the person isn't sure of that.
function lockToRecovery(typed?: string): Promise<boolean> {
  const done = vault.idle.then(() =>
    lockOnce(typed).catch((error: unknown) => {
      console.warn("moose: the vault key wasn't sealed to the recovery key:", error);
      return false;
    }),
  );
  vault.idle = done;
  return done;
}

/// The vault item in which the recovery key's holder says which account it
/// is for. An account from before there was one gets it once a device
/// that has the key at hand seals the vault to it (`lockOnce`).
const SAID_OF_ACCOUNT = "wrap/recovery/identity";

interface SaidOfAccount {
  home: string;
  name: string;
  identity: string;
  number: number;
}

/// What `items` hold of it: null where there is nothing, or another recovery
/// key's word, which was the account's before; "wrong" where nobody who
/// holds `recovery` said it.
function saidOfAccount(items: { item: string; ciphertext: string }[], recovery: string): SaidOfAccount | null | "wrong" {
  const said = items.find((i) => i.item === SAID_OF_ACCOUNT);
  if (!said) return null;
  try {
    return JSON.parse(recovery_account_read(recovery, said.ciphertext)) as SaidOfAccount | null;
  } catch {
    return "wrong";
  }
}

/// `recovery`'s word that it is for the account of `document`, at `home` as
/// `name`, after its `last` one.
function sayAccount(recovery: string, document: string, name: string, last: SaidOfAccount | null = null, home = location.hostname): string {
  return recovery_account(recovery, home, name, info(document).identity, Math.max(Date.now(), (last?.number ?? 0) + 1));
}

/// Stores that word of `recovery`'s, unless the vault as read (`items`) has
/// it. One that isn't stored is told to the person as they next sign in with
/// the key.
async function sayOnce(recovery: string, document: string, name: string, items: { item: string; version: number; ciphertext: string }[]) {
  const { identity, recovery: of } = info(document);
  if (recovery_public(recovery) !== of) return;
  const said = saidOfAccount(items, recovery);
  const last = said === "wrong" ? null : said;
  if (last?.identity === identity && last.home === location.hostname && last.name === name) return;
  const ciphertext = sayAccount(recovery, document, name, last);
  const put = await account("PUT", `/v1/account/vault/${SAID_OF_ACCOUNT}`, {
    ciphertext,
    recovery: recovery_order(recovery, location.hostname, "account", ciphertext, saved?.token ?? ""),
    version: items.find((i) => i.item === SAID_OF_ACCOUNT)?.version ?? 0,
  });
  if (!put.ok) console.warn(`moose: what the recovery key is for wasn't stored: ${put.status}`);
}

async function lockOnce(typed?: string): Promise<boolean> {
  for (let attempt = 0; attempt < 3; attempt++) {
    if (!saved?.vaultKey || !saved.token || movedTo()) return false;
    // The item's version is read before the document, so a device that
    // replaces the recovery key meanwhile, and then writes the item,
    // is never written over with the old key's.
    const listed = await account("GET", "/v1/account/vault");
    // Also where the home was set up anew while the app was open.
    if (listed.status === 401) await warnSignedOut();
    if (!listed.ok) return false;
    const { items } = (await listed.json()) as { items: { item: string; version: number; ciphertext: string }[] };
    const newest = await homeDocument(homeName(saved));
    if (!newest) return false;
    await adopt(newest);
    if (!saved?.vaultKey || movedTo()) return false;
    const { document } = keysOf(saved);
    const put = await account("PUT", "/v1/account/vault/wrap/recovery", {
      ciphertext: wrap_for_recovery(saved.vaultKey, document),
      version: items.find((i) => i.item === "wrap/recovery")?.version ?? 0,
    });
    if (put.ok) {
      lockedTo = info(document).recovery;
      push();
      const held = typed ?? unsavedRecovery();
      const says = async (recovery: string) => {
        await takeItsWord(items, recovery);
        if (saved && !saved.accountUnsure) await sayOnce(recovery, document, homeName(saved), items);
      };
      if (held) await says(held).catch((error: unknown) => console.warn("moose: what the recovery key is for wasn't stored:", error));
      return true;
    }
    if (put.status !== 409) throw new Error(`saving it answered ${put.status}`);
  }
  return false;
}

/// Opens what the home keeps for the account with the recovery key
/// `typed`, which fails unless it all opens, and notes the member keys it
/// can't replace. Answers as `askCompared` does.
async function checkRecovery(typed: string): Promise<boolean> {
  if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device to check your recovery key.");
  const unreachable = "Can't reach your server. Check your connection and try again.";
  const newest = await homeDocument(homeName(saved));
  if (!newest) throw new Problem(unreachable);
  await adopt(newest);
  await syncVault("members");
  if (!saved?.token) throw new Problem("Sign in again on this device to check your recovery key.");
  const { document } = keysOf(saved);
  let known: string | null = null;
  try {
    known = recovery_public(typed.trim());
  } catch {
    // Not a key at all.
  }
  if (known !== info(document).recovery) throw new Problem("That isn't your recovery key.");
  const opens = async (token: string) => {
    const items = await vaultItems(token);
    const find = (name: string) => items.find((i) => i.item === name)?.ciphertext ?? "";
    try {
      vault_open(unwrap_for_recovery(find("wrap/recovery"), typed.trim()), "identity", find("identity"));
    } catch {
      return false;
    }
    await takeItsWord(items, typed.trim());
    return true;
  };
  if (!(await opens(saved.token)) && !((await lockToRecovery()) && saved?.token && (await opens(saved.token)))) {
    throw new Problem("This is your recovery key, but your server didn't store what it opens. Try again in a moment.");
  }
  await typedRecovery();
  void lockToRecovery(typed.trim());
  const opened = resealedMembers(typed.trim(), document);
  for (const m of present(saved?.members ?? [])) {
    if (!saved || opened[m.recovery] || isStuck(m)) continue;
    saved.members = withMember(saved.members!, m.root, { sealedTo: SEALED_TO_ANOTHER });
  }
  push();
  await syncVault("members");
  return !!saved?.accountUnsure;
}

/// The member recovery keys that the recovery key `current` opens, sealed
/// to the one `document` names, by their public halves. One sealed
/// to an earlier key is left out.
function resealedMembers(current: string, document: string): Record<string, string> {
  const sealed: Record<string, string> = {};
  for (const m of present(saved?.members ?? [])) {
    try {
      sealed[m.recovery] = reseal_member(m.sealedRecovery, current, document);
    } catch {
      // Left out.
    }
  }
  return sealed;
}

/// Takes the recovery key `change` made, once the home's document names
/// it: what was sealed to the old one is sealed to it.
function takeRecovery(change: NonNullable<Saved["recoveryChange"]>) {
  if (!saved) return;
  saved.recovery = change.fresh;
  saved.recoveryMadeAt = change.at;
  const sealedTo = recovery_public(change.fresh);
  for (const m of present(saved.members ?? [])) {
    const sealedRecovery = change.members?.[m.recovery];
    const now = sealedRecovery ? { sealedRecovery, sealedTo } : { sealedTo: SEALED_TO_ANOTHER };
    saved.members = withMember(saved.members!, m.root, now);
  }
}

/// Settles a recovery-key change sent before this device last stopped, or
/// whose answer was lost: shown for saving if the home holds it, else
/// dropped, since it never took effect.
async function settleRecoveryChange(): Promise<void> {
  const change = saved?.recoveryChange;
  if (!saved || !change) return;
  const current = await homeDocument(homeName(saved));
  if (current === null) return;
  const taken = info(current).recovery === recovery_public(change.fresh);
  if (taken) takeRecovery(change);
  delete saved.recoveryChange;
  await adopt(current);
  await persist();
  push();
  if (taken) await sealedAgain();
}

/// Takes the member keys as another device left them, and stores what a new
/// recovery key is to open.
async function sealedAgain() {
  await syncVault("members");
  await lockToRecovery();
}

/// Replaces the account's recovery key: the current one, `typed` (or the
/// one this device still shows), signs the change to a new one, which the
/// home then holds and every device and server follows. The new key is
/// kept from before the request is sent, so a lost answer can't leave the
/// account on a key nobody saw.
async function changeRecovery(typed: string) {
  if (!saved?.token) throw new Problem("Sign in again on this device to change your recovery key.");
  await settleRecoveryChange();
  await syncVault("members");
  const current = typed.trim() || unsavedRecovery();
  if (!current) throw new Problem("Enter your current recovery key.");
  await lookWhose(current);
  if (!saved?.token) throw new Problem("Sign in again on this device to change your recovery key.");
  const keys = keysOf(saved);
  const fresh = new_recovery_key();
  const freshPublic = recovery_public(fresh);
  const change = (document: string) =>
    info(document).recovery === freshPublic
      ? null
      : with_recovery(keys.identitySeed, document, current, fresh, Date.now());
  const document = (await homeDocument(homeName(saved))) ?? keys.document;
  // Checks the current key before anything is kept or sent.
  let first: string;
  try {
    first = change(document)!;
  } catch (error) {
    throw new Problem((error as Error).message);
  }
  const sent = { fresh, at: Date.now(), members: resealedMembers(current, first) };
  saved.recoveryChange = sent;
  await persist();
  let stored: string;
  try {
    stored = await storeDocument(saved.token, first, change);
  } catch (error) {
    // Refused, or the answer lost: the home's document says which.
    await settleRecoveryChange();
    if (saved.recovery === fresh) return;
    throw error;
  }
  delete saved.recoveryChange;
  takeRecovery(sent);
  // It answers that somebody may have the last one.
  void readNotices();
  await adopt(stored);
  await persist();
  if (signedWith && Date.now() - signedWith.at < GIVEN_MS) await tookSignIn(signedWith.key);
  push();
  await sealedAgain();
}

// -- Open sign-up --------------------------------------------------------------

async function signupOpen(): Promise<boolean> {
  try {
    const response = await fetch("/v1/signup", { cache: "no-store" });
    return response.ok && ((await response.json()) as { open?: boolean }).open === true;
  } catch {
    return false;
  }
}

/// Whether the setup link with `token` still works, asked by starting an
/// account with it and leaving it there: a start uses nothing up, and the
/// server forgets it after some minutes. True where the server doesn't say.
async function setupLinkWorks(token: string, unsure = true): Promise<boolean> {
  // Never used after: it only has to be of the right form.
  const registration = new PasswordRegistration("setup");
  try {
    await api("/v1/account/password/register/start", {
      name: "setup",
      request: registration.request,
      ...admissionBody({ claimToken: token }, "setup"),
    });
    return true;
  } catch (error) {
    return unsure && !(error instanceof Problem && error.code === "NOT_PERMITTED");
  } finally {
    registration.free();
  }
}

// -- Moving home -------------------------------------------------------------

/// On the new home's page: what the account's page handed over, and the
/// port to answer on.
let moving: { handover: Handover; from: string; port: MessagePort } | null = null;
const MOVE_WAIT_MS = 30_000;

function movingHandover(): Handover {
  if (!moving) throw new Problem("Start the move again from your current server's app.");
  return moving.handover;
}

/// The lists that would be gone with a move, as people know them: the new
/// home's vault is made from what this device holds. Where the home doesn't
/// answer, as last known.
async function moveLoses(): Promise<string | null> {
  if (!saved) return null;
  let lost = [...listsLacking, ...Object.keys(saved.vaultSeen?.lacks ?? {})];
  const { token } = saved;
  if (token && saved.vaultKey && !movedTo()) {
    const look = async () => {
      // As it is before this device puts anything back.
      await vault.idle;
      const listing = await vault.list(() => vaultItems(token));
      if (!listing) return;
      lost = lostFrom(listing, holdsItem, isVaultList);
      await readVault();
    };
    await within(look().catch(() => undefined), HOME_TIMEOUT_MS);
  }
  // What this app doesn't know stays behind in any case.
  const known = lost.filter((item) => item in ITEM_NAMES);
  return known.length > 0 ? itemNames(known) : null;
}

/// On the account's page: hands the identity over on `port`. The move's
/// document reaches this device as any other device's change does, through
/// the log of the new home's community, of which it is a member; where
/// that community knows the account by a member key, its log never names
/// the identity's document, so the new home's page also sends it back on
/// `port`, adopted like any document of this identity.
///
/// Answers true once this device followed the move, false if no move came of
/// it. In the Android app the page there may take as long as the app keeps its
/// window, as the app shows this page no more once the account moved.
async function handOver(port: MessagePort): Promise<boolean> {
  if (!saved) throw new Problem("Sign in first.");
  const keys = keysOf(saved);
  const handover: Handover = {
    identitySeed: keys.identitySeed,
    document: keys.document,
    changedAt: saved.keysChangedAt,
    list: saved.list,
    friends: saved.friends,
    verified: saved.verified,
    blocked: saved.blocked,
    places: saved.places,
    status: saved.status,
    strict: saved.strict,
    helpers: saved.helpers,
    conversations: saved.conversations,
    profileKey: saved.profileKey,
    profile: profiles.get(info(keys.document).address)?.profile ?? null,
    members: saved.members,
    ...(saidForMove ? { recoverySays: saidForMove } : {}),
    ...(saved.accountUnsure ? { accountUnsure: true } : {}),
    ...(store?.asksProof() ? { locked: true } : {}),
    ...(given && saved.notify?.on ? { notify: { text: saved.notify.text } } : {}),
  };
  port.postMessage({ handover });
  const moved = await new Promise<unknown>((resolve) => {
    const timer = given ? undefined : setTimeout(resolve, 10 * 60_000);
    port.onmessage = (event: MessageEvent<{ moved?: unknown }>) => {
      clearTimeout(timer);
      resolve(event.data?.moved);
    };
  });
  port.close();
  if (typeof moved !== "string" || !saved) return false;
  saved.moveMine = true;
  await adopt(moved, "own");
  return true;
}

/// On the new home's page: waits for the identity on `port`, from a page
/// of `from`, and says which account it is.
async function takeHandover(port: MessagePort, from: string): Promise<{ address: string; from: string }> {
  const handover = await new Promise<Handover>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Problem("Your account's page didn't answer. Start the move again there.")), MOVE_WAIT_MS);
    port.onmessage = (event: MessageEvent<{ handover?: Handover }>) => {
      clearTimeout(timer);
      if (event.data?.handover) resolve(event.data.handover);
      else reject(new Problem(`That isn't a ${APP} account. Start the move again from your account's page.`));
    };
  });
  let current: DocumentInfo;
  try {
    current = info(handover.document);
  } catch {
    throw new Problem(`That isn't a ${APP} account. Start the move again from your account's page.`);
  }
  if (public_key_of(handover.identitySeed) !== current.identity) {
    throw new Problem(`That isn't a ${APP} account. Start the move again from your account's page.`);
  }
  moving = { handover, from, port };
  return { address: current.address, from };
}

/// The vault of an account made from what a device holds of it, whose seed
/// is `deviceSeed` and which had `seen` a vault with the same key.
function sealedLists(vaultKey: string, held: Omit<Handover, "profile"> & Pick<Saved, "cameFrom">, deviceSeed: string, seen?: VaultSeen) {
  const { identitySeed, document, changedAt, list, friends, verified = [], blocked = [], places = [], status = [], strict = [], helpers = [], conversations, profileKey, members } = held;
  return sealedVault(
    vaultKey,
    {
      identity: { identitySeed, document, ...(changedAt ? { changedAt } : {}), ...cameFrom(held) },
      ...{ servers: list, friends, verified, blocked, places, status, strict, helpers, conversations },
      ...(profileKey ? { profile: { key: profileKey } } : {}),
      ...(members ? { members } : {}),
    },
    { document, deviceSeed },
    seen,
  );
}

/// The items of a new vault that holds `values`, made by the device of
/// `deviceSeed` on the account `document` is of.
function sealedVault(vaultKey: string, values: Record<string, unknown>, by: { document: string; deviceSeed: string }, seen?: VaultSeen) {
  const texts = Object.fromEntries(Object.entries(values).map(([item, value]) => [item, JSON.stringify(value)]));
  const me = { device: public_key_of(by.deviceSeed), version: info(by.document).version };
  return Object.entries(wholeVault(texts, me, seen)).map(([item, text]) => ({
    item,
    ciphertext: vault_seal(vaultKey, item, new TextEncoder().encode(text)),
  }));
}

/// The new home's account for a move, named `name`: this page's own device
/// listed in the identity's next document, which names the new address,
/// and a new vault key sealing what the old page handed over.
function movedAccount(name: string) {
  const { identitySeed, document, changedAt, list, profileKey, members, notify, recoverySays } = movingHandover();
  const host = location.host;
  const oldName = info(document).address.split("@")[0];
  const device = JSON.parse(new_device()) as { deviceSeed: string; deviceKey: string };
  const made = JSON.parse(
    moved_document(identitySeed, device.deviceSeed, document, `${name}@${location.hostname}`, deviceLabel(), Date.now()),
  ) as { certificate: string; document: string };
  const vaultKey = vault_key();
  const listed = present(list).some((e) => e.server === host);
  const servers = listed ? list : [...list.filter((e) => e.server !== host), { server: host, addedAt: Date.now() }];
  const from = { host: new URL(moving!.from).host, name: oldName };
  const items = sealedLists(vaultKey, { ...movingHandover(), document: made.document, list: servers, cameFrom: from }, device.deviceSeed);
  // It names the account as it was called before.
  if (recoverySays && name === oldName) items.push({ item: SAID_OF_ACCOUNT, ciphertext: recoverySays });
  const root = servers.find((e) => e.server === host)?.root;
  const state: Saved = {
    home: host,
    identity: JSON.stringify({
      identitySeed,
      deviceSeed: device.deviceSeed,
      document: made.document,
      certificate: made.certificate,
    }),
    // Signed in to this server's community, of which the move needs it
    // to be a member; the rest of the list, friends and conversations come
    // from the vault, as at a sign-in.
    servers: { [host]: { snapshot: null, intent: JSON.stringify(root ? { root } : {}), inviteLink: null } },
    list: servers.filter((e) => e.server === host),
    vaultKey,
    token: null,
    keysChangedAt: changedAt,
    recovery: null,
    recoveryMadeAt: 0,
    ...socialDefaults(),
    movedFrom: new URL(moving!.from).host,
    cameFrom: from,
    ...(name === oldName ? {} : { renamedFrom: oldName }),
    ...(profileKey ? { profileKey } : {}),
    // This server's community may know the account by a member key.
    ...(members ? { members } : {}),
    ...(movingHandover().locked ? { lockLeft: true } : {}),
    ...(movingHandover().accountUnsure ? { accountUnsure: true } : {}),
    ...(given && notify ? { notify: { on: true, text: notify.text, levels: {}, push: null, tokens: {} } } : {}),
  };
  return { document: made.document, vaultKey, items, state };
}

/// Makes an account here: a new one, or for a move, the moving identity's.
/// Returns the vault key, the items to store and the saved state, which says
/// that the name `wanted` was taken where `name` is another.
function accountFor(displayName: string, name: string, admission: Admission, communityName: string | undefined, wanted: string) {
  if ("move" in admission) return movedAccount(name);
  const made = newAccount(displayName, name, admission, communityName);
  if (name !== wanted) made.state.nameTaken = wanted;
  return { ...made, document: made.identity.document };
}

/// After the account is made: a move's new home's page takes the vault's
/// lists, as a sign-in does.
function accountMade(admission: Admission) {
  if (!("move" in admission) || !moving) return;
  const { profile } = moving.handover;
  if (saved) moving.port.postMessage({ moved: keysOf(saved).document });
  moving.port.close();
  moving = null;
  // The profile, sealed again for the new address, at the new home: kept
  // until that is done, and tried again at each start.
  if (profile && saved) {
    saved.profileToMove = { ...profile, picture: profile.picture ? b64(profile.picture) : null };
    void persist().then(moveProfile);
  }
  void syncList();
  void syncVault("friends");
  void syncVault("verified");
  void syncVault("blocked");
  void syncVault("places");
  void syncVault("status");
  void syncVault("strict");
  void syncVault("helpers");
  void syncVault("conversations");
}

/// This account's identity key, from its document.
function whoAmI(state: Saved) {
  const keys = JSON.parse(state.identity) as { document: string };
  me = JSON.parse(identity_of(unb64(keys.document))) as { identity: string; hex: string };
}

/// Before a server is asked to make an account or to take this device into one:
/// what would keep it from being stored here afterwards is to show now. `begun`:
/// something was made for it already.
const roomForAccount = async (begun = false) => {
  if (saved) return;
  await mayStore();
  // Only storing something tells, where nobody says how much is free.
  if (!store) return;
  if (store.isOver()) {
    await openStore();
    // One made in another tab since isn't this one's to write over.
    if (await store.hasAccount()) return staleThrows(new StaleKey());
  }
  await store.tryRoom().catch((error: unknown) => {
    // Firefox may only say that it was aborted.
    if (isFull(error) || saysFull(error) || wasAborted(error)) throw new Problem(`This device is full. ${roomWanted(lastFree())} on it, then try again.${begun ? "" : " Nothing was changed."}`);
    return staleThrows(error);
  });
};
const readyForAccount = async () => {
  await roomForAccount(true);
  if (!saved) await mendNew();
};

/// `readyForAccount` comes first.
async function finishAccount(state: Saved, session: { token: string }) {
  if (!saved && !KEEP_HISTORY) await globalStore().begin().catch(staleThrows);
  if (!saved && KEEP_HISTORY) {
    history = await globalStore().newHistory(openHistory).catch(staleThrows);
    keepWarning = history ? null : KEEPS_NONE;
    // What waits beside the account saved before is another account's.
    if (!history) held = await globalStore().hold(false);
  }
  state.token = session.token;
  saved = state;
  whoAmI(state);
  await persist();
  void proveSession();
  void lockToRecovery();
  void tendKey();
  active = state.home;
  openHome();
  for (const key of Object.keys(state.servers)) {
    if (key === state.home) continue;
    // A community hosted at the home that the invite was for, shown.
    active = key;
    open(key);
  }
  // No state saved before this one holds a text still to be sent.
  opened = true;
  void watchTabs({}).catch((error: unknown) => console.error("moose: the other tabs aren't watched:", error));
  // Whoever moved here is in.
  await forgetMoveTries(await triesOf(keysOf(state).document));
}

/// The home's connection: its community, or, for an account in none
/// there, one that only signs in.
function openHome() {
  if (saved?.servers[saved.home]) open(saved.home);
  else if (saved) connFor(saved.home);
}

/// How long an opening waits for the account's homes before it shows what
/// this device keeps.
const KEYS_WAIT_MS = 500;
/// How long a start without an account waits for the kept messages.
const HISTORY_WAIT_MS = 5000;

async function openHistory(): Promise<History> {
  const opened = await globalStore().openHistory(stale, (failing) => {
    keepWarning = damage ? KEPT_DAMAGED : failing ? KEEP_FAILS : null;
    push();
  });
  opened.broke = (error) => void lookForDamage(error);
  opened.over = overAt;
  opened.linked = (place, channel) => {
    const k = placeKnown(place.where);
    if (!k || placeOf(place.where, k)?.root !== place.root) return;
    // One may lie before all that is shown: the page asks for it then.
    void showLeft(place.where, k, [channel]).then(() => readingOf(place.where, k, channel, true)?.count());
  };
  const forumAt = (place: Place, channel: number) => {
    const k = placeKnown(place.where);
    const forum = k && placeOf(place.where, k)?.root === place.root ? readings.get(k.screen.messages)?.get(channel) : null;
    return forum instanceof ForumReading ? forum : null;
  };
  opened.counted = (place, channel) => {
    void forumAt(place, channel)?.refresh();
    const c = conns.get(place.where);
    if (c && placeOf(place.where, c)?.root === place.root) void threadIn(c, channel)?.refresh();
  };
  opened.fewer = (place, channel, posts) => forumAt(place, channel)?.fewer(posts);
  return opened;
}

/// The place the page's history names, until the device is unlocked.
let stepAsked: string | undefined;
/// Places the history of open tabs may still name.
const STEPS_KEPT = 50;

/// Shows the place `step` names, or the last one, where it is still there.
function returnToDesk(desk: Desk, step?: string): Desk {
  const there = (p: Spot | null | undefined) =>
    p && ("host" in p ? saved!.servers[p.host] : p.conversation === null || saved!.conversations.some((e) => e.conversation === p.conversation && !blockedIn(e))) ? p : null;
  const place = there(desk.steps.find(([id]) => id === step)?.[1]) ?? there(desk.place);
  if (place && "host" in place) {
    active = place.host;
  } else if (place) {
    atHome = true;
    selected = place.conversation;
  }
  return { ...desk, place };
}

function rememberPlace(step: string, place: Spot) {
  return globalStore().changeDesk((desk) => {
    const steps = (desk?.steps ?? []).filter(([id]) => id !== step);
    steps.push([step, place]);
    return { place, steps: steps.slice(-STEPS_KEPT) };
  });
}

/// Looks whether the account's keys were changed, on another device or by
/// this one's own change whose answer was lost, and only then lets this
/// device connect. Answers whether they were.
async function settleKeys(): Promise<boolean> {
  keysUnsettled = true;
  const moved = await lookForKeyChange();
  keysUnsettled = false;
  for (const c of allConns()) if (!c.socket) connect(c);
  return moved;
}

/// How long the first page waits to hear whether a copy of what was here is kept.
const COPY_MS = 2_000;
const askMended = () => Promise.race([askSystem("mendLost"), new Promise<KeyStoreAnswer>((resolve) => setTimeout(resolve, COPY_MS, {}))]);

/// Has the app wait no longer for an account that was signed out: what is stored
/// next is a new one, or nothing. Only then may it be, or a later start would
/// delete it.
async function mendNew(): Promise<void> {
  for (let asked = 1; ; asked++) {
    const late = new Promise<KeyStoreAnswer>((resolve) => setTimeout(resolve, MEND_MS, { error: "later" }));
    const { error } = await Promise.race([askSystem("mendNew"), late]);
    if (!mendFailed(error)) return;
    if (asked === 3) {
      const why = error === "later" ? `something still uses it. ${LET_GO}` : error === "full" ? `this device is full. ${roomWanted(null)}` : "its files couldn't be read or written. Restart this device";
      throw new Problem(`${APP} couldn't put away what was stored here before, as ${why}, then try again.`);
    }
    await new Promise((resolve) => setTimeout(resolve, ACCOUNT_AGAIN_MS));
  }
}

async function openStore() {
  store = await Store.open();
  store.room = needRoom;
  store.onClosed = (error) => saved && notStored(error);
  // A start or an unlock that ends a repair cut short may take a while.
  store.onPuttingBack = (part) => postMessage({ type: "puttingBack", part } satisfies Push);
}

/// How often the account is read before the page says that it can't be, and how
/// long after the first time, each later one waiting that much longer: a virus
/// scanner may have the file open for a moment.
const READS = 5;
const ACCOUNT_AGAIN_MS = 700;

/// Tells the app that the account and its messages opened.
const opensWell = () => void askSystem("mendOver");

/// Set while an account is here that can't be read: only then may the first
/// page have what is here deleted.
let unread = false;

/// The account this device keeps. Chromium has a large record in a file of its
/// own, which a fault of the disk or a cleaning program may take, and which it
/// deletes itself once a newer one is stored: gone too, where what is stored
/// went back to before that. The first page says so then, and nothing goes
/// but at the person's word (`eraseDamaged`).
async function loadAccount(): Promise<Awaited<ReturnType<Store["load"]>>> {
  unread = false;
  for (let read = 1; ; read++) {
    try {
      const raw = await store!.load();
      // What is to be sent lies beside it.
      if (raw) await store!.loadQueued();
      return raw;
    } catch (error) {
      if (error instanceof Problem) throw error;
      if (!saysDamage(error) || isFull(error) || saysFull(error)) throw error;
      if (read < READS) {
        await new Promise((resolve) => setTimeout(resolve, read * ACCOUNT_AGAIN_MS));
        continue;
      }
      // A full disk has nothing to do with one that was read whole.
      if (!(error as DOMException).message.startsWith(OPENS_NOT)) {
        const free = await freeBytes();
        if (typeof free === "string" ? !(await hasRoom()) : free < FULL_BYTES) throw error;
      }
      console.error("moose: the account kept here can't be read:", error);
      unread = true;
      throw new Problem(await whyUnread(error), "UNREAD");
    }
  }
}

const READ_LATER =
  "Your account is stored here, but it can't be read right now. Another program may be using it, such as a virus scanner. Close other programs or restart this device, then try again. Nothing was deleted.";

async function whyUnread(error: unknown): Promise<string> {
  // Chromium says the first where the file isn't there.
  if (!(error instanceof DOMException) || !(/missing file/i.test(error.message) || [READS_EMPTY, OPENS_NOT].some((says) => error.message.startsWith(says)))) {
    return READ_LATER;
  }
  const { kept } = await askMended();
  const why = goneBack ? "What was stored here was damaged, and what is left is from before." : "A fault of the disk or a program that cleans up may have taken it.";
  return `The file that holds your account is missing or damaged on this device. ${why}${kept ? ` A copy of what was stored here is in ${kept}.` : ""} The rest of what is stored here is still there.`;
}

/// Opens the account this device keeps, once its store is open, and
/// connects to its servers.
async function openAccount(step?: string): Promise<Opened> {
  const raw = await loadAccount();
  const store = globalStore();
  const desk = await store.loadDesk().catch((error: unknown) => {
    console.warn("moose: the last place didn't open:", error);
    return null;
  });
  // Messages kept while the app flag is off go.
  if (!KEEP_HISTORY) await History.erase();
  if (KEEP_HISTORY) {
    if (!raw && !leaving) {
      leaving = { of: null, noted: true, gone: true, why: null };
      await finishLeaving();
    }
    const forgotten = await (raw ? store.finishForgetting().then(() => true) : Promise.resolve(!leaving)).catch(
      (error: unknown) => {
        console.error("moose: another account's messages aren't deleted yet; going on without any:", error);
        return false;
      },
    );
    if (forgotten) {
      let failed: unknown = null;
      history = await (raw ? openHistory() : within(openHistory(), HISTORY_WAIT_MS)).catch((error: unknown) => {
        if (error instanceof StaleKey) throw error;
        console.error("moose: couldn't open the kept messages:", error);
        failed = error;
        return null;
      });
      // The account goes on without them, and what comes waits beside it.
      // Making an account here deletes one that is damaged.
      if (raw && history) opensWell();
      if (raw && !history) {
        keepWarning = isFull(failed) ? KEEP_FAILS : KEEPS_NONE;
        held = await store.hold(true);
        void lookForDamage(failed);
      }
    } else {
      keepWarning = KEEPS_NONE;
      if (raw) held = await store.hold(true);
    }
  }
  if (!KEEP_HISTORY && raw) opensWell();
  if (!KEEP_HISTORY) await store.eraseDrafts();
  if (!raw) {
    push();
    const { kept, until } = await askMended();
    return { account: false, fresh: store.neverHeld() || !!goneBack, ...(openedDamaged && { damaged: true }), ...(kept ? { copy: { at: kept, until } } : {}) };
  }
  await loaded();
  saver.found(await store.loadQueued());
  saved = { ...socialDefaults(), ...raw };
  if (saved.recovery && !unsavedRecovery()) {
    const of = recovery_public(saved.recovery);
    const said = saved.recoverySaid?.of === of ? saved.recoverySaid.is : null;
    if (said !== "held" && said !== "typed") saved.recoverySaid = { of, is: "gone" };
  }
  saved.recovery = unsavedRecovery();
  await copiesHere().catch(copyFailed);
  noteOwnKey(
    store.way("account")
      ? await store.deviceKey().catch((error: unknown) => {
          console.warn("moose: this device's copy of its secret in the vault didn't open:", error);
          return null;
        })
      : null,
  );
  // Shares a lock change left at the home go once it is reached.
  if (store.isRemote() || store.hasStale()) {
    void store
      .dropStale(homeLock())
      .catch((error: unknown) => console.error("moose: old device-lock shares not dropped:", error));
  }
  takeWays(saved.doors ?? {});
  for (const { server, door } of present(saved.list)) if (door) spare(server.split("!")[0], door);
  doorsOfFriends();
  // On a full disk what is here shows all the same, with why nothing comes.
  await persist().catch((error: unknown) => {
    if (!isFull(error) && !saysFull(error)) throw error;
  });
  void dropForKeys();
  active = saved.home;
  whoAmI(saved);
  placesChanged();
  const kept = desk && returnToDesk(desk, step);
  postMessage({ type: "emoji", used: saved.emoji ?? [] } satisfies Push);
  unsent.clear();
  typed.clear();
  keptEdits.clear();
  lost.clear();
  gone.clear();
  opened = false;
  writtenAs = null;
  along = nothing();
  carried = nothing();
  owed.clear();
  let waits: Record<string, Waits> = {};
  if (KEEP_HISTORY) {
    const written = await store.written(me!.identity);
    waits = written.waits;
    for (const [key, kept] of Object.entries(written.unsent)) unsent.set(key, kept);
    for (const [id, how] of Object.entries(written.gone)) gone.set(id, how);
    for (const [key, edit] of Object.entries(written.drafts)) if (edit.ref) keptEdits.set(key, edit as KeptEdit);
    for (const [key, { text, at = 0 }] of Object.entries(written.drafts)) if (key.includes(LOST)) lost.set(key, { text, at });
    postMessage({ type: "drafts", drafts: written.drafts } satisfies Push);
  }
  store.onAside = () => void lookForAside();
  await lookForAside();
  await lookAtRepaired().catch((error: unknown) => console.error("moose: messages a repair brought back weren't looked at:", error));
  // A home that doesn't answer soon isn't waited for: what this device
  // keeps shows, and connects once that is settled.
  const settled = settleKeys();
  const moved = await within(settled, KEYS_WAIT_MS);
  if (!saved) return { account: false };
  if (!moved) {
    // What is shown first, so that it is read first.
    const from = (first: string | null) => (a: string, b: string) => Number(b === first) - Number(a === first);
    for (const host of Object.keys(saved.servers).sort(from(active))) open(host);
    if (!saved.servers[saved.home]) openHome();
    for (const key of Object.keys(saved.spaces).sort(from(selected))) openSpace(key);
    const c = conns.get(active);
    const shown = (atHome && selected ? findSpace(selected) : (c?.community ?? c))?.keptShown;
    if (shown) {
      keptComing = within(shown, KEPT_WAIT_MS)
        .catch((error: unknown) => console.error("moose: what is kept couldn't be shown:", error))
        .then(() => void (keptComing = null));
    }
  }
  opened = true;
  void watchTabs(waits).catch((error: unknown) => console.error("moose: the other tabs aren't watched:", error));
  if (moved !== null) atWork();
  else
    settled.then(atWork, (error: unknown) => {
      console.error("moose: couldn't settle whether the account's keys were changed:", error);
      homeNotice = "This device couldn't check your account's keys, so it isn't connected. Reload the app.";
      push();
    });
  return { account: true, ...(kept ? { kept } : {}) };
}

/// Begins what the app does for the account at its home, once open.
function atWork() {
  if (!saved) return;
  void signInsHere.tend().catch((error: unknown) => console.warn("moose: this device's sign-in wasn't looked at:", error));
  // The server list at once, as it says when it can't be saved.
  void syncList();
  void readVault();
  void lookAtCopies().catch(copyFailed);
  void tendKey();
  // Not in the way of what the start reads and writes.
  setTimeout(() => {
    void history?.tidyFiles().catch(() => undefined);
    void wipeTraces().catch((error: unknown) => console.warn(`moose: the files weren't rid of the old key yet: ${error instanceof Error ? error.name : typeof error}`));
  }, TIDY_AFTER_MS);
  void flushOutbox();
  void signedInAtHome()
    .then(lookForRemoval)
    .then(() => {
      moveAsked = true;
      push();
      if (movedTo()) return tellHome().then(() => undefined);
      return lookBack();
    });
  void lookAtSignedOut();
  if (saved.token) {
    // Signed in again by a link while it was off the account, this device
    // couldn't be named to the home (`linkAgain`), which it is once it is back.
    const device_key = public_key_of(keysOf(saved).deviceSeed);
    void authed(saved.token, "PUT", "/v1/account/session", { device_key })
      .catch(() => undefined)
      .then(proveSession);
  }
  void moveProfile();
  void settleRecoveryChange()
    .catch((e: unknown) => console.warn("moose: recovery key change unsettled:", e))
    .then(() => lockToRecovery());
  void ownProfileKey(false)
    .then(() => push())
    .catch((e: unknown) => console.warn("moose: profile key not read:", e));
}

// -- Requests from the page ---------------------------------------------------

/// The shown server's connection, once it has a session.
/// The open community, for what the page asked while it showed `on`. A
/// change meant for one never lands in another.
function shown(on: string | undefined, how: "changes" | "reads" = "changes"): Conn {
  if (on !== undefined && on !== active) {
    throw new Problem("Another community was opened meanwhile. Nothing was changed.", how === "changes" ? "MEANWHILE" : undefined);
  }
  const c = conns.get(active);
  if (!c || !engineOf(c)) throw new Problem("Not connected yet.");
  return c;
}

/// Where what was written goes: where the page showed it, though another
/// community may have been opened since.
const writtenAt = (request: { community?: string; conversation?: string }) => request.conversation ?? request.community ?? active;

/// The newest message read of each channel as it was last opened, by
/// `place#channel`: opening it reads the rest.
const openedAt = new Map<string, number | null>();

function keeperOf(request: { conversation?: string }): Keeper | null | undefined {
  return request.conversation ? findSpace(request.conversation) : conns.get(active);
}

/// The reading of the channel a request names, or of the open thread.
async function reading(request: { conversation?: string; channel: number; thread?: number }): Promise<Reading | ForumReading | ThreadReading | null> {
  const k = keeperOf(request);
  if (request.thread !== undefined) {
    const c = conns.get(active);
    return c?.thread?.channel === request.channel && c.thread.root === request.thread ? threadReading(c) : null;
  }
  return k ? readingOf(request.conversation ?? active, k, request.channel) : null;
}

/// Requests that begin without the engine and wait for it where they need
/// it: what a first visit shows doesn't wait for a megabyte to arrive.
const BEFORE_ENGINE: ReadonlySet<Request["op"]> = new Set(["init", "saveFor", "preview", "signupOpen", "systemAnswer", "cleanAnswer", "door", "linkTo"]);

/// The shown community's invites, each with its link where this device made
/// it. Links that no longer work are forgotten.
function invitesOf(c: Conn): Invite[] {
  const engine = engineOf(c)!;
  const made = JSON.parse(engine.invites(Date.now())) as (Pick<Invite, "id" | "maker" | "made" | "expiresAt" | "maxUses" | "state" | "revealing" | "invitee"> & {
    joined: { member: string; at: number }[];
  })[];
  const list = made.map((i) => ({ ...i, makerName: nameOf(engine, i.maker), joined: i.joined.map((j) => ({ ...j, name: nameOf(engine, j.member) })) }));
  const kept = keptOf(c);
  const links: Record<string, string> = { ...kept?.links };
  const standing = kept?.inviteLink;
  const invites = list.map((i) => ({ ...i, link: links[i.id] && namesRoot(links[i.id]) ? links[i.id] : null }));
  if (standing && namesRoot(standing)) {
    const id = invite_id(new URL(standing).hash.slice(1).split(".")[0]);
    for (const i of invites) if (i.id === id) i.link = standing;
  }
  const over = invites.filter((i) => i.state !== "open" && links[i.id]);
  if (kept && over.length > 0) {
    for (const i of over) delete links[i.id];
    kept.links = links;
    void persist();
  }
  // With the door as it is now: a link kept may be from before it changed.
  return invites.map((i) => ({ ...i, link: i.link && linkFor(i.link) }));
}

/// What removing someone from `c`'s community is done with (removal.ts).
function handsOn(c: Conn): Hands {
  let failures = c.screen.failures;
  return {
    view: () => c.screen.view,
    invites: () => invitesOf(c),
    keysOf: (member) => engineOf(c)!.keys_of(member),
    act(action) {
      const before = c.screen.failures;
      engineOf(c)!.act(JSON.stringify(action), Date.now());
      flush(c);
      if (c.screen.failures === before) return;
      failures += c.screen.failures - before;
      throw new Problem(c.screen.notice ?? "The change couldn't be made.");
    },
    async settled() {
      // As long as answers come; a server gone quiet isn't waited for.
      const left = () => changesWaiting(c);
      let before = Infinity;
      for (let quiet = 0; quiet < 100 && left() > 0; quiet += 1) {
        if (left() < before) quiet = 0;
        before = left();
        await new Promise((done) => setTimeout(done, 100));
      }
      push();
      const refused = c.screen.failures === failures ? null : c.screen.notice;
      failures = c.screen.failures;
      return { refused, waiting: left() > 0 };
    },
    async page(channel, before) {
      const place = placeOf(c.host, c);
      if (place) return history!.earlier(place, channel, before, 500);
      const held = (c.screen.messages[channel] ?? []).filter((m) => m.id < before);
      return { messages: held, more: false };
    },
  };
}

/// Has the engine shown on `screen` send what `send` gives it, and throws
/// its refusal, so the page keeps the words. What the server refuses later
/// shows as its notice.
function orRefused(screen: { notice: string | null; failures: number }, send: () => void) {
  screen.notice = null;
  const before = screen.failures;
  send();
  if (screen.failures === before) return;
  const why = screen.notice;
  screen.notice = null;
  push();
  throw new Problem(why ?? "That couldn't be sent. Try again.");
}

/// Does what the page asks; `on`: the community it showed then.
async function serve(request: Request, on?: string): Promise<unknown> {
  if (!BEFORE_ENGINE.has(request.op)) await loaded();
  if (storageWarning && needsStoring(request)) throw new Problem(`That wasn't done. ${storageWarning}`);
  switch (request.op) {
    case "joinCall":
    case "callRoom":
    case "callUnseen":
    case "callBlind":
    case "leaveCall": {
      // Measured before the session is read, since measuring takes round
      // trips.
      const via = request.op === "joinCall" ? await chooseCallServer(request.where, request.channel) : "";
      const at = sessionOf(request.where);
      if (!at) throw new Problem("Not connected yet. Try again in a moment.");
      if (request.op === "joinCall") at.session.join_call(request.channel, via, Date.now());
      else if (request.op === "callRoom") at.session.call_room(request.channel, JSON.stringify(request.devices), Date.now());
      else if (request.op === "callUnseen") at.session.call_room_unseen(request.channel);
      else if (request.op === "callBlind") at.session.call_blind(request.channel, request.device, request.blind, Date.now());
      else at.session.leave_call(request.channel, Date.now());
      at.flush();
      // The call's own connection broke and is back, so the network may be
      // another: the browser doesn't always say so, and without the server
      // the call gets no new keys.
      if (request.op === "callRoom" && request.back) {
        networkBack(at.conn);
        await answered(at.conn);
      } else if (request.op === "callUnseen") {
        // Likely gone with it: looked at now, it is here again by the time
        // the call is.
        sayWhere((c) => c === at.conn, (c) => patienceWith(c, ANSWER_CALL_MS));
        await answered(at.conn);
      }
      return null;
    }
    case "callNote": {
      const s = findSpace(request.where);
      const c = s && connOf(s);
      if (!s?.session || !c) throw new Problem("Not connected yet. Try again in a moment.");
      // As for any message: nothing goes to someone whose keys changed
      // until that is acknowledged.
      if (keyChangeIn(request.where)?.hold) return null;
      // A decline is for the call that rings now: one sent once the
      // connection is back could end another.
      if (request.note === "declined" && c.screen.connection !== "online") return null;
      const text = NOTE_WORDS[request.note][0];
      s.session.send_content(request.channel, JSON.stringify({ kind: "text", text, attachments: [], emoji: [], previews: [], call: request.note, disappearsAfter: timerToSet(saved?.spaces[s.key]) }), Date.now());
      afterSpace(c, s);
      push();
      return null;
    }
    case "callNames": {
      const c = conns.get(request.where);
      const s = c ? null : findSpace(request.where);
      const members = (c ?? s)?.screen.view?.community?.members ?? [];
      return Object.fromEntries(members.map((m) => [m.id, { name: shownName(m), address: m.address, identity: checkedAs(m) }]));
    }
    case "init": {
      // A change of keys another tab makes starts groups anew, which this
      // one has only from what that tab saves.
      await within(navigator.locks.request(KEYS_LOCK, { mode: "shared" }, () => undefined), KEYS_CHANGE_MS);
      stepAsked = request.step;
      return opening(async () => {
        let back: GoneBack | null = null;
        let out: string | boolean = false;
        setApp(
          async () => {
            const free = await freeBytes();
            return free === "none" ? undefined : free === "later" ? null : free;
          },
          async (when) => {
            const asked = askSystem(when === "start" ? "mendStart" : when === "keep" ? "mendKeep" : "mendAgain");
            const late = new Promise<KeyStoreAnswer>((resolve) => setTimeout(resolve, MEND_MS, { error: "later" }));
            const said = await Promise.race([asked, late]);
            const { error, whole } = said;
            mends = error !== "none";
            mendsFull = error === "full";
            copyTakes = (mendsFull && said.takes) || 0;
            out = said.out ?? false;
            openedDamaged ||= whole === false && !error;
            if (said.back) {
              // One of nothing damaged hasn't what went.
              back = { made: said.back, kept: said.made && !said.healthy ? said.kept : undefined, until: said.until };
              // While the app runs: the store waits for this answer itself.
              if (store) void noteBack(back).then(push);
            }
            return error === "full" || error === "later" || error === "unread" ? error : whole ? "whole" : "done";
          },
        );
        await leftBefore(() => out, !!request.stays);
        const open = async () => {
          await openStore();
          if (back) await noteBack(back);
          return openOrLocked();
        };
        // Another tab may have deleted what an account left just as it opened.
        return open().catch((error: unknown) => {
          if (saved || !store?.isOver()) throw error;
          return open();
        });
      });
    }
    case "handOver": {
      if (!saved || !store) return false;
      handing = request.to;
      try {
        await saver.save();
      } catch (error) {
        if (!(error instanceof HandedAway)) throw error;
      } finally {
        handing = null;
      }
      return true;
    }
    case "saveFor": {
      // The app has mended them for the other worker, and nothing was written since.
      setApp(
        () => Promise.resolve(undefined),
        () => Promise.resolve("whole"),
      );
      const all = await new Promise<HandedOver>((resolve) => (request.from.onmessage = ({ data }) => resolve(data as HandedOver)));
      return Store.saveFor(all).catch((error: unknown) => {
        throw error instanceof StaleKey ? new Problem(error.message, "STALE") : error;
      });
    }
    case "savedBy":
      store?.savedBy(request.marks);
      return null;
    case "systemAnswer":
      systemAsked.get(request.id)?.(request.answer);
      systemAsked.delete(request.id);
      return null;
    case "cleanAnswer":
      cleanings.answered(request.id, request.answer);
      return null;
    case "unlockAgain":
      if (!store?.locked()) throw new Problem("This device isn't locked.");
      return opening(openOrLocked);
    case "unlockOther":
      dontWait?.();
      return null;
    case "unlockByAccount":
      return opening(() => unlockByAccount(request.name, request.password));
    case "unlockedAsIs":
      accountProof = null;
      return null;
    case "unlock": {
      if (!store || !store.locked()) throw new Problem("This device isn't locked.");
      const at = store;
      return opening(async () => {
        const { failures, total } = await unlockWith(await lockProof(at, request));
        return { ...(await openAccount(stepAsked).catch(staleThrows)), wrongTries: failures, totalTries: total };
      });
    }
    case "remember":
      // Nothing is kept for a page that outlives its account.
      if (saved) await rememberPlace(request.step, request.place);
      return null;
    case "lockState": {
      const passkey = store?.passkeyWay();
      const typed = store?.typedWay();
      return {
        pin: !!store?.hasPin(),
        digits: typed?.kind === "system-pin" || !!typed?.digits,
        passkey: passkey ? { credentialId: passkey.credentialId, salt: b64(passkey.salt) } : null,
        ...(store?.way("finger") ? { finger: true } : {}),
        asks: !!store?.asksProof(),
        account: !!store?.way("account") && saved?.home === location.host && !movedTo(),
        idle: store?.idle() ?? null,
        remote: !!store?.isRemote(),
        remoteOffered: !!saved?.token && saved.home === location.host,
        ...(store?.isUnfinished() ? { short: await shortToFinish(store.took()) } : {}),
      } satisfies LockState;
    }
    case "systemState":
      return systemState();
    case "systemUse":
      await keeping(() => useSystem(request));
      return null;
    case "systemSet":
      await keeping(() => setKept(request));
      await lockedHere();
      return null;
    case "systemStop":
      await keeping(() => stopSystem(request.current));
      return null;
    case "lockIdle":
      if (request.idle !== null && !IDLE_CHOICES.includes(request.idle)) throw new Problem("That isn't one of the choices.");
      await store?.setIdle(request.idle).catch(staleThrows);
      lockChannel.postMessage("changed");
      return null;
    case "lockSet":
      await keeping(() => setLock(request));
      await lockedHere();
      return null;
    case "lockFinger":
      await keeping(() => setFinger(request));
      return null;
    case "lockCheck": {
      if (!store) throw new Problem("Make an account first.");
      const proof = await lockProof(store, request.current);
      try {
        await store.check(proof, homeLock());
      } catch (error) {
        lockFailure(error, proof);
      }
      return null;
    }
    case "hasAccount": {
      for (const name of namesHere(request.name)) {
        const response = await fetch(`/.well-known/moose/id/${encodeURIComponent(name)}`, { cache: "no-store" }).catch(() => null);
        if (response?.ok) return name;
        if (response?.status !== 404) throw new Problem("Can't reach your server. Check your connection and try again.");
      }
      return null;
    }
    case "eraseDevice": {
      await stopAll();
      await dropMended(store?.leaves().signIn);
      await leavesHere();
      sayWhereLeft();
      return null;
    }
    case "eraseDamaged": {
      if (saved || !unread) throw new Problem("Nothing was deleted: your account may open again. Reload this page.");
      // The app's copy stays, whoever signs in.
      await mendNew();
      await leavesHere({ copyStays: true });
      if (leaving && !leaving.gone) throw new Problem(whyLeft()!, "UNDELETED");
      unread = false;
      if (globalStore().isOver()) await openStore();
      // Read already.
      if (goneBack) await noteBack(goneBack);
      return opening(() => openAccount());
    }
    case "preview": {
      const host = request.host ? parseHost(request.host) : location.host;
      if (!host) throw new Problem("That isn't an invite link.", "MALFORMED");
      const { code, names } = splitInvite(request.inviteCode);
      const ask = async (at: string) => {
        const preview = await api<{ name: string; member_count: number; sealed_name?: string }>(
          `${originOf(at)}/v1/invite`,
          // The code, not its hash: servers before this release know an
          // invite only by its code, and its own server holds it anyway.
          { invite_code: code },
          `${serverName(at)} can't be reached right now. Check the link, or try again later.`,
        );
        // A sealed name shows only when the link carries the key it opens
        // with; otherwise the server's placeholder stays.
        const sealed = names && preview.sealed_name;
        if (sealed) await loaded();
        const opened = sealed ? open_community_name(names, preview.sealed_name!) : undefined;
        return { name: thingName(opened ?? preview.name), member_count: preview.member_count };
      };
      try {
        return await ask(host);
      } catch (e) {
        // The community moved: shown as its hub has it, with the invite
        // link there, which a person without an account here opens.
        const moved = e instanceof Problem && e.code === "SPACE_MOVED" && e.movedTo;
        const link = moved ? movedInvite(request.inviteCode, moved) : null;
        if (!moved || !link) throw e;
        return { ...(await ask(new URL(link).host)), movedTo: linkFor(link) };
      }
    }
    case "join": {
      if (!saved) throw new Problem("Make an account first.");
      const host = parseHost(request.host);
      if (!host) throw new Problem("That isn't an invite link.", "MALFORMED");
      // A community hosted there that it didn't found is kept by its own
      // key.
      const hosted = hostedJoin(host, request.inviteCode);
      const key = hosted?.[0] ?? host;
      const intent = joinIntent(request.inviteCode);
      const kept = saved.servers[key];
      if (kept) {
        const c = conns.get(key);
        // Already here, or already joining: show it.
        active = key;
        atHome = false;
        if (!c || !outOf(c)) {
          if (c && intent.names && intent.root === c.screen.view?.community?.root) openNames(c, intent.names);
          push();
          return null;
        }
        if (host !== saved.home && !intent.root) throw new Problem(LINK_WITHOUT_ROOT, "MALFORMED");
        await rejoin(c, kept, JSON.stringify(intent));
        return null;
      }
      // Without the root there is no member key to join with, only the
      // account itself. The home knows that one, and signs it in.
      if (host !== saved.home && !intent.root) throw new Problem(LINK_WITHOUT_ROOT, "MALFORMED");
      // Away from home, the community gets a member key of its own, once
      // the vault holds it for this account's other devices, wherever it
      // is hosted. Whoever closes the invite meanwhile doesn't join.
      if (host !== saved.home && intent.root) {
        const asked = {};
        joinAsked.set(key, asked);
        await makeMemberKey(intent.root);
        if (joinAsked.get(key) !== asked || !saved) return null;
        joinAsked.delete(key);
      }
      active = key;
      saved.servers[key] = hosted?.[1] ?? {
        snapshot: null,
        intent: JSON.stringify(intent),
        inviteLink: null,
      };
      await persist();
      const c = open(key);
      await new Promise<void>((resolve, reject) => {
        c.joining = { resolve, reject, until: Date.now() + JOIN_TRIED_MS };
      });
      return null;
    }
    case "cancelJoin": {
      const host = parseHost(request.host);
      const key = host && (hostedJoin(host, request.inviteCode)?.[0] ?? host);
      if (key) joinAsked.delete(key);
      const c = key && conns.get(key);
      if (c && (saved?.servers[c.host]?.before || (c.joining && !c.reached))) fail(c, "");
      return null;
    }
    case "switch": {
      if (!waiting.has(request.host) && (!conns.has(request.host) || !saved?.servers[request.host])) {
        throw new Problem("That server isn't in your list.");
      }
      atHome = false;
      active = request.host;
      push();
      return null;
    }
    case "leave": {
      const c = shown(on);
      if (cantTake(c)) return null;
      c.screen.notice = null;
      const failures = c.screen.failures;
      c.leaving = true;
      engineOf(c)!.act(JSON.stringify({ kind: "leave" }), Date.now());
      flush(c);
      // Refused here (an owner can't leave): say why and stay.
      if (c.screen.failures !== failures) c.leaving = false;
      push();
      return null;
    }
    case "forget":
      forget(request.host);
      return null;
    case "moveLoses":
      return moveLoses();
    case "moveHandover":
      return handOver(request.port);
    case "moveTold":
      return telling;
    case "moveTake":
      return takeHandover(request.port, request.from);
    case "userName":
      return user_name(request.typed);
    case "passkeyStart": {
      // Before a passkey is made for it.
      await roomForAccount();
      const admission = request.admission;
      const displayName = "move" in admission ? info(movingHandover().document).displayName : request.displayName;
      const wanted = request.name ?? baseName(admission, displayName);
      const [name, started] = await withFreeName(
        wanted,
        (name) =>
          api<{ ceremony: string; options: unknown }>("/v1/account/passkey/register/start", {
            name,
            display_name: displayName,
            ...admissionBody(admission, name),
          }),
        request.name !== undefined,
      );
      passkeyCeremony = {
        ceremony: started.ceremony,
        name,
        wanted: user_name(wanted),
        displayName,
        admission: request.admission,
        communityName: request.communityName,
      };
      return started.options;
    }
    case "passkeyFinish": {
      const c = passkeyCeremony;
      if (!c) throw new Problem("Start again: the sign-up was interrupted.");
      await readyForAccount();
      passkeyCeremony = null;
      const made = accountFor(c.displayName, c.name, c.admission, c.communityName, c.wanted);
      made.items.push({
        item: await passkeyWrapItem(request.credentialId),
        ciphertext: wrap_for_passkey(made.vaultKey, request.prfOutput, request.credentialId),
      });
      await maybeMade("move" in c.admission ? { name: c.name, by: "passkey" } : null, async () => {
        const signedIn = await api<{ token: string }>("/v1/account/passkey/register/finish", {
          ceremony: c.ceremony,
          credential: request.credential,
          account: { identity_document: made.document, vault: made.items },
        });
        await finishAccount(made.state, signedIn);
      });
      void tookSignIn({ prfOutput: request.prfOutput, credentialId: request.credentialId });
      accountMade(c.admission);
      return c.name;
    }
    case "passwordRegister": {
      const problem = await passwordProblem(request.password, [request.displayName, request.name ?? ""]);
      if (problem) throw new Problem(problem);
      await roomForAccount();
      const registration = new PasswordRegistration(request.password);
      try {
        const admission = request.admission;
        const wanted = request.name ?? baseName(admission, request.displayName);
        const [name, started] = await withFreeName(
          wanted,
          (name) =>
            api<{ ceremony: string; response: string }>("/v1/account/password/register/start", {
              name,
              request: registration.request,
              ...admissionBody(admission, name),
            }),
          request.name !== undefined,
        );
        const finished = JSON.parse(registration.finish(request.password, started.response)) as {
          upload: string;
          exportKey: string;
        };
        const made = accountFor(request.displayName, name, admission, request.communityName, user_name(wanted));
        made.items.push({
          item: "wrap/password",
          ciphertext: wrap_for_password(made.vaultKey, finished.exportKey),
        });
        made.state.keyStore = true;
        await readyForAccount();
        await maybeMade("move" in admission ? { name, by: "password" } : null, async () => {
          const signedIn = await api<{ token: string }>("/v1/account/password/register/finish", {
            ceremony: started.ceremony,
            upload: finished.upload,
            account: { identity_document: made.document, vault: made.items },
          });
          await finishAccount(made.state, signedIn);
        });
        void tookSignIn({ exportKey: finished.exportKey });
        accountMade(admission);
        return name;
      } finally {
        registration.free();
      }
    }
    case "send": {
      const text = request.text.trim();
      const where = writtenAt(request);
      const asked = request.files ?? [];
      const files = asked.map((id) => uploads.get(id)).filter((u) => u !== undefined);
      if (!text && asked.length === 0) return null;
      const pending: PendingMessage = {
        key: request.key,
        channel: request.channel,
        ...(request.thread ? { thread: request.thread.id } : {}),
        ...(request.title ? { title: request.title } : {}),
        text,
        at: Math.floor(Date.now() / 1000),
        files: files.map(unplaced),
        ...(request.replyTo ? { replyTo: request.replyTo.id } : {}),
        ...(request.emoji?.length ? { emoji: request.emoji } : {}),
        ...(request.previews?.length ? { previews: request.previews } : {}),
        failed: false,
      };
      // One refused before, which another tab may have had since. A new one
      // waits for nothing here: what is asked next must come after it.
      if (elsewhere.has(request.key) || (unsent.has(request.key) && !(await claim(request.key)))) {
        drop(request.key);
        throw new Problem("Another tab of the app has already sent or removed this message.", "ELSEWHERE");
      }
      const target = sessionOf(where);
      const others = target?.screen.pending.filter((p) => p.key !== request.key) ?? [];
      const foreign = (u: Upload) => u.where !== where || u.channel !== request.channel || u.root !== request.thread?.id;
      try {
        if (request.conversation && (request.thread || request.title)) {
          throw new Problem("Conversations have no threads or forum posts.");
        }
        // A file chosen for it that is gone (failed, or removed in another
        // tab) never lets the rest go without it.
        if (files.length < asked.length) pending.filesGone = true;
        if (pending.filesGone) throw new FilesGone("A file chosen for this message is gone. Attach it again, or send without it.");
        if (files.some(foreign)) throw new Problem("Those files belong to another conversation.");
        mustBeSure(where);
        if (!target) throw new Problem("Not connected yet.");
        target.screen.pending = [...others, pending];
        target.screen.notice = null;
        outgoing.set(request.key, { request, where, files });
        enqueueMessage(pending, request.key);
        if (saved?.wrote === false) {
          delete saved.wrote;
          void persist().catch((error: unknown) => console.warn("moose: that a message was written wasn't kept:", error));
        }
      } catch (e) {
        // Not taken: the page says so of the row it drew, and it is there
        // after a restart too.
        outgoing.delete(request.key);
        queued.delete(request.key);
        delete pending.waits;
        if (e instanceof FilesGone) pending.filesGone = true;
        // Those of another field stay there.
        for (const u of files.filter((u) => !foreign(u))) {
          if (pending.filesGone) dropUpload(u);
          else Object.assign(u, { message: request.key });
        }
        if (target) target.screen.pending = others;
        pending.failed = true;
        keepUnsent(where, pending, request);
        throw e;
      }
      push();
      return null;
    }
    case "sendAgain":
      await retrySend(request.key);
      return null;
    case "sendAsIs": {
      const sent = outgoing.get(request.key);
      if (!sent?.files || !queued.has(request.key)) return null;
      // Only what the person was told of: another may be stuck since.
      for (const u of sent.files) if (u.hidden === "stuck" && request.files.includes(u.id)) uploadAsIs(u.id);
      sent.files = sent.files.map((u) => uploads.get(u.id) ?? u);
      return null;
    }
    case "takeBack": {
      const sent = outgoing.get(request.key);
      const files = (queued.has(request.key) && sent?.files) || [];
      // One whose hidden data was left in can't be rid of it here any more
      // where only its server has it: it is chosen again, with the others.
      const back = files.some((u) => !u.bytes && !u.clean && !u.asIs && u.hidden) ? [] : files;
      // First, or they would go with it.
      if (back.length) {
        sent!.files = [];
        for (const u of back) {
          delete u.message;
          uploads.set(u.id, u);
        }
      }
      await mustRemove(request.key);
      const batch = crypto.randomUUID();
      // The field may keep that of another file; this was taken out of these.
      if (request.clean) for (const u of back) cleanUpload(u.id, true, batch);
      return { files: back.map((u) => u.id) } satisfies TakenBack;
    }
    case "discard": {
      const at = sessionOf(request.conversation ?? active);
      const screen = at?.screen;
      // The engine still sends one that didn't fail, but for one that waits
      // for the server's answer (`awaitsServer`).
      if (at && screen?.pending.some((p) => p.key === request.key && !p.failed)) {
        await mustRemove(request.key);
        return null;
      }
      if (screen) screen.pending = screen.pending.filter((p) => p.key !== request.key);
      if (await claim(request.key, true)) {
        filesOf(request.key).forEach(dropUpload);
        settled(request.key, "removed");
      } else drop(request.key);
      push();
      return null;
    }
    case "react":
    case "edit": {
      const where = writtenAt(request);
      const target = sessionOf(where);
      if (!target) throw new Problem("Not connected yet.");
      const k = placeKnown(where);
      if (k) mustBeSettled(k, request.channel, request.target);
      const old = request.op === "edit" && k ? withEdits(k, request.channel, request.target)[0] : undefined;
      if (old && old.sender !== k?.screen.view?.me) throw new Problem(EDIT_OLD_KEYS);
      if (old?.deleted || old?.deleting) throw new Problem("That message was deleted.");
      const message =
        request.op === "react"
          ? {
              kind: "reaction",
              target: request.target,
              targetRef: request.targetRef,
              emoji: request.emoji,
              custom: request.custom ?? null,
              remove: request.remove,
            }
          : {
              kind: "edit",
              target: request.target,
              targetRef: request.targetRef,
              text: request.text.trim(),
              emoji: request.emoji ?? [],
              previews: request.previews ?? [],
            };
      const thread = request.thread ? { id: request.thread.id, hash: request.thread.hash } : null;
      // It goes with its message, on every device and server.
      const its = k ? withEdits(k, request.channel, request.target)[0] : undefined;
      const lasting = its ? { disappearsAfter: its.disappearsAfter ?? 0, targetTime: its.serverTime } : {};
      orRefused(target.screen, () => {
        const sendId = request.op === "edit" ? b64(crypto.getRandomValues(new Uint8Array(16))) : undefined;
        const sent = target.session.send_content(request.channel, JSON.stringify({ ...message, ...lasting, thread, sendId }), Date.now());
        // In place of one that wasn't taken before.
        if (request.op === "edit") {
          const key = editKey(where, request.channel, request.target);
          keepEdit(key, { text: request.text.trim(), ref: request.targetRef, sent, sendId, tab: TAB });
          unstored.set(key, keptEdits.get(key)!);
        }
        target.flush();
      });
      if (k) markQueued(where, k);
      push();
      return null;
    }
    case "dropEdit": {
      const where = writtenAt(request);
      const k = placeKnown(where);
      keepEdit(editKey(where, request.channel, request.id), null);
      if (k) markQueued(where, k);
      push();
      return null;
    }
    case "deletingTells": {
      const k = conns.get(request.community);
      return k ? deletingTells(request.community, k, request.channel, request.id) : false;
    }
    case "deleteMessage": {
      const where = writtenAt(request);
      const target = sessionOf(where);
      const k = placeKnown(where);
      if (!target || !k) throw new Problem("Not connected yet.");
      if (!request.hide) {
        mustBeSettled(k, request.channel, request.id);
        // Told by number alone, it would show for the one beside it.
        if (k.screen.messages[request.channel]?.some((m) => m.id !== request.id && numberOf(m) === request.id)) throw new Problem(UNSETTLED);
      }
      target.screen.notice = null;
      deleteMessage(where, k, request.channel, request.id, request.hide === true, request.agreed === true);
      // Gone from view before the server is asked.
      push();
      target.flush();
      return null;
    }
    case "openThread": {
      const c = shown(on, "reads");
      leaveThread(c);
      c.thread = { channel: request.channel, root: request.root };
      // Those it has stay, whatever is let go of meanwhile.
      readingOf(active, c, request.channel)?.open(request.root);
      threadReading(c);
      push();
      void fetchThread(c);
      return null;
    }
    case "closeThread": {
      const c = conns.get(request.community);
      // Another may have been opened since.
      if (c?.thread?.channel !== request.channel || c.thread.root !== request.root) return null;
      // Nobody gets back to one whose first message shows no more: what waits
      // there would for ever. With replies it keeps its place, and one still
      // being deleted may come back.
      const first = threadRoot(c, c.thread);
      const shows = !!first && (!!first.deleting || replyCounts([first, ...(c.screen.messages[request.channel] ?? []).filter((m) => m.id !== first.id)]).has(first.id));
      if (goneThread(c) && !shows) for (const u of [...uploads.values()]) if (!u.message && u.where === c.host && u.channel === request.channel && u.root === request.root) dropUpload(u);
      leaveThread(c);
      push();
      return null;
    }
    case "setPins": {
      const c = shown(on);
      const session = engineOf(c)!;
      // The list names messages by number alone.
      if (unsettledIn(c.host, c, request.channel)) throw new Problem(UNSETTLED);
      session.set_pins(request.channel, JSON.stringify(request.pins), Date.now());
      c.screen.notice = null;
      flush(c);
      return null;
    }
    case "command": {
      const c = conns.get(request.community);
      if (!c || !engineOf(c)) throw new Problem("Not connected yet.");
      orRefused(c.screen, () => {
        engineOf(c)!.send_command(request.channel, request.bot, request.name, request.args, Date.now());
        flush(c);
      });
      push();
      return null;
    }
    case "botCard":
      try {
        return JSON.parse(bot_card(request.code)) as unknown;
      } catch (e) {
        // A card that opens but breaks a limit says which, so its owner
        // knows what to change.
        const over = e instanceof Error && /^over the limit: (.*)$/.exec(e.message);
        if (over) throw new Problem(`That bot card is over a limit (${over[1]}). Its owner can make the bot again within it.`);
        throw new Problem("That isn't a bot card. Copy the whole code `moose-bot card` printed.");
      }
    case "keepEmoji":
      if (!saved) return null;
      saved.emoji = request.used;
      await persist();
      return null;
    case "keepDrafts":
      for (const [key, draft] of Object.entries(request.drafts)) {
        if (draft) typed.set(key, draft);
        else typed.delete(key);
      }
      await keepDrafts(request.drafts);
      return null;
    case "attach":
      return attach(request.id, writtenAt(request), request.channel, request.root, request.file, request.size, request.clean ?? true, request.batch);
    case "cleanUploads": {
      const batch = crypto.randomUUID();
      for (const id of request.ids) cleanUpload(id, request.clean, batch);
      return null;
    }
    case "uploadAsIs":
      uploadAsIs(request.id);
      return null;
    case "contactCheck": {
      const theirs = contactKey(request.identity);
      checkVerifying(theirs).catch((error: unknown) => console.warn("moose: the key to verify wasn't compared:", error));
      return JSON.parse(contact_check(me!.identity, theirs)) as { number: string; qr: string };
    }
    case "checkContactCode": {
      const theirs = contactKey(request.identity);
      const found = check_contact_code(request.code, me!.identity, theirs);
      if (found === "matches") setVerified(theirs, true);
      return found;
    }
    case "setVerified":
      setVerified(contactKey(request.identity), request.verified);
      return null;
    case "friendLink": {
      const address = saved && info(keysOf(saved).document).address;
      if (!address || !me) throw new Problem("Make an account first.");
      return linkFor(friendLink(saved!.home, address.slice(0, address.lastIndexOf("@")), me.identity));
    }
    case "keyDoubtNumbers": {
      const doubt = doubtShown(request);
      if (!doubt || !me) return null;
      const number = (held: HeldKey) => (JSON.parse(contact_check(me!.identity, held.key)) as { number: string }).number;
      return { held: number(doubt.held), seen: number(doubt.seen) };
    }
    case "keyDoubtHome": {
      // Which of the two their home gives now.
      const doubt = doubtShown(request);
      const now = doubt && (await answerOf(request.address, true).catch(() => null));
      return !now ? "away" : now.identity === doubt.seen.key ? "seen" : now.identity === doubt.held.key ? "held" : "other";
    }
    case "keyDoubtDone": {
      const doubt = doubtShown(request);
      if (doubt) keyChecks.done(request.address, doubt.held.key, doubt.seen.key);
      return null;
    }
    case "keyChangeSeen": {
      const identity = b64OfHex(request.identity);
      if (identity) keyChangeSeen(identity);
      return null;
    }
    case "unattach": {
      const u = uploads.get(request.id);
      if (u) dropUpload(u);
      push();
      return null;
    }
    case "openFile":
      return fetchFile(request.where, request.channel, request.message, request.index);
    case "search": {
      const where = request.conversation ?? active;
      return search(where, !!request.conversation, request.everywhere, request.query, request.limit);
    }
    case "showFrom": {
      const of = await reading(request);
      if (of) return (await of.jump({ id: request.id })) !== null;
      return !!keeperOf(request)?.screen.messages[request.channel]?.some((m) => m.id === request.id);
    }
    case "threadOf": {
      const c = shown(on, "reads");
      const m = c.screen.messages[request.channel]?.find((m) => m.id === request.id);
      const place = placeOf(active, c);
      const [kept] = m || !place || !history ? [m] : await history.some(place, request.channel, [request.id]);
      if (!kept) return null;
      const forum = c.screen.view?.community?.channels.find((x) => x.id === request.channel)?.forum;
      return kept.thread?.id ?? (forum ? kept.id : null);
    }
    case "showAt":
      return (await (await reading(request))?.jump({ rank: request.rank })) ?? null;
    case "earlier":
      await (await reading(request))?.up(request.around);
      return null;
    case "later":
      await (await reading(request))?.down(request.around);
      return null;
    case "lastRead": {
      const place = request.conversation ?? active;
      const opened = openedAt.get(`${place}#${request.channel}`);
      const left = viewing.place !== place || viewing.channel !== request.channel;
      return opened === undefined || left ? readUpTo(place, placeKnown(place), request.channel) : opened;
    }
    case "latest":
      await (await reading(request))?.rest();
      return null;
    case "repairMessages":
      return repairMessages();
    case "warningDone":
      if (accountWarning() === wentBackWarning() && wentBack) {
        const { made } = wentBack;
        await store?.readOfBack(made);
        // It may have gone back once more meanwhile.
        if (wentBack?.made === made) wentBack = null;
        void askSystem(`mendTold ${made}`);
        push();
        return null;
      }
      if (saved?.olderLists) saved.olderLists.done = true;
      await persist();
      push();
      return null;
    case "lockLeftSeen":
      delete saved?.lockLeft;
      await persist();
      push();
      return null;
    case "listsFromSeen":
      delete saved?.listsFrom;
      await persist();
      push();
      return null;
    case "useListsHere": {
      if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device to change your saved lists.");
      let all = true;
      for (const item of request.items) {
        if (!listsLacking.includes(item)) continue;
        if (await vault.settle(item)) await goOnWith(item);
        else all = false;
      }
      if (!all) throw new Problem("Your server didn't save your lists. Try again in a moment.");
      if (saved.olderLists) saved.olderLists.done = true;
      await persist();
      push();
      return null;
    }
    case "warningSeen":
      warningSeen(request.warning);
      return null;
    case "viewing": {
      const left = viewing;
      if (request.place !== null && request.channel !== null && (left.place !== request.place || left.channel !== request.channel)) {
        openedAt.set(`${request.place}#${request.channel}`, readUpTo(request.place, placeKnown(request.place), request.channel));
      }
      viewing = { place: request.place, channel: request.channel, visible: request.visible };
      if (left.place !== viewing.place || left.channel !== viewing.channel) {
        if (left.place !== null && left.place !== viewing.place) tellOpen(left.place, null);
        if (viewing.place !== null) tellOpen(viewing.place, viewing.channel);
      }
      // Before the page is looked at after a while.
      sweepIfTime();
      if (left.place !== null && left.channel !== null && (left.place !== viewing.place || left.channel !== viewing.channel)) {
        const k = left.place.includes("/") ? findSpace(left.place) : conns.get(left.place);
        // What was read back there needn't be held while it isn't shown.
        if (k) void readings.get(k.screen.messages)?.get(left.channel)?.rest();
      }
      push();
      countViewed();
      // What the person just opened is saved read at once.
      if (readTimer) {
        clearTimeout(readTimer);
        readTimer = null;
        await persist();
      }
      return null;
    }
    case "notify": {
      const notify = notifySettings();
      if (!notify) throw new Problem("Make an account first.");
      if (request.on !== undefined) notify.on = request.on;
      if (request.text !== undefined) notify.text = request.text;
      if (request.on === false && saved?.token) {
        // Off: the home forgets this device's subscription, and servers
        // their wakes.
        notify.push = null;
        // Kept before the home answers, which it may never do.
        await persist();
        await authed(saved.token, "DELETE", "/v1/push/subscription").catch(() => null);
      }
      await persist();
      wakeAll();
      push();
      return null;
    }
    case "helpers":
      return helpers.handle(request.ask);
    case "strict":
      chooseStrict(request.choices, request.on);
      return null;
    case "status": {
      if (!saved) throw new Problem("Make an account first.");
      statuses.choose(request.choice, request.until);
      return null;
    }
    case "statusLine": {
      if (!saved) throw new Problem("Make an account first.");
      if (!statuses.say(request.emoji, request.text, request.until)) throw new Problem("That status is too long. Use fewer words.");
      return null;
    }
    case "idle":
      statuses.setIdle(request.idle);
      return null;
    case "statusAnyway": {
      if (saved) statuses.anyway(request.place, request.on);
      return null;
    }
    case "place": {
      await choosePlace(request.place, request);
      return null;
    }
    case "pushKey": {
      if (!saved?.token) throw new Problem("Sign in again on this device to turn on push.");
      const r = await authed(saved.token, "GET", "/v1/push/key").catch(() => null);
      if (!r || r.status === 429 || r.status >= 500) return null;
      if (!r.ok) throw new Problem("Your server doesn't send pushes yet.");
      return ((await r.json()) as { key: string }).key;
    }
    case "pushSubscription": {
      const notify = notifySettings();
      if (!notify || !saved?.token) throw new Problem("Sign in again on this device to turn on push.");
      let taken: PushTaken = "yes";
      if (!request.subscription) {
        notify.push = { on: false, problem: request.problem ?? "This browser can't receive pushes." };
      } else {
        const r = await authed(saved.token, "PUT", "/v1/push/subscription", request.subscription).catch(() => null);
        // 403: the home sends to public addresses only.
        const lan = `Your server finds no public address for ${request.by ? `${request.by}'s server` : "this browser's push service"}, so it can't send there.`;
        if (!notify.on) {
          // Turned off meanwhile: the home may have forgotten the earlier one before it took this one.
          taken = "no";
          await authed(saved.token, "DELETE", "/v1/push/subscription").catch(() => null);
        } else if (r?.ok) notify.push = { on: true };
        else if (!r || r.status === 429 || r.status >= 500) {
          taken = "later";
          if (!notify.push?.on) notify.push = { on: false, problem: "Your server couldn't take this device's push address just now. It is tried again." };
        } else if (r.status === 409) taken = "again";
        else {
          taken = "no";
          notify.push = { on: false, problem: r.status === 403 ? lan : "Your server refused this device's push address." };
        }
      }
      await persist();
      wakeAll();
      push();
      return taken;
    }
    case "home": {
      const back = saved?.conversations.find((e) => e.conversation === selected);
      // Come back to, the conversation with someone blocked isn't shown.
      if (!atHome && back && blockedIn(back)) selected = null;
      atHome = true;
      homeNotice = null;
      if (request.conversation !== undefined) {
        selected = request.conversation;
      }
      push();
      return null;
    }
    case "addFriend": {
      if (!saved || !me) throw new Problem("Make an account first.");
      homeNotice = null;
      const link = parseFriendLink(typedUrl(request.address));
      const who = link ? await friendAt(link) : await lookUp(request.address);
      if (who.identity === me.identity) throw new Problem("That's your own address.");
      if (request.identity && who.hex !== request.identity) {
        throw new Problem(`${who.address} belongs to someone else now, or they changed their keys. Ask them for their address and add it under Friends.`);
      }
      if (blocked().has(who.hex)) throw new Problem(`You blocked ${who.name}. Unblock them first, in Settings › Privacy and security.`);
      if (present(saved.friends).some((f) => f.identity === who.identity)) {
        throw new Problem(`${who.name} is already your friend.`);
      }
      const theirs = requests.find((r) => r.identity === who.identity);
      if (theirs) return serve({ op: "answerRequest", id: theirs.id, identity: theirs.hex, accept: true, anyway: request.anyway });
      await nobodyElse(who, request.anyway === true);
      await allow(who.identity, false);
      saved.asked[who.identity] = { address: who.address, name: who.name, at: Date.now() };
      enqueue(who.address, who.identity, { type: "friendRequest", dmsAtHome: saved.dmsAtHome });
      push();
      return null;
    }
    case "answerRequest": {
      if (!saved || !me) throw new Problem("Make an account first.");
      const request_ = requests.find((r) => r.id === request.id);
      if (!request_) throw new Problem("That request was already answered.");
      if (request_.hex !== request.identity) throw new Problem("That is another request by now. Look at your requests again.");
      // Read now: a pass during the lookups below may swap the map.
      const theyHost = requestHosts.get(request_.id) ?? false;
      if (request.accept) {
        if (!(await verified(request_.address, request_.identity))) {
          throw new Problem(`${request_.address} doesn't confirm this request came from them, so it can't be accepted.`);
        }
        const found = await lookUp(request_.address);
        if (found.identity !== request_.identity) throw new Problem(`${request_.address} has just changed. Try again.`);
        await nobodyElse(found, request.anyway === true);
        const who = { ...request_, hex: found.hex };
        await befriend(
          who,
          { hex: who.hex, dmsAtHome: theyHost },
          { dmsAtHome: saved.dmsAtHome },
        );
        enqueue(who.address, who.identity, { type: "friendAccept", dmsAtHome: saved.dmsAtHome });
      }
      await persist();
      await account("DELETE", `/v1/inbox/${request_.id}`);
      inboxStrangers.delete(request_.id);
      requests = requests.filter((r) => r.id !== request_.id);
      push();
      return null;
    }
    case "cancelRequest": {
      if (!saved) return null;
      await forgetContact(request.identity);
      delete saved.asked[request.identity];
      saved.outbox = saved.outbox.filter((o) => !(o.recipient === request.identity && o.kind.type === "friendRequest"));
      await persist();
      push();
      return null;
    }
    case "block":
      await block(request.identity, request.name, request.address);
      return null;
    case "unblock":
      await unblock(request.identity);
      return null;
    case "removeFriend": {
      if (!saved) return null;
      await forgetContact(request.identity);
      saved.friends = JSON.parse(
        mark_entry(JSON.stringify(saved.friends), "identity", request.identity, false, Date.now(), "{}"),
      ) as FriendEntry[];
      // An ask kept after their group invite would otherwise accept their
      // next request on its own.
      delete saved.asked[request.identity];
      await persist();
      void syncVault("friends");
      push();
      return null;
    }
    case "startGroup": {
      if (!saved) throw new Problem("Make an account first.");
      const chosen = chosenFriends(request.identities);
      if (chosen.length >= GROUP_SIZE) throw new Problem(`A group holds up to ${GROUP_SIZE} people, you included.`);
      const key = await startConversation("group", chosen, request.name.trim());
      atHome = true;
      selected = key;
      push();
      return key;
    }
    case "renameGroup":
      actIn(groupOf(request.key), { kind: "rename", name: request.name.trim() });
      push();
      return null;
    case "setMessageTimer":
      actIn(changeable(request.key, "conversation"), { kind: "setMessageTimer", seconds: request.seconds });
      push();
      return null;
    case "timerSet":
      return timerSet(findSpace(request.key));
    case "addToGroup":
      await addToGroup(groupOf(request.key), chosenFriends(request.identities));
      push();
      return null;
    case "removeFromGroup": {
      // A ban, as their invite would let them back in after a kick.
      actIn(groupOf(request.key), { kind: "ban", member: request.member });
      const kept = saved?.spaces[request.key];
      if (kept) kept.invites = kept.invites.filter((i) => hexOf(i.identity) !== request.member);
      await persist();
      push();
      return null;
    }
    case "leaveGroup": {
      const s = groupOf(request.key);
      s.leaving = true;
      try {
        actIn(s, { kind: "leave" });
      } catch (e) {
        s.leaving = false;
        throw e;
      }
      push();
      return null;
    }
    case "restartGroup": {
      if (!saved || !me) throw new Problem("Make an account first.");
      const entry = present(saved.conversations).find((e) => e.conversation === request.key);
      if (!entry) throw new Problem("That conversation is gone already.");
      if (entry.replaced) throw new Problem("This group was started again already.");
      const members = findSpace(request.key)?.screen.view?.community?.members ?? [];
      const chosen = present(saved.friends).filter((f) =>
        members.some((m) => m.id === hexOf(f.identity) && m.id !== me!.hex),
      );
      if (chosen.length === 0) throw new Problem("No one else in this group is your friend, so there's no one to invite.");
      const key = await startConversation("group", chosen.slice(0, GROUP_SIZE - 1), entry.name || title(entry, findSpace(request.key)));
      replaceConversation(request.key);
      atHome = true;
      selected = key;
      push();
      return key;
    }
    case "moveConversation": {
      await moveConversation(request.key, request.to);
      push();
      return null;
    }
    case "setReplicas": {
      setReplicas(request.key, request.on);
      push();
      return null;
    }
    case "setNetworkCopies": {
      setNetworkCopies(request.key, request.on);
      push();
      return null;
    }
    case "setCommunityCopies": {
      setCommunityCopies(request.on, on);
      push();
      return null;
    }
    case "copyStates":
      return copyStates(on);
    case "moveCommunity":
      await moveCommunity(request.to, on);
      push();
      return null;
    case "revokeRevealingInvites": {
      const c = shown(on);
      if (!communityCopies(c)) throw new Problem("Copies of this community can't be kept on other servers from this app.");
      c.screen.notice = null;
      const revoked = engineOf(c)!.revoke_revealing_invites(Date.now());
      flush(c);
      push();
      if (!revoked) throw new Problem(c.screen.notice ?? "The invite links couldn't be revoked.");
      return null;
    }
    case "removeConversation": {
      if (!saved) return null;
      const entry = present(saved.conversations).find((e) => e.conversation === request.key);
      if (!entry) return null;
      // A direct conversation still a friend's is theirs to keep reading.
      // A group goes once its server, or its log, says this account isn't in
      // it: it goes on every device, and one that hasn't read the log, or
      // hasn't reached the server, can't tell.
      const s = findSpace(request.key);
      const out = s !== null && ((s.screen.view?.removed === true && !s.inIt) || joiningOf(s) === "refused");
      if (!entry.replaced && !(entry.kind === "group" && (out || isGone(entry)))) {
        throw new Problem("Only a conversation that was replaced, or a group whose server is gone or that you aren't in, can be removed.");
      }
      dropConversation(request.key);
      return null;
    }
    case "signOutHere":
      await signOutHere(request.anyway);
      return null;
    case "deleteAccount":
      return deleteAccount(request.recovery.trim(), request.confirmed);
    case "joinAgain":
      joinNow(shown(on));
      return null;
    case "changePassword":
      await sureOfAccount(request.compared);
      return await changePassword(request.current, request.next, request.recovery, request.passkey);
    case "askPassword":
      return await askPassword(request.next, request.current);
    case "cancelPassword":
      await cancelPassword();
      return null;
    case "passkeyAsk":
      return await api("/v1/account/passkey/login/start", {});
    case "moveAllow":
      return await moveAllow(request.host, request.way);
    case "passkeys":
      return await ownPasskeys();
    case "addPasskeyStart":
      return await addPasskeyStart();
    case "addPasskeyFinish":
      await addPasskeyFinish(request.adding, request.passkey, request.way);
      return null;
    case "removePasskey":
      await removePasskey(request.id, request.way);
      return null;
    case "linkByPasskey":
      await linkByPasskey(request.code, request.ceremony, request.passkey);
      return null;
    case "linkOpen":
      await linkOpen(request.link);
      return null;
    case "copyEndSeen":
      copyEnds(true);
      push();
      await persist();
      return null;
    case "noticesSeen":
      await noticesSeen(request.ids);
      return null;
    case "notMine":
      return notMine(request.ids);
    case "signIns":
      return signIns();
    case "endSignIn":
      // A home takes this from a device that showed its key.
      await proveSession();
      await refusal(await account("DELETE", `/v1/account/sessions/${request.id}`));
      return null;
    case "removeDevice":
      await takeOff(request.device, request.recovery);
      return null;
    case "eraseOther":
      if (!saved?.token) throw new Problem("Sign in again on this device to change your devices.");
      if (!(await sayRemoved(saved.token, request.device, request.recovery))) {
        throw new Problem("That device was on your account before this one, so this one can't erase it without your recovery key.");
      }
      await lookAtSignedOut();
      return null;
    case "removalErases":
      return (await homeDevices())?.erasable?.includes(request.device) ?? true;
    case "followKeys":
      if (saved?.heardKeys) await removed(true);
      return null;
    case "settings": {
      if (!saved) return null;
      const current = await account("GET", "/v1/account/settings");
      const settings = current.ok ? ((await current.json()) as Record<string, unknown>) : {};
      const response = await account("PUT", "/v1/account/settings", { ...settings, dms_at_home: request.dmsAtHome });
      if (!response.ok) throw new Problem(await refusalOf(response, "Your server"));
      saved.dmsAtHome = request.dmsAtHome;
      await persist();
      push();
      return null;
    }
    case "act": {
      const c = shown(on);
      if (cantTake(c)) return false;
      c.screen.notice = null;
      try {
        await keepClosed(handsOn(c), request.action);
      } catch (error) {
        c.screen.notice = (error as Error).message;
        c.screen.failures += 1;
        push();
        return false;
      }
      const { failures } = c.screen;
      engineOf(c)!.act(JSON.stringify(request.action), Date.now());
      flush(c);
      push();
      return c.screen.failures === failures;
    }
    case "letBe": {
      const c = conns.get(request.host);
      // What is gone meanwhile the engine passes over.
      if (!c || !engineOf(c)) return null;
      engineOf(c)!.let_be(request.id);
      flush(c);
      push();
      return null;
    }
    case "goOn": {
      const at = sessionOf(request.where);
      const went = at?.session.go_on(request.id) ?? false;
      at?.flush();
      push();
      return went;
    }
    case "takeAgain": {
      const c = conns.get(request.host);
      if (!c || !engineOf(c) || cantTake(c)) return false;
      c.screen.notice = null;
      const { failures } = c.screen;
      const takes = engineOf(c)!.take_again(request.id, Date.now());
      flush(c);
      push();
      return takes && c.screen.failures === failures;
    }
    case "keysShown": {
      if (!saved || saved.keysTold?.includes(request.member)) return null;
      tellingKeys.add(request.member);
      saved.keysTold = [...(saved.keysTold ?? []), request.member].slice(-KEYS_TOLD_KEPT);
      void persist();
      return null;
    }
    case "hostState":
      await askHost(request.wish);
      return null;
    case "changeLostRead": {
      const place = request.key ?? on ?? active;
      lostRead(place, request.text);
      // Gone from the screen, it is gone for good.
      await keepNow();
      const k = placeKnown(place);
      if (k) k.screen.changesLost = lostIn(place);
      push();
      return null;
    }
    case "nameAnew": {
      if (request.key !== undefined) {
        const s = groupOf(request.key);
        const { failures } = s.screen;
        s.screen.notice = null;
        const may = s.session!.name_anew(Date.now());
        afterSpace(connOf(s)!, s);
        push();
        return may && s.screen.failures === failures;
      }
      const c = shown(on);
      const { failures } = c.screen;
      if (cantTake(c)) return false;
      c.screen.notice = null;
      const may = engineOf(c)!.name_anew(Date.now());
      flush(c);
      push();
      return may && c.screen.failures === failures;
    }
    case "sendAnyway": {
      const c = shown(on);
      engineOf(c)!.send_anyway(request.channel, request.entry, Date.now());
      flush(c);
      push();
      return null;
    }
    case "ownerAway": {
      const target = sessionOf(request.conversation ?? on ?? active);
      if (!target) throw new Problem("Not connected yet.");
      target.session.answer_away(request.channel, request.since, request.send, Date.now());
      target.flush();
      push();
      return null;
    }
    case "offerCommunity": {
      const c = shown(on);
      const { failures } = c.screen;
      const recovery = request.recovery.trim() || unsavedRecovery();
      if (!recovery) throw new Problem("Enter your recovery key.");
      const m = memberOf(c.host);
      if (m && isStuck(m)) {
        throw new Problem("Your recovery key doesn't count in this community, so it can't hand it over.");
      }
      if (cantTake(c)) return false;
      const action = { kind: "offerCommunity", member: request.member, recovery, sealedRecovery: m?.sealedRecovery };
      try {
        engineOf(c)!.act(JSON.stringify(action), Date.now());
      } catch (error) {
        throw new Problem(error instanceof Error ? error.message : String(error));
      }
      c.screen.notice = null;
      flush(c);
      push();
      return c.screen.failures === failures;
    }
    case "report": {
      const c = shown(on);
      mustBeSettled(c, request.channel, request.id);
      orRefused(c.screen, () => {
        engineOf(c)!.report(request.channel, request.id, request.reason, request.comment, Date.now());
        flush(c);
      });
      push();
      return null;
    }
    case "fetchReports": {
      const c = shown(on, "reads");
      engineOf(c)!.fetch_reports();
      flush(c);
      return null;
    }
    case "closeReport": {
      const c = shown(on);
      c.screen.notice = null;
      engineOf(c)!.close_report(request.id, Date.now());
      flush(c);
      push();
      return null;
    }
    case "createInvite": {
      const c = shown(on);
      const root = c.screen.view?.community?.root;
      if (!root) throw new Problem("This community hasn't loaded yet, so there is no link to it. Try again once you're connected.");
      // Known before the link is made: one without the door opens nothing.
      await isHidden(c.community?.host ?? c.host);
      c.screen.notice = null;
      const hands = handsOn(c);
      let code: string | null = null;
      try {
        code = engineOf(c)!.create_invite(request.hours, request.maxUses, Date.now());
      } catch {
        // Refused: the engine says why in a failed event, handled below.
      }
      flush(c);
      push();
      if (code === null) throw new Problem(c.screen.notice ?? "The invite couldn't be made.");
      // Whoever gets it may open it at once.
      const { refused, waiting } = await hands.settled();
      if (refused || waiting) throw new Problem(refused ?? "The server hasn't answered, so there is no link yet. Try again once you're connected.");
      // At a hub the community moved to, the link names its space there.
      const at = c.community;
      const link = at
        ? `${originOf(at.host)}/invite#${code}.${root}.${at.space}`
        : `${originOf(c.host)}/invite#${code}.${root}`;
      const named = withNames(link, c.screen.view);
      const kept = keptOf(c);
      if (kept) {
        kept.links = { ...kept.links, [invite_id(code)]: named };
        void keepChoice();
      }
      return linkFor(named);
    }
    case "createPrivateChannel": {
      const c = shown(on);
      if (cantTake(c)) throw new Problem(c.screen.notice!);
      c.screen.notice = null;
      const left = await createPrivate(handsOn(c), request.channel);
      push();
      return left;
    }
    case "invites": {
      const c = shown(on, "reads");
      // The links it gives need the door, as a new one does.
      await isHidden(c.community?.host ?? c.host);
      return invitesOf(c);
    }
    case "recentOf":
      return recentOf(handsOn(shown(on, "reads")), request.member, Math.floor(Date.now() / 1000));
    case "remove": {
      const c = shown(on);
      c.screen.notice = null;
      const removed = await remove(handsOn(c), request.removal);
      c.screen.notice = removed.problem;
      push();
      return removed;
    }
    case "viewAs":
      return JSON.parse(engineOf(shown(on, "reads"))!.view_as(request.role)) as RoleSees;
    case "audit": {
      const engine = engineOf(shown(on, "reads"))!;
      const page = JSON.parse(engine.audit_log(request.person, request.kind, request.limit)) as AuditPage;
      const name = (id: string) => nameOf(engine, id);
      page.entries = page.entries.map((e) => ({
        ...e,
        removed: e.removed && { id: e.removed as unknown as string, name: name(e.removed as unknown as string) },
        authorName: name(e.author),
        reason: e.reason && visible(e.reason),
        parts: e.parts.map((p) => {
          if (typeof p === "string") return p;
          if ("member" in p) return { ...p, name: name(p.member) };
          return "name" in p ? { name: visible(p.name) } : p;
        }),
      }));
      return page;
    }
    case "signInPasskeyStart": {
      const started = await api<{ ceremony: string; options: unknown }>("/v1/account/passkey/login/start", {});
      signInCeremony = started.ceremony;
      return started.options;
    }
    case "signInPasskeyFinish": {
      const ceremony = signInCeremony;
      if (!ceremony) throw new Problem("Start again: the sign-in was interrupted.");
      signInCeremony = null;
      const device = await signingIn();
      const session = await api<{ token: string; name: string }>(
        "/v1/account/passkey/login/finish",
        { ceremony, credential: request.credential, device_key: device.deviceKey },
        "Can't reach your server. Check your connection and try again.",
      );
      const items = await vaultItems(session.token);
      const name = await passkeyWrapItem(request.credentialId);
      const wrapped = items.find((i) => i.item === name);
      let vaultKey: string | null = null;
      if (wrapped && request.prfOutput) {
        try {
          vaultKey = unwrap_for_passkey(wrapped.ciphertext, request.prfOutput, request.credentialId);
        } catch {
          vaultKey = null;
        }
      }
      if (!vaultKey) {
        void signOut(session.token);
        const hasPassword = items.some((i) => i.item === "wrap/password");
        throw new Problem(
          hasPassword
            ? "This browser can't unlock your account with this passkey. Use your password instead."
            : 'This browser can\'t unlock your account with this passkey. Choose "Use a signed-in device" below, or sign in on a browser that can, such as Chrome.',
          "NO_PRF",
        );
      }
      await signedInBy(session, device, vaultKey, items, { inviteCode: request.inviteCode });
      void tookSignIn({ prfOutput: request.prfOutput!, credentialId: request.credentialId });
      return null;
    }
    case "signUpAgain":
      return signUpAgain(request.password);
    case "signInRecovery":
      await signInRecovery(request.name, request.recovery.trim(), request.password, request.inviteCode, undefined, request.anyway);
      return null;
    case "signInPassword": {
      const { session, exportKey, device } = await underItsName(request.name, (name) =>
        signInByPassword(name, request.password, async (name) => {
          await dropPendingUnlessFor(name);
          return signingIn();
        }),
      );
      const items = await vaultItems(session.token);
      const wrapped = items.find((i) => i.item === "wrap/password");
      if (!wrapped) {
        void signOut(session.token);
        throw new Problem('This account has no password. Sign in with its passkey in a browser, or choose "Use a signed-in device" below.');
      }
      const vaultKey = unwrap_for_password(wrapped.ciphertext, exportKey);
      await signedInBy(session, device!, vaultKey, items, { inviteCode: request.inviteCode, byPassword: true });
      void tookSignIn({ exportKey });
      return null;
    }
    case "signInGoOn":
      await signInGoOn(request.anyway);
      return null;
    case "signInStop":
      signInStop();
      return null;
    case "linkStart":
      return await linkStart();
    case "linkCode":
      return await linkCode();
    case "linkFinish":
      return await linkFinish();
    case "moveTries": {
      const of = moving ? await triesOf(moving.handover.document) : undefined;
      if (of && request.has && (await moveTries(of)).length === 0) await noteTry(of, request.has, "unknown");
      return await moveTries(of);
    }
    case "forgetMoveTries":
      await forgetMoveTries();
      return null;
    case "linkKept":
      return await linkKept();
    case "linkUse":
      await linkUse(request.address, request.inviteCode);
      return null;
    case "linkDecline":
      await linkDecline();
      return null;
    case "linkCancel":
      if (linking) linking.ended = true;
      linking = null;
      return null;
    case "linkAccept":
      return await linkAccept(request.link);
    case "linkConfirm":
      await linkConfirm(request.code);
      return null;
    case "unsentCount":
      return unsent.size;
    case "keyChangeNeeds": {
      if (!saved?.token) throw new Problem("Sign in again on this device to change keys.");
      const items = await vaultItems(saved.token);
      const state = recoveryState();
      return { password: items.some((i) => i.item === "wrap/password"), names: ownNames(saved), keyHere: state === "plain" || state === "copy" };
    }
    case "changeKeysStart": {
      if (!saved?.token || !saved.vaultKey) throw new Problem("Sign in again on this device to change keys.");
      if (!request.passkey && request.password === null) {
        throw new Problem("Make a new passkey or a new password to change keys.");
      }
      if (request.password !== null) {
        const problem = await passwordProblem(request.password, ownNames(saved));
        if (problem) throw new Problem(problem);
      }
      keyChange?.password?.registration.free();
      keyChange = null;
      keysTaken = null;
      await sureOfAccount(request.compared);
      const shown = showsRecovery();
      const typed = request.recovery.trim();
      const copied = shown && copies.length > 0 && isRecoveryKey(typed) ? typed : undefined;
      const own = keysOf(saved).document;
      const current = (await homeDocument(homeName(saved))) ?? own;
      if (info(current).identity !== info(own).identity) {
        if (await lookForKeyChange()) {
          keysTaken = { copied };
          return null;
        }
        throw new Problem("Your server holds other keys for this account than this device. Try again in a moment.");
      }
      const unfinished = unfinishedIn(saved);
      if (unfinished.length > 0) {
        throw new Problem(
          `Your last change of keys hasn't reached ${unfinished.join(", ")} yet. It goes on by itself once the server there answers. If that server is gone, leave what was on it, then change your keys.`,
        );
      }
      if (!request.anyway) {
        // As it is before this device puts anything back, which would hide
        // what it can't.
        await vault.idle;
        const listing = await vault.list(() => vaultItems(saved!.token!));
        const lost = lostFrom(listing!, holdsItem, isVaultList);
        if (lost.length > 0) {
          void readVault();
          throw new Problem(listsLost(lost), LISTS_OLDER);
        }
        await readVault();
      }
      await syncVault("members");
      if (!saved?.token) throw new Problem("Sign in again on this device to change keys.");
      let made: Keys & { statement: string };
      // Each member key is replaced too, so a device that held the old
      // keys can no longer act in those communities either.
      const memberStatements: Record<string, string> = {};
      try {
        made = JSON.parse(change_keys(current, request.recovery.trim(), deviceLabel(), Date.now())) as typeof made;
      } catch (error) {
        throw new Problem(error instanceof Error ? error.message : String(error));
      }
      let members = saved?.members ?? [];
      for (const m of present(members)) {
        let next: { seed: string; statement: string };
        try {
          next = JSON.parse(rotate_member(m.seed, m.sealedRecovery, request.recovery.trim(), Date.now())) as typeof next;
        } catch {
          // Sealed to an earlier recovery key: this one stays, which the
          // person is told.
          members = withMember(members, m.root, { sealedTo: SEALED_TO_ANOTHER, former: [...(m.former ?? []), info(current).identity] });
          continue;
        }
        members = withMember(members, m.root, { seed: next.seed, sealedTo: info(current).recovery });
        memberStatements[m.root] = next.statement;
      }
      const registration = request.password !== null ? new PasswordRegistration(request.password) : null;
      try {
        const { displayName, address } = info(current);
        const response = await authed(saved.token, "POST", "/v1/account/rotate/start", {
          ...(request.passkey ? { display_name: displayName || address } : {}),
          ...(registration ? { password_request: registration.request } : {}),
        });
        await refusal(response);
        const started = (await response.json()) as { ceremony: string; passkey?: unknown; password_response?: string };
        keyChange = {
          ceremony: started.ceremony,
          made,
          members,
          memberStatements,
          passkey: request.passkey,
          anyway: !!request.anyway,
          shown,
          copied,
          recovery: typed,
          password:
            registration && request.password !== null
              ? { registration, password: request.password, response: started.password_response ?? "" }
              : null,
        };
        return started.passkey ?? null;
      } catch (error) {
        registration?.free();
        throw error;
      }
    }
    case "changeKeysFinish": {
      const change = keyChange;
      keyChange = null;
      if (!change && keysTaken) {
        const { copied } = keysTaken;
        keysTaken = null;
        return lastSight(copied);
      }
      if (!change || change.passkey !== (request.passkey !== null)) {
        change?.password?.registration.free();
        throw new Problem("Start again: the key change was interrupted.");
      }
      try {
        const last = await finishKeyChange(change, request.passkey);
        await typedRecovery(change.shown);
        void helpers.read();
        return last;
      } finally {
        change.password?.registration.free();
      }
    }
    case "callChecked": {
      const kept = saved?.servers[active];
      if (kept?.callCheck) {
        delete kept.callCheck;
        await persist();
      }
      push();
      return null;
    }
    case "refreshRecovery":
      await syncVault("members");
      if (!isLocked()) await lockToRecovery();
      push();
      return null;
    case "askCompared":
      return await lookWhose(request.recovery);
    case "checkRecovery":
      await sureOfAccount(request.compared);
      return await checkRecovery(request.recovery);
    case "changeRecovery":
      await changeRecovery(request.recovery);
      await helpers.read();
      return null;
    case "saveProfile":
      await saveProfile(request);
      return null;
    case "signupOpen":
      return await signupOpen();
    case "setupLinkWorks":
      return await setupLinkWorks(request.token);
    case "fromBefore":
      return await fromBefore(request.claim);
    case "followMove": {
      if (!saved) return null;
      const asked = heardScreen();
      if (asked?.address !== request.address || asked.removed !== request.removed) {
        throw new Problem("What this device heard of your account has just changed. Look at the question again.");
      }
      const heard = saved.heardMove!;
      if (asked.removed) {
        await removed();
        return null;
      }
      delete saved.heardMove;
      saved.moveMine = true;
      await adopt(heard, "own");
      await persist();
      push();
      return null;
    }
    case "refuseMove":
      await refuseMove();
      return null;
    case "canTellHome":
      return signedInAtHome();
    case "door": {
      await offer(request.host, request.door);
      const waiting = allConns().filter((c) => c.host === request.host && !c.socket && !c.closed && !c.halted);
      for (const c of waiting) {
        if (c.retryTimer) clearTimeout(c.retryTimer);
        connect(c);
      }
      if (!request.wait) return null;
      const leads = (await enter(request.host)) === request.door;
      return { leads, refused: isRefused(request.host, request.door), known: !!saved && hostNaming(Object.keys(saved.servers), serverName(request.host)) !== undefined };
    }
    case "linkTo": {
      const hidden = await isHidden(request.host);
      return { link: linkFor(`${originOf(request.host)}${request.path}`), needsDoor: hidden && !doorOf(request.host) };
    }
    case "ownLink": {
      const { host } = location;
      if (!(await isHidden(host)) || !doorOf(host)) return null;
      const link = linkFor(`${originOf(host)}/`);
      return { link, qr: qr_svg(link) };
    }
    case "mayMove":
      return (await homeDevices())?.may_move ?? true;
    case "renamedRead": {
      if (saved?.renamedFrom || saved?.nameTaken) {
        delete saved.renamedFrom;
        delete saved.nameTaken;
        await persist();
      }
      push();
      return null;
    }
    case "recoveryOpen":
      return await openRecovery(request.by);
    case "recoverySaved": {
      await recoverySaved(request.key);
      push();
      return null;
    }
  }
}

/// The open doubt a page shows, if it is still the one it shows: what a
/// person answers about two keys counts for no others.
function doubtShown({ address, held, seen }: { address: string; held: string; seen: string }) {
  const doubt = keyChecks.open(address);
  if (doubt && (hexOf(doubt.held.key) !== held || hexOf(doubt.seen.key) !== seen)) {
    throw new Problem(`What is known of ${doubt.name}'s keys has just changed. Close this and look again.`);
  }
  return doubt;
}

/// What people are told of a failure that has no sentence of the app's.
/// The browser's own words for one of its parts failing (storage, say:
/// "Uncaught exception in event handler.") tell them nothing.
function plainly(error: unknown): string {
  if (error instanceof DOMException && error.name === "TimeoutError") return "Can't reach your server. Check your connection and try again.";
  if (isDiskFull(error)) return `This device is full. ${roomWanted(lastFree())}, then try again.`;
  if (error instanceof DOMException) return "This browser couldn't do that just now. Try again, and reload the app if it goes on.";
  return error instanceof Error ? error.message : String(error);
}

onmessage = async (event: MessageEvent<Envelope>) => {
  const { id, request, on } = event.data;
  let reply: ReplyEnvelope["reply"];
  try {
    if (given) await given;
    reply = { ok: true, value: await serve(request, on) };
  } catch (error) {
    if (error instanceof Problem) {
      reply = { ok: false, message: error.message, code: error.code, ...(error.identity && { identity: error.identity }) };
    } else {
      console.error("moose worker:", error);
      reply = { ok: false, message: plainly(error) };
    }
  }
  // An answer never comes before the screen it speaks of.
  await onDisk();
  pushNow();
  postMessage({ id, reply } satisfies ReplyEnvelope);
};

postMessage({ type: "running" } satisfies Push);
