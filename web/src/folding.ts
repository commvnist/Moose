// The messages of a channel as shown (rich.ts `fold`), kept from one change
// to the next: a message that comes, goes or changes has only itself worked
// out again, and those that show something of it. What comes out is what
// `fold` makes of the whole list.

import type { ChatMessage } from "./protocol";
import { editsMessage, fold, shownOf, type Shown } from "./rich";
import { keepSame, sameShown } from "./log/rows";
import { byId, changed, placeOf } from "./sorted";
import { replyCount, replyCounts } from "./threads";

/// How many replies each message has, by its id.
export type Counts = Pick<ReadonlyMap<number, number>, "get" | "has">;

/// Messages to work out anew from which going through all is no more work.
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
  private answers = new Naming<number>();
  /// Replies that aren't deleted, by the root they name.
  private replies = new Naming<string>();
  /// How many messages of one's own are in the thread of each.
  private mine = new Map<number, number>();
  private counted = new Map<number, number>();
  /// Another object once a count is another.
  counts: Counts = this.told();
  /// Whether the list is by id, each once. One that isn't is gone through
  /// whole each time.
  ordered = true;

  take(list: ChatMessage[], me: string | undefined, online: boolean, blocked: ReadonlySet<string>): Shown[] {
    const same = me === this.me && online === this.online && blocked === this.blocked;
    let c = changed(this.list, list);
    if (same && !c) return this.shown;
    // Where most of it is another list, it is read anew.
    const anew = !this.ordered || me !== this.me || (!!c && c.was - c.from + c.now - c.from > Math.max(MANY, list.length / 2));
    if (anew) {
      this.forget();
      c = changed(this.list, list);
    }
    const was = this.list;
    this.list = list;
    this.me = me;
    this.online = online;
    this.blocked = blocked;
    if (c && !inOrder(list, c.from, c.now)) return this.plain();
    const touched = new Set<number>();
    if (c) {
      for (let i = c.from; i < c.was; i++) this.note(was[i], "remove", touched);
      for (let i = c.from; i < c.now; i++) this.note(list[i], "add", touched);
      this.count(touched);
    }
    if (!same || anew || touched.size > MANY) {
      const next: Shown[] = [];
      for (const m of list) {
        const s = this.one(m);
        if (s) next.push(s);
      }
      return (this.shown = keepSame(this.shown, next));
    }
    return (this.shown = this.renewed([...touched].sort((a, b) => a - b)));
  }

  /// Replies under `root`: as many as the server counted, or as arrived.
  replyCount(root: ChatMessage): number {
    if (!this.ordered) return replyCount(root, this.list);
    return Math.max(root.replies ?? 0, root.hash ? this.replies.get(threadKey(root.id, root.hash)).length : 0);
  }

  /// When the thread under `m` last moved (server time, seconds).
  lastActivity(m: ChatMessage): number {
    const last = !m.hash
      ? undefined
      : this.ordered
        ? this.replies.get(threadKey(m.id, m.hash)).at(-1)
        : this.list.findLast((r) => !r.deleted && r.thread?.id === m.id && r.thread.hash === m.hash);
    return Math.max(m.serverTime, m.lastReplyAt ?? 0, last?.serverTime ?? 0);
  }

  /// Whether `me` wrote in the thread of message `root`.
  wroteIn(root: number): boolean {
    return this.ordered ? this.mine.has(root) : this.list.some((m) => m.thread?.id === root && m.sender === this.me);
  }

  private forget() {
    this.list = [];
    this.edits = new Naming();
    this.reactions = new Naming();
    this.answers = new Naming();
    this.replies = new Naming();
    this.mine = new Map();
    this.counted = new Map();
    this.counts = this.told();
    this.ordered = true;
  }

  /// All of it gone through.
  private plain(): Shown[] {
    this.ordered = false;
    this.counted = replyCounts(this.list);
    this.counts = this.told();
    return (this.shown = keepSame(this.shown, fold(this.list, this.me, this.online, this.blocked)));
  }

  /// Notes what `m` names, or takes it back, and in `touched` every message
  /// that shows something of it.
  private note(m: ChatMessage, how: "add" | "remove", touched: Set<number>) {
    const touch = (id: number) => {
      touched.add(id);
      for (const answer of this.answers.get(id)) touched.add(answer.id);
    };
    touched.add(m.id);
    if (m.edit) {
      this.edits[how](m.edit.target, m);
      touch(m.edit.target);
    } else if (m.reaction) {
      this.reactions[how](m.reaction.target, m);
      touched.add(m.reaction.target);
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

  private count(touched: Set<number>) {
    let other = false;
    for (const id of touched) {
      const m = byId(this.list, id, idOf);
      const count = m && !m.thread ? this.replyCount(m) : 0;
      if (count === (this.counted.get(id) ?? 0)) continue;
      other = true;
      if (count > 0) this.counted.set(id, count);
      else this.counted.delete(id);
    }
    if (other) this.counts = this.told();
  }

  private told(): Counts {
    const counted = this.counted;
    return { get: (id) => counted.get(id), has: (id) => counted.has(id) };
  }

  /// `m` as shown; null where it is no row.
  private one(m: ChatMessage): Shown | null {
    if (m.edit || m.reaction) return null;
    return shownOf(m, {
      me: this.me,
      online: this.online,
      blocked: this.blocked,
      hasReplies: (id) => this.counted.has(id),
      message: (id) => {
        const target = byId(this.list, id, idOf);
        return target && !target.edit && !target.reaction ? target : undefined;
      },
      edit: (of) => this.edits.get(of.id).findLast((e) => editsMessage(e, of)),
      reactions: (id) => this.reactions.get(id),
    });
  }

  /// What is shown, with messages `ids` worked out anew.
  private renewed(ids: number[]): Shown[] {
    const parts: Shown[][] = [];
    let done = 0;
    for (const id of ids) {
      const at = placeOf(this.shown, id, idIn);
      const old = this.shown[at]?.message.id === id ? this.shown[at] : undefined;
      const m = byId(this.list, id, idOf);
      const now = m && this.one(m);
      if (now ? old && sameShown(old, now) : !old) continue;
      parts.push(this.shown.slice(done, at));
      if (now) parts.push([now]);
      done = old ? at + 1 : at;
    }
    return parts.length === 0 ? this.shown : ([] as Shown[]).concat(...parts, this.shown.slice(done));
  }
}

/// Whether `list` goes by id around what is from `from` up to `to`.
function inOrder(list: ChatMessage[], from: number, to: number): boolean {
  for (let i = Math.max(from, 1); i <= to && i < list.length; i++) if (list[i - 1].id >= list[i].id) return false;
  return true;
}
