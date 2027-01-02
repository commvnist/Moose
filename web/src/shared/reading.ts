// The worker's window over a channel's history.
//
// The worker shows the page the newest messages of a channel, always, and
// what lies before them as someone scrolls up. Once that grows past what a
// reader can need at once, the far end of it goes again, which leaves one
// hole in the list: between what is read and the newest messages. A history
// of any length so costs what a short one does.
//
// Reactions, edits and replies may lie in the hole, far from the message
// they belong to. What names a message is remembered by id, and read again
// when that message is shown.

import { changes } from "./expiry";
import type { ChatMessage, Span } from "./protocol";
import type { Kept, KeptMessage, Page, Place } from "./store";
import { hereOf } from "./threads";

/// Messages added at a time.
const PAGE = 200;
/// The window grows to `MOST`, then is cut to `KEEP`.
const MOST = 1000;
const KEEP = 700;
/// Messages on each side of those drawn that a cut leaves alone.
const MARGIN = 100;
/// The newest messages, which always stay.
const NEWEST = 100;
/// Messages read before and after one jumped to.
const JUMP_BEFORE = 120;
const JUMP_AFTER = 200;
/// Messages read at a time to learn what they name.
const SCAN = 500;

/// The first and last message drawn, by id: a cut never takes them.
export interface Around {
  from: number;
  to: number;
}

/// What a reading needs of the channel, or the thread, it belongs to.
export interface Shelf {
  history: Kept;
  place: Place;
  channel: number;
  /// Of a thread: whether `m` is one of its replies. A channel's own are those
  /// in no thread.
  replies?(m: ChatMessage): boolean;
  /// The messages as shown, by id, oldest first.
  list(): ChatMessage[];
  setList(list: ChatMessage[]): void;
  /// Shows a kept message.
  add(m: KeptMessage): void;
  /// The newest message already read; everything after it stays.
  readTo(): number;
  /// Still the session and channel this reading was made for.
  live(): boolean;
  /// Tells the page.
  changed(span: Span): void;
}

const rootKey = (id: number, hash: string) => `${id}:${hash}`;

/// Whether the page draws a row for `m` in its channel (rich.ts `fold`).
export const isRow = (m: ChatMessage) => !m.thread && changes(m) === undefined && (!m.deleted || (!m.hidden && !!m.replies));

export class Reading {
  /// The list is whole from this message on, but for the hole.
  private from: number;
  private before: number | null = null;
  private gap: Span["gap"] = null;
  /// Reactions and edits, by the message they name.
  private naming = new Map<number, Set<number>>();
  /// Replies by the root they name, with their times.
  private replies = new Map<string, Map<number, number>>();
  /// Everything from this message on has been looked at for the two above.
  private seenFrom: number;
  private work: Promise<unknown> = Promise.resolve();
  private thread: number | null = null;
  /// Counts jumps, so a scan for one that was left ends.
  private jumps = 0;

  constructor(
    private shelf: Shelf,
    /// The oldest message the list is whole from.
    from: number,
  ) {
    this.from = from;
    this.seenFrom = from;
  }

  /// What the page is told of it.
  span(): Span {
    return { from: this.from, before: this.before ?? 0, gap: this.gap };
  }

  /// One thing at a time, each from what the one before left.
  private run<T>(job: () => Promise<T>, otherwise: T): Promise<T> {
    const done = this.work.then(() => (this.shelf.live() ? job() : otherwise));
    this.work = done.catch(() => undefined);
    return done;
  }

  /// Counts what is kept before the list, for the scroll bar.
  count(): Promise<void> {
    return this.run(async () => {
      if (this.before !== null) return;
      await this.countBefore();
      this.tell();
    }, undefined);
  }

  /// Adds older messages; answers whether any came, or there are none. Where
  /// neither, more of the history was looked through for them.
  up(around: Around): Promise<boolean> {
    return this.run(async () => {
      if (this.gap && around.from >= this.gap.before) this.toNewest();
      const { messages, changes, more, deeper, end } = await this.earlier();
      if (!this.shelf.live()) return true;
      if (this.before === null) await this.countBefore();
      await this.add(messages, changes);
      if (messages.length > 0) {
        this.from = end ?? messages[0].id;
        this.seenFrom = Math.min(this.seenFrom, this.from);
      }
      this.before = more ? Math.max((this.before ?? 0) - messages.length, 1) : 0;
      this.whole();
      this.cutNewer(around);
      this.tell();
      return messages.length > 0 || !deeper;
    }, true);
  }

