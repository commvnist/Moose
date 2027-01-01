// Where the rows of a long list lie, when only those near the screen are
// drawn and the height of the rest is a guess.
//
// All of it hangs on one row, the anchor: the first whose top is in view.
// Its place in the list is fixed, and every other row's follows from it, so
// whatever is learned of the rows above it moves them and never it. The
// scroll position is left alone: what the guesses got wrong is put right
// once the list rests (`settle`), or when there is no room left above.

import { changed, type Places } from "../shared/sorted";

/// A hole in the list: rows not held, standing for `height` pixels before
/// the row at `index`.
export interface Hole {
  index: number;
  height: number;
}

export interface Span {
  /// The first and last row to draw; `to` < `from` where no row lies there.
  from: number;
  to: number;
}

/// A row's height until any is measured, in pixels.
const GUESS = 56;

export class Layout {
  keys: string[] = [];
  private heights = new Map<string, number>();
  private sum = 0;
  /// The heights measured of the rows before each, and how many: right for
  /// the first `summed` rows.
  private before = new Float64Array(0);
  private measuredBefore = new Uint32Array(0);
  private summed = 0;
  private holes: readonly Hole[] = [];
  /// Pixels kept free above the first row for those not held.
  private head = 0;
  private anchor: { key: string; top: number } | null = null;

  /// `index` has the place of each row, and is told of them first.
  constructor(private index: Places) {}

  /// Takes the list as it is now. `lost` finds a place for a list whose
  /// anchor is gone: the rows last drawn and where they were.
  set(keys: string[], head: number, holes: readonly Hole[], drawn: ReadonlyMap<string, number>) {
    const c = changed(this.keys, keys);
    if (c) {
      for (let i = c.from; i < c.was; i++) {
        const height = this.heights.get(this.keys[i]);
        if (height === undefined || this.index.has(this.keys[i])) continue;
        this.heights.delete(this.keys[i]);
        this.sum -= height;
      }
      this.summed = Math.min(this.summed, c.from);
    }
    this.keys = keys;
    this.holes = holes;
    this.head = head;
    if (this.anchor && this.index.has(this.anchor.key)) return;
    const was = this.anchor?.top ?? Infinity;
    let best: { key: string; top: number } | null = null;
    for (const [key, top] of drawn) {
      if (!this.index.has(key)) continue;
      if (!best || Math.abs(top - was) < Math.abs(best.top - was)) best = { key, top };
    }
    this.anchor = best ?? (keys.length > 0 ? { key: keys[0], top: this.ideal(0) } : null);
  }

  has(key: string): boolean {
    return this.index.has(key);
  }

  indexOf(key: string): number {
    return this.index.indexOf(key);
  }

  /// The mean height of the rows measured.
  mean(): number {
    return this.heights.size > 0 ? this.sum / this.heights.size : GUESS;
  }

  height(i: number): number {
    return this.heights.get(this.keys[i]) ?? this.mean();
  }

  measured(key: string, height: number) {
    const was = this.heights.get(key);
    if (was === height) return;
    this.sum += height - (was ?? 0);
    this.heights.set(key, height);
    this.summed = Math.min(this.summed, Math.max(this.indexOf(key), 0));
  }

  /// Forgets the heights of rows not in `drawn`, for a list of another
  /// width. The rest are measured again as they stand.
  widthChanged(drawn: Iterable<string>) {
    const kept = new Map<string, number>();
    let sum = 0;
    for (const key of drawn) {
      const h = this.heights.get(key);
      if (h === undefined) continue;
      kept.set(key, h);
      sum += h;
    }
    this.heights = kept;
    this.sum = sum;
    this.summed = 0;
  }

  /// The heights of rows `a` up to `b`, one by one.
  private added(a: number, b: number): number {
    let sum = 0;
    for (let i = a; i < b; i++) sum += this.height(i);
    return sum;
  }

  /// The heights of the rows before `i`, by the sums kept.
  private upTo(i: number): number {
    if (this.before.length <= this.keys.length) {
      const room = Math.ceil((this.keys.length + 64) * 1.25);
      const { before, measuredBefore } = this;
      this.before = new Float64Array(room);
      this.before.set(before);
      this.measuredBefore = new Uint32Array(room);
      this.measuredBefore.set(measuredBefore);
    }
    for (; this.summed < i; this.summed++) {
      const height = this.heights.get(this.keys[this.summed]);
      this.before[this.summed + 1] = this.before[this.summed] + (height ?? 0);
      this.measuredBefore[this.summed + 1] = this.measuredBefore[this.summed] + (height === undefined ? 0 : 1);
    }
    return this.before[i] + (i - this.measuredBefore[i]) * this.mean();
  }

