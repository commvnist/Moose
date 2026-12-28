// What the worker tells the page: only what changed since it last did.
// Both ends are here. `Sent` is the worker's memory of what the page has;
// `apply` gives the page the next screen, in which everything that did not
// change is the same object as before, so what shows it need not draw again.
//
// Messages are compared as objects: a shown message is never changed in
// place, it is replaced. A member or channel is compared field by field with
// the one last sent, as there are thousands of them and one changes; what
// was sent is never written to either. The rest is compared by its JSON.

import type { ChatMessage, Screen } from "./protocol";
import { changes, patched, type Patch } from "./sorted";

/// A list of messages as it changed: what comes in the place of what the
/// page has. An answer in an old thread changes the thread's first message
/// too: what lies between stays.
export type ListChange = Patch<ChatMessage>[];

type Lists = Record<number, ChatMessage[]>;

/// A list of things with an id of their own, as it changed: `items` new or
/// changed, and where any came, went or moved, the ids of all in order.
export interface RowsChange {
  ids?: Id[];
  items: Row[];
}
type Id = string | number;
type Row = { id: Id };

/// What changed of an object: fields set anew, fields that are lists of
/// messages by channel (null: gone), lists of things with ids, and fields
/// that are objects with changes of their own.
export interface Change {
  set?: Record<string, unknown>;
  drop?: string[];
  lists?: Record<string, Record<number, ListChange | null>>;
  rows?: Record<string, RowsChange>;
  within?: Record<string, Change>;
}

/// Fields holding messages by channel, those holding things with ids, of
/// which a large community has many, and those sent in parts.
const LISTS = new Set(["messages", "loaded"]);
const ROWS = new Set(["members", "channels"]);
const PARTS = new Set(["view", "community", "home", "conversation"]);

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

const isRows = (v: unknown): v is Row[] => Array.isArray(v) && new Set(v.map((row: Row) => row.id)).size === v.length;

/// Whether the two say the same, a field that is undefined being as good as
/// absent.
export function same(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || !a || !b || Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a)) return a.length === (b as unknown[]).length && a.every((v, i) => same(v, (b as unknown[])[i]));
  for (const key in a) if (!same(a[key as never], b[key as never])) return false;
  for (const key in b) if (a[key as never] === undefined && b[key as never] !== undefined) return false;
  return true;
}

/// What a reader of an object was sent of it.
class Memory {
  /// The object itself, where the same one again means nothing changed.
  private whole: object | null = null;
  private said = new Map<string, string | undefined>();
  private lists = new Map<string, Map<number, ChatMessage[]>>();
  private rows = new Map<string, Map<Id, Row>>();
  private within = new Map<string, Memory>();
  /// Says whose parts these are: another conversation's share nothing.
  key: unknown;

  constructor(private name: string) {}

  change(now: Record<string, unknown>): Change | null {
    // The view is made anew from the engine's word and never written to.
    if (this.name === "view" && this.whole === now) return null;
    this.whole = now;
    const out: Change = {};
    for (const [field, value] of Object.entries(now)) {
      if (LISTS.has(field)) {
        const lists = this.listChanges(field, value as Lists);
        if (lists) (out.lists ??= {})[field] = lists;
      } else if (PARTS.has(field) && isObject(value)) {
        const key = field === "conversation" ? value.key : field;
        let memory = this.within.get(field);
        const fresh = !memory || memory.key !== key;
        if (!memory || fresh) {
          memory = new Memory(field);
          memory.key = key;
          this.within.set(field, memory);
        }
        const change = memory.change(value);
        if (fresh) (out.set ??= {})[field] = null;
        if (change || fresh) (out.within ??= {})[field] = change ?? {};
        this.said.delete(field);
      } else if (ROWS.has(field) && this.rows.has(field) && (this.inPlace(field, value) || isRows(value))) {
        const rows = this.rowsChange(field, value as Row[]);
        if (rows) (out.rows ??= {})[field] = rows;
      } else if (ROWS.has(field) && isRows(value)) {
        this.rows.set(field, new Map(value.map((row) => [row.id, row])));
        this.said.delete(field);
        (out.set ??= {})[field] = value;
      } else {
        this.rows.delete(field);
        const says = JSON.stringify(value);
        if (this.said.has(field) && this.said.get(field) === says) continue;
        this.said.set(field, says);
        this.within.delete(field);
        (out.set ??= {})[field] = value;
      }
    }
    for (const field of [...this.said.keys()]) {
      if (field in now) continue;
      this.said.delete(field);
      (out.drop ??= []).push(field);
    }
    for (const field of [...this.rows.keys()]) {
      if (field in now) continue;
      this.rows.delete(field);
      (out.drop ??= []).push(field);
    }
    return out.set || out.lists || out.rows || out.within || out.drop ? out : null;
  }

