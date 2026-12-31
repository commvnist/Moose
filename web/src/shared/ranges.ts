// What a server gave of a thread or a forum: the ranges of message numbers of
// which it gave everything, the newest first. Whether a list is whole, where
// something may be missing from it and what is asked for next all follow from
// these and the rows listed, for the worker and the page alike.

/// The end of a range that takes in all that arrives.
export const NEWEST = Number.MAX_SAFE_INTEGER;

export interface Range {
  /// The first number of it; 0 where the server has nothing older.
  from: number;
  to: number;
  /// Of a forum, whose posts are given by when they were last written in: the
  /// range reaches back to that time.
  since?: number;
}

/// `ranges` with one more, those that touch made one.
export function withRange(ranges: readonly Range[], range: Range): Range[] {
  const out: Range[] = [];
  for (const r of [...ranges, range].sort((a, b) => b.to - a.to || a.from - b.from)) {
    const above = out.at(-1);
    if (!above || r.to + 1 < above.from) out.push(r);
    else if (r.from < above.from) out[out.length - 1] = { ...r, to: above.to };
  }
  return out;
}

/// The numbers after `after` that weren't given, the newest first.
export function holesIn(ranges: readonly Range[], after = -1): { from: number; to: number }[] {
  const out: { from: number; to: number }[] = [];
  let to = NEWEST;
  for (const r of ranges) {
    if (to <= after) return out;
    if (r.to < to) out.push({ from: Math.max(r.to, after) + 1, to });
    to = r.from - 1;
  }
  if (to > after) out.push({ from: after + 1, to });
  return out;
}

/// Before which message the server is asked next, 0 for the newest; null where
/// it gave all.
export function nextBefore(ranges: readonly Range[]): number | null {
  const newest = ranges[0];
  if (newest?.to !== NEWEST) return 0;
  return newest.from || null;
}

/// Whether a forum's server is still to say which posts belong among those
/// listed: down to `until`, or else all of `posts`, by when each was last
/// written in.
export function lacksAmong(ranges: readonly Range[], until: readonly [number, number] | null, posts: Iterable<number>): boolean {
  if (nextBefore(ranges) === null) return false;
  const since = ranges[0]?.to === NEWEST ? (ranges[0].since ?? NEWEST) : NEWEST;
  if (since === NEWEST) return true;
  if (until) return since >= until[0];
  for (const at of posts) if (at < since) return true;
  return false;
}

/// The record of one thread or forum.
export class Given {
  ranges: readonly Range[] = [];
  /// The newest number given for sure on this connection.
  private high = 0;
  /// Another with each connection: what was asked for on one before says
  /// nothing of what came since.
  turn = 0;

  next(): number | null {
    return nextBefore(this.ranges);
  }

  /// Asked for what is before `before`, the server gave messages down to
  /// `next` (0: there are none before them), the newest of them `high`.
  take(before: number, next: number, high: number, since?: number) {
    if (before === 0) this.high = Math.max(high, next);
    // One that names no earlier message has nothing before it.
    const from = before > 0 && next >= before ? 0 : next;
    this.ranges = withRange(this.ranges, { from, to: before > 0 ? before - 1 : NEWEST, ...(since === undefined ? {} : { since: from === 0 ? 0 : since }) });
  }

  /// The connection was another: of what came since, nothing is known.
  close() {
    this.turn += 1;
    const [newest, ...rest] = this.ranges;
    if (newest?.to === NEWEST) this.ranges = [{ ...newest, to: this.high }, ...rest];
  }
}