  /// What lies between the tops of rows `a` and `b`, `a` <= `b`: added up
  /// the shortest way.
  private between(a: number, b: number): number {
    const n = this.keys.length;
    const straight = b - a;
    const summed = Math.max(0, b - this.summed);
    const around = Math.max(0, a - this.summed) + n - b;
    let sum;
    if (straight <= summed && straight <= around) sum = this.added(a, b);
    else if (summed <= around) sum = this.upTo(b) - this.upTo(a);
    else sum = this.sum + (n - this.heights.size) * this.mean() - this.upTo(a) - this.added(b, n);
    for (const hole of this.holes) if (a < hole.index && hole.index <= b) sum += hole.height;
    return sum;
  }

  top(i: number): number {
    if (!this.anchor) return this.ideal(i);
    const at = this.indexOf(this.anchor.key);
    return i >= at ? this.anchor.top + this.between(at, i) : this.anchor.top - this.between(i, at);
  }

  /// Where row `i` would be if every guess had been right.
  private ideal(i: number): number {
    return this.head + this.between(0, i);
  }

  /// The height of the whole list.
  total(): number {
    const n = this.keys.length;
    return n === 0 ? 0 : this.top(n - 1) + this.height(n - 1);
  }

  anchored(): { key: string; top: number } | null {
    return this.anchor;
  }

  /// Puts row `key` at `top`, and with it all the others.
  put(key: string, top: number) {
    this.anchor = { key, top };
  }

  /// Hangs the list on the first row whose top is at or below `y`, else the
  /// last one above it, of those drawn: the place of any other is a guess.
  /// Where rows may come right before row `after`, the one above that is held
  /// while its message, which begins `inset` below its top, does so in view, or
  /// it fills half of what shows down to `end`. Moves nothing.
  hang(y: number, from: number, to: number, after = 0, end = Infinity, inset = 0) {
    let i = to < from ? this.first(y) : Math.min(Math.max(this.first(y), from), to);
    if (i > 0 && i === after && (to < from || from < i) && (this.top(i - 1) + inset >= y || this.top(i) - y > (end - y) / 2)) i -= 1;
    if (i >= 0) this.anchor = { key: this.keys[i], top: this.top(i) };
  }

  private first(y: number): number {
    const n = this.keys.length;
    if (n === 0 || !this.anchor) return -1;
    let i = this.indexOf(this.anchor.key);
    let top = this.anchor.top;
    while (i > 0 && top >= y) {
      const above = top - this.step(i - 1);
      if (above < y) break;
      i -= 1;
      top = above;
    }
    while (i < n - 1 && top < y) {
      top += this.step(i);
      i += 1;
    }
    return i;
  }

  /// From the top of row `i` to the top of the next.
  private step(i: number): number {
    return this.height(i) + this.gapBefore(i + 1);
  }

  /// The rows that lie between `y0` and `y1`.
  span(y0: number, y1: number): Span {
    const n = this.keys.length;
    if (n === 0) return { from: 0, to: -1 };
    let first = this.first(y0);
    let top = this.top(first);
    while (first > 0 && top > y0 && top - this.gapBefore(first) > y0) {
      first -= 1;
      top -= this.step(first);
    }
    let from = -1;
    let to = -1;
    for (let i = first; i < n && top < y1; i++) {
      const bottom = top + this.height(i);
      if (bottom > y0) {
        if (from < 0) from = i;
        to = i;
      }
      top += this.step(i);
    }
    return from < 0 ? { from: 0, to: -1 } : { from, to };
  }

  private gapBefore(i: number): number {
    let height = 0;
    for (const hole of this.holes) if (hole.index === i) height += hole.height;
    return height;
  }

  /// Where the rows not held lie: above the first, and in the holes.
  missing(): { above: number; holes: { index: number; top: number; bottom: number }[] } {
    const n = this.keys.length;
    return {
      above: n === 0 ? 0 : this.top(0),
      holes: this.holes.filter((h) => h.index < n).map((h) => ({ index: h.index, top: this.top(h.index) - h.height, bottom: this.top(h.index) })),
    };
  }

  /// How far the list is from where it would be had every guess been right:
  /// moving rows and scroll position by it changes nothing in view.
  drift(): number {
    if (!this.anchor) return 0;
    return this.ideal(this.indexOf(this.anchor.key)) - this.anchor.top;
  }

  shift(by: number) {
    if (this.anchor) this.anchor = { key: this.anchor.key, top: this.anchor.top + by };
  }
}