  /// Whether `now` has the rows sent last, each in its place, so that no two
  /// share an id.
  private inPlace(field: string, now: unknown): boolean {
    const was = this.rows.get(field)!;
    if (!Array.isArray(now) || was.size !== now.length) return false;
    const before = was.keys();
    return now.every((row: Row) => before.next().value === row.id);
  }

  private rowsChange(field: string, now: Row[]): RowsChange | null {
    const was = this.rows.get(field)!;
    const items = now.filter((row) => !same(was.get(row.id), row));
    const moved = !this.inPlace(field, now);
    if (moved) this.rows.set(field, new Map(now.map((row) => [row.id, row])));
    else for (const row of items) was.set(row.id, row);
    return items.length > 0 || moved ? { items, ...(moved ? { ids: now.map((row) => row.id) } : {}) } : null;
  }

  private listChanges(field: string, now: Lists): Record<number, ListChange | null> | null {
    let sent = this.lists.get(field);
    const first = !sent;
    if (!sent) this.lists.set(field, (sent = new Map()));
    const out: Record<number, ListChange | null> = {};
    let any = first;
    for (const [key, list] of Object.entries(now)) {
      const channel = Number(key);
      const change = listChange(sent.get(channel), list);
      if (!change) continue;
      sent.set(channel, [...list]);
      out[channel] = change;
      any = true;
    }
    for (const channel of sent.keys()) {
      if (now[channel]) continue;
      sent.delete(channel);
      out[channel] = null;
      any = true;
    }
    return any ? out : null;
  }
}

/// How `now` differs from `was`, or null where it doesn't.
export function listChange(was: ChatMessage[] | undefined, now: ChatMessage[]): ListChange | null {
  if (!was) return [{ from: 0, to: 0, by: now }];
  const parts = changes(was, now, (m) => m.id);
  return parts.length === 0 ? null : parts.map((p) => ({ from: p.from, to: p.was, by: now.slice(p.at, p.now) }));
}

/// The worker's memory of the page: what it has of the server shown.
export class Sent {
  private memory = new Memory("screen");
  private host: string | null = null;

  /// What to send for `screen`; null when the page has it all.
  change(screen: Screen): Change | null {
    if (screen.host !== this.host) {
      this.host = screen.host;
      this.memory = new Memory("screen");
    }
    return this.memory.change(screen as unknown as Record<string, unknown>);
  }
}

function applyTo(was: Record<string, unknown>, change: Change): Record<string, unknown> {
  const next = { ...was, ...change.set };
  for (const field of change.drop ?? []) delete next[field];
  for (const [field, lists] of Object.entries(change.lists ?? {})) {
    const all = { ...(was[field] as Lists | undefined) };
    for (const [key, list] of Object.entries(lists)) {
      const channel = Number(key);
      if (!list) {
        delete all[channel];
        continue;
      }
      all[channel] = patched(all[channel] ?? [], list);
    }
    next[field] = all;
  }
  for (const [field, rows] of Object.entries(change.rows ?? {})) {
    const had = (was[field] ?? []) as Row[];
    const { ids } = rows;
    const all = new Map((ids ? [...had, ...rows.items] : rows.items).map((row) => [row.id, row]));
    next[field] = ids ? ids.map((id) => all.get(id)) : had.map((row) => all.get(row.id) ?? row);
  }
  for (const [field, inner] of Object.entries(change.within ?? {})) {
    next[field] = applyTo((next[field] as Record<string, unknown> | null) ?? {}, inner);
  }
  return next;
}

/// The page's next screen. A change that sets `host` starts from nothing.
export function apply(was: Screen | null, change: Change): Screen {
  const from = change.set && "host" in change.set ? {} : (was ?? {});
  return applyTo(from as Record<string, unknown>, change) as unknown as Screen;
}

/// Hands `screen` to each of `listeners`: one that can't take it, as the
/// number on the app's icon, keeps it from none of the others, so the app
/// itself still shows it, or says that it can't.
export function tell(listeners: Iterable<(screen: Screen) => void>, screen: Screen) {
  for (const listener of listeners) {
    try {
      listener(screen);
    } catch (error) {
      console.error("moose: something couldn't take in what the app shows:", error);
    }
  }
}
