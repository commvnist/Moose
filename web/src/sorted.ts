// Lists that go by id, oldest first, and what changed of one. A busy channel
// holds tens of thousands of messages and changes by one: what is made of
// them is kept, and made anew only where the list isn't what it was.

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

/// The thing in `list` with `id`.
export function byId<T>(list: readonly T[], id: number, idOf: (x: T) => number): T | undefined {
  const x = list[placeOf(list, id, idOf)];
  return x !== undefined && idOf(x) === id ? x : undefined;
}

/// `list` with what is from `from` up to `to` replaced by `by`: the list
/// itself where that is the same.
export function replaced<T>(list: T[], from: number, to: number, by: T[]): T[] {
  if (to - from === by.length && by.every((x, i) => x === list[from + i])) return list;
  return list.slice(0, from).concat(by, list.slice(to));
}

/// What `make` makes of a list by id, which is kept but for the part that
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

  /// `by`: what else `make` goes by. `widen` widens the part made anew to
  /// what it can't be told from.
  take(list: readonly T[], by: readonly unknown[], make: (part: readonly T[], at: number) => M[], widen?: (c: Changed) => Changed): M[] {
    const same = by.length === this.by.length && by.every((x, i) => Object.is(x, this.by[i]));
    let c = changed(this.list, list);
    if (same && !c) return this.made;
    if (same && c && widen) c = widen(c);
    if (!same || !c) this.made = replaced(this.made, 0, this.made.length, make(list, 0));
    else {
      const from = c.from === 0 ? 0 : placeOf(this.made, this.idOf(list[c.from - 1]) + 1, this.idIn);
      const to = c.now === list.length ? this.made.length : placeOf(this.made, this.idOf(list[c.now]), this.idIn);
      this.made = replaced(this.made, from, to, make(list.slice(c.from, c.now), c.from));
    }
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