  /// Everything from message `from` to message `to` was given: the list, which
  /// began at `to` or before, begins there. That shows at once, then those of
  /// them that are only kept.
  reach(from: number, to: number): Promise<void> {
    return this.run(async () => {
      const was = this.from;
      if (from >= was || was > to || this.gap) return;
      this.from = from;
      await this.countBefore();
      if (!this.shelf.live()) return;
      this.tell();
      if (await this.fill(from - 1, was)) this.tell();
    }, undefined);
  }

  /// Shows those of `messages` that belong to the list.
  put(messages: KeptMessage[]): Promise<void> {
    return this.run(async () => {
      const { from, gap } = this;
      const have = this.have();
      const next = messages.filter((m) => !have.has(m.id) && m.id >= from && (!gap || m.id <= gap.after || m.id >= gap.before));
      if (next.length === 0) return;
      await this.add(next);
      this.tell();
    }, undefined);
  }

  private have() {
    return new Set(this.shelf.list().map((m) => m.id));
  }

  /// Shows those kept between messages `after` and `before`; answers whether
  /// any weren't.
  private async fill(after: number, before: number): Promise<boolean> {
    const { history, place, channel } = this.shelf;
    for (let came = false; ; ) {
      const { messages, changes, more, end } = await history.later(place, channel, after, before, SCAN);
      if (!this.shelf.live()) return false;
      const have = this.have();
      const next = [...messages, ...(changes ?? [])].filter((m) => !have.has(m.id));
      await this.add(
        next.filter((m) => messages.includes(m)),
        next.filter((m) => !messages.includes(m)),
      );
      came ||= next.length > 0;
      const last = end ?? messages.at(-1)?.id;
      if (!more || last === undefined) return came;
      after = last;
    }
  }

  /// Adds newer messages, on this side of the hole.
  down(around: Around): Promise<void> {
    return this.run(async () => {
      const gap = this.gap;
      if (!gap) return;
      const { history, place, channel } = this.shelf;
      const { messages, changes, more, end } = await history.later(place, channel, gap.after, gap.before, PAGE);
      if (!this.shelf.live()) return;
      await this.add(messages, changes);
      const last = end ?? messages.at(-1)?.id;
      this.gap = more && last !== undefined ? { ...gap, after: last, count: Math.max(gap.count - messages.length, 1) } : null;
      this.cutOlder(around);
      this.tell();
    }, undefined);
  }

  /// Shows the messages around `at`: a message by id, or the one so many
  /// places after the oldest kept. Answers the id shown there, null where
  /// there is none.
  jump(at: { id: number } | { rank: number }): Promise<number | null> {
    return this.run<number | null>(async () => {
      const { history, place, channel } = this.shelf;
      const id = "id" in at ? at.id : await history.idAt(place, channel, at.rank);
      if (id === null || !this.shelf.live()) return null;
      if (id >= this.from && (!this.gap || id <= this.gap.after || id >= this.gap.before)) {
        return this.shelf.list().some((m) => m.id === id) ? id : null;
      }
      const had = this.have();
      const older = await history.earlier(place, channel, id + 1, JUMP_BEFORE);
      if (!this.shelf.live() || older.messages.at(-1)?.id !== id) return null;
      const newest = this.gap?.before ?? this.newestFrom();
      const newer = await history.later(place, channel, id, newest, JUMP_AFTER);
      if (!this.shelf.live()) return null;
      const messages = [...older.messages, ...newer.messages];
      this.remember(this.shelf.list());
      // What came while those were read may be in neither page: it stays.
      this.shelf.setList(this.without((m) => m.id < newest && had.has(m.id)));
      this.from = messages[0].id;
      const last = messages[messages.length - 1].id;
      this.gap = newer.more ? { after: last, before: newest, count: await history.count(place, channel, newest, last) } : null;
      await this.countBefore();
      if (!this.shelf.live()) return null;
      await this.add(messages, older.changes && [...older.changes, ...(newer.changes ?? [])]);
      this.tell();
      const jump = ++this.jumps;
      if (!older.changes) void this.scan(jump).catch((e: unknown) => console.error("moose: couldn't read what names the messages shown:", e));
      return id;
    }, null);
  }

