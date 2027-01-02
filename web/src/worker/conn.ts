// The shapes the worker and its services share: a connection, a conversation,
// what keeps their messages, and what an engine tells of them. Types, and what
// can be told from them alone.

import type {
  CallEvent,
  ChatMessage,
  ConversationScreen,
  CustomEmoji,
  HostState,
  LinkPreview,
  Poll,
  Report,
  Screen,
  ThreadRef,
  View,
  WakeLevel,
} from "../shared/protocol";
import type { LibraryNote } from "../shared/library";
import type { FileInfo } from "../shared/protocol/files";
import { numberOf } from "../shared/rich";
import type { KeptMessage, SearchHit } from "../shared/store";
import type { Session } from "../wasm/moose_wasm.js";
import type { Answer as PostsAnswer } from "../forum";
import type { ThreadAnswer, ThreadReading } from "../thread";
import type { Problem } from "../problem";

/// A file as a message carries it, with what fetches and opens it.
/// paddedSize: what the file was padded to before sealing, absent or 0 for one
/// sent unpadded.
export type ArrivedFile = FileInfo & { readSecret: string; key: string; paddedSize?: number; width?: number; height?: number };

/// A place whose server can wake this device.
export interface Wakeful {
  /// What became of this device's wake here since it last signed in: to be
  /// asked for, asked for at a level, or not to be had. Absent before that.
  wakeAsked?: "due" | WakeLevel | "failed";
  /// What the latest ask told: the level, and the chosen places as JSON.
  wakeTold?: { level: string; places: string };
  /// The name last kept for its pushes.
  wakeName?: string;
}

/// One server's session and connection.
export interface Conn extends Wakeful {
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
  keptFor: Session | null;
  marked?: boolean;
  keptShown?: Promise<void>;
  dropped: Set<string>;
  /// Signed in with a member key (its community's), so it hosts no
  /// conversations: those go on a connection signed in with the identity.
  member: boolean;
  /// The thread the page shows, by its first message.
  thread: OpenThread | null;
}

export interface OpenThread {
  channel: number;
  root: number;
  /// Once its first message is here.
  reading?: ThreadReading;
  /// Its first message as last seen: a session made anew begins without it.
  seen?: Pick<ChatMessage, "sender" | "ref" | "sentAt" | "serverTime" | "disappearsAfter" | "received">;
  /// Its server, asked for it, had it no more.
  missing?: boolean;
}

/// A conversation's session, on its host's connection.
export interface Space extends Wakeful {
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
    | "keyChange"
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
}

