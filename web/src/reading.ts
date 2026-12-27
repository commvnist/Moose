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

import type { ChatMessage, Span } from "./protocol";
import type { History, KeptMessage, Place } from "./store";

/// Messages added at a time.
const PAGE = 200;
/// The window grows to `MOST`, then is cut to `KEEP`.
export const MOST = 1000;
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

/// What a reading needs of the channel it belongs to.
export interface Shelf {
  history: History;
  place: Place;
  channel: number;
  /// The channel's messages as shown, by id, oldest first.
  list(): ChatMessage[];
  setList(list: ChatMessage[]): void;
  /// Shows a kept message.
  add(m: KeptMessage): void;
  /// The newest message already read; everything after it stays.
  readTo(): number;
  /// Whether `m` counts as unread, or as a mention, which is unread too.
  unread?(m: ChatMessage): "unread" | "mention" | null;
  /// Still the session and channel this reading was made for.
  live(): boolean;
  /// Tells the page.
  changed(span: Span): void;
}

const rootKey = (id: number, hash: string) => `${id}:${hash}`;

/// Whether the page draws a row for `m` in its channel (rich.ts `fold`).
export const isRow = (m: ChatMessage) => !m.thread && !m.edit && !m.reaction && (!m.deleted || (!m.hidden && !!m.replies));

export class Reading {
  /// The list is whole from this message on, but for the hole.
  private from: number;
  private before: number | null = null;
  private gap: Span["gap"] = null;
  /// Reactions and edits, by the message they name.
  private naming = new Map<number, Set<number>>();
  /// Replies by the root they name, with their times.
  private replies = new Map<string, Map<number, number>>();
  /// Messages let go before they were read, by id.
  private unread = new Map<number, { sender: string; mention: boolean }>();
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

  /// Adds older messages.
  up(around: Around): Promise<void> {
    return this.run(async () => {
      if (this.gap && around.from >= this.gap.before) this.toNewest();
      const { history, place, channel } = this.shelf;
      const { messages, more } = await history.earlier(place, channel, this.from, PAGE);
      if (!this.shelf.live()) return;
      if (this.before === null) await this.countBefore();
      await this.add(messages);
      if (messages.length > 0) {
        this.from = messages[0].id;
        this.seenFrom = Math.min(this.seenFrom, this.from);
      }
      this.before = more ? Math.max((this.before ?? 0) - messages.length, 1) : 0;
      this.cutNewer(around);
      this.tell();
    }, undefined);
  }

  /// Adds newer messages, on this side of the hole. With none, they came by
  /// themselves: those far above the reader go, once there are many.
  down(around: Around): Promise<void> {
    return this.run(async () => {
      const gap = this.gap;
      if (!gap) {
        if (this.shelf.list().length <= MOST) return;
        if (this.before === null) await this.countBefore();
        if (this.shelf.live() && this.cutOlder(around)) this.tell();
        return;
      }
      const { history, place, channel } = this.shelf;
      const { messages, more } = await history.later(place, channel, gap.after, gap.before, PAGE);
      if (!this.shelf.live()) return;
      await this.add(messages);
      const last = messages.at(-1)?.id;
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
      const older = await history.earlier(place, channel, id + 1, JUMP_BEFORE);
      if (!this.shelf.live() || older.messages.at(-1)?.id !== id) return null;
      const newest = this.gap?.before ?? this.newestFrom();
      const newer = await history.later(place, channel, id, newest, JUMP_AFTER);
      if (!this.shelf.live()) return null;
      const messages = [...older.messages, ...newer.messages];
      this.remember(this.shelf.list());
      this.shelf.setList(this.without((m) => m.id < newest));
      this.from = messages[0].id;
      const last = messages[messages.length - 1].id;
      this.gap = newer.more ? { after: last, before: newest, count: await history.count(place, channel, newest, last) } : null;
      await this.countBefore();
      if (!this.shelf.live()) return null;
      await this.add(messages);
      this.tell();
      const jump = ++this.jumps;
      void this.scan(jump).catch((e: unknown) => console.error("moose: couldn't read what names the messages shown:", e));
      return id;
    }, null);
  }

  /// Leaves what was read: only the newest messages stay.
  rest(): Promise<void> {
    return this.run(async () => {
      this.toNewest();
      const list = this.shelf.list();
      if (list.length <= MOST / 2) return this.tell();
      if (this.before === null) await this.countBefore();
      if (!this.shelf.live()) return;
      this.cutBefore(this.newestFrom());
      this.tell();
    }, undefined);
  }

  /// A message that arrived: what it names is remembered.
  arrived(m: ChatMessage) {
    this.remember([m]);
    if (m.thread) this.countReplies();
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
    this.unread.delete(id);
    this.naming.delete(id);
    for (const ids of this.naming.values()) ids.delete(id);
    for (const ids of this.replies.values()) ids.delete(id);
  }

  /// What `sender` wrote in message `id` went: it isn't there to read.
  emptied(id: number, sender: string) {
    if (this.unread.get(id)?.sender === sender) this.unread.delete(id);
  }

