// What a forum is listed by: its posts, the one last written in first, with
// how many replies each has; and what a thread is read by, in any channel.
//
// The kept messages lie by number, sealed, replies among them, so none of
// that can be told without opening every one. Beside them stands an index of
// a channel's numbers and times: which thread each reply is in, what each
// edit and reaction changes, and when each post was last written in. It
// changes in the transaction that changes the messages. What was kept before
// there was one is taken in from the newest back (store/history.ts, `takePart`), and
// a post is listed right as soon as everything since it was last written in
// has been.

import { changes } from "./expiry";
import type { ThreadHere, ThreadRef } from "./protocol";
import type { KeptMessage } from "./store";

/// In `META`: a channel with an index, as `[FORUM, where, root, channel]`;
/// and the last number given to one.
export const FORUM = "forum";
export const FORUMS = "forums";
export interface Forum {
  /// What its index goes by: a number, as each message has a few keys there.
  no: number;
  /// The message everything from has been taken in; null once all is.
  from: number | null;
  /// That one's time.
  time: number;
}

/// Beside the messages, each by the index's number: what is known of message
/// `id`, as `[OF, no, id]`, of every one there is,
const OF = "of";
/// what hangs on a message, as `[ON, no, on, id]` with its time: `on` is the
/// number of what is edited or reacted to, a thread by `threadOf`, or, for
/// what changes a thread's replies, that as `inThread` has it,
const ON = "on";
/// the posts, as `[ACTIVE, no, time, id]`,
const ACTIVE = "active";
/// and the same ones by number, which is when each was sent, as
/// `[SENT, no, id]`.
const SENT = "sent";
/// About what one message takes of all that, in bytes.
export const ENTRY = 300;

/// A message outside threads: its own time, the replies its server counted,
/// the newest of those and its time.
interface Post {
  own: number;
  thread: string;
  replies: number;
  /// Infinity where the server didn't say, as 0.17.2 kept them.
  newest: number;
  upTo: number;
  /// The server was asked since: what the message itself says is older.
  told?: true;
  /// Only its place is left, which shows as long as it has replies.
  gone?: true;
  /// When it was last written in, as listed; 0 for one that isn't.
  at: number;
}
interface Hanging {
  on: number | string;
  time: number;
  /// The thread of the reply it changes.
  in?: string;
}
/// Only a place in a thread, or a row that doesn't open.
type Nothing = Record<string, never>;
export type Entry = Post | Hanging | Nothing;
export const NOTHING: Entry = {};
/// What became of a message: see `PostIndex.change`.
export interface Change {
  /// Null for one that isn't kept any more.
  entry: Entry | null;
  /// It is there no more, so its thread has one less; else only this device
  /// has it no more.
  deleted?: boolean;
}

/// A post with what is known of its thread.
export interface Listed {
  id: number;
  replies: number;
  lastReplyAt: number;
  /// Its newest reply, 0 for none.
  lastReply: number;
  /// Which of them are here.
  here: ThreadHere;
  /// The edits of it and reactions to it.
  changes: number[];
}

/// What the server says of a post's thread.
export interface Told {
  id: number;
  replies: number;
  lastReplyAt: number;
  lastReply: number;
}

/// From where a page of posts goes on: when the last one before was last
/// written in, and its number.
export type Cursor = [time: number, id: number];

/// Whether `a` is listed before `b`, or is `b`.
export const isBefore = (a: Cursor, b: Cursor) => a[0] > b[0] || (a[0] === b[0] && a[1] >= b[1]);

/// A thread as replies name it, by number and hash: numbers are the server's
/// to give, and a reply that means another message isn't one of this post.
export const threadOf = ({ id, hash }: { id: number; hash?: string }) => `${id}:${(hash ?? "").slice(0, 12)}`;
/// What the edits of a thread's replies, and the reactions to them, hang on.
const inThread = (thread: string) => `~${thread}`;

/// What the index holds of `m`.
export function entryOf(m: KeptMessage): Entry {
  const on = changes(m);
  if (on !== undefined) return m.deleted ? NOTHING : { on, time: m.serverTime };
  if (m.thread) return m.deleted || m.disappeared ? NOTHING : { on: threadOf(m.thread as ThreadRef), time: m.serverTime };
  const replies = m.replies ?? 0;
  return {
    own: m.serverTime,
    thread: threadOf(m),
    replies,
    newest: m.lastReply || (replies ? Infinity : 0),
    upTo: m.lastReplyAt ?? 0,
    ...(m.deleted || m.disappeared ? { gone: true as const } : {}),
    at: 0,
  };
}

