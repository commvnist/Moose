// The worker's window over a forum: its posts, the one last written in first.
//
// They may be listed by when they were sent instead: then each goes by its
// number alone, where this speaks of when it was last written in.
//
// A list of messages by number, as other channels have (reading.ts), would
// lose posts among replies: fifty of those in one thread are as many messages
// as fifty posts. So a forum is read by posts, a page at a time: first those
// this device kept (store/history.ts, `History.posts`), and at their end those its
// server still has. The server is asked for what is shown of the kept ones
// too, once each time this device connects: it knows of replies that never
// came here.

import { changes } from "./shared/expiry";
import { Given, lacksAmong, NEWEST } from "./shared/ranges";
import { isBefore, type Cursor, type Told } from "./shared/postIndex";
import type { Asking, ChatMessage, Span, ThreadHere } from "./shared/protocol";
import { isRow, type Around, type Shelf } from "./shared/reading";
import type { History, KeptMessage, ListedPost, SomePosts } from "./shared/store";
import { hereOf } from "./shared/threads";

/// Posts read at a time.
const PAGE = 50;
/// Pages of the server's with no post, or with some that can't be opened,
/// looked through at a time for one that can: those before this member joined
/// can't, say.
const PAGES = 10;
/// How long after the server didn't answer it is asked again, where it isn't
/// for being connected anew.
const AGAIN_MS = 30_000;

/// What the server says of a page of posts: from where to go on (0: that was
/// the last), the replies each has, and when it was last written in (`at`).
export interface Answer {
  next: number;
  posts: (Told & { at: number })[];
}

export interface ForumShelf extends Omit<Shelf, "history"> {
  /// Null where this device keeps no messages.
  history: History | null;
  /// Asks the server for the posts last written in before message `before`
  /// (0: the first), or with `newest` those sent before it. They have arrived
  /// once it answers; null where it can't be asked, or doesn't answer.
  ask(before: number, newest: boolean): Promise<Answer | null>;
  /// The messages pinned in the channel, whose headlines show too.
  pins?(): number[];
  /// Has the server give message `id`, which arrives.
  fetch(id: number): void;
  /// Has the server give what changed posts `roots` show in the list, which
  /// arrives; nothing where it can't be asked now.
  headlines(roots: number[]): void;
}

/// What a window asks of its server by message: `session` is null where it
/// can't be asked. What wasn't asked is asked once the channel is ready
/// (`ForumReading.connected`).
export function forumAsks(channel: number, session: () => { load_messages(channel: number, ids: string): void; load_headlines(channel: number, roots: string): void } | null, flush: () => void, pins: () => { id: number }[]): Pick<ForumShelf, "fetch" | "headlines" | "pins"> {
  const ask = (send: (to: NonNullable<ReturnType<typeof session>>) => void) => {
    const to = session();
    if (!to) return;
    send(to);
    flush();
  };
  return {
    fetch: (id) => ask((to) => to.load_messages(channel, JSON.stringify([id]))),
    headlines: (roots) => ask((to) => to.load_headlines(channel, JSON.stringify(roots))),
    pins: () => pins().map((p) => p.id),
  };
}

export const lastWritten = (m: Pick<ChatMessage, "serverTime" | "lastReplyAt">) => Math.max(m.serverTime, m.lastReplyAt ?? 0);
const sameHere = (a?: ThreadHere, b?: ThreadHere) => a?.replies === b?.replies && a?.all === b?.all && a?.of === b?.of && a?.upTo === b?.upTo;

export class ForumReading {
  /// The list holds every kept post up to this one; null once it holds all,
  /// undefined before any was read.
  private until: Cursor | null | undefined;
  /// The posts go by when they were sent.
  private newest = false;
  /// The kept messages aren't all looked through yet.
  private partial = false;
  private total: number | null = null;
  /// What the server gave. It has posts in the order of the newest message in
  /// each, by whose number it goes on.
  private given = new Given();
  private state: Asking = null;
  private asking: Promise<void> | null = null;
  /// This device connected anew while it was asked.
  private anew = false;
  private waits: ReturnType<typeof setTimeout> | undefined;
  /// What was given as the page was told last.
  private told = this.given.ranges;
  /// Someone waits at the end of the list for older posts.
  private wanted = false;
  /// The posts that were ever in the list, and those the server was asked
  /// for one by one.
  private known = new Set<number>();
  private fetched = new Set<number>();
  /// The posts whose headlines were asked for on this connection.
  private headlined = new Set<number>();
  /// Those of them whose headlines the server answered for.
  private answered = new Set<number>();
  /// The post of each reply that arrived.
  private posted = new Map<number, number>();
  /// Posts to be looked at again.
  private due = new Set<number>();
  private looking = false;
  private thread: number | null = null;
  private work: Promise<unknown> = Promise.resolve();

