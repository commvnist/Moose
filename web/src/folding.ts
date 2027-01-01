// The messages of a channel as shown (rich.ts `fold`), kept from one change
// to the next: a message that comes, goes or changes has only itself worked
// out again, and those that show something of it. What comes out is what
// `fold` makes of the whole list.

import { changes as named } from "./shared/expiry";
import type { ChatMessage } from "./shared/protocol";
import { editsMessage, fold, names, numberOf, shownOf, type Shown } from "./shared/rich";
import { keepSame, sameShown } from "./log/rows";
import { byId, changes, patched, placeOf, type Patch } from "./shared/sorted";
import { countReplies, replyCounts, type Replies } from "./shared/threads";

/// The replies each message has, by its id.
export type Counts = Pick<ReadonlyMap<number, Replies>, "get" | "has">;

/// Changed messages up to which a list is never read anew.
const MANY = 1000;

const idOf = (m: ChatMessage) => m.id;
const idIn = (s: Shown) => s.message.id;
const threadKey = (id: number, hash: string) => `${id}:${hash}`;

/// Messages by what they name, each list by id.
class Naming<K> {
  private lists = new Map<K, ChatMessage[]>();

  get(key: K): readonly ChatMessage[] {
    return this.lists.get(key) ?? [];
  }

  add(key: K, m: ChatMessage) {
    const list = this.lists.get(key);
    if (!list) this.lists.set(key, [m]);
    else list.splice(placeOf(list, m.id, idOf), 0, m);
  }

  remove(key: K, m: ChatMessage) {
    const list = this.lists.get(key);
    const at = list ? placeOf(list, m.id, idOf) : -1;
    if (!list || list[at] !== m) return;
    if (list.length === 1) this.lists.delete(key);
    else list.splice(at, 1);
  }
}

export class Folding {
  private list: ChatMessage[] = [];
  private me: string | undefined;
  private online = false;
  private blocked: ReadonlySet<string> = new Set();
  private shown: Shown[] = [];
  private edits = new Naming<number>();
  private reactions = new Naming<number>();
  private votes = new Naming<number>();
  private states = new Naming<number>();
  private answers = new Naming<number>();
  /// Replies that aren't deleted, by the root they name.
  private replies = new Naming<string>();
  /// The last of those in a list that isn't by id.
  private latest = new Map<string, ChatMessage>();
  /// How many messages of one's own are in the thread of each.
  private mine = new Map<number, number>();
  private counted = new Map<number, Replies>();
  /// How many messages have a number another one took (rich.ts, `numberOf`).
  private beside = 0;
  /// Another object once a count is another.
  counts: Counts = this.told();
  /// Whether the list is by id, each once. One that isn't is gone through
  /// whole each time.
  ordered = true;

  take(list: ChatMessage[], me: string | undefined, online: boolean, blocked: ReadonlySet<string>): Shown[] {
    const same = me === this.me && online === this.online && blocked === this.blocked;
    let parts = changes(this.list, list, idOf);
    if (same && parts.length === 0) return this.shown;
    // Where most of it is another list, it is read anew.
    const anew = !this.ordered || me !== this.me || parts.reduce((n, p) => n + p.was - p.from + p.now - p.at, 0) > Math.max(MANY, list.length / 2);
    if (anew) {
      this.forget();
      parts = changes(this.list, list, idOf);
    }
    const was = this.list;
    this.list = list;
    this.me = me;
    this.online = online;
    this.blocked = blocked;
    if (!parts.every((p) => inOrder(list, p.at, p.now))) return this.plain();
    const touched = new Set<number>();
    for (const p of parts) for (let i = p.from; i < p.was; i++) this.note(was[i], "remove", touched);
    for (const p of parts) for (let i = p.at; i < p.now; i++) this.note(list[i], "add", touched);
    // What names a number may mean any message that has it.
    if (this.beside > 0) for (const id of [...touched]) for (const m of this.having(id)) touched.add(m.id);
    this.count(touched);
    if (!same || anew) {
      const next: Shown[] = [];
      for (const m of list) {
        const s = this.one(m);
        if (s) next.push(s);
      }
      return (this.shown = keepSame(this.shown, next));
    }
    return (this.shown = this.renewed([...touched].sort((a, b) => a - b)));
  }

  /// The replies under `root`.
  repliesTo(root: ChatMessage): Replies {
    if (!this.ordered) return replyCounts(this.list).get(root.id) ?? { count: 0, more: false };
    const replies = root.hash ? this.replies.get(threadKey(numberOf(root), root.hash)) : [];
    return countReplies(root, replies, (r) => [...this.edits.get(numberOf(r)), ...this.reactions.get(numberOf(r)), ...this.votes.get(numberOf(r))]);
  }

  /// The newest reply here in the thread under `m`.
  lastReply(m: ChatMessage): ChatMessage | undefined {
    if (!m.hash) return undefined;
    if (this.ordered) return this.replies.get(threadKey(numberOf(m), m.hash)).at(-1);
    return this.latest.get(threadKey(numberOf(m), m.hash));
  }

  /// When the thread under `m` last moved (server time, seconds).
  lastActivity(m: ChatMessage): number {
    return Math.max(m.serverTime, this.byServer(m) ? (m.lastReplyAt ?? 0) : 0, this.lastReply(m)?.serverTime ?? 0);
  }

  /// Whether what the server says of the newest in the thread under `m` counts:
  /// where all of that is in the list, it was a reply there, or an edit of one
  /// or a reaction, which are none.
  byServer(m: ChatMessage): boolean {
    return !!m.here || !!this.counted.get(m.id)?.more;
  }