const isPost = (e: Entry | null | undefined): e is Post => !!e && "own" in e;
const isHanging = (e: Entry | null | undefined): e is Hanging => !!e && "on" in e;
/// The number of the post a thread is named by.
const postOf = (thread: string) => Number(thread.slice(0, thread.indexOf(":")));
/// The post that a reply hangs on, by number.
export const repliesTo = (e: Entry | null | undefined): number | undefined => (isHanging(e) && typeof e.on === "string" ? postOf(e.on) : undefined);

/// Where an index lies. What is written shows in what is read after it.
interface Side {
  of(id: number): Promise<Entry | undefined>;
  put(id: number, entry: Entry): void;
  drop(id: number): void;
  hang(on: number | string, id: number, time: number): void;
  unhang(on: number | string, id: number): void;
  /// How many hang on `on` with numbers above `after` and below `before`.
  count(on: number | string, after: number, before: number): Promise<number>;
  /// Their numbers in order, the first `count` or the `last` ones.
  ids(on: number | string, after: number, before: number, count?: number, last?: boolean): Promise<number[]>;
  /// The newest of them.
  newest(on: number | string): Promise<{ id: number; time: number } | null>;
  list(time: number, id: number): void;
  unlist(time: number, id: number): void;
  posts(): Promise<number>;
  /// With `newest`, by number, and each post's number is its time.
  page(after: Cursor | null, count: number, newest: boolean): Promise<{ posts: Cursor[]; more: boolean }>;
  /// How many messages it knows of, from message `from` on.
  size(from: number): Promise<number>;
  clear(): void;
}

function asked<T>(r: IDBRequest): Promise<T> {
  return new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result as T);
    r.onerror = () => reject(r.error);
  });
}

const under = (...key: (string | number)[]) => IDBKeyRange.bound(key, [...key, []]);

/// Index `no` on the disk, within one transaction over `meta`.
class OnDisk implements Side {
  constructor(
    private meta: IDBObjectStore,
    private no: number,
  ) {}

  of(id: number) {
    return asked<Entry | undefined>(this.meta.get([OF, this.no, id]));
  }

  put(id: number, entry: Entry) {
    this.meta.put(entry, [OF, this.no, id]);
  }

  drop(id: number) {
    this.meta.delete([OF, this.no, id]);
  }

  hang(on: number | string, id: number, time: number) {
    this.meta.put(time, [ON, this.no, on, id]);
  }

  unhang(on: number | string, id: number) {
    this.meta.delete([ON, this.no, on, id]);
  }

  private hanging(on: number | string, after: number, before: number) {
    return IDBKeyRange.bound([ON, this.no, on, after], [ON, this.no, on, before], true, true);
  }

  async count(on: number | string, after: number, before: number) {
    return after < before ? asked<number>(this.meta.count(this.hanging(on, after, before))) : 0;
  }

  async ids(on: number | string, after: number, before: number, count = Infinity, last = false) {
    if (after >= before) return [];
    const range = this.hanging(on, after, before);
    const keys = last ? (await this.last(range, count)).keys : await asked<IDBValidKey[]>(this.meta.getAllKeys(range, count === Infinity ? undefined : count));
    return keys.map((k) => (k as number[])[3]);
  }

  async newest(on: number | string) {
    const last = await asked<IDBCursorWithValue | null>(this.meta.openCursor(under(ON, this.no, on), "prev"));
    return last && { id: (last.key as number[])[3], time: last.value as number };
  }

  list(time: number, id: number) {
    this.meta.put(1, [ACTIVE, this.no, time, id]);
    this.meta.put(1, [SENT, this.no, id]);
  }

  unlist(time: number, id: number) {
    this.meta.delete([ACTIVE, this.no, time, id]);
    this.meta.delete([SENT, this.no, id]);
  }

  posts() {
    return asked<number>(this.meta.count(under(ACTIVE, this.no)));
  }

  async page(after: Cursor | null, count: number, newest: boolean) {
    const kind = newest ? SENT : ACTIVE;
    const to = !after ? [[]] : newest ? [after[1]] : after;
    const all = IDBKeyRange.bound([kind, this.no], [kind, this.no, ...to], false, true);
    const { keys, more } = await this.last(all, count);
    return { posts: keys.reverse().map((k): Cursor => [(k as number[])[2], (k as number[])[newest ? 2 : 3]]), more };
  }