/// A community's or conversation's session, as its kept messages need it.
export interface Keeper extends Wakeful {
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

/// What is unsettled of the numbers in a place.
export interface Unsettled {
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

/// A message the engine has not sent, as it gives it.
export type Unsent = Pick<ChatMessage, "channel" | "text"> & {
  ref: string;
  sendId: string;
  /// Unix seconds, 0 where that isn't known.
  queuedAt: number;
  disappearsAfter: number;
  thread: ThreadRef | null;
  title: string;
  tags: number[];
  attachments: (ArrivedFile & { attachSecret?: string })[];
  replyTo: number | null;
  targetRef: string | null;
  emoji: CustomEmoji[];
  previews: LinkPreview[];
  poll: Poll | null;
  /// Where slow mode alone refused it: seconds until it may go.
  wait?: number;
  /// Whether it was refused as its server has not all of its files, or no
  /// longer. Else it has them still.
  filesMissing?: boolean;
  /// The release set it publishes, and what it says of a library.
  set?: string | null;
  library?: LibraryNote | null;
};

/// An edit the engine has not sent, as it gives it: of message `target`,
/// whose ref is `targetRef`.
export interface UnsentEdit {
  channel: number;
  target: number;
  targetRef: string;
  /// A forum post's; empty for anything else.
  title: string;
  /// Null where the edit leaves the post's tags.
  tags: number[] | null;
  text: string;
  sendId: string;
  /// Unix seconds; 0 where an older version queued it.
  queuedAt: number;
  emoji: CustomEmoji[];
  previews: LinkPreview[];
  library?: LibraryNote | null;
}

export type EngineEvent =
  | { type: "signedIn"; member: boolean }
  | { type: "spaceCreated"; space: string }
  | { type: "spaceRefused"; message: string }
  | { type: "wakeRefused"; message: string }
  /// The log goes on with its other side, which this session follows now.
  | { type: "superseded" }
  | ({ type: "hostState"; needsOwner?: boolean } & HostState)
  | { type: "inboxChanged" }
  | { type: "changed" }
  | { type: "ready"; channel: number }
  | { type: "historyRead"; channel: number; newest: number | null }
  /// The answer to `load_posts`; `next` is null where the server refused.
  | { type: "postsRead"; channel: number; before: number; newest: boolean; next: number | null; posts: PostsAnswer["posts"] }
  /// The headlines asked for in the threads of `roots` have arrived.
  | { type: "headlinesRead"; channel: number; roots: number[] }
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
  | { type: "setOpened"; handle: number; set: string; room: number }
  | { type: "setRefused"; handle: number; why: string }
  | { type: "setsRead"; channel: number; sets: { set: string; thread: number; addsTo: number; openedAt: number; files: { blob: string; size: number; complete: boolean }[] }[] }
  /// `unsent`: the message given up, where one was.
  | { type: "failed"; channel: number | null; message: string; unsent: Unsent | null }
  | { type: "admissionRefused"; message: string }
  | { type: "deleted"; channel: number; id: number }
  /// A message that can't be opened; `member`, whose device the server says
  /// sent it, by the log.
  | { type: "unopened"; channel: number; id: number; serverTime: number }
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
  | CallEvent;

/// A message event as the engine gives it (crates/wasm `event_json`): what
/// a message lacks is null there.
export type ArrivedMessage = Omit<ChatMessage, "firstSentAt" | "attachments" | "replyTo" | "targetRef" | "reaction" | "edit" | "postState" | "tags" | "deletion" | "received" | "library" | "poll" | "vote"> & {
  library?: LibraryNote | null;
  poll: Poll | null;
  vote: NonNullable<ChatMessage["vote"]> | null;
  tags?: number[] | null;
  firstSentAt?: number | null;
  attachments: ArrivedFile[];
  replyTo: number | null;
  targetRef: string | null;
  reaction: NonNullable<ChatMessage["reaction"]> | null;
  edit: NonNullable<ChatMessage["edit"]> | null;
  postState: Omit<NonNullable<ChatMessage["postState"]>, "byModerator"> | null;
  deletion: NonNullable<ChatMessage["deletion"]> | null;
};

/// The server's time (Unix seconds), by which messages are stamped: this
/// device's clock may be wrong.
export const serverNow = (k: Keeper) => Date.now() / 1000 + (k.screen.view?.serverAhead ?? 0);

/// Whether what is kept as `m`, from before a failover, is shown as the new
/// server gave it.
export function isGivenAgain(k: Keeper, m: KeptMessage): boolean {
  const { anew } = k;
  if (!anew?.channels.has(m.channel) || m.era === anew.era || !m.ref) return false;
  return !!k.screen.messages[m.channel]?.some((x) => x.ref === m.ref && x.sender === m.sender && anew.fresh.get(m.channel)?.has(x.id));
}

/// Gives `h`, found of `m`, the number it shows by where another message
/// has its own.
export function numbered(k: Keeper, h: SearchHit, m: KeptMessage): true {
  const { anew } = k;
  const name = `${m.channel}:${m.id}`;
  if (anew?.channels.has(m.channel) && m.era !== anew.era && anew.fresh.get(m.channel)?.has(m.id) && !anew.had.has(name)) {
    h.id = k.screen.messages[m.channel]?.find((x) => numberOf(x) === m.id && x.id !== m.id && x.ref === m.ref)?.id ?? m.id + 0.5;
  }
  return true;
}

/// The engines on `c`: its own, and its conversations'.
export function sessionsOf(c: Conn): Session[] {
  return [c.session, ...[...c.spaces.values()].map((s) => s.session)].filter((s) => s !== null);
}

export const awaitsMuch = (c: Conn) => sessionsOf(c).some((session) => session.awaits_much());