  /// Leaves what was read: only the newest messages stay.
  rest(): Promise<void> {
    return this.run(async () => {
      this.toNewest();
      const list = this.shelf.list();
      if (list.length <= MOST / 2) return this.tell();
      this.cutBefore(this.newestFrom());
      this.tell();
    }, undefined);
  }

  /// A message that arrived: what it names is remembered.
  arrived(m: ChatMessage) {
    this.remember([m]);
    const { replies } = this.shelf;
    if (replies && !replies(m)) return;
    if (!replies && m.thread) this.countReplies(rootKey(m.thread.id, m.thread.hash));
    // In the hole: it is read with what lies there.
    else if (this.gap && m.id > this.gap.after && m.id < this.gap.before) {
      this.gap = { ...this.gap, count: this.gap.count + 1 };
      this.tell();
    }
    // One older than the list, as history comes late: shown where nothing
    // lies between, else counted with what is kept before.
    else if (m.id < this.from && this.before !== null) {
      if (this.before === 0) this.from = m.id;
      else this.before += 1;
      this.tell();
    }
  }

  /// A message deleted: it names nothing any more.
  forget(id: number) {
    this.naming.delete(id);
    for (const ids of this.naming.values()) ids.delete(id);
    for (const ids of this.replies.values()) ids.delete(id);
  }

  /// Replies in one of the channel's threads were read apart from the list.
  knows(messages: ChatMessage[]) {
    this.remember(messages);
    for (const key of new Set(messages.flatMap((m) => (m.thread ? [rootKey(m.thread.id, m.thread.hash)] : [])))) this.countReplies(key);
  }

  /// Lets go of what came and lies outside the window, and of its end far from
  /// those drawn once it is too long.
  tidy(around: Around): Promise<void> {
    return this.run(async () => {
      const { from, gap } = this;
      const had = this.shelf.list();
      const next = this.without((m) => m.id < from || (!!gap && m.id > gap.after && m.id < gap.before));
      if (next.length < had.length) {
        this.remember(had);
        this.shelf.setList(next);
      }
      this.cutNewer(around);
      this.cutOlder(around);
      if (this.shelf.list() !== had) this.tell();
    }, undefined);
  }

  /// Messages went from what is kept, or may be shown again: shows all that
  /// is kept where the list is whole, reads back where no row is left, which
  /// is how the page asks for more, and counts anew.
  refresh(): Promise<void> {
    return this.run(async () => {
      const { history, place, channel } = this.shelf;
      if (this.from === Infinity) this.from = this.shelf.list().find((m) => this.own(m))?.id ?? Infinity;
      if (this.gap && !this.shelf.list().some((m) => this.row(m))) this.toNewest();
      const gap = this.gap;
      for (const [from, before] of gap ? [[this.from, gap.after + 1], [gap.before, Infinity]] : [[this.from, Infinity]]) await this.fill(from - 1, before);
      if (!this.shelf.live()) return;
      if (gap) this.gap = { ...gap, count: await history.count(place, channel, gap.before, gap.after) };
      const bare = () => !this.shelf.list().some((m) => this.row(m));
      if (this.before !== null || bare()) await this.countBefore();
      while (this.shelf.live() && this.before && bare()) {
        const { messages, changes, more, end } = await this.earlier();
        if (!this.shelf.live()) return;
        await this.add(messages, changes);
        if (messages.length > 0) this.from = end ?? messages[0].id;
        this.seenFrom = Math.min(this.seenFrom, this.from);
        this.before = more ? Math.max(this.before - messages.length, 1) : 0;
      }
      if (this.shelf.live()) this.tell();
    }, undefined);
  }