  /// The last `count` keys of `range`, and whether there are more.
  private async last(range: IDBKeyRange, count: number): Promise<{ keys: IDBValidKey[]; more: boolean }> {
    let before = await asked<IDBCursor | null>(this.meta.openKeyCursor(range, "prev"));
    if (before) {
      before.advance(count);
      before = await asked<IDBCursor | null>(before.request as IDBRequest);
    }
    const keys = await asked<IDBValidKey[]>(this.meta.getAllKeys(before ? IDBKeyRange.bound(before.key, range.upper, true, true) : range));
    return { keys, more: before !== null };
  }

  size(from: number) {
    return asked<number>(this.meta.count(IDBKeyRange.bound([OF, this.no, from], [OF, this.no, []])));
  }

  clear() {
    for (const kind of [OF, ON, ACTIVE, SENT]) this.meta.delete(under(kind, this.no));
  }
}

/// How many of the first in `all`, which goes by `isLess`, are less than what
/// is looked for.
function less<T>(all: readonly T[], isLess: (each: T) => boolean): number {
  let [low, high] = [0, all.length];
  while (low < high) {
    const middle = (low + high) >> 1;
    if (isLess(all[middle])) low = middle + 1;
    else high = middle;
  }
  return low;
}

/// An index that the disk has no room for.
class InMemory implements Side {
  private all = new Map<number, Entry>();
  private on = new Map<number | string, { id: number; time: number }[]>();
  private active: Cursor[] = [];

  async of(id: number) {
    return this.all.get(id);
  }

  put(id: number, entry: Entry) {
    this.all.set(id, entry);
  }

  drop(id: number) {
    this.all.delete(id);
  }

  hang(on: number | string, id: number, time: number) {
    let there = this.on.get(on);
    if (!there) this.on.set(on, (there = []));
    const i = less(there, (x) => x.id < id);
    there.splice(i, there[i]?.id === id ? 1 : 0, { id, time });
  }

  unhang(on: number | string, id: number) {
    const there = this.on.get(on) ?? [];
    const i = less(there, (x) => x.id < id);
    if (there[i]?.id === id) there.splice(i, 1);
  }

  private hanging(on: number | string, after: number, before: number) {
    const there = this.on.get(on) ?? [];
    return there.slice(less(there, (x) => x.id <= after), less(there, (x) => x.id < before));
  }

  async count(on: number | string, after: number, before: number) {
    return this.hanging(on, after, before).length;
  }

  async ids(on: number | string, after: number, before: number, count = Infinity, last = false) {
    const all = this.hanging(on, after, before).map((x) => x.id);
    return last ? all.slice(-count) : all.slice(0, count);
  }

  async newest(on: number | string) {
    return this.on.get(on)?.at(-1) ?? null;
  }

  private place(time: number, id: number) {
    return less(this.active, ([at, x]) => at < time || (at === time && x < id));
  }

  list(time: number, id: number) {
    this.active.splice(this.place(time, id), 0, [time, id]);
  }

  unlist(time: number, id: number) {
    this.active.splice(this.place(time, id), 1);
  }

  async posts() {
    return this.active.length;
  }

  async page(after: Cursor | null, count: number, newest: boolean) {
    if (newest) {
      const ids = this.active.map(([, id]) => id).filter((id) => !after || id < after[1]).sort((a, b) => b - a);
      return { posts: ids.slice(0, count).map((id): Cursor => [id, id]), more: ids.length > count };
    }
    const to = after ? this.place(...after) : this.active.length;
    return { posts: this.active.slice(Math.max(0, to - count), to).reverse(), more: to > count };
  }

  async size() {
    return this.all.size;
  }

  clear() {
    this.all.clear();
    this.on.clear();
    this.active = [];
  }
}

export class PostIndex {
  /// The posts whose thread lost a message, and by how many messages the
  /// index grew.
  readonly fewer = new Set<number>();
  grown = 0;

  private constructor(private side: Side) {}

  /// That of `no`, within one transaction over `meta`.
  static onDisk(meta: IDBObjectStore, no: number) {
    return new PostIndex(new OnDisk(meta, no));
  }

  static inMemory() {
    return new PostIndex(new InMemory());
  }