  /// The messages after `read` that were let go before they were read, and
  /// aren't held again.
  unreadAway(read: number): { sender: string; mention: boolean }[] {
    for (const id of this.unread.keys()) if (id <= read) this.unread.delete(id);
    if (this.unread.size === 0) return [];
    const held = new Set(this.shelf.list().map((m) => m.id));
    return [...this.unread].filter(([id]) => !held.has(id)).map(([, m]) => m);
  }

  /// Messages went from what is kept, or may be shown again: shows all that
  /// is kept where the list is whole, reads back where no row is left, which
  /// is how the page asks for more, and counts anew.
  refresh(): Promise<void> {
    return this.run(async () => {
      const { history, place, channel } = this.shelf;
      if (this.from === Infinity) this.from = this.shelf.list().find((m) => !m.thread)?.id ?? Infinity;
      if (this.gap && !this.shelf.list().some(isRow)) this.toNewest();
      const gap = this.gap;
      for (const [from, before] of gap ? [[this.from, gap.after + 1], [gap.before, Infinity]] : [[this.from, Infinity]]) {
        let after = from - 1;
        for (let more = true; more; ) {
          const page = await history.later(place, channel, after, before, SCAN);
          if (!this.shelf.live()) return;
          const have = new Set(this.shelf.list().map((m) => m.id));
          await this.add(page.messages.filter((m) => !have.has(m.id)));
          more = page.more && page.messages.length > 0;
          after = page.messages.at(-1)?.id ?? after;
        }
      }
      if (gap) this.gap = { ...gap, count: await history.count(place, channel, gap.before, gap.after) };
      const bare = () => !this.shelf.list().some(isRow);
      if (this.before !== null || bare()) await this.countBefore();
      while (this.shelf.live() && this.before && bare()) {
        const { messages, more } = await history.earlier(place, channel, this.from, PAGE);
        if (!this.shelf.live()) return;
        await this.add(messages);
        if (messages.length > 0) this.from = messages[0].id;
        this.seenFrom = Math.min(this.seenFrom, this.from);
        this.before = more && messages.length > 0 ? Math.max(this.before - messages.length, 1) : 0;
      }
      if (this.shelf.live()) this.tell();
    }, undefined);
  }

  /// A thread opened beside the list: its root and replies stay, wherever
  /// the list goes.
  open(root: number) {
    this.thread = root;
  }

  // -- Within a step ----------------------------------------------------------

  private tell() {
    this.shelf.changed(this.span());
  }

  private async countBefore() {
    this.before = await this.shelf.history.count(this.shelf.place, this.shelf.channel, this.from);
    const first = this.before === 0 && this.shelf.list().find((m) => !m.thread);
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

  /// Once the window is past `MOST`, lets its older end go. What isn't read
  /// of it is counted first.
  private cutOlder(around: Around): boolean {
    const list = this.shelf.list();
    const held = list.filter((m) => m.id >= this.from && (!this.gap || m.id <= this.gap.after));
    if (held.length <= MOST) return false;
    let first = held.length - KEEP;
    const drawn = held.findIndex((m) => m.id >= around.from);
    if (drawn >= 0) first = Math.min(first, drawn - MARGIN);
    if (first <= 0) return false;
    const from = held[first].id;
    for (const m of held.slice(0, first)) {
      const is = this.shelf.unread?.(m);
      if (is) this.unread.set(m.id, { sender: m.sender, mention: is === "mention" });
    }
    this.cutBefore(from);
    return true;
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
    return list.filter((m) => stays.has(m.id) || stays.has(m.reaction?.target ?? m.edit?.target ?? -1));
  }

  /// Shows `messages`, with what names them wherever it lies.
  private async add(messages: KeptMessage[]) {
    for (const m of messages) this.shelf.add(m);
    this.remember(messages);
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

  private remember(messages: Pick<ChatMessage, "id" | "reaction" | "edit" | "thread" | "serverTime" | "deleted">[]) {
    for (const m of messages) {
      if (m.deleted) continue;
      const target = m.reaction?.target ?? m.edit?.target;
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

  /// Gives each root shown the number of its replies, of which some may
  /// not be in the list.
  private countReplies() {
    if (this.replies.size === 0) return;
    const list = this.shelf.list();
    let next: ChatMessage[] | null = null;
    list.forEach((m, i) => {
      if (!m.hash || m.thread) return;
      const replies = this.replies.get(rootKey(m.id, m.hash));
      if (!replies || replies.size <= (m.replies ?? 0)) return;
      next ??= [...list];
      next[i] = { ...m, replies: replies.size, lastReplyAt: Math.max(m.lastReplyAt ?? 0, ...replies.values()) };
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
      const { messages, more } = await history.later(place, channel, after, until, SCAN);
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
      if (!more || messages.length === 0) {
        this.seenFrom = Math.min(this.seenFrom, this.from);
        return;
      }
      after = messages[messages.length - 1].id;
    }
  }
}