  constructor(private shelf: ForumShelf) {}

  span(): Span {
    const headlined = this.posts().every((m) => this.answered.has(m.id));
    return { from: 0, before: 0, gap: null, posts: { until: this.until ?? null, total: this.total, given: this.given.ranges, asking: this.state, sort: this.newest ? "newest" : "activity", headlined } };
  }

  /// Lists the posts anew from the first, in the other order. What was given
  /// in the one says nothing of the other.
  sort(newest: boolean): Promise<void> {
    return this.run(async () => {
      if (newest === this.newest) return;
      this.newest = newest;
      const given = new Given();
      given.turn = this.given.turn + 1;
      this.given = given;
      this.told = given.ranges;
      [this.until, this.partial, this.state, this.wanted, this.anew] = [undefined, false, null, false, true];
      this.known.clear();
      this.fetched.clear();
      clearTimeout(this.waits);
      await this.page();
    }, undefined).then(() => void this.askServer());
  }

  private cursorOf(m: ChatMessage): Cursor {
    return [this.newest ? m.id : lastWritten(m), m.id];
  }

  private run<T>(job: () => Promise<T>, otherwise: T): Promise<T> {
    const done = this.work.then(() => (this.shelf.live() ? job() : otherwise));
    this.work = done.catch(() => undefined);
    return done;
  }

  /// Reads the first posts, unless some were.
  async count(): Promise<void> {
    await this.run(async () => {
      if (this.until === undefined) await this.page();
    }, undefined);
    void this.askServer();
  }

  /// Adds older posts.
  async up(_around?: Around): Promise<void> {
    await this.run(async () => {
      if (this.until !== null) await this.page();
      else this.wanted = true;
    }, undefined);
    if (this.wanted) await this.askServer();
    else void this.askServer();
  }

  async down(_around: Around): Promise<void> {}

  /// A message of a forum shows in its post's thread, not in the list.
  async jump(at: { id: number } | { rank: number }): Promise<number | null> {
    return "id" in at && this.shelf.list().some((m) => m.id === at.id) ? at.id : null;
  }

  /// Leaves what was read: only the first posts stay, the open thread, and
  /// what wasn't read yet.
  rest(): Promise<void> {
    this.wanted = false;
    return this.run(async () => {
      const { history, place, channel } = this.shelf;
      if (!history || this.until === undefined || this.posts().length <= 2 * PAGE) return;
      const { next, total, partial } = await history.posts(place, channel, null, PAGE, this.newest);
      if (!this.shelf.live() || !next || partial) return;
      const read = this.shelf.readTo();
      const list = this.shelf.list();
      // The pinned ones show however old.
      const stays = new Set<number>(this.shelf.pins?.());
      for (const m of list) {
        const post = !m.thread && changes(m) === undefined;
        // A library's versions show in the list, with their item.
        const here = post ? isBefore(this.cursorOf(m), next) : m.thread?.id === this.thread || (!!m.library && stays.has(m.thread?.id ?? 0));
        if (here || m.id > read || m.id === this.thread) stays.add(m.id);
      }
      this.shelf.setList(list.filter((m) => stays.has(m.id) || stays.has(changes(m) ?? -1)));
      this.until = next;
      this.total = total;
      this.state = null;
      this.tell();
    }, undefined);
  }

  /// A message that arrived: a reply moves its post to the top.
  arrived(m: ChatMessage) {
    if (changes(m) !== undefined) return;
    if (!m.thread) this.known.add(m.id);
    else this.posted.set(m.id, m.thread.id);
    if (m.thread && !this.shelf.history) return this.oneMore(m, m.thread.id);
    this.look(m.thread?.id ?? m.id);
  }

  /// A message deleted.
  forget(id: number) {
    const post = this.posted.get(id);
    this.posted.delete(id);
    this.look(...(post === undefined ? [] : [post]));
  }

  /// Posts `ids` have fewer replies than they had.
  fewer(ids: Iterable<number>) {
    this.look(...ids);
  }

  /// Messages went from what is kept, or may be shown again.
  refresh(): Promise<void> {
    return this.run(async () => {
      const { history, place, channel } = this.shelf;
      if (!history || this.until === undefined) return this.page();
      const page = await history.posts(place, channel, null, this.posts().length + PAGE, this.newest);
      if (!this.shelf.live()) return;
      this.reach(page);
      this.tell();
    }, undefined);
  }