  /// Whether `me` wrote in the thread of message `root`.
  wroteIn(root: ChatMessage): boolean {
    const id = numberOf(root);
    return this.ordered ? this.mine.has(id) : this.list.some((m) => m.thread?.id === id && m.sender === this.me);
  }

  private forget() {
    this.list = [];
    this.edits = new Naming();
    this.reactions = new Naming();
    this.votes = new Naming();
    this.states = new Naming();
    this.answers = new Naming();
    this.replies = new Naming();
    this.latest = new Map();
    this.mine = new Map();
    this.counted = new Map();
    this.beside = 0;
    this.counts = this.told();
    this.ordered = true;
  }

  /// All of it gone through.
  private plain(): Shown[] {
    this.ordered = false;
    this.counted = replyCounts(this.list);
    this.latest = new Map(this.list.flatMap((m) => (m.thread && !m.deleted ? [[threadKey(m.thread.id, m.thread.hash), m] as const] : [])));
    this.counts = this.told();
    return (this.shown = keepSame(this.shown, fold(this.list, this.me, this.online, this.blocked)));
  }

  /// Notes what `m` names, or takes it back, and in `touched` every message
  /// that shows something of it.
  private note(m: ChatMessage, how: "add" | "remove", touched: Set<number>) {
    const touch = (id: number) => {
      touched.add(id);
      for (const answer of this.answers.get(Math.floor(id))) touched.add(answer.id);
    };
    touched.add(m.id);
    if (!Number.isInteger(m.id)) this.beside += how === "add" ? 1 : -1;
    if (m.edit) {
      this.edits[how](m.edit.target, m);
      touch(m.edit.target);
      this.touchRoot(m.edit.target, touched);
    } else if (m.reaction) {
      this.reactions[how](m.reaction.target, m);
      touched.add(m.reaction.target);
      this.touchRoot(m.reaction.target, touched);
    } else if (m.vote) {
      this.votes[how](m.vote.target, m);
      touched.add(m.vote.target);
      this.touchRoot(m.vote.target, touched);
    } else if (m.postState) {
      this.states[how](m.postState.target, m);
      touched.add(m.postState.target);
    } else {
      if (m.replyTo !== undefined) this.answers[how](m.replyTo, m);
      touch(m.id);
    }
    if (m.thread) {
      if (m.sender === this.me) {
        const mine = (this.mine.get(m.thread.id) ?? 0) + (how === "add" ? 1 : -1);
        if (mine > 0) this.mine.set(m.thread.id, mine);
        else this.mine.delete(m.thread.id);
      }
      if (!m.deleted) this.replies[how](threadKey(m.thread.id, m.thread.hash), m);
      touched.add(m.thread.id);
    }
  }

  /// The server counts what changes a reply too.
  private touchRoot(id: number, touched: Set<number>) {
    for (const m of this.having(id)) if (m.thread) touched.add(m.thread.id);
  }

  private count(touched: Set<number>) {
    let other = false;
    for (const id of touched) {
      const m = byId(this.list, id, idOf);
      const now = m && !m.thread ? this.repliesTo(m) : { count: 0, more: false };
      const was = this.counted.get(id);
      if (now.count === (was?.count ?? 0) && now.more === (was?.more ?? false)) continue;
      other = true;
      if (now.count > 0 || now.more) this.counted.set(id, now);
      else this.counted.delete(id);
    }
    if (other) this.counts = this.told();
  }

  private told(): Counts {
    const counted = this.counted;
    return { get: (id) => counted.get(id), has: (id) => counted.has(id) };
  }

  /// The messages of the number `id` has, by the order of the list.
  private *having(id: number) {
    const number = Math.floor(id);
    for (let i = placeOf(this.list, number, idOf); i < this.list.length && numberOf(this.list[i]) === number; i++) yield this.list[i];
  }

  /// `m` as shown; null where it is no row.
  private one(m: ChatMessage): Shown | null {
    if (named(m) !== undefined) return null;
    return shownOf(m, {
      me: this.me,
      online: this.online,
      blocked: this.blocked,
      hasReplies: (id) => this.counted.has(id),
      message: (id, ref) => {
        for (const target of this.having(id)) if (named(target) === undefined && names(ref, target)) return target;
      },
      edit: (of) => this.edits.get(numberOf(of)).findLast((e) => editsMessage(e, of)),
      reactions: (of) => this.reactions.get(numberOf(of)),
      votes: (of) => this.votes.get(numberOf(of)),
      states: (of) => this.states.get(numberOf(of)),
    });
  }

  /// What is shown, with messages `ids` worked out anew.
  private renewed(ids: number[]): Shown[] {
    const patches: Patch<Shown>[] = [];
    for (const id of ids) {
      const from = placeOf(this.shown, id, idIn);
      const old = this.shown[from]?.message.id === id ? this.shown[from] : undefined;
      const m = byId(this.list, id, idOf);
      const now = m && this.one(m);
      if (old && now && sameShown(old, now)) continue;
      patches.push({ from, to: old ? from + 1 : from, by: now ? [now] : [] });
    }
    return patched(this.shown, patches);
  }
}

/// Whether `list` goes by id around what is from `from` up to `to`.
function inOrder(list: ChatMessage[], from: number, to: number): boolean {
  for (let i = Math.max(from, 1); i <= to && i < list.length; i++) if (list[i - 1].id >= list[i].id) return false;
  return true;
}
