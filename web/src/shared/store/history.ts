// Every message this device received, kept and read back (store.ts).

import type { ChatMessage, ThreadRef } from "../protocol";
import { disappeared, emptied } from "../deletions";
import {
  dropForums,
  ENTRY,
  entryOf,
  FORUM,
  forumAt,
  isBefore,
  newForum,
  NOTHING,
  PostIndex,
  repliesTo,
  threadOf,
  type Change,
  type Cursor,
  type Entry,
  type Forum,
  type Listed,
  type Told,
} from "../postIndex";
import { changes, dueAt, isDue, strays, sweep } from "../expiry";
import { isDiskFull } from "../disk";
import { editsMessage, isSentAgain, namingNow } from "../rich";
import { matches, terms } from "../search";
import {
  HISTORY_DB,
  SEARCH_DB,
  StaleKey,
  isFull,
  saysDamage,
  type Damage,
  Connection,
  dropDatabase,
  everyOne,
  SIGN_IN,
  inTime,
  request,
  transaction,
  readAll,
} from "./connection";
import { seal, unseal, sameBytes } from "./seal";
import { type KeptMessage, type Place, type Row, type Key, MESSAGES, META, BYTES, GENERATION, openRows, openKeyed } from "./rows";
import { type SearchPlace, type SearchHit, type SearchResult, messageWords, hitOf, openSearch, SearchIndex } from "./searchIndex";

/// How many bytes of sealed messages a device keeps before the oldest go.
export const HISTORY_LIMIT = 2 * 1024 ** 3;

/// The time (Unix seconds) a message is filed under, by which the oldest go
/// where room is short: its server's, but never one that is yet to come.
const filedAt = (serverTime: number) => Math.min(serverTime, Math.floor(Date.now() / 1000) + 300);
/// Kept messages sealed again per transaction while re-keying.
const REKEY_BATCH = 500;
/// As they lie in the messages' database: sealed, under the same names.
export type Rescued = { rows: Row[] } | { files: { key: Key; index: number; of: KeptFile; sealed: Uint8Array }[] };
/// How long one reading may take before nothing more is asked of a damaged
/// database: nothing of it is deleted then.
const RESCUE_READ_MS = 20_000;
/// A database that doesn't open is tried once more after this long.
const SHUT_AGAIN_MS = 1_000;

/// Whether `edit` gives `target` the text it shows (web/src/shared/rich.ts
/// `editsMessage`), newer than any edit it already shows.
type Editing = Pick<KeptMessage, "id" | "sender" | "ref" | "was" | "targetRef" | "edit" | "reaction" | "deleted" | "shown">;
export function edits(edit: Editing, target: Editing): boolean {
  return !target.edit && !target.reaction && !target.deleted && editsMessage(edit, target) && (target.shown?.by ?? 0) <= edit.id;
}

/// What `now` takes over from `old`, the same message before it was sent
/// again (rich.ts, `isSentAgain`).
export function takenOver(now: KeptMessage | ChatMessage, old: KeptMessage | ChatMessage, read: boolean): Pick<KeptMessage, "was" | "received" | "shown"> {
  const [first] = [old, old.was, now.was].filter((x) => x !== undefined).sort((a, b) => a.id - b.id);
  const { shown } = old as KeptMessage;
  // A shorter time counts from when it came again.
  const received = old.disappearsAfter === now.disappearsAfter ? Math.min(old.received ?? Infinity, now.received ?? Infinity) : Infinity;
  return {
    was: { id: first.id, ...(first.hash ? { hash: first.hash } : {}), ...(read || old.was?.read || now.was?.read ? { read: true } : {}) },
    ...(received < Infinity ? { received } : {}),
    ...(shown && !(now as KeptMessage).shown ? { shown } : {}),
  };
}

/// Where what came to `place` after the failover `era` is kept until the
/// numbers there are settled.
export const sideOf = ({ where, root }: Place, era: number): Place => ({ where, root: `${root}#${era}` });