  /// A thread opened beside the list: its root and replies stay, wherever
  /// the list goes; null once it is closed.
  open(root: number | null) {
    this.thread = root;
  }

  // -- Within a step ----------------------------------------------------------

  /// The page before the list. One that can't be opened as a whole is passed
  /// over.
  private async earlier(): Promise<Page> {
    const { history, place, channel } = this.shelf;
    for (;;) {
      const page = await history.earlier(place, channel, this.from, PAGE);
      if (page.messages.length > 0 || !page.more || !this.shelf.live()) return page;
      const passed = page.end !== undefined && page.end < this.from;
      if (passed) this.from = page.end!;
      if (page.deeper) return page;
      if (!passed) return { ...page, more: false };
    }
  }

  private tell() {
    this.shelf.changed(this.span());
  }

  private own(m: ChatMessage): boolean {
    return this.shelf.replies ? this.shelf.replies(m) : !m.thread;
  }

  private row(m: ChatMessage): boolean {
    return this.shelf.replies ? this.shelf.replies(m) : isRow(m);
  }

  private async countBefore() {
    this.before = await this.shelf.history.count(this.shelf.place, this.shelf.channel, this.from);
    this.whole();
  }

  /// With nothing kept before the list, all that it holds belongs to it.
  private whole() {
    const first = this.before === 0 && this.shelf.list().find((m) => this.own(m));
    if (first && first.id < this.from) this.from = first.id;
  }

  /// Drops the window, where there is a hole, so the list is whole again.
  private toNewest() {
    const gap = this.gap;
    if (!gap) return;
    this.jumps += 1;
    const held = this.shelf.list().filter((m) => m.id >= this.from && m.id <= gap.after).length;
    this.before = (this.before ?? 0) + held + gap.count;
    this.remember(this.shelf.list());
    this.shelf.setList(this.without((m) => m.id < gap.before));
    this.from = gap.before;
    this.gap = null;
  }

  /// Where the newest messages start, which always stay: a number of them,
  /// and every one not read yet.
  private newestFrom(): number {
    const list = this.shelf.list();
    const read = this.shelf.readTo();
    let i = Math.max(0, list.length - NEWEST);
    while (i > 0 && list[i - 1].id > read) i -= 1;
    return list[i]?.id ?? this.from;
  }

  /// Once the window is past `MOST`, lets its newer end go.
  private cutNewer(around: Around) {
    const list = this.shelf.list();
    const before = this.gap?.before ?? this.newestFrom();
    const held = list.filter((m) => m.id >= this.from && m.id < before && (!this.gap || m.id <= this.gap.after));
    if (held.length <= MOST) return;
    let last = KEEP - 1;
    const drawn = held.findLastIndex((m) => m.id <= around.to);
    last = Math.max(last, drawn + MARGIN);
    if (last >= held.length - 1) return;
    const after = held[last].id;
    const count = held.length - 1 - last + (this.gap?.count ?? 0);
    this.remember(list);
    this.shelf.setList(this.without((m) => m.id > after && m.id < before));
    this.gap = { after, before, count };
    this.countReplies();
  }

  /// Once the window is past `MOST`, lets its older end go.
  private cutOlder(around: Around) {
    const list = this.shelf.list();
    const held = list.filter((m) => m.id >= this.from && (!this.gap || m.id <= this.gap.after));
    if (held.length <= MOST) return;
    let first = held.length - KEEP;
    const drawn = held.findIndex((m) => m.id >= around.from);
    if (drawn >= 0) first = Math.min(first, drawn - MARGIN);
    if (first > 0) this.cutBefore(held[first].id);
  }

  private cutBefore(from: number) {
    const list = this.shelf.list();
    const held = list.filter((m) => m.id >= this.from && m.id < from).length;
    if (held === 0) return;
    this.remember(list);
    this.shelf.setList(this.without((m) => m.id < from));
    this.from = from;
    this.before = (this.before ?? 0) + held;
  }

  /// The list without the messages `gone`, but for what names one that
  /// stays.
  private without(gone: (m: ChatMessage) => boolean): ChatMessage[] {
    const list = this.shelf.list();
    const stays = new Set<number>();
    for (const m of list) if (!gone(m) || m.id === this.thread || (m.thread && m.thread.id === this.thread)) stays.add(m.id);
    return list.filter((m) => stays.has(m.id) || stays.has(changes(m) ?? -1));
  }

