// Long lists in parts, so that a change to one row asks nothing of the
// others: a list is drawn run by run (LongList.tsx), and a run that is the
// same as before isn't drawn again.

/// How many rows stand together in one run, about.
export const RUN = 16;
/// How long one may grow as rows come one by one.
export const LONGEST = 4 * RUN;

export interface RunOf<T> {
  key: string;
  /// Where in the list it begins.
  from: number;
  items: T[];
}

/// The run each row of a list stood in last, by id, and how many runs there
/// have been.
export interface Stood {
  in: Map<string, string>;
  made: number;
}
export const newStood = (): Stood => ({ in: new Map(), made: 0 });

/// Whether a run may begin at the row `id`: at one in so many, always the same
/// ones, so that a list falls into the same runs whoever comes and goes.
function beginsAt(id: string): boolean {
  let hash = 0;
  for (let i = Math.max(0, id.length - 12); i < id.length; i++) hash = (Math.imul(hash, 31) + id.charCodeAt(i)) >>> 0;
  return (hash ^ (hash >>> 7)) % RUN === 0;
}

/// `items` in runs. Whatever stood in a run stays in it while others come
/// and go, whoever leaves: a row put in another would be a new element, and
/// take the focus with it. A new one joins the run it comes into, or begins
/// one, as its id says, between two or in one grown long.
export function runsOf<T>(items: T[], idOf: (item: T) => string, stood: Stood): RunOf<T>[] {
  const out: RunOf<T>[] = [];
  const begun = new Set<string>();
  const were = items.map((item) => stood.in.get(idOf(item)));
  const count = new Map<string | undefined, number>();
  for (const key of were) count.set(key, (count.get(key) ?? 0) + 1);
  // One that went on alone to where others stand, as by a new name, is as new.
  const before = were.map((key, i) => (key !== were[i - 1] && key !== were[i + 1] && count.get(key)! > 1 ? undefined : key));
  // For each, the run of the next that stood in one.
  const next: (string | undefined)[] = [];
  for (let i = items.length - 1, key: string | undefined; i >= 0; i--) next[i] = key = before[i] ?? key;
  items.forEach((item, from) => {
    const last = out.at(-1);
    let key = before[from];
    if (key === undefined) {
      const between = next[from] !== last?.key;
      const begins = !last || ((between || last.items.length >= 3 * RUN) && beginsAt(idOf(item)));
      const joins = last ? last.key : next[from];
      key = begins && (last || joins === undefined) ? undefined : joins;
    }
    // Its others stand elsewhere, with other runs between.
    if (last && key !== last.key && key !== undefined && begun.has(key)) key = last.key;
    key ??= `run ${stood.made++}`;
    if (key === last?.key) last.items.push(item);
    else {
      begun.add(key);
      out.push({ key, from, items: [item] });
    }
    if (were[from] !== key) stood.in.set(idOf(item), key);
  });
  return out;
}

const placed = <T>(runs: RunOf<T>[]): RunOf<T>[] => {
  let from = 0;
  return runs.map((r) => {
    const now = r.from === from ? r : { ...r, from };
    from += r.items.length;
    return now;
  });
};

/// The run that holds the row at `at`, by its place among `runs`.
export function runAt<T>(runs: RunOf<T>[], at: number): number {
  let low = 0;
  for (let high = runs.length - 1; low < high; ) {
    const middle = (low + high + 1) >> 1;
    if (runs[middle].from <= at) low = middle;
    else high = middle - 1;
  }
  return low;
}

/// `runs` with `item` in place of the row at `at`, or without that one.
export function put<T>(runs: RunOf<T>[], at: number, ...item: [T?]): RunOf<T>[] {
  const i = runAt(runs, at);
  const items = runs[i].items.toSpliced(at - runs[i].from, 1, ...(item as T[]));
  return placed(items.length ? runs.with(i, { ...runs[i], items }) : runs.toSpliced(i, 1));
}

/// `runs` with `item` before the row at `at`, in the run `runsOf` would put it
/// in. One that has grown long by it is parted in the middle: thousands come
/// online one after another, and all of a run is drawn at once.
export function putIn<T>(runs: RunOf<T>[], at: number, item: T, idOf: (item: T) => string, stood: Stood): RunOf<T>[] {
  const id = idOf(item);
  const size = runs.length ? runs.at(-1)!.from + runs.at(-1)!.items.length : 0;
  const last = at > 0 ? runAt(runs, at - 1) : -1;
  const next = at < size ? runAt(runs, at) : runs.length;
  const was = stood.in.get(id);
  const beside = (i: number) => was !== undefined && runs[i]?.key === was;
  let into = last === next || beside(last) ? last : beside(next) ? next : -1;
  if (into < 0) {
    const alone = was !== undefined && !runs.some((r) => r.key === was);
    if (alone || (last >= 0 ? beginsAt(id) : !runs.length)) {
      const key = alone ? was : `run ${stood.made++}`;
      stood.in.set(id, key);
      return placed(runs.toSpliced(next, 0, { key, from: at, items: [item] }));
    }
    into = last >= 0 ? last : next;
  }
  const run = runs[into];
  stood.in.set(id, run.key);
  const items = run.items.toSpliced(at - run.from, 0, item);
  if (items.length <= LONGEST) return placed(runs.with(into, { ...run, items }));
  const half = items.length >> 1;
  const rest = { key: `run ${stood.made++}`, from: 0, items: items.slice(half) };
  for (const moved of rest.items) stood.in.set(idOf(moved), rest.key);
  return placed(runs.toSpliced(into, 1, { ...run, items: items.slice(0, half) }, rest));
}