  /// This device is connected again: what the server says may be another.
  connected() {
    this.given.close();
    this.anew = true;
    this.fetched.clear();
    this.headlined.clear();
    this.answered.clear();
    if (this.until === undefined) return;
    this.state = null;
    this.tell();
    void this.askServer();
  }

  /// The server answered for the headlines of posts `roots`.
  headlinesRead(roots: number[]) {
    for (const id of roots) this.answered.add(id);
    if (this.until !== undefined) this.tell();
  }

  /// A thread opened beside the list, whose messages stay; null once it is
  /// closed.
  open(root: number | null) {
    this.thread = root;
  }

  // -- Within a step ------------------------------------------------------------

  private tell() {
    this.shelf.changed(this.span());
    this.headline();
  }

  /// A post loads without its thread, where a newer title lies: asked for once
  /// for each post listed or pinned.
  headline() {
    const roots = [...this.posts().map((m) => m.id), ...(this.shelf.pins?.() ?? [])].filter((id) => !this.headlined.has(id));
    if (roots.length === 0) return;
    for (const id of roots) this.headlined.add(id);
    this.shelf.headlines(roots);
  }

  private posts(): ChatMessage[] {
    return this.shelf.list().filter(isRow);
  }

  private async page() {
    const { history, place, channel } = this.shelf;
    if (!history) {
      this.until = null;
      return this.tell();
    }
    const page = await history.posts(place, channel, this.until ?? null, PAGE, this.newest);
    if (!this.shelf.live()) return;
    this.reach(page);
    this.tell();
  }

  /// Shows `page`, up to which the list then goes: further where the server
  /// said what comes next, until all that is kept is looked through.
  private reach(page: SomePosts & { next: Cursor | null; partial: boolean }) {
    const { until } = this;
    this.partial = page.partial;
    this.until = page.partial && until && page.next && isBefore(page.next, until) ? until : page.next;
    this.take(page);
  }

  /// Shows `posts` and what changes them, with their replies as counted now.
  private take({ posts, changes, total }: SomePosts) {
    this.total = total;
    this.add([...posts, ...changes]);
    const now = new Map(posts.map((p) => [p.id, p]));
    for (const id of now.keys()) this.known.add(id);
    this.recount(now);
  }

  /// Shows those of `messages` that aren't yet.
  private add(messages: KeptMessage[]) {
    const have = new Set(this.shelf.list().map((m) => m.id));
    for (const m of messages) if (!have.has(m.id)) this.shelf.add(m);
  }

  private recount(now: ReadonlyMap<number, Pick<ListedPost, "replies" | "lastReplyAt" | "lastReply"> & { here?: ThreadHere }>): boolean {
    let next: ChatMessage[] | null = null;
    this.shelf.list().forEach((m, i, list) => {
      const p = now.get(m.id);
      if (!p || ((m.replies ?? 0) === p.replies && (m.lastReplyAt ?? 0) === p.lastReplyAt && (m.lastReply ?? 0) === p.lastReply && sameHere(m.here, p.here))) return;
      next ??= [...list];
      next[i] = { ...m, replies: p.replies, lastReplyAt: p.lastReplyAt, lastReply: p.lastReply, here: p.here };
    });
    if (next) this.shelf.setList(next);
    return next !== null;
  }

  /// Where nothing is kept, the list itself counts.
  private oneMore(m: ChatMessage, root: number) {
    const post = this.shelf.list().find((x) => x.id === root && !x.thread);
    if (!post) return this.look(root);
    if (m.id <= (post.lastReply ?? 0) || m.serverTime < (post.lastReplyAt ?? 0)) return;
    this.recount(new Map([[root, { replies: (post.replies ?? 0) + 1, lastReplyAt: m.serverTime, lastReply: m.id, here: hereOf(post) }]]));
  }

  /// Has posts `ids` looked at again, as many together as were named by then.
  private look(...ids: number[]) {
    // What nobody looked at yet is read as it is then.
    if (this.until === undefined) return;
    for (const id of ids) this.due.add(id);
    if (this.looking) return;
    this.looking = true;
    void this.run(async () => {
      const all = [...this.due];
      this.due.clear();
      this.looking = false;
      await this.lookAt(all, true);
    }, undefined).catch(() => (this.looking = false));
  }