  /// Shows `messages`, with what names them wherever it lies: `changes`, where
  /// that is known.
  private async add(messages: KeptMessage[], changes: KeptMessage[] = []) {
    for (const m of [...messages, ...changes]) this.shelf.add(m);
    this.remember(messages);
    this.remember(changes);
    await this.addNaming(messages);
    this.countReplies();
  }

  private async addNaming(messages: { id: number }[]) {
    const have = new Set(this.shelf.list().map((m) => m.id));
    const missing = messages.flatMap((m) => [...(this.naming.get(m.id) ?? [])]).filter((id) => !have.has(id));
    if (missing.length === 0) return false;
    const { history, place, channel } = this.shelf;
    const found = await history.some(place, channel, missing);
    if (!this.shelf.live()) return false;
    for (const m of found) this.shelf.add(m);
    return found.length > 0;
  }

  private remember(messages: Pick<ChatMessage, "id" | "reaction" | "edit" | "vote" | "postState" | "thread" | "serverTime" | "deleted">[]) {
    for (const m of messages) {
      if (m.deleted) continue;
      const target = changes(m);
      if (target !== undefined) {
        const ids = this.naming.get(target);
        if (ids) ids.add(m.id);
        else this.naming.set(target, new Set([m.id]));
      } else if (m.thread) {
        const key = rootKey(m.thread.id, m.thread.hash);
        const ids = this.replies.get(key);
        if (ids) ids.set(m.id, m.serverTime);
        else this.replies.set(key, new Map([[m.id, m.serverTime]]));
      }
    }
  }

  /// Gives each root shown, or the one named by `only`, what is kept of its
  /// thread, of which some may not be in the list.
  private countReplies(only?: string) {
    if (this.replies.size === 0 || this.shelf.replies) return;
    const list = this.shelf.list();
    let next: ChatMessage[] | null = null;
    list.forEach((m, i) => {
      if (!m.hash || m.thread) return;
      const key = rootKey(m.id, m.hash);
      if (only !== undefined && key !== only) return;
      const replies = this.replies.get(key);
      if (!replies) return;
      const { of, upTo } = hereOf(m);
      const upToThen = (ids: Iterable<number>) => [...ids].filter((id) => id <= upTo).length;
      let all = upToThen(replies.keys());
      if (all < of) for (const id of replies.keys()) all += upToThen(this.naming.get(id) ?? []);
      const same = m.here?.replies === replies.size && m.here.all === all;
      if (same && replies.size <= (m.replies ?? 0)) return;
      next ??= [...list];
      next[i] = {
        ...m,
        here: { replies: replies.size, all, of, upTo },
        ...(replies.size > (m.replies ?? 0) ? { replies: replies.size, lastReplyAt: Math.max(m.lastReplyAt ?? 0, ...replies.values()) } : {}),
      };
    });
    if (next) this.shelf.setList(next);
  }

  /// After a jump past messages never read: looks through them, in pieces,
  /// for what names the messages shown.
  private async scan(jump: number) {
    const { history, place, channel } = this.shelf;
    const here = () => this.shelf.live() && jump === this.jumps;
    let after = this.gap?.after;
    if (after === undefined) return;
    const until = this.seenFrom;
    for (;;) {
      const { messages, more, end } = await history.later(place, channel, after, until, SCAN);
      if (!here()) return;
      this.remember(messages);
      await this.run(async () => {
        if (!here()) return;
        const shown = this.shelf.list().filter((m) => m.id >= this.from && (!this.gap || m.id <= this.gap.after));
        const had = this.shelf.list();
        const added = await this.addNaming(shown);
        this.countReplies();
        if (added || this.shelf.list() !== had) this.tell();
      }, undefined);
      if (!here()) return;
      const last = end ?? messages.at(-1)?.id;
      if (!more || last === undefined) {
        this.seenFrom = Math.min(this.seenFrom, this.from);
        return;
      }
      after = last;
    }
  }
}