  /// Takes in what became of some messages, the last word on each. All in one
  /// go, as each step waits its turn and thousands may come at once.
  async change(all: ReadonlyMap<number, Change>) {
    const { side } = this;
    const ids = [...all.keys()];
    const known = await Promise.all(ids.map((id) => side.of(id)));
    /// The threads something came to or went from: what was deleted there.
    const threads = new Map<string, number[]>();
    const touch = (thread: string | undefined, gone?: number) => {
      if (thread === undefined) return;
      const its = threads.get(thread) ?? [];
      if (gone !== undefined) its.push(gone);
      threads.set(thread, its);
    };
    const threadBy = (e: Hanging) => (typeof e.on === "string" ? e.on : e.in);
    const posts = new Map<number, Post>();
    await Promise.all(
      ids.map(async (id, i) => {
        const [was, { entry, deleted }] = [known[i], all.get(id)!];
        this.grown += (entry ? 1 : 0) - (was ? 1 : 0);
        const same = isHanging(was) && isHanging(entry) && was.on === entry.on && was.time === entry.time;
        if (same && threadBy(was) !== undefined) return;
        if (isPost(was) && was.at) side.unlist(was.at, id);
        else if (isHanging(was)) {
          side.unhang(was.on, id);
          if (was.in) side.unhang(inThread(was.in), id);
          touch(threadBy(was), deleted ? id : undefined);
        }
        if (isPost(entry)) {
          // The count known here is the newer, less those deleted since.
          const counted = isPost(was) && was.thread === entry.thread && (was.told || was.newest > 0) ? was : entry;
          const { replies, newest, upTo, told } = counted;
          posts.set(id, { ...entry, replies, newest, upTo, ...(told ? { told } : {}), at: 0 });
        } else if (!entry) {
          if (was) side.drop(id);
        } else if (!isHanging(entry)) {
          side.put(id, entry);
        } else if (typeof entry.on === "string") {
          side.put(id, entry);
          side.hang(entry.on, id, entry.time);
          touch(entry.on);
          const thread = entry.on;
          // What changes it may have come first.
          await Promise.all(
            (await side.ids(id, 0, Infinity)).map(async (by) => {
              const change = all.has(by) ? undefined : await side.of(by);
              if (isHanging(change)) this.changes(by, change, thread);
            }),
          );
        } else {
          side.hang(entry.on, id, entry.time);
          const on = all.has(entry.on) ? all.get(entry.on)!.entry : await side.of(entry.on);
          const thread = isHanging(on) && typeof on.on === "string" ? on.on : undefined;
          if (thread) this.changes(id, entry, thread);
          else side.put(id, entry);
          touch(thread);
        }
      }),
    );
    await Promise.all(
      [...threads].map(async ([thread, gone]) => {
        const id = postOf(thread);
        const post = posts.get(id) ?? (all.has(id) ? undefined : await side.of(id));
        if (!isPost(post) || post.thread !== thread) return;
        if (gone.length > 0) this.fewer.add(id);
        posts.set(id, { ...post, replies: Math.max(0, post.replies - gone.filter((x) => x <= post.newest).length) });
      }),
    );
    await Promise.all([...posts].map(([id, post]) => this.list(id, post)));
  }

  /// Message `id` changes a reply in `thread`.
  private changes(id: number, entry: Hanging, thread: string) {
    this.side.put(id, { ...entry, in: thread });
    this.side.hang(inThread(thread), id, entry.time);
  }

  /// Lists `post` where it belongs now.
  private async list(id: number, post: Post) {
    const { replies, lastReplyAt } = await this.counted(post);
    const at = post.gone && replies === 0 ? 0 : Math.max(post.own, lastReplyAt);
    if (at !== post.at) {
      if (post.at) this.side.unlist(post.at, id);
      if (at) this.side.list(at, id);
    }
    this.side.put(id, { ...post, at });
  }

  /// The replies to `post`. Where all that its server counted is here, edits
  /// and reactions among them, those kept are all there are; else those it
  /// counted and those that came since, or those kept where that is more.
  private async counted(post: Post): Promise<Pick<Listed, "replies" | "lastReplyAt" | "lastReply" | "here">> {
    const { side } = this;
    const [kept, later, newest] = await Promise.all([
      side.count(post.thread, 0, Infinity),
      post.newest === Infinity ? 0 : side.count(post.thread, post.newest, Infinity),
      side.newest(post.thread),
    ]);
    let all = kept - later;
    if (all < post.replies) all += await side.count(inThread(post.thread), 0, post.newest + 1);
    const here = { replies: kept, all, of: post.replies, upTo: post.newest };
    const last = { lastReplyAt: newest?.time ?? 0, lastReply: newest?.id ?? 0 };
    if (all >= post.replies) return { replies: kept, ...last, here };
    const replies = Math.max(kept, post.replies + later);
    if (later > 0) return { replies, ...last, here };
    if (post.newest === Infinity) return { replies, lastReplyAt: Math.max(last.lastReplyAt, post.upTo), lastReply: last.lastReply, here };
    return { replies, lastReplyAt: post.upTo, lastReply: post.newest, here };
  }