  /// Shows posts `ids` as they are kept now, those that belong to what is
  /// shown; `fetch`: the server is asked for those that aren't here.
  private async lookAt(ids: number[], fetch: boolean) {
    const { history, place, channel } = this.shelf;
    const found = history ? await history.somePosts(place, channel, ids) : { posts: [], changes: [], total: null };
    if (!this.shelf.live()) return;
    const here = found.posts.filter((p) => !this.until || isBefore(this.cursorOf(p), this.until));
    const shown = new Set(here.map((p) => p.id));
    const list = new Set(this.shelf.list().map((m) => m.id));
    // What is shown is counted anew, wherever it belongs.
    this.take({ ...found, posts: [...here, ...found.posts.filter((p) => !shown.has(p.id) && list.has(p.id))], changes: found.changes.filter((m) => shown.has(changes(m) ?? -1)) });
    const kept = new Set(found.posts.map((p) => p.id));
    for (const id of fetch ? ids : []) {
      if (kept.has(id) || list.has(id) || this.fetched.has(id) || this.known.has(id)) continue;
      this.fetched.add(id);
      this.shelf.fetch(id);
    }
    if (this.until !== undefined) this.tell();
  }

  /// Asks the server for its posts up to where the list goes; past its end as
  /// far as someone wants, until one came that wasn't here.
  private askServer(): Promise<void> {
    // One that runs goes on as far as is wanted now.
    return (this.asking ??= (async () => {
      try {
        do this.anew = false;
        while (!(await this.askPages()) && this.anew);
      } finally {
        // Not a turn later: a connection made in between would be forgotten.
        this.asking = null;
      }
    })());
  }

  /// Whether the server is still to say which posts belong among those listed.
  private lacks(): boolean {
    return lacksAmong(this.given.ranges, this.until ?? null, this.posts().map((m) => this.cursorOf(m)[0]));
  }

  /// Answers whether the server did.
  private async askPages(): Promise<boolean> {
    let bare = 0;
    clearTimeout(this.waits);
    const later = () => (this.waits = setTimeout(() => this.shelf.live() && void this.askServer(), AGAIN_MS));
    while (this.until !== undefined && this.shelf.live() && (this.lacks() || (this.until === null && this.wanted))) {
      const before = this.given.next();
      if (before === null) break;
      this.say("asking");
      const { turn } = this.given;
      const answer = await this.shelf.ask(before, this.newest);
      if (!this.shelf.live()) return true;
      if (!answer) {
        if (this.anew) return false;
        // The kept ones go on meanwhile.
        this.say("failed");
        later();
        return false;
      }
      // Connected anew meanwhile: the first are asked for first.
      const { came, none } = await this.run(() => this.heard(before, answer, turn), { came: false, none: false });
      if (this.given.turn !== turn) continue;
      if (came) this.wanted = false;
      else if (none && ++bare === PAGES && this.given.next() !== null) {
        this.wanted = false;
        const among = this.lacks();
        this.say(among ? "failed" : "unopened");
        if (among) later();
        return true;
      }
    }
    if (this.given.next() === null) this.wanted = false;
    if (this.shelf.live()) this.say(null);
    return true;
  }

  private say(state: Asking) {
    const told = this.told;
    this.told = this.given.ranges;
    if (this.state === state && told === this.told) return;
    this.state = state;
    this.tell();
  }

  /// Takes over what the server said of the posts before `before`; answers
  /// whether any of them wasn't here, and whether there are none, or some that
  /// this device can't open.
  private async heard(before: number, { next, posts }: Answer, turn: number): Promise<{ came: boolean; none: boolean }> {
    const { history, place, channel } = this.shelf;
    const had = new Set(this.known);
    if (history) await history.told(place, channel, posts);
    else this.recount(new Map(posts.map((p) => [p.id, p])));
    if (this.given.turn !== turn) return { came: false, none: false };
    // One without posts says nothing of when.
    const since = (this.newest ? posts.at(-1)?.id : posts.at(-1)?.at) ?? (before > 0 ? this.given.ranges[0]?.since : undefined) ?? NEWEST;
    this.given.take(before, next, Math.max(0, ...posts.map((p) => Math.max(p.id, p.lastReply))), since);
    const reached = this.given.ranges[0].since ?? NEWEST;
    // What isn't looked through yet of what is kept lies among these.
    if (this.partial && this.until && reached < this.until[0]) this.until = [reached, 0];
    await this.lookAt(posts.map((p) => p.id), false);
    const list = new Map(this.shelf.list().map((m) => [m.id, m]));
    const others: number[] = [];
    let came = false;
    for (const { id } of posts) {
      const m = list.get(id);
      if (!m) others.push(id);
      // An edit of a post or a reaction to one is no row, and there all the same.
      else if (isRow(m)) {
        this.known.add(id);
        came ||= !had.has(id);
      }
    }
    const kept = history && others.length > 0 ? new Set((await history.some(place, channel, others)).map((m) => m.id)) : null;
    return { came, none: posts.length === 0 || others.some((id) => !had.has(id) && !kept?.has(id)) };
  }
}
