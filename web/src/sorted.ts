// Lists that go by id, oldest first, and what changed of one. A busy channel
// holds tens of thousands of messages and changes by one: what is made of
// them is kept, and made anew only where the list isn't what it was.

import type { ChatMessage } from "./protocol";

/// The number the server gave `m`. One whose number another message took, as
/// after a failover, shows just after that one: its id is a little more.
export const numberOf = (m: Pick<ChatMessage, "id">) => Math.floor(m.id);

/// A part of a list that isn't what it was: `from` up to `was` in the list
/// before, `from` up to `now` in the list after.
export interface Changed {
  from: number;
  was: number;
  now: number;
}

/// Where `now` differs from `was`, going by the things themselves; null
/// where it doesn't.
export function changed<T>(was: readonly T[], now: readonly T[]): Changed | null {
  if (was === now) return null;
  const most = Math.min(was.length, now.length);
  let from = 0;
  while (from < most && was[from] === now[from]) from += 1;
  if (from === was.length && from === now.length) return null;
  let tail = 0;
  while (tail < most - from && was[was.length - 1 - tail] === now[now.length - 1 - tail]) tail += 1;
  return { from, was: was.length - tail, now: now.length - tail };
}

/// The same of a list by id, apart for each place that changed: what is from
/// `from` up to `was` in the list before is from `at` up to `now` after. An
/// answer in an old thread changes two places, far from each other.
export interface Part {
  from: number;
  was: number;
  at: number;
  now: number;
}

export function changes<T>(was: readonly T[], now: readonly T[], idOf: (x: T) => number): Part[] {
  const c = changed(was, now);
  if (!c) return [];
  const parts: Part[] = [];
  let part: Part | null = null;
  for (let i = c.from, j = c.from; i < c.was || j < c.now; ) {
    if (i < c.was && j < c.now && was[i] === now[j]) {
      part = null;
      i += 1;
      j += 1;
      continue;
    }
    if (!part) parts.push((part = { from: i, was: i, at: j, now: j }));
    const by = i === c.was ? 1 : j === c.now ? -1 : idOf(was[i]) - idOf(now[j]);
    if (by <= 0) i += 1;
    if (by >= 0) j += 1;
    part.was = i;
    part.now = j;
  }
  return parts;
}

/// The place in `list` of the first thing with `id` or a later one.
export function placeOf<T>(list: readonly T[], id: number, idOf: (x: T) => number): number {
  let low = 0;
  let high = list.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (idOf(list[middle]) < id) low = middle + 1;
    else high = middle;
  }
  return low;
}

/// The place in `list` of the first thing with an id later than `id`: that may
/// be a part of a number later only (rich.ts, `numberOf`).
function placeAfter<T>(list: readonly T[], id: number, idOf: (x: T) => number): number {
  let at = placeOf(list, id, idOf);
  while (at < list.length && idOf(list[at]) === id) at += 1;
  return at;
}

/// The thing in `list` with `id`.
export function byId<T>(list: readonly T[], id: number, idOf: (x: T) => number): T | undefined {
  const x = list[placeOf(list, id, idOf)];
  return x !== undefined && idOf(x) === id ? x : undefined;
}

/// What comes in the place of what is from `from` up to `to` in a list.
export interface Patch<T> {
  from: number;
  to: number;
  by: T[];
}

/// `list` with each of `patches`, in their order, put in: the list itself
/// where they are what is there.
export function patched<T>(list: T[], patches: readonly Patch<T>[]): T[] {
  const pieces: T[][] = [];
  let done = 0;
  for (const { from, to, by } of patches) {
    if (to - from === by.length && by.every((x, i) => x === list[from + i])) continue;
    pieces.push(list.slice(done, from), by);
    done = to;
  }
  if (pieces.length === 0) return list;
  pieces.push(list.slice(done));
  // `concat` is the faster, but takes only so many at a time.
  return pieces.length > 1000 ? (pieces.flat() as T[]) : ([] as T[]).concat(...pieces);
}

/// What `make` makes of a list by id, which is kept but for the parts that
/// changed. What is made is by id too, and what is made of one part doesn't
/// depend on the others.
export class Made<T, M> {
  private list: readonly T[] = [];
  private by: readonly unknown[] = [];
  private made: M[] = [];

  constructor(
    private idOf: (x: T) => number,
    private idIn: (x: M) => number,
  ) {}

  /// `by`: what else `make` goes by. `widen` widens a part made anew, from
  /// `at` up to `now`, to what it can't be told from.
  take(list: readonly T[], by: readonly unknown[], make: (part: readonly T[], at: number) => M[], widen = (at: number, now: number): [number, number] => [at, now]): M[] {
    const same = by.length === this.by.length && by.every((x, i) => Object.is(x, this.by[i]));
    const parts: [number, number][] = [];
    if (!same) parts.push([0, list.length]);
    else {
      for (const part of changes(this.list, list, this.idOf)) {
        const [at, now] = widen(part.at, part.now);
        const last = parts.at(-1);
        if (last && at <= last[1]) last[1] = Math.max(last[1], now);
        else parts.push([at, now]);
      }
    }
    this.made = patched(
      this.made,
      parts.map(([at, now]) => ({
        from: at === 0 ? 0 : placeAfter(this.made, this.idOf(list[at - 1]), this.idIn),
        to: now === list.length ? this.made.length : placeOf(this.made, this.idOf(list[now]), this.idIn),
        by: make(list.slice(at, now), at),
      })),
    );
    this.list = list;
    this.by = by;
    return this.made;
  }
}

/// Moves after which places are counted anew.
const LOOSE = 64;

/// The place of each name in a list of names, each there once.
export class Places {
  private list: readonly string[] = [];
  private at = new Map<string, number>();
  /// How far a name may have moved since its place was noted.
  private loose = 0;

  take(list: readonly string[]) {
    const c = changed(this.list, list);
    if (!c) return;
    const was = this.list;
    this.list = list;
    if (c.was < was.length) this.loose += Math.abs(c.now - c.was);
    if (this.loose > LOOSE) {
      this.loose = 0;
      this.at = new Map(list.map((name, i) => [name, i]));
      return;
    }
    for (let i = c.from; i < c.was; i++) this.at.delete(was[i]);
    for (let i = c.from; i < c.now; i++) this.at.set(list[i], i);
  }

  has(name: string): boolean {
    return this.at.has(name);
  }

  /// -1 where it isn't there.
  indexOf(name: string): number {
    const noted = this.at.get(name);
    if (noted === undefined) return -1;
    for (let by = 0; by <= this.loose; by++) {
      if (this.list[noted + by] === name) return noted + by;
      if (this.list[noted - by] === name) return noted - by;
    }
    return -1;
  }
}