/// What the kept history is still to write: a message to keep, the id of
/// one to drop, with what names it where `answers` says so, or that of one
/// to leave only the place of (`History.empty`).
type Keeping = { place: Place; keep: KeptMessage };
/// `replies`: also those in its thread, which their server deletes with it.
type Dropping = { place: Place; channel: number; drop: number; answers: boolean; replies?: true };
type Emptying = { place: Place; channel: number; empty: number; sender: string; ref: string; hidden: boolean };
type Removing = Dropping | Emptying;
export type Unwritten = Keeping | Removing;
const removes = (each: Removing) => ("drop" in each ? each.drop : each.empty);
/// About how many characters of those go with a save of the account: past
/// it a save waits for the history to write some, as while a device reads
/// many pages at once. A history that can't be written isn't waited for;
/// once it has failed `FAILING` times over, only the newest go.
export const UNWRITTEN_MAX = 4_000_000;
const ROOM_WAIT_MS = 10_000;
const FAILING = 3;
export const weight = (each: Unwritten) => ("keep" in each ? JSON.stringify(each.keep).length : 0) + 200;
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

  /// As `History.dropThread`.
  dropThread(place: Place, channel: number, id: number, went: (replies: number[]) => void) {
    const replies = this.all.flatMap((each) =>
      "keep" in each && each.place.where === place.where && each.place.root === place.root && each.keep.channel === channel && each.keep.thread?.id === id ? [each.keep.id] : [],
    );
    for (const reply of replies) this.dropping({ place, channel, drop: reply, answers: true });
    this.dropping({ place, channel, drop: id, answers: true, replies: true });
    went(replies);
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

  /// The deletion stays among the rest: the history may hold the message.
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

/// A row to write, with what its message names, whether it is without
/// files, the key its pictures were kept under where that was another, and
/// what its channel's index holds of it.
type Writing = Row & { links?: Link[]; bare?: boolean; from?: Key; entry?: Entry };

/// Some of a forum's posts, each with its replies counted, and what edits and
/// reacts to them; how many posts there are, where that is known by now.
export interface SomePosts {
  posts: ListedPost[];
  changes: KeptMessage[];
  total: number | null;
}
export type ListedPost = KeptMessage & Required<Pick<KeptMessage, "replies" | "lastReplyAt" | "lastReply" | "here">>;

/// Messages in the order of their numbers, as a page is read. Where `changes`
/// are given, they are all that edits and reacts to them.
export interface Page {
  messages: KeptMessage[];
  changes?: KeptMessage[];
  more: boolean;
  /// The last number looked at: messages that can't be shown aren't given.
  /// Undefined where none was.
  end?: number;
  /// Of a thread: older messages of the channel are still to be looked through
  /// for its replies.
  deeper?: boolean;
}
/// The kept messages of a channel, or of a thread in it (`inThread`), as they
/// are read page by page (reading.ts).
export type Kept = Pick<History, "earlier" | "later" | "some" | "count" | "idAt">;

/// The same for the replies in a thread. The channel may not all be looked
/// through for them yet: then `later` gives those found so far, and `count` is
/// at least 1.
export interface KeptReplies extends Kept {
  /// Looks through the channel back to message `from`.
  through(from: number): Promise<void>;
}

/// Messages of one channel that went, and what is left of those whose place
/// stays.
export type Expired = Place & { channel: number; gone: number[]; left: KeptMessage[] };

/// A channel's messages that are over and still kept: those not shown, and
/// those of which the place is, for the replies that need it.
interface Hidden {
  gone: Set<number>;
  places: Set<number>;
}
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
/// root, channel]`.
const LINKED = "linked";
/// In `META`: what 0.17.2 noted of a channel, as `[TIMED, where, root,
/// channel]`. It names a place, so it goes with it.
const TIMED = "timed";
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
/// Messages taken into a channel's index at a time.
const TAKEN = 1000;
/// How often some that changed meanwhile are tried again at once.
const SWEEP_TRIES = 3;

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
  private threads = new WeakMap<Dropping, (replies: number[]) => void>();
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
  /// The channels being taken into their index, and those whose index was
  /// found to be of just what is kept.
  private taking = new Map<string, number>();
  private compared = new Set<string>();
  /// The indexes that a full disk has no room for (`roomless`), and what is
  /// still to change in them.
  private crowded = new Map<string, PostIndex>();
  private crowding: Promise<unknown> = Promise.resolve();
  private roomless = false;
  /// Hears that all of a forum is in its index now.
  counted: (place: Place, channel: number) => void = () => {};
  /// Hears of posts with fewer replies than they had.
  fewer: (place: Place, channel: number, posts: ReadonlySet<number>) => void = () => {};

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
    // Tabs of the key before write nothing from here on, or from when there
    // is room for that (`claim`).
    if (older && generation) {
      const has = await transaction(db, "readonly", (tx) => request<unknown>(tx.objectStore(META).get(GENERATION)));
      if (has !== generation) {
        await transaction(db, "readwrite", async (tx) => void tx.objectStore(META).put(generation, GENERATION)).catch((error: unknown) => {
          if (!isDiskFull(error)) throw error;
        });
      }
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
        // Forums too are looked through again.
        bytes -= await dropForums(meta, FORUMS_ALL);
        this.crowded.clear();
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
    return (async () => {
      const found: { channel: number; id: number; m: KeptMessage | null; is: T }[] = [];
      // In parts, so that whatever else is read or written takes its turn between.
      for (let after: Key | null | undefined; after !== null; ) {
        const from: IDBValidKey = after ?? [place.where, place.root];
        after = await this.run("look for deleted messages", async () => {
          const rows: Row[] = await readAll<Row>(this.db, MESSAGES, IDBKeyRange.bound(from, [place.where, place.root, []], true), REKEY_BATCH);
          const opened = new Map((await openKeyed(this.key, rows, this.older)).map(({ k, message }) => [JSON.stringify(k), message]));
          for (const { k } of rows) {
            const m = opened.get(JSON.stringify(k)) ?? null;
            const is = judge(k[2], k[3], m);
            if (is !== null) found.push({ channel: k[2], id: k[3], m, is });
          }
          return rows.length < REKEY_BATCH ? null : rows[rows.length - 1].k;
        });
      }
      return found;
    })();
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
          if (!isFull(error) || isDiskFull(error)) throw error;
          // Pictures can be fetched again, messages can't.
          if (await this.dropFiles()) continue;
          if (await this.dropIndexes()) continue;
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
  /// On a full disk that is done with the first write there is room for.
  async claim(): Promise<void> {
    // Mostly there is nothing to write.
    if ((await transaction(this.db, "readonly", (tx) => this.claims(tx))).length === 0) return;
    this.unclaimed = true;
    await transaction(this.db, "readwrite", (tx) => this.claimIn(tx)).catch((error: unknown) => {
      if (!isDiskFull(error)) throw error;
      console.warn("moose: no room to note whose the messages kept are; they are read all the same");
    });
  }

  private unclaimed = false;

  /// What `claim` is to write.
  private async claims(tx: IDBTransaction): Promise<(() => void)[]> {
    const meta = tx.objectStore(META);
    const [kept, signIn] = await Promise.all([GENERATION, SIGN_IN].map((key) => request<unknown>(meta.get(key))));
    const all: (() => void)[] = [];
    const lacks = kept === undefined || (!!this.older && kept !== this.generation);
    if (lacks && this.generation !== null) all.push(() => meta.put(this.generation, GENERATION));
    if (signIn !== this.signIn && this.signIn !== undefined) all.push(() => meta.put(this.signIn, SIGN_IN));
    return all;
  }

  private async claimIn(tx: IDBTransaction): Promise<void> {
    if (!this.unclaimed) return;
    tx.addEventListener("complete", () => (this.unclaimed = false));
    (await this.claims(tx)).forEach((write) => write());
  }

  /// Throws `StaleKey` when another tab set a lock, or signed out or in,
  /// after this one opened.
  private async checkGeneration(tx: IDBTransaction): Promise<void> {
    await this.claimIn(tx);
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

  private async keepNow(all: (Keeping & { from?: Key })[], gone: Key[] = []): Promise<() => Promise<void>> {
    const going = new Set(gone.map((k) => JSON.stringify(k)));
    const batch = all.map(({ place, keep: message, from }) => ({
      from,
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
      if (!same && going.has(JSON.stringify(k))) continue;
      // One that doesn't open is skipped by openRows and left as kept.
      const stored = await readAll<Row>(this.db, MESSAGES, IDBKeyRange.only(k));
      const target = same?.message ?? (await openRows(this.key, stored, this.older))[0];
      if (!target || !edits(message, target)) continue;
      const shown = { text: message.text, by: message.id, ...(message.title ? { title: message.title } : {}) };
      if (same) same.message = { ...same.message, shown };
      else batch.push({ from: undefined, row: { k, t: filedAt(target.serverTime) }, message: { ...target, shown } });
    }
    const rows: Writing[] = await Promise.all(
      batch.map(async ({ row, message, from }) => {
        const sealed = await seal(this.key, message, row.k);
        // The sealed text, and about what its key and fields take.
        return { ...row, ...sealed, n: sealed.data.byteLength + 64, ...noted(message), links: linksOf(message), bare: !message.attachments?.length, entry: entryOf(message), ...(from ? { from } : {}) };
      }),
    );
    const { replaced, dropped } = await this.put(rows, gone, { older: await this.untaken(rows) });
    return async () => {
      await this.index.added(batch.map(({ row, message }) => ({ k: row.k, message, replaced: replaced.has(JSON.stringify(row.k)) })));
      await this.index.removed([...gone, ...dropped]);
    };
  }

  /// Settles the numbers of `channel` at `place` after failovers. The copy
  /// went up to message `to`: what was kept above it goes, as the server gave
  /// those numbers anew, and what came since (at `sides`, the last failover's
  /// last) takes its place, in one write. Null for `to`: that isn't known, and
  /// nothing goes: what is here under a number given anew stays just after it.
  /// What is here twice, by its ref, is kept once. Safe to repeat.
  settle(place: Place, channel: number, to: number | null, sides: Place[], era: number): Promise<void> {
    return this.run("settle the messages after a failover", async () => {
      await this.follow();
      const within = ({ where, root }: Place) => IDBKeyRange.bound([where, root, channel], [where, root, channel, []]);
      const beside: Key[] = [];
      const read = async (at: Place) => {
        const messages: KeptMessage[] = [];
        await this.eachRow(within(at), (k, m) => {
          beside.push(k);
          if (m) messages.push(m);
        });
        return messages;
      };
      const older: { at: Place; m: KeptMessage }[] = [];
      for (const at of sides.slice(0, -1)) older.push(...(await read(at)).map((m) => ({ at, m })));
      const last = sides.at(-1);
      const fresh = new Map((last ? await read(last) : []).map((m) => [m.id, m]));
      if (beside.length === 0 && to === null) return;
      const refs = new Map([...fresh.values()].filter((m) => m.ref).map((m) => [m.ref!, m.id]));
      const gone: Key[] = [];
      // The same message, by the number it had here: its pictures go along.
      const had = new Map<string, Key>();
      const puts: (Keeping & { from?: Key })[] = [];
      const side = (at: Place, id: number): Key => [at.where, at.root, channel, id];
      const here = new Set<number>();
      const hereByRef = new Set<string>();
      const nextTo = (id: number) => {
        let at = id + 0.5;
        while (here.has(at)) at = (at + id + 1) / 2;
        return at;
      };
      const moves: { k: Key; m: KeptMessage }[] = [];
      await this.eachRow(within(place), (k, m) => {
        const id = k[3];
        const again = m?.ref ? refs.get(m.ref) : undefined;
        const stands = to === null || id <= to || m?.era === era || again === id;
        if (!stands || (again !== undefined && again !== id)) {
          if (again !== undefined && again !== id) had.set(m!.ref!, k);
          return void gone.push(k);
        }
        // Above `to` only by the new server's word: a second time it must
        // still count.
        if (to !== null && id > to && m && m.era !== era) puts.push({ place, keep: { ...m, era } });
        if (again === id) fresh.delete(id);
        else if (to === null && m && m.era !== era && fresh.has(id)) return void moves.push({ k, m });
        here.add(id);
        if (m?.ref) hereByRef.add(m.ref);
      });
      for (const { k, m } of moves) {
        const id = nextTo(k[3]);
        puts.push({ place, keep: { ...m, id }, from: k });
        gone.push(k);
        here.add(id);
        if (m.ref) hereByRef.add(m.ref);
      }
      for (const m of fresh.values()) {
        // By the server's word: what is here under its number is another.
        if (to === null && here.has(m.id)) continue;
        puts.push({ place, keep: { ...m, era }, from: (m.ref && had.get(m.ref)) || side(last!, m.id) });
        here.add(m.id);
        if (m.ref) hereByRef.add(m.ref);
      }
      // Nothing above what the last copy held, nor from a server whose
      // failover didn't count: they are read again.
      for (const { at, m } of older) {
        if (m.ref && hereByRef.has(m.ref)) continue;
        if (to !== null && (to === Number.MAX_SAFE_INTEGER || m.id > to || here.has(m.id))) continue;
        const id = here.has(m.id) ? nextTo(m.id) : m.id;
        puts.push({ place, keep: { ...m, id }, from: side(at, m.id) });
        here.add(id);
        if (m.ref) hereByRef.add(m.ref);
      }
      if (gone.length + puts.length > 0) await (await this.keepNow(puts, gone))();
      if (beside.length === 0) return;
      for (const at of sides) await this.remove(within(at));
      await this.index.removed(beside);
    });
  }

  /// Keeps once what `channel` holds twice from message `from` on, as it was
  /// sent again after its server was put back: by the newer number, with the
  /// pictures it had, and named by it in what names it. `read` says whether a
  /// message was read. Safe to repeat.
  once(place: Place, channel: number, from: number, read: (m: KeptMessage) => boolean): Promise<void> {
    return this.run("keep a message once", async () => {
      await this.follow();
      const { where, root } = place;
      const all: KeptMessage[] = [];
      await this.eachRow(IDBKeyRange.bound([where, root, channel, from], [where, root, channel, []]), (_, m) => m && all.push(m));
      const newest = new Map(all.filter((m) => m.ref).map((m) => [m.ref!, m]));
      const olds = all.filter((m) => m.ref && isSentAgain(m, newest.get(m.ref)!));
      if (olds.length === 0) return;
      const went = new Set(olds);
      const of = new Map<string, KeptMessage[]>();
      for (const old of olds) of.set(old.ref!, [...(of.get(old.ref!) ?? []), old]);
      const threads = new Map(olds.filter((m) => m.hash).map((m) => [`${m.id}:${m.hash}`, m]));
      const key = (m: KeptMessage): Key => [where, root, channel, m.id];
      const puts: (Keeping & { from?: Key })[] = [];
      for (const m of all) {
        if (went.has(m)) continue;
        let keep = m;
        let had: Key | undefined;
        if (newest.get(m.ref ?? "") === m) {
          for (const old of of.get(m.ref!) ?? []) {
            keep = { ...keep, ...takenOver(keep, old, read(old)) };
            if (old.attachments.length > 0 && m.attachments.length > 0) had = key(old);
          }
        }
        for (const old of [...(of.get(m.targetRef ?? "") ?? []), ...(m.thread ? [threads.get(`${m.thread.id}:${m.thread.hash}`)] : [])]) {
          if (old) keep = namingNow(keep, old, newest.get(old.ref!)!);
        }
        if (keep !== m) puts.push({ place, keep, ...(had ? { from: had } : {}) });
      }
      await (await this.keepNow(puts, olds.map(key)))();
    });
  }

  /// The newest `count` messages of `channel` from before its numbers last
  /// jumped by `by` or more; none where they never did.
  async beforeJump(place: Place, channel: number, by: number, count: number): Promise<KeptMessage[]> {
    return this.run("look for messages from before a restore", async () => {
      const { where, root } = place;
      const range = IDBKeyRange.bound([where, root, channel], [where, root, channel, []]);
      const keys = await transaction(this.db, "readonly", (tx) => request<IDBValidKey[]>(tx.objectStore(MESSAGES).getAllKeys(range)));
      const ids = keys.map((k) => (k as Key)[3]);
      const at = ids.findLastIndex((id, i) => i > 0 && id - ids[i - 1] >= by);
      if (at < 0) return [];
      const found: KeptMessage[] = [];
      const from = ids[Math.max(at - count, 0)];
      await this.eachRow(IDBKeyRange.bound([where, root, channel, from], [where, root, channel, ids[at - 1]]), (_, m) => m && found.push(m));
      return found;
    });
  }

  /// The channels messages are kept of at any of `places`.
  channelsOf(places: Place[]): Promise<number[]> {
    return this.run("look which channels messages are of", async () => {
      const found = new Set<number>();
      for (const { where, root } of places) await this.eachRow(IDBKeyRange.bound([where, root], [where, root, []]), (k) => found.add(k[2]));
      return [...found];
    });
  }

  /// Gives `each` the rows in `range`, some at a time, with null for one
  /// that doesn't open.
  private async eachRow(range: IDBKeyRange, each: (k: Key, m: KeptMessage | null) => void) {
    for (let from: IDBKeyRange = range; ; ) {
      const rows = await readAll<Row>(this.db, MESSAGES, from, REKEY_BATCH);
      const opened = new Map((await openKeyed(this.key, rows, this.older)).map(({ k, message }) => [JSON.stringify(k), message]));
      for (const { k } of rows) each(k, opened.get(JSON.stringify(k)) ?? null);
      if (rows.length < REKEY_BATCH) return;
      from = IDBKeyRange.bound(rows[rows.length - 1].k, range.upper, true, range.upperOpen);
    }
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

  /// As `dropAnswered`, with the replies in its thread and what names those;
  /// `went` hears which replies were kept.
  dropThread(place: Place, channel: number, id: number, went: (replies: number[]) => void) {
    const each: Dropping = { place, channel, drop: id, answers: true, replies: true };
    this.threads.set(each, went);
    this.hand([each]);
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
      const threads = new Map<number, number[]>();
      for (const each of its) {
        const id = removes(each);
        const m = kept.get(id);
        if ("drop" in each) {
          if (each.answers) naming.set(id, m?.ref ?? naming.get(id));
          if (each.replies) {
            const replies = threads.get(id) ?? [];
            threads.set(id, replies);
            told.push(() => this.threads.get(each)?.(replies));
          }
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
      // Edits and reactions come after the message they name, and replies
      // after the one that began their thread.
      let after: Key | null = naming.size > 0 ? at([...naming.keys()].reduce((least, id) => Math.min(least, id))) : null;
      while (after) {
        const rows: Row[] = await readAll<Row>(this.db, MESSAGES, IDBKeyRange.bound(after, at(Infinity), true), REKEY_BATCH);
        for (const m of await this.open(rows)) {
          const replies = m.thread && threads.get(m.thread.id);
          if (replies) {
            going.add(m.id);
            naming.set(m.id, m.ref);
            replies.push(m.id);
            continue;
          }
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
        return { k, t: filedAt(message.serverTime), ...sealed, n: sealed.data.byteLength + 64, ...noted(message), bare: true, entry: entryOf(message) };
      }),
    );
    const { dropped } = rows.length + gone.length > 0 ? await this.put(rows, gone, { deleted: true }) : { dropped: [] };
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
      const forums = this.indexes(tx);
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
        forums.note(row.k, null, true);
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
        forums.note(row.k, entryOf(message));
        if (!message.replies) meta.delete(key([ANSWERS, id, 0], id));
        if (places.has(id)) for (const kind of [FILE, FILES]) meta.delete(linkRange(kind, row.k));
        if (places.has(id)) expired.left.push(message);
      }
      // Not of one that is still there: it changed, or didn't open now.
      for (const key of due) {
        const row = await request<Row | undefined>(store.get(at(key[5])));
        if (row?.due !== key[1] && !moved.has(key[5])) meta.delete(key);
      }
      bytes += await forums.settle();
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

  /// Notes what names what in `channel`, and when each goes, unless that is
  /// noted. In parts, each in its turn;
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
      if (await request<unknown>(meta.get([LINKED, place.where, place.root, channel]))) return null;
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
      // First: with an index, each message is taken out of that one by one.
      await transaction(this.db, "readwrite", async (tx) => {
        await this.checkGeneration(tx);
        const meta = tx.objectStore(META);
        countBytes(meta, (await bytesIn(meta)) - (await dropForums(meta, IDBKeyRange.bound([FORUM, where], [FORUM, where, []]))));
      });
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
        await dropForums(meta, FORUMS_ALL);
        meta.put(signIn, SIGN_IN);
        // It may name a lock that went with that account.
        if (this.generation === null) meta.delete(GENERATION);
        else meta.put(this.generation, GENERATION);
        // That they are still to go is forgotten next.
      }, "strict");
      this.signIn = signIn;
      this.crowded.clear();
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
  earlier(place: Place, channel: number, before: number, count: number): Promise<Page> {
    return this.run("read messages", async () => {
      const range = IDBKeyRange.bound([place.where, place.root, channel], [place.where, place.root, channel, before], false, true);
      await this.linkOver(place, channel);
      const { rows, more, hidden } = await transaction(this.db, "readonly", async (tx) => {
        const hidden = await this.hidden(tx, place, channel);
        const its = hidden.get(channel);
        if (its) return { ...(await this.within(tx, range, count, true, its)), hidden };
        return { ...(await this.last(tx, range, count)), hidden };
      });
      return { messages: await this.shown(rows, hidden), more, end: rows[0]?.k[3] };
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
  later(place: Place, channel: number, after: number, before: number, count: number): Promise<Page> {
    return this.run("read messages", async () => {
      // One may be kept beside the number `after`.
      if (after >= before) return { messages: [], more: false };
      const range = IDBKeyRange.bound([place.where, place.root, channel, after], [place.where, place.root, channel, before], true, true);
      return this.first(place, channel, range, count);
    });
  }

  /// The first `count` messages of `range` in `channel`, and whether there
  /// are more.
  private async first(place: Place, channel: number, range: IDBKeyRange, count: number): Promise<Page> {
    await this.linkOver(place, channel);
    const { rows, more, hidden } = await transaction(this.db, "readonly", async (tx) => {
      const hidden = await this.hidden(tx, place, channel);
      const its = hidden.get(channel);
      if (its) return { ...(await this.within(tx, range, count, false, its)), hidden };
      const rows = await request<Row[]>(tx.objectStore(MESSAGES).getAll(range, count + 1));
      return { rows: rows.slice(0, count), more: rows.length > count, hidden };
    });
    return { messages: await this.shown(rows, hidden), more, end: rows.at(-1)?.k[3] };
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

  // -- Forums and threads --------------------------------------------------------

  /// Up to `count` posts of the forum `channel` after `after`, the one last
  /// written in first, and from where to go on; null where there are no more.
  /// While older messages are still to be looked through, the posts that surely
  /// come next, maybe none, after one part of those.
  async posts(place: Place, channel: number, after: Cursor | null, count: number, newest = false): Promise<SomePosts & { next: Cursor | null; partial: boolean }> {
    for (let took = false; ; took = true) {
      const page = await this.run("read posts", async () => {
        await this.linkOver(place, channel);
        return this.readIndex(place, channel, async (index, tx, { from, time }) => {
          const { posts, more } = await index.page(after, count, newest);
          const partial = from !== null;
          // One written in before all that was taken in may still be missing,
          // and by number one sent before it.
          const reached = newest ? (from ?? 0) - 1 : time;
          const sure = partial ? posts.filter(([at]) => at > reached) : posts;
          if (sure.length < count && partial && !took) return null;
          const read: Cursor = newest ? [from ?? 0, from ?? 0] : [time, Infinity];
          const last = sure.at(-1) ?? null;
          let next = more ? last : null;
          if (partial) next = sure.length === count ? last : after && isBefore(read, after) ? after : read;
          return { ...(await this.listed(index, tx, place, channel, sure.map(([, id]) => id), from)), next, partial };
        });
      });
      if (page) {
        this.takeRest(place, channel);
        return { ...(await this.openPosts(page)), next: page.next, partial: page.partial, total: page.total };
      }
      await this.run("look through a forum", () => this.takePart(place, channel));
    }
  }

  /// Those of the posts `ids` that are kept and listed.
  async somePosts(place: Place, channel: number, ids: number[]): Promise<SomePosts> {
    const page = await this.run("read posts", () =>
      this.readIndex(place, channel, (index, tx, { from }) => this.listed(index, tx, place, channel, ids, from)),
    );
    return page ? { ...(await this.openPosts(page)), total: page.total } : { posts: [], changes: [], total: null };
  }

  /// The replies kept in the thread under message `root` of `channel`.
  inThread(place: Place, channel: number, root: ThreadRef): KeptReplies {
    const thread = threadOf(root);
    const through = async (from: number) => {
      const there = async () => (await this.readIndex(place, channel, async (_, __, at) => at.from === null || at.from <= Math.max(from, root.id))) ?? false;
      while (await this.run("look through a channel", async () => !(await there()) && (await this.takePart(place, channel))));
    };
    /// `last`: those before the first looked through are left out, as some may
    /// still be missing between them.
    const page = async (after: number, before: number, count: number, last: boolean): Promise<Page | null> => {
      const read = await this.run("read a thread", () =>
        this.readIndex(place, channel, async (index, _, { from }) => {
          const deeper = last && from !== null && from > root.id;
          const above = deeper ? Math.max(after, from - 1) : after;
          const { ids, more } = above < before ? await index.replies(thread, above, before, count, last) : { ids: [], more: true };
          return { ids, more: more || deeper, deeper, changes: await index.changesOf(ids) };
        }),
      );
      if (!read) return null;
      const replies = new Set(read.ids);
      const found = await this.some(place, channel, [...read.ids, ...read.changes]);
      return { messages: found.filter((m) => replies.has(m.id)), changes: found.filter((m) => !replies.has(m.id)), more: read.more, deeper: read.deeper, end: read.ids.at(last ? 0 : -1) };
    };
    const none: Page = { messages: [], changes: [], more: false };
    return {
      some: (_, __, ids) => this.some(place, channel, ids),
      // Maybe none, with more to come, after one part of those not looked
      // through yet.
      earlier: async (_, __, before, count) => {
        let read = await page(0, before, count, true);
        if (!read || (read.deeper && read.messages.length < count)) {
          await this.run("look through a channel", () => this.takePart(place, channel));
          read = await page(0, before, count, true);
        }
        if (read?.deeper || !this.compared.has(channelName(place, channel))) this.takeRest(place, channel, root.id);
        return read ?? none;
      },
      later: async (_, __, after, before, count) => (after < before ? await page(after, before, count, false) : null) ?? none,
      // At least one where some may be missing still.
      count: async (_, __, before, after = 0) =>
        after >= before
          ? 0
          : ((await this.run("count replies", () =>
              this.readIndex(place, channel, async (index, _, { from }) =>
                Math.max(await index.count(thread, Math.max(after, 0), before), from !== null && from > Math.max(after, root.id) && before > root.id ? 1 : 0),
              ),
            )) ?? (before > root.id ? 1 : 0)),
      through,
      idAt: async (_, __, rank) => {
        const read = await this.run("find a reply", () => this.readIndex(place, channel, (index) => index.replies(thread, 0, Infinity, rank + 1, false)));
        return read?.ids[rank] ?? null;
      },
    };
  }

  /// Takes over what the server says of the replies to posts, and those of
  /// them into the index that are kept and weren't looked through yet; answers
  /// those of which it is news.
  told(place: Place, channel: number, posts: Told[]): Promise<number[]> {
    return this.run("note how many replies posts have", async () => {
      const crowded = await this.inMemory(place, channel);
      if (crowded) return crowded.told(posts);
      const missing = await this.readIndex(place, channel, async (index, _, { from }) => {
        const has = await Promise.all(posts.map(({ id }) => from === null || id >= from || index.has(id)));
        return posts.filter((_, i) => !has[i]).map((p) => p.id);
      });
      const older = missing?.length ? [...(await this.found(place, channel, missing)).values()] : [];
      const entries = older.map((m) => ({ id: m.id, entry: entryOf(m) }));
      return transaction(this.db, "readwrite", async (tx) => {
        await this.checkGeneration(tx);
        const meta = tx.objectStore(META);
        const index = await this.indexes(tx).of([place.where, place.root, channel, 0]);
        if (!index) return posts.map((p) => p.id);
        await index.takeIn(await stillKept(tx, place, channel, entries));
        const news = await index.told(posts);
        if (index.grown) countBytes(meta, (await bytesIn(meta)) + index.grown * ENTRY);
        return news;
      }).catch((error: unknown) => {
        if (!isFull(error)) throw error;
        // The page shows them all the same, and the server says so again.
        return posts.map((p) => p.id);
      });
    });
  }

  /// The indexes of the channels a transaction changes.
  private indexes(tx: IDBTransaction) {
    const meta = tx.objectStore(META);
    const found = new Map<string, Promise<PostIndex | null>>();
    const noted = new Map<string, { k: Key; all: Map<number, Change> }>();
    const fewer = (name: string, index: PostIndex) => {
      if (index.fewer.size === 0) return;
      const [where, root, channel] = JSON.parse(name) as [string, string, number];
      this.fewer({ where, root }, channel, new Set(index.fewer));
      index.fewer.clear();
    };
    /// That of the channel key `k` is of; null for one without.
    const of = ([where, root, channel]: Key) => {
      const name = channelName({ where, root }, channel);
      let index = found.get(name);
      if (!index) {
        index = forumAt(meta, where, root, channel).then((forum) => {
          if (!forum) return null;
          const index = PostIndex.onDisk(meta, forum.no);
          tx.addEventListener("complete", () => fewer(name, index));
          return index;
        });
        found.set(name, index);
      }
      return index;
    };
    return {
      of,
      /// Notes what became of the message at `k`, for `settle`.
      note: (k: Key, entry: Entry | null, deleted = false) => {
        const name = channelName({ where: k[0], root: k[1] }, k[2]);
        const its = noted.get(name);
        if (its) its.all.set(k[3], { entry, deleted });
        else noted.set(name, { k, all: new Map([[k[3], { entry, deleted }]]) });
      },
      /// Changes the indexes by what was noted: the last step of each
      /// transaction that notes anything. Answers how many bytes that takes.
      settle: async () => {
        let bytes = 0;
        for (const [name, { k, all }] of noted) {
          const index = await of(k);
          const had = index?.grown ?? 0;
          await index?.change(all);
          bytes += ((index?.grown ?? 0) - had) * ENTRY;
          const crowded = this.crowded.get(name);
          if (!crowded) continue;
          // Once it is so on the disk.
          tx.addEventListener("complete", () => {
            this.crowding = this.crowding
              .then(() => crowded.change(all))
              .then(() => fewer(name, crowded))
              .catch(() => this.crowded.delete(name));
          });
        }
        noted.clear();
        return bytes;
      },
    };
  }

  /// The index of `channel` where the disk has no room for it, if there is one:
  /// made anew where another tab changed what is kept.
  private async inMemory(place: Place, channel: number): Promise<PostIndex | null> {
    const name = channelName(place, channel);
    const crowded = this.crowded.get(name);
    if (!crowded) return null;
    await this.crowding;
    const kept = await transaction(this.db, "readonly", (tx) => request<number>(tx.objectStore(MESSAGES).count(channelRange(place, channel))));
    return kept === (await crowded.size()) ? crowded : this.remember(place, channel);
  }

  /// Makes the index of `channel` in memory.
  private async remember(place: Place, channel: number): Promise<PostIndex> {
    const all = new Map<number, Change>();
    await this.eachRow(channelRange(place, channel), (k, m) => all.set(k[3], { entry: m ? entryOf(m) : NOTHING }));
    const index = PostIndex.inMemory();
    await index.change(all);
    this.crowded.set(channelName(place, channel), index);
    return index;
  }

  private async readIndex<T>(place: Place, channel: number, read: (index: PostIndex, tx: IDBTransaction, of: Pick<Forum, "from" | "time">) => Promise<T>): Promise<T | null> {
    const crowded = await this.inMemory(place, channel);
    return transaction(this.db, "readonly", async (tx) => {
      if (crowded) return read(crowded, tx, { from: null, time: 0 });
      const meta = tx.objectStore(META);
      const forum = await forumAt(meta, place.where, place.root, channel);
      return forum && read(PostIndex.onDisk(meta, forum.no), tx, forum);
    });
  }

  /// The rows of posts `ids`, less what is over, with those of what changes
  /// them.
  private async listed(index: PostIndex, tx: IDBTransaction, place: Place, channel: number, ids: number[], from: number | null) {
    const hidden = await this.hidden(tx, place, channel);
    const gone = hidden.get(channel)?.gone;
    const store = tx.objectStore(MESSAGES);
    const row = (id: number) => request<Row | undefined>(store.get([place.where, place.root, channel, id]));
    const [total, posts] = await Promise.all([
      from === null ? index.total() : null,
      Promise.all(
        ids
          .filter((id) => !gone?.has(id))
          .map(async (id) => {
            const of = await index.listed(id);
            if (!of) return null;
            // There may be more replies among those not looked through yet.
            if (from !== null && from > id) of.here.of = Math.max(of.here.of, of.here.all + 1);
            const [post, ...changes] = await Promise.all([id, ...of.changes.filter((id) => !gone?.has(id))].map(row));
            return post ? { of, rows: [post, ...changes.filter((r) => r !== undefined)] } : null;
          }),
      ),
    ]);
    const all = posts.filter((p) => p !== null);
    return { rows: all.flatMap((p) => p.rows), of: new Map(all.map((p) => [p.of.id, p.of])), hidden, total };
  }

  /// The posts among `rows`, in the order of `of`, and what changes them.
  private async openPosts({ rows, of, hidden }: { rows: Row[]; of: Map<number, Listed>; hidden: Map<number, Hidden> }): Promise<Pick<SomePosts, "posts" | "changes">> {
    const opened = await this.shown(rows, hidden);
    const by = new Map(opened.map((m) => [m.id, m]));
    const posts = [...of.values()].flatMap(({ id, replies, lastReplyAt, lastReply, here }) => {
      const m = by.get(id);
      return m ? [{ ...m, replies, lastReplyAt, lastReply, here }] : [];
    });
    return { posts, changes: opened.filter((m) => !of.has(m.id)) };
  }

  /// Takes the rest of a channel into its index, or what follows message
  /// `down`, a part at a time, each in its turn. Once a start what is in it is
  /// compared with what is kept first, whatever parted them.
  private takeRest(place: Place, channel: number, down = 0) {
    const name = channelName(place, channel);
    const to = this.taking.get(name);
    if (this.crowded.has(name)) return;
    this.taking.set(name, Math.min(down, to ?? down));
    if (to !== undefined) return;
    void (async () => {
      const left = () => this.readIndex(place, channel, async (_, __, { from }) => from !== null && from > this.taking.get(name)!);
      if (!(await this.run("look through a forum", async () => (await this.parted(place, channel)) || (await left()) !== false))) return;
      while (!this.ended && (await this.run("look through a forum", async () => (await left()) !== false && (await this.takePart(place, channel)))));
      if (!this.ended) this.counted(place, channel);
    })()
      // Said by `run`; the next read tries again.
      .catch(() => undefined)
      .finally(() => this.taking.delete(name));
  }

  /// Whether the index of `channel` was of other messages than are kept: it is
  /// dropped then.
  private async parted(place: Place, channel: number): Promise<boolean> {
    const name = channelName(place, channel);
    if (this.compared.has(name)) return false;
    this.compared.add(name);
    const same = await transaction(this.db, "readonly", async (tx) => {
      const meta = tx.objectStore(META);
      const forum = await forumAt(meta, place.where, place.root, channel);
      if (!forum) return true;
      const from = forum.from ?? 0;
      const all = IDBKeyRange.bound([place.where, place.root, channel, from], [place.where, place.root, channel, []]);
      const [kept, known] = await Promise.all([request<number>(tx.objectStore(MESSAGES).count(all)), PostIndex.onDisk(meta, forum.no).size(from)]);
      return kept === known;
    });
    if (same) return false;
    console.warn("moose: a channel's index wasn't of the messages kept, and is made anew");
    await transaction(this.db, "readwrite", async (tx) => {
      await this.checkGeneration(tx);
      const meta = tx.objectStore(META);
      countBytes(meta, (await bytesIn(meta)) - (await dropForums(meta, IDBKeyRange.only([FORUM, place.where, place.root, channel]))));
    });
    return true;
  }

  /// Takes the newest messages of a channel that aren't in its index into it;
  /// answers whether there are more.
  private async takePart(place: Place, channel: number): Promise<boolean> {
    const { where, root } = place;
    const at = (id: number): Key => [where, root, channel, id];
    try {
      if (await this.inMemory(place, channel)) return false;
      if (this.roomless) throw new DOMException("No room for an index", "QuotaExceededError");
      const forum =
        (await transaction(this.db, "readonly", (tx) => forumAt(tx.objectStore(META), where, root, channel))) ??
        // From here on every tab takes in what it writes.
        (await transaction(this.db, "readwrite", async (tx) => {
          await this.checkGeneration(tx);
          return (await forumAt(tx.objectStore(META), where, root, channel)) ?? newForum(tx.objectStore(META), where, root, channel);
        }));
      if (forum.from === null) return false;
      const range = IDBKeyRange.bound([where, root, channel], at(forum.from), false, true);
      const { rows, more } = await transaction(this.db, "readonly", (tx) => this.last(tx, range, TAKEN));
      const opened = new Map((await this.open(rows)).map((m) => [m.id, entryOf(m)]));
      const found = rows.map(({ k }) => ({ id: k[3], entry: opened.get(k[3]) ?? NOTHING }));
      const here = new Set(found.map(({ id }) => id));
      const further = new Set(found.map(({ entry }) => repliesTo(entry)).filter((id) => id !== undefined && !here.has(id)) as number[]);
      const older = [...(await this.found(place, channel, [...further])).values()];
      const first = rows[0];
      await transaction(this.db, "readwrite", async (tx) => {
        await this.checkGeneration(tx);
        const [store, meta] = [tx.objectStore(MESSAGES), tx.objectStore(META)];
        const now = await forumAt(meta, where, root, channel);
        // Another tab took these in, or all of it went.
        if (now?.no !== forum.no || now.from !== forum.from) return;
        const iv = new Map((first ? await request<Row[]>(store.getAll(IDBKeyRange.bound(first.k, rows[rows.length - 1].k))) : []).map((row) => [row.k[3], row.iv]));
        const was = new Map(rows.map((row) => [row.k[3], row.iv]));
        const same = found.filter(({ id }) => iv.has(id) && sameBytes(iv.get(id)!, was.get(id)!));
        const index = PostIndex.onDisk(meta, forum.no);
        await index.takeIn(same, new Map(older.map((m) => [m.id, entryOf(m)])));
        const bytes = (await bytesIn(meta)) + index.grown * ENTRY;
        if (bytes > this.limit) {
          this.roomless = true;
          throw new DOMException("No room for an index", "QuotaExceededError");
        }
        countBytes(meta, bytes);
        meta.put({ no: forum.no, from: more ? first.k[3] : null, time: first?.t ?? 0 } satisfies Forum, [FORUM, where, root, channel]);
      });
      return more;
    } catch (error) {
      if (!isFull(error)) throw error;
      // The browser's own limit: pictures can be fetched again.
      if (!this.roomless && !isDiskFull(error) && (await this.dropFiles())) return true;
      await this.remember(place, channel);
      return false;
    }
  }

  /// The posts that `rows` reply to and that aren't in their forum's index
  /// yet, as it isn't whole.
  private async untaken(rows: Writing[]): Promise<{ k: Key; entry: Entry }[]> {
    const wanted = new Map<string, Key>();
    for (const { k, entry } of rows) {
      const post = repliesTo(entry);
      if (post === undefined) continue;
      const of: Key = [k[0], k[1], k[2], post];
      wanted.set(JSON.stringify(of), of);
    }
    if (wanted.size === 0) return [];
    const found = await transaction(this.db, "readonly", async (tx) => {
      const [store, meta] = [tx.objectStore(MESSAGES), tx.objectStore(META)];
      const forums = new Map<string, Forum | null>();
      const all: Row[] = [];
      for (const k of wanted.values()) {
        const name = channelName({ where: k[0], root: k[1] }, k[2]);
        if (!forums.has(name)) forums.set(name, await forumAt(meta, k[0], k[1], k[2]));
        const from = forums.get(name)?.from;
        if (from == null || k[3] >= from) continue;
        const row = await request<Row | undefined>(store.get(k));
        if (row) all.push(row);
      }
      return all;
    });
    return (await openKeyed(this.key, found, this.older)).map(({ k, message }) => ({ k, entry: entryOf(message) }));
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
  /// kept under their key (as JSON) and the keys of those dropped. `deleted`:
  /// those `gone` were deleted, not moved; `older`: posts from further back
  /// that forums' indexes need first.
  private async put(
    rows: Writing[],
    gone: Key[],
    { deleted = false, older = [], retried = false }: { deleted?: boolean; older?: { k: Key; entry: Entry }[]; retried?: boolean },
  ): Promise<{ replaced: Set<string>; dropped: Key[] }> {
    const replaced = new Set<string>();
    const dropped: Key[] = [];
    try {
      await transaction(this.db, "readwrite", async (tx) => {
        await this.checkGeneration(tx);
        const store = tx.objectStore(MESSAGES);
        const meta = tx.objectStore(META);
        let bytes = await bytesIn(meta);
        const forums = this.indexes(tx);
        const first = new Map<PostIndex | null, { id: number; entry: Entry }[]>();
        for (const { k, entry } of older) {
          const forum = await forums.of(k);
          first.set(forum, [...(first.get(forum) ?? []), { id: k[3], entry }]);
        }
        for (const [forum, found] of first) {
          await forum?.takeIn(found);
          bytes += (forum?.grown ?? 0) * ENTRY;
        }
        const going = new Set(gone.map((k) => JSON.stringify(k)));
        const carried = new Map<string, Picture[]>();
        for (const { from } of rows) if (from && going.has(JSON.stringify(from))) carried.set(JSON.stringify(from), await picturesOf(meta, from));
        for (const k of gone) {
          for (const kind of [FILE, FILES]) meta.delete(linkRange(kind, k));
          const old = await request<Row | undefined>(store.get(k));
          if (!old) continue;
          bytes -= old.n;
          store.delete(k);
          forums.note(k, null, deleted);
        }
        for (const { links = [], bare, from, entry = NOTHING, ...row } of rows) {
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
          forums.note(row.k, entry);
          if (!from) continue;
          for (const { index, of, sealed } of carried.get(JSON.stringify(from)) ?? (await picturesOf(meta, from))) {
            meta.put(sealed, [FILE, ...row.k, index] satisfies FileKey);
            meta.put({ ...of, iv: row.iv }, [FILES, ...row.k, index] satisfies FileKey);
          }
        }
        bytes += await forums.settle();
        if (bytes > this.limit) {
          // Indexes can be made again, messages can't.
          bytes -= await dropForums(meta, FORUMS_ALL);
          this.roomless = true;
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
      if (retried || !isFull(error) || isDiskFull(error)) throw error;
      // Pictures can be fetched again, messages can't.
      if ((await this.dropFiles()) || (await this.dropIndexes())) return this.put(rows, gone, { deleted, older });
      if (this.failures > 0) throw error;
      const freed = await this.dropOldestTenth();
      const again = await this.put(rows, gone, { deleted, older, retried: true });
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
    const forums = this.indexes(store.transaction);
    let cursor = await request<IDBCursorWithValue | null>(store.index("t").openCursor());
    while (cursor && bytes > limit) {
      const row = cursor.value as Row;
      bytes -= row.n;
      dropped.push(row.k);
      for (const kind of [FILE, FILES]) store.transaction.objectStore(META).delete(linkRange(kind, row.k));
      forums.note(row.k, null);
      cursor.delete();
      cursor.continue();
      cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
    }
    return bytes + (await forums.settle());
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
      const forums = this.indexes(tx);
      let bytes = await bytesIn(meta);
      let cursor = await request<IDBCursorWithValue | null>(tx.objectStore(MESSAGES).openCursor(range));
      while (cursor) {
        const { k, n } = cursor.value as Row;
        bytes -= n;
        forums.note(k, null);
        cursor.delete();
        cursor.continue();
        cursor = await request<IDBCursorWithValue | null>(cursor.request as IDBRequest);
      }
      bytes += await forums.settle();
      countBytes(meta, bytes);
      for (const kind of [FILE, FILES]) meta.delete(files(kind));
    }, "strict");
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

  /// Drops the index of every channel, which are kept in memory from here on;
  /// answers whether there were any.
  private dropIndexes(): Promise<boolean> {
    this.roomless = true;
    return transaction(this.db, "readwrite", async (tx) => {
      await this.checkGeneration(tx);
      const meta = tx.objectStore(META);
      const freed = await dropForums(meta, FORUMS_ALL);
      if (freed > 0) countBytes(meta, (await bytesIn(meta)) - freed);
      return freed > 0;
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

const FORUMS_ALL = IDBKeyRange.bound([FORUM], [FORUM, []]);
const channelRange = ({ where, root }: Place, channel: number) => IDBKeyRange.bound([where, root, channel], [where, root, channel, []]);

/// Those of `found` in `channel` that are kept still.
async function stillKept(tx: IDBTransaction, { where, root }: Place, channel: number, found: { id: number; entry: Entry }[]) {
  const keys = await Promise.all(found.map(({ id }) => request(tx.objectStore(MESSAGES).getKey([where, root, channel, id]))));
  return found.filter((_, i) => keys[i] !== undefined);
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
/// The pictures kept of the message under `k`.
interface Picture {
  index: number;
  of: KeptFile;
  sealed: Uint8Array;
}
async function picturesOf(meta: IDBObjectStore, k: Key): Promise<Picture[]> {
  const keys = (await request(meta.getAllKeys(linkRange(FILES, k)))) as FileKey[];
  const all = await Promise.all(
    keys.map(async (key) => {
      const index = key[key.length - 1] as number;
      const [of, sealed] = await Promise.all([request<KeptFile | undefined>(meta.get(key)), request<Uint8Array | undefined>(meta.get([FILE, ...k, index]))]);
      return of && sealed ? [{ index, of, sealed }] : [];
    }),
  );
  return all.flat();
}
/// What names the message kept under `k`.
const linksTo = async (tx: IDBTransaction, k: Key) =>
  (await Promise.all([NAMES, ANSWERS].map((kind) => request<LinkKey[]>(tx.objectStore(META).getAllKeys(linkRange(kind, k)))))).flat();

/// The bytes all rows take, to be changed and counted anew (`countBytes`) in
/// the same transaction.
async function bytesIn(meta: IDBObjectStore): Promise<number> {
  return (await request<number | undefined>(meta.get(BYTES))) ?? 0;
}

function countBytes(meta: IDBObjectStore, bytes: number) {
  meta.put(Math.max(0, bytes), BYTES);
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