  /// Takes in those of `found` that aren't known yet, in one go, with the
  /// posts they reply to from further back (`older`, by number).
  async takeIn(found: { id: number; entry: Entry }[], older: ReadonlyMap<number, Entry> = new Map()) {
    const known = await Promise.all(found.map(({ id }) => this.side.of(id)));
    const all = new Map<number, Change>();
    found.forEach(({ id, entry }, i) => !known[i] && all.set(id, { entry }));
    const posts = new Set([...all.values()].map(({ entry }) => repliesTo(entry)).filter((id) => id !== undefined && !all.has(id) && older.has(id)) as number[]);
    await Promise.all([...posts].map(async (id) => !(await this.side.of(id)) && all.set(id, { entry: older.get(id)! })));
    await this.change(all);
  }

  /// Takes over what the server says now of the replies to `posts`, fewer
  /// too; answers those of which that is news.
  async told(posts: readonly Told[]): Promise<number[]> {
    const news = await Promise.all(
      posts.map(async ({ id, replies, lastReplyAt, lastReply }) => {
        const post = await this.side.of(id);
        if (!isPost(post)) return [];
        const newest = lastReply || (replies ? Infinity : 0);
        if (post.replies === replies && post.upTo === lastReplyAt && post.newest === newest) {
          if (!post.told) this.side.put(id, { ...post, told: true });
          return [];
        }
        await this.list(id, { ...post, replies, upTo: lastReplyAt, newest, told: true });
        return [id];
      }),
    );
    return news.flat();
  }

  /// How many posts there are.
  total(): Promise<number> {
    return this.side.posts();
  }

  /// Up to `count` posts after `after`, the last written in first, or with
  /// `newest` the last sent, and whether there are more.
  page(after: Cursor | null, count: number, newest = false): Promise<{ posts: Cursor[]; more: boolean }> {
    return this.side.page(after, count, newest);
  }

  /// What is known of post `id`; null where it isn't listed.
  async listed(id: number): Promise<Listed | null> {
    const post = await this.side.of(id);
    if (!isPost(post) || !post.at) return null;
    const [counted, changes] = await Promise.all([this.counted(post), this.side.ids(id, 0, Infinity)]);
    return { id, ...counted, changes };
  }

  /// The numbers of up to `count` replies in `thread` after `after` and
  /// before `before`, in order: the first, or the `last`; and whether there
  /// are more.
  async replies(thread: string, after: number, before: number, count: number, last: boolean): Promise<{ ids: number[]; more: boolean }> {
    const ids = await this.side.ids(thread, after, before, count + 1, last);
    const more = ids.length > count;
    if (more) ids.splice(last ? 0 : count, 1);
    return { ids, more };
  }

  /// How many of those there are.
  count(thread: string, after: number, before: number): Promise<number> {
    return this.side.count(thread, after, before);
  }

  /// What edits messages `ids`, and what reacts to them.
  async changesOf(ids: readonly number[]): Promise<number[]> {
    return (await Promise.all(ids.map((id) => this.side.ids(id, 0, Infinity)))).flat();
  }

  has(id: number): Promise<boolean> {
    return this.side.of(id).then((entry) => entry !== undefined);
  }

  size(from = 0): Promise<number> {
    return this.side.size(from);
  }

  clear() {
    this.side.clear();
  }
}

/// The index of the channel at `[where, root, channel]`; null for none.
export async function forumAt(meta: IDBObjectStore, where: string, root: string, channel: number): Promise<Forum | null> {
  return (await asked<Forum | undefined>(meta.get([FORUM, where, root, channel]))) ?? null;
}

/// Drops the indexes of the channels whose keys are in `range`; answers how
/// many bytes that frees.
export async function dropForums(meta: IDBObjectStore, range: IDBKeyRange): Promise<number> {
  const [keys, forums] = await Promise.all([asked<IDBValidKey[]>(meta.getAllKeys(range)), asked<Forum[]>(meta.getAll(range))]);
  const indexes = forums.map(({ no }) => PostIndex.onDisk(meta, no));
  const sizes = await Promise.all(indexes.map((index) => index.size()));
  for (const index of indexes) index.clear();
  for (const key of keys) meta.delete(key);
  return sizes.reduce((a, b) => a + b, 0) * ENTRY;
}

/// The index of a channel anew, with nothing taken in yet.
export async function newForum(meta: IDBObjectStore, where: string, root: string, channel: number): Promise<Forum> {
  const no = ((await asked<number | undefined>(meta.get(FORUMS))) ?? 0) + 1;
  meta.put(no, FORUMS);
  const forum: Forum = { no, from: Infinity, time: Infinity };
  meta.put(forum, [FORUM, where, root, channel]);
  return forum;
}
