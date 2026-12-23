// Keeping the account's lists the same on this device and in the vault its
// home holds, which every device of the account shares.
//
// Each item holds a counter `n`, the account's own, inside its seal, and
// the item `index`, sealed too, holds every item's. A device knows by them,
// and by the highest it saw, whether its home gives it an older copy of an
// item, or leaves one out: it then puts the newer one back. Apps up to 0.9.x
// write items without a counter and never read the index.

import type { Rises } from "./starts";

export interface VaultItem {
  item: string;
  ciphertext: string;
  version: number;
}

type Counts = Record<string, number>;

/// What the item `index` holds. What a later app adds beside these stays as
/// it is.
export interface VaultIndex {
  [later: string]: unknown;
  /// Its own counter.
  n: number;
  /// Each item's, but for the wrapped keys, which are read before it can be.
  items: Counts;
  /// The devices known to write counters, by their keys.
  apps: Record<string, unknown>;
  /// The version of the account's document whose devices were all looked at
  /// while each item had a counter: at a later one, a device that writes none
  /// may have come and gone.
  document: number;
  /// When a counter in `items` last rose (Unix ms).
  at: number;
  /// The copies of each list that what the vault has of it may not hold, as
  /// a device saved it that knew of them but didn't get them from the home,
  /// until one that holds them has merged them in.
  short?: Gaps;
  /// What the times in each list came to at its newest (`timesOf`).
  times?: Counts;
  /// Of a list that doesn't open, the copies up to `n` that none of the
  /// devices that found it so holds. Once there are none, what was in it is
  /// all on devices, and one of them saves over it.
  shut?: Record<string, { n: number; lacks: Copies }>;
  /// The devices that were given older lists as they signed in, as another
  /// one found (starts.ts).
  olderStarts?: string[];
}

/// The highest counters a device saw, kept with its account.
export interface VaultSeen {
  /// The vault key they are of, by a short hash: another starts anew.
  of: string;
  /// The index's.
  n: number;
  items: Counts;
  /// The copies known of that this device doesn't hold and the home didn't
  /// give.
  lacks?: Gaps;
  /// When `n` rose.
  rises?: Rises;
}

/// The device asking: its key, and the account's document as it knows it.
export interface VaultDevice {
  device: string;
  version: number;
  devices: string[];
}

/// The vault as the home gave it.
export interface Listing {
  items: VaultItem[];
  index: VaultIndex | null;
  /// The counter of each item that opened, 0 for one without.
  counts: Map<string, number>;
  /// What the times in each list that opened come to.
  times: Map<string, number>;
  /// What this device had seen, and who it was, as it asked. What it saved
  /// since may be missing here without being missing there.
  since: VaultSeen;
  me: VaultDevice | null;
  /// Whether the vault key is still the account's, once that was asked.
  current?: Promise<boolean>;
}

const INDEX = "index";
/// `n`, but no further than the last whole number: a counter a faulty device
/// sent there stays there.
const capped = (n: number) => Math.min(Number.MAX_SAFE_INTEGER, n);
/// The counter past all of `counts`.
const after = (...counts: number[]) => capped(1 + Math.max(...counts));
/// How far a counter jumps over a copy without one: the save it replaced may
/// be of a device that is still about to name its counter in the index.
const JUMP = 1000;

/// Copies of one item, by their counters: from the first of each pair to the
/// second, in order.
type Copies = [number, number][];
/// The same for each item that has any.
export type Gaps = Record<string, Copies>;

/// Those from `first` to `last`.
const copies = (first: number, last: number): Copies => (first <= last ? [[first, last]] : []);
/// More pairs than these are kept as one from the first to the last.
const MOST_PAIRS = 32;

/// The copies in `a`, in `b` or in both.
function either(a: Copies, b: Copies): Copies {
  const all: Copies = [];
  for (const [first, last] of [...a, ...b].sort((x, y) => x[0] - y[0])) {
    const before = all[all.length - 1];
    if (before && first <= before[1] + 1) before[1] = Math.max(before[1], last);
    else all.push([first, last]);
  }
  return all.length > MOST_PAIRS ? [[all[0][0], all[all.length - 1][1]]] : all;
}

/// The copies in `a` and in `b`.
const both = (a: Copies, b: Copies): Copies =>
  either(a.flatMap(([first, last]) => b.flatMap((other) => copies(Math.max(first, other[0]), Math.min(last, other[1])))), []);

const lastOf = (some: Copies) => some[some.length - 1][1];

function gapsOf(held: unknown): Gaps {
  const isPair = (pair: unknown): pair is [number, number] => Array.isArray(pair) && isCount(pair[0]) && isCount(pair[1]) && pair[0] <= pair[1];
  const all = Object.entries((held ?? {}) as Record<string, unknown>).map(([item, some]): [string, Copies] => [
    item,
    Array.isArray(some) ? either(some.filter(isPair).map(([first, last]) => [first, last]), []) : [],
  ]);
  return Object.fromEntries(all.filter(([, some]) => some.length > 0));
}

function shutOf(held: unknown): NonNullable<VaultIndex["shut"]> {
  const all = Object.entries((held ?? {}) as Record<string, { n?: unknown; lacks?: unknown } | null>);
  return Object.fromEntries(all.flatMap(([item, e]) => (isCount(e?.n) ? [[item, { n: e.n, lacks: gapsOf({ item: e.lacks }).item ?? [] }]] : [])));
}

const isCount = (n: unknown): n is number => Number.isSafeInteger(n) && (n as number) > 0;
const isMarker = (entry: unknown): entry is { vault: { n?: unknown } } =>
  typeof entry === "object" && entry !== null && typeof (entry as { vault?: unknown }).vault === "object" && (entry as { vault: unknown }).vault !== null;

/// The counter in an item's text: a list has it in an entry of its own,
/// which merging drops, and anything else in its field `n`. 0: it has none.
export function counterOf(text: string): number {
  let held: unknown;
  try {
    held = JSON.parse(text);
  } catch {
    return 0;
  }
  const n = Array.isArray(held) ? held.find(isMarker)?.vault.n : (held as { n?: unknown } | null)?.n;
  return isCount(n) ? n : 0;
}

/// What the times in `text`, a list, come to; null for any other item. Merging
/// only ever raises a time, so of two copies of a list the older one's come to
/// less, whatever app wrote it.
export function timesOf(text: string): number | null {
  const held = JSON.parse(text) as unknown;
  if (!Array.isArray(held)) return null;
  const time = (t: unknown) => (typeof t === "number" && t > 0 ? t : 0);
  return held.reduce<number>((sum, e: { addedAt?: unknown; removedAt?: unknown } | null) => capped(sum + time(e?.addedAt) + time(e?.removedAt)), 0);
}

/// `text`, an item's, with the counter `n` in place of the one it has.
export function withCounter(text: string, n: number): string {
  const held = JSON.parse(text) as unknown;
  if (Array.isArray(held)) return JSON.stringify([...held.filter((e) => !isMarker(e)), { vault: { n } }]);
  return JSON.stringify({ ...(held as object), n });
}

/// The index in `text`; null where it is none, as where it is missing.
export function indexOf(text: string): VaultIndex | null {
  try {
    const { n, items, apps, document, at, short, times, shut, ...later } = JSON.parse(text) as Partial<VaultIndex>;
    if (!isCount(n)) return null;
    const counted = (counts?: Counts) => Object.fromEntries(Object.entries(counts ?? {}).filter(([, count]) => isCount(count)));
    return {
      ...later,
      n,
      items: counted(items),
      apps: { ...apps },
      document: isCount(document) ? document : 0,
      at: isCount(at) ? at : 0,
      short: gapsOf(short),
      times: counted(times),
      shut: shutOf(shut),
    };
  } catch {
    return null;
  }
}

/// `items`, the vault as the home gave it to `me`, who had seen `since`.
export function listingOf(
  items: VaultItem[],
  open: (item: string, ciphertext: string) => string,
  since: VaultSeen,
  me: VaultDevice | null,
): Listing {
  const counts = new Map<string, number>();
  const times = new Map<string, number>();
  let index: VaultIndex | null = null;
  for (const { item, ciphertext } of items) {
    if (item.startsWith("wrap/")) continue;
    try {
      const text = open(item, ciphertext);
      if (item === INDEX) index = indexOf(text);
      else {
        const sum = timesOf(text);
        if (sum !== null) times.set(item, sum);
        counts.set(item, counterOf(text));
      }
    } catch {
      // As one the home didn't give.
    }
  }
  return { items, index, counts, times, since, me };
}

/// The texts of a vault made whole by `me`, each with a counter past those
/// in `seen`, and its index. `carried` are the counters of items that go into
/// it as they are, and `later` is what a later app keeps in the index.
export function wholeVault(
  texts: Record<string, string>,
  me: { device: string; version: number },
  seen: Pick<VaultSeen, "n" | "items"> = { n: 0, items: {} },
  carried: Counts = {},
  later: Partial<VaultIndex> = {},
): Record<string, string> {
  const items: Counts = { ...carried };
  const times: Counts = {};
  const made: Record<string, string> = {};
  for (const [item, text] of Object.entries(texts)) {
    items[item] = after(seen.items[item] ?? 0, counterOf(text));
    made[item] = withCounter(text, items[item]);
    const sum = timesOf(text);
    if (sum) times[item] = sum;
  }
  const own = { n: after(seen.n), items, apps: { [me.device]: 1 }, document: me.version, at: Date.now(), short: {}, times, shut: {} };
  const index: VaultIndex = { ...later, ...own };
  return { ...made, [INDEX]: JSON.stringify(index) };
}

/// Whether every device on the account writes counters, and did since each
/// item had one. Until then a copy without one is no older one, and nor is
/// one with a lower one: a save by an earlier app takes the counter away, and
/// the next can't tell how far it had come.
function allCount({ index, me }: Listing): boolean {
  return !!index && !!me && me.devices.length > 0 && index.document >= me.version && me.devices.every((d) => index.apps[d]);
}

/// Whether an app up to 0.9.x may have left `item` out as it changed the
/// account's keys: it seals the index again as it was, but makes the identity
/// anew, without a counter, and leaves out member keys where there are none.
const leftByOldApp = (listing: Listing, item: string) => item === "members" && listing.counts.get("identity") === 0 && !allCount(listing);

/// Whether the copy of `item` without a counter holds less than the newest one
/// known. An app up to 0.9.x, the account's on a device that went back to one,
/// takes the counter away but leaves nothing out. A list the index names and
/// has no times of was empty.
const holdsLess = ({ index, times }: Listing, item: string) =>
  (times.get(item) ?? 0) < (index?.times?.[item] ?? (index?.items[item] ? 0 : Infinity));

/// The account's document, among the names of what the home didn't give.
const DOCUMENT = "document";

/// The items `listing` lacks or has an older copy of, by the index and by
/// what this device, or the one that linked it, saw. `index` stands for them
/// all: a counter is only ever written where there is one.
export function olderIn(listing: Listing): string[] {
  const { index, counts, since, me } = listing;
  if (!index && (since.n > 0 || [...counts.values()].some((n) => n > 0))) return [INDEX];
  const sure = allCount(listing) || (index?.n ?? 0) < since.n;
  const older = namedIn(listing).filter((item) => {
    const n = counts.get(item);
    if (n === undefined) return knownOf(listing, item) > 0 && !leftByOldApp(listing, item);
    // Only a list is put together from several devices' copies.
    if (listing.times.has(item) && shortOf(listing, item).length > 0) return true;
    return sure && n < knownOf(listing, item) && (n > 0 || holdsLess(listing, item));
  });
  // Without the document as it was when they were counted, nothing says
  // which devices write counters.
  if (index && index.document > 0 && (me?.version ?? 0) < index.document) older.push(DOCUMENT);
  return older;
}

const isSame = (one: unknown, other: unknown) => JSON.stringify(one) === JSON.stringify(other);

/// All of `gaps` in one.
function allGaps(...gaps: (Gaps | undefined)[]): Gaps {
  const all: Gaps = {};
  for (const some of gaps) for (const [item, of] of Object.entries(some ?? {})) all[item] = either(all[item] ?? [], of);
  return all;
}

/// Whether something in the vault doesn't open.
const shut = ({ items, index, counts }: Listing) =>
  items.some(({ item }) => !item.startsWith("wrap/") && (item === INDEX ? !index : !counts.has(item)));

/// Every item the index, or what this device saw, names.
const namedIn = ({ index, since }: Listing) => [
  ...new Set([index?.items, index?.short, since.items, since.lacks].flatMap((counts) => Object.keys(counts ?? {}))),
];

/// Whether the home gave no index, or one before the last this device saw.
const isIndexOlder = ({ index, since }: Listing) => (index?.n ?? 0) < since.n;

/// The copies of `item` that the one in `listing` was saved without, but for
/// itself. An index older than the last this device saw may not say so.
function shortOf(listing: Listing, item: string): Copies {
  const { index, counts, since } = listing;
  const short = either(index?.short?.[item] ?? [], isIndexOlder(listing) ? (since.lacks?.[item] ?? []) : []);
  const n = counts.get(item) ?? 0;
  return either(both(short, copies(1, n - 1)), both(short, copies(n + 1, Number.MAX_SAFE_INTEGER)));
}

/// The copies of `item` known of that neither the vault nor this device holds.
function gapIn(listing: Listing, item: string): Copies {
  const { counts, since } = listing;
  const n = counts.get(item);
  if (n === undefined && leftByOldApp(listing, item)) return [];
  const older = n === undefined || (n === 0 && allCount(listing) && holdsLess(listing, item));
  const known = knownOf(listing, item);
  const there = either(shortOf(listing, item), older ? copies(1, known) : n > 0 ? copies(n + 1, known) : []);
  return both(there, notHeld(since, item));
}

/// The copies of `item` a device that saw `seen` doesn't hold.
const notHeld = (seen: VaultSeen, item: string) =>
  either(seen.lacks?.[item] ?? [], copies((seen.items[item] ?? 0) + 1, Number.MAX_SAFE_INTEGER));

/// The items a vault made from `listing` and what this device `holds` would
/// lack, or have an older copy of; `isList` tells those that are merged from
/// those it holds whole. To be asked of the vault as it was before this device
/// put anything back.
export function lostFrom(listing: Listing, holds: (item: string) => boolean, isList: (item: string) => boolean): string[] {
  const { counts } = listing;
  const lost = namedIn(listing).filter((item) => {
    if ((isList(item) || !holds(item)) && gapIn(listing, item).length > 0) return true;
    const n = counts.get(item);
    return !holds(item) && (n === undefined ? !leftByOldApp(listing, item) : n > 0 && n < knownOf(listing, item));
  });
  return isIndexOlder(listing) ? [...lost, INDEX] : lost;
}

/// What a device lacks that was told what another one saw, and holds nothing.
export const lacksAll = ({ items }: VaultSeen): Gaps =>
  Object.fromEntries(Object.entries(items).map(([item, n]) => [item, copies(1, n)]));

/// The highest counters known of the vault `listing` is of.
export function highest({ index, counts, since }: Listing): Pick<VaultSeen, "n" | "items"> {
  const items: Counts = { ...since.items };
  for (const [item, n] of [...Object.entries(index?.items ?? {}), ...counts]) if (n > (items[item] ?? 0)) items[item] = n;
  return { n: Math.max(since.n, index?.n ?? 0), items };
}

const knownOf = ({ index, since }: Listing, item: string) => Math.max(index?.items[item] ?? 0, since.items[item] ?? 0);

/// What the lists are kept in, and how two copies of one merge. Lists are
/// JSON, in one form: merging the same entries gives the same text.
export interface VaultLists<Item extends string> {
  /// The devices the index is to say were given older lists, those that it
  /// says so of (`told`) among them.
  olderStarts?(told: string[]): string[];
  /// The lists' items, in the order a reading takes them.
  names: readonly Item[];
  /// The vault's items, or null where the home didn't say.
  read(): Promise<VaultItem[] | null>;
  /// The item as saved, or null where another device saved it meanwhile.
  /// Throws where the home refused it or can't be reached.
  save(item: string, text: string, over: number): Promise<VaultItem | null>;
  open(item: string, ciphertext: string): string;
  merge(item: Item, one: string, other: string): string;
  own(item: Item): string;
  /// Takes `merged` as this device's list. `same`: the vault holds just that.
  take(item: Item, merged: string, same: boolean): Promise<void>;
  /// The items that are no list, with this device's own copy of each put
  /// over the one the vault holds, if any, whose other fields all stay; null
  /// where it has none, or it isn't the time to write that item.
  kept: Record<string, (held: Record<string, unknown> | null) => Record<string, unknown> | null>;
  me(): VaultDevice | null;
  /// What this device saw, to be changed here, and kept by `keepSeen`.
  seen(): Promise<VaultSeen>;
  keepSeen(): Promise<void>;
  /// The home gave an older copy of something, or left it out. `back`: the
  /// newest one this device or the index knows of is there again.
  older(back: boolean): Promise<void>;
  /// The vault holds the newest of all this device and the index know of.
  whole(): Promise<void>;
  /// Whether the vault key is still the account's, as its home says now:
  /// after a change of keys, what doesn't open is sealed under the new one.
  current(): Promise<boolean>;
  /// Whether the person went on without what the home left out.
  anyway(): boolean;
  /// When the lists last changed, as the index says.
  changed(at: number): void;
  /// The items that neither the vault nor this device has the newest known
  /// copy of.
  missing(items: string[]): void;
  /// What was missing of `item` was given up, as no other device is left on
  /// the account that could have it.
  alone(item: string): Promise<void>;
  /// What `item`, which is no list, becomes where nothing is left of it.
  made(item: string): string;
}

const ATTEMPTS = 3;

export class VaultSync<Item extends string> {
  /// Resolves once the syncs asked for so far are over.
  idle: Promise<unknown> = Promise.resolve();

  /// The copy of each item last read or saved here, for those whose changes
  /// here the vault has.
  private readonly seen = new Map<string, string>();
  /// The items this device has the newest known copy of, as it last read them.
  private readonly newest = new Set<string>();
  private tending = false;
  /// The item whose missing copies are being given up.
  private settling: string | null = null;
  /// Those given up in this run of the app without being asked.
  private readonly settled = new Set<string>();
  private readonly lists: VaultLists<Item>;

  constructor(lists: VaultLists<Item>) {
    this.lists = lists;
  }

  /// Whether `item`, as the vault holds it in `listing`, is to be merged
  /// here: another device saved it since, the last sync here failed, it is an
  /// older copy or left out, or it has no counter yet.
  stale(item: string, listing: Listing): boolean {
    const found = listing.items.find((i) => i.item === item);
    if (found ? copyOf(found) !== this.seen.get(item) : !this.seen.has(item)) return true;
    if (listing.index?.short?.[item] || listing.since.lacks?.[item]) return true;
    return found ? (listing.counts.get(item) ?? 0) < Math.max(1, knownOf(listing, item)) : knownOf(listing, item) > 0;
  }

  /// Whether this device had the newest copy known of `item` when it last
  /// read the vault, and could read it.
  hasNewest(item: string): boolean {
    return this.newest.has(item);
  }

  /// Has the next reading merge `item`, whatever the vault holds then.
  forget(item: string) {
    this.seen.delete(item);
  }

  /// The vault as the home gives it now; null where it doesn't say. `read`
  /// asks it, where not as every other time.
  async list(read = () => this.lists.read()): Promise<Listing | null> {
    const seen = await this.lists.seen();
    const since = { ...seen, items: { ...seen.items }, lacks: { ...seen.lacks } };
    const me = this.lists.me();
    const items = await read();
    if (!items) return null;
    return listingOf(items, this.lists.open, since, me);
  }

  /// Merges this device's list with the vault's and saves the merge to both,
  /// after any sync under way. Resolves whether both hold it. `read` is the
  /// vault, where it was just read.
  sync(item: Item, read?: Listing): Promise<boolean> {
    return this.next(item, () => this.once(item, (text) => this.merged(item, text), read));
  }

  /// Gives each of `kept` its counter, and puts it back where the vault has
  /// an older copy or none any more.
  private keep(item: string, read?: Listing): Promise<boolean> {
    const put = async (text: string | null, older: boolean) => {
      const held = text === null ? null : (JSON.parse(text) as Record<string, unknown>);
      if (!held && !older) return { text: "", same: true };
      const own = this.lists.kept[item](held);
      return own && { text: JSON.stringify(own), same: !older };
    };
    return this.next(item, () => this.once(item, put, read));
  }

  /// Saves `text` as `item`, unless the vault has one.
  make(item: string, text: string): Promise<boolean> {
    return this.next(item, () => this.once(item, async (held) => (held === null ? { text, same: false } : { text: held, same: true })));
  }

  /// Saves what `make` makes of `item`, which is no list, from what the vault
  /// holds of it (null: nothing that opens); where it makes null, the item
  /// stays. Resolves whether the vault has it so.
  change(item: string, make: (held: Record<string, unknown> | null) => Record<string, unknown> | null): Promise<boolean> {
    return this.next(item, () =>
      this.once(item, async (text) => {
        const made = make(text === null ? null : (JSON.parse(text) as Record<string, unknown>));
        return made && { text: JSON.stringify(made), same: false };
      }),
    );
  }

  /// Has this device keep `item`, which is no list, in the vault as `own` says
  /// (`VaultLists.kept`); null: no more.
  hold(item: string, own: VaultLists<Item>["kept"][string] | null) {
    if (own) this.lists.kept[item] = own;
    else delete this.lists.kept[item];
  }

  /// Gives up the copies of `item` that neither the vault nor this device
  /// has: what this device holds of it is the newest from now on. A device
  /// that turns up later with one of them still merges it in. Resolves
  /// whether the vault took it.
  settle(item: string): Promise<boolean> {
    return this.next(item, async () => {
      const listing = await this.list();
      if (!listing || !(await this.isCurrent(listing))) return false;
      this.settling = item;
      try {
        if (!this.isList(item)) return await this.once(item, async (held) => ({ text: held ?? this.lists.made(item), same: false }));
        const seen = await this.lists.seen();
        const [before, lacked] = [seen.items[item], seen.lacks?.[item]];
        const known = either(either(listing.index?.short?.[item] ?? [], lacked ?? []), copies(1, knownOf(listing, item)));
        if (known.length > 0) seen.items[item] = Math.max(before ?? 0, lastOf(known));
        delete seen.lacks?.[item];
        const done = await this.once(item, (text) => this.merged(item as Item, text)).catch(() => false);
        // The home may still have it: it is missing as before.
        if (!done) {
          if (before === undefined) delete seen.items[item];
          else seen.items[item] = before;
          if (lacked) (seen.lacks ??= {})[item] = lacked;
        }
        return done;
      } finally {
        this.settling = null;
        // The index is told too, where the list itself was as it should be.
        this.tendSoon();
      }
    });
  }

  /// Says what `listing` and this device lack. Where this is the account's
  /// only device, no other can bring it: it goes on with what it has.
  private noteMissing(listing: Listing) {
    const missing = lostFrom(listing, (item) => this.holds(item), (item) => this.isList(item)).filter((item) => item !== INDEX);
    this.lists.missing(missing);
    const { index, me } = listing;
    if (!me || me.version < (index?.document ?? 0) || me.devices.length !== 1 || me.devices[0] !== me.device) return;
    for (const item of missing) {
      if (this.settled.has(item)) continue;
      this.settled.add(item);
      void this.settle(item).then((done) => (done ? this.lists.alone(item) : undefined));
    }
  }

  private next(item: string, once: () => Promise<boolean>): Promise<boolean> {
    const done = this.idle.then(async () => {
      const synced = await once().catch((error: unknown) => {
        console.warn(`moose: ${item} didn't sync:`, error);
        return false;
      });
      // What changed here may be missing there, whatever its version says.
      if (!synced) {
        this.seen.delete(item);
        this.newest.delete(item);
      }
      return synced;
    });
    this.idle = done;
    return done;
  }

  private async merged(item: Item, held: string | null): Promise<{ text: string; same: boolean }> {
    const remote = held ?? "[]";
    const text = this.lists.merge(item, this.lists.own(item), remote);
    const same = text === this.lists.merge(item, remote, "[]");
    await this.lists.take(item, text, same);
    return { text, same };
  }

  /// Saves what `make` makes of the vault's copy, with a counter past every
  /// one known, unless the vault holds just that.
  private async once(
    item: string,
    make: (text: string | null, older: boolean) => Promise<{ text: string; same: boolean } | null>,
    read?: Listing,
  ): Promise<boolean> {
    let listing = read ?? (await this.list());
    // An older copy was given, at any reading.
    let older = false;
    // This device, or what it was given, is as new as all it knows of.
    let newest = true;
    for (let attempt = 0; attempt < ATTEMPTS && listing; attempt++) {
      const current = listing.items.find((i) => i.item === item) ?? null;
      const opens = listing.counts.has(item);
      // One that doesn't open is as one left out, and is saved over, unless
      // the whole vault is another key's.
      if (!(await this.isCurrent(listing))) return false;
      const text = current && opens ? this.lists.open(item, current.ciphertext) : null;
      const n = text === null ? 0 : counterOf(text);
      const known = knownOf(listing, item);
      const unmarked = opens && n === 0 && known > 0 && allCount(listing) && holdsLess(listing, item);
      const behind = opens ? (n > 0 && n < known) || unmarked : !!current || known > 0;
      const gap = this.isList(item) ? gapIn(listing, item) : [];
      // Another device may have what this one lacks, and this may have been
      // one bad answer: only the person gives up what is there.
      if (current && !opens && gap.length > 0 && !this.lists.anyway() && !(await this.isAllHeld(listing, item))) {
        await this.lists.older(false);
        return false;
      }
      if (behind && (opens ? allCount(listing) : !!current || !leftByOldApp(listing, item))) {
        older = true;
        newest = gap.length === 0;
      } else if (n > 0) newest = true;
      if (current) this.seen.set(item, copyOf(current));
      else this.seen.set(item, "");
      const made = await make(text, behind);
      if (!made) return true;
      if (made.same && !behind && (n > 0 || !current)) {
        await this.saw(item, n, gap);
        return this.put(older, newest);
      }
      // A counter is only written where the vault has an index, so that one
      // left out is told from an account that never had one.
      let indexed = listing.index !== null || (await this.makeIndex(listing));
      // Before the save whose counter would hide that something is missing.
      const noted = listing.index?.short?.[item] ?? [];
      if (indexed && !isSame(either(noted, gap), noted)) indexed = await this.noteShort(listing, item, gap);
      if (indexed === null) {
        listing = await this.list();
        continue;
      }
      if (made.same && !behind && !indexed) return true;
      const { items } = await this.lists.seen();
      const next = capped(after(n, known, items[item] ?? 0) + (current && n === 0 ? JUMP : 0));
      const saved = await this.lists.save(item, indexed ? withCounter(made.text, next) : made.text, current?.version ?? 0);
      if (saved !== null) {
        this.seen.set(item, copyOf(saved));
        if (indexed) await this.saw(item, next, gap);
        this.tendSoon();
        return this.put(older, newest);
      }
      listing = await this.list();
    }
    if (listing && older && this.settling === null) await this.lists.older(false);
    return false;
  }

  private async put(older: boolean, newest: boolean): Promise<boolean> {
    if (older && this.settling === null) await this.lists.older(newest);
    return true;
  }

  /// The vault's copy of `item` now has the counter `n`; this device holds
  /// all it does, and all copies known of but for `gap`.
  private async saw(item: string, n: number, gap: Copies) {
    const seen = await this.lists.seen();
    if (n > (seen.items[item] ?? 0)) seen.items[item] = n;
    if (gap.length > 0) {
      (seen.lacks ??= {})[item] = gap;
      this.newest.delete(item);
    } else {
      delete seen.lacks?.[item];
      this.newest.add(item);
    }
  }

  /// Makes the vault's index, which names nothing yet but what this device
  /// knows to be missing. Resolves whether it has one, and null where another
  /// device made it.
  private async makeIndex(listing: Listing): Promise<boolean | null> {
    const seen = await this.lists.seen();
    this.noteLacking(listing, seen);
    const index: VaultIndex = { n: after(seen.n, listing.since.n), items: {}, apps: {}, document: 0, at: 0, short: { ...seen.lacks }, times: {} };
    try {
      if (!(await this.saveIndex(listing, index))) return null;
    } catch (error) {
      console.warn("moose: the vault has no index:", error);
      return false;
    }
    if (listing.since.n > 0) await this.lists.older(true);
    return true;
  }

  /// Has the index say that `item` lacks the copies `gap`. Resolves as
  /// `makeIndex` does.
  private async noteShort(listing: Listing, item: string, gap: Copies): Promise<true | null> {
    const seen = await this.lists.seen();
    (seen.lacks ??= {})[item] = gap;
    await this.lists.keepSeen();
    const index = listing.index!;
    const older = isIndexOlder(listing);
    if (older) this.noteLacking(listing, seen);
    const short = allGaps(index.short, older ? seen.lacks : {}, { [item]: gap });
    if (!(await this.saveIndex(listing, { ...index, n: after(index.n, seen.n), short }))) return null;
    if (older) await this.lists.older(false);
    return true;
  }

  /// Whether the devices that found `item`, a list, not to open hold all that
  /// was in it between them, this one counted, which the index is told.
  private async isAllHeld(listing: Listing, item: string): Promise<boolean> {
    const { index, since } = listing;
    if (!index || isIndexOlder(listing)) return false;
    const noted = index.shut?.[item];
    const n = Math.max(knownOf(listing, item), noted?.n ?? 0);
    const before = noted?.n === n ? noted.lacks : null;
    const lacks = both(before ?? copies(1, n), notHeld(since, item));
    if (!before || !isSame(before, lacks)) {
      const { n: seen } = await this.lists.seen();
      if (!(await this.saveIndex(listing, { ...index, n: after(index.n, seen), shut: { ...index.shut, [item]: { n, lacks } } }))) return false;
    }
    return lacks.length === 0;
  }

  /// Whether what is in `listing` may be saved over with this vault key.
  private async isCurrent(listing: Listing): Promise<boolean> {
    return !shut(listing) || (listing.current ??= this.lists.current());
  }

  /// Saves `index` over the one in `listing`, which the syncs after this one
  /// are given too. False where another device saved one meanwhile.
  private async saveIndex(listing: Listing, index: VaultIndex): Promise<boolean> {
    const held = listing.items.find((i) => i.item === INDEX);
    if (!(await this.isCurrent(listing))) throw new Error("the vault is sealed under other keys");
    const saved = await this.lists.save(INDEX, JSON.stringify(index), held?.version ?? 0);
    if (saved === null) return false;
    const seen = await this.lists.seen();
    seen.n = Math.max(seen.n, index.n);
    listing.items = [...listing.items.filter((i) => i.item !== INDEX), saved];
    listing.index = index;
    return true;
  }

  /// Notes in `seen` what `listing` lacks that this device can't put back, and
  /// what is there again. Such an item goes by what the home has of it: it
  /// isn't warned of each time, but asked about before the keys change.
  private noteLacking({ index, counts }: Listing, seen: VaultSeen) {
    const lacks = { ...seen.lacks };
    const short = Object.entries(index?.short ?? {}).map(([item, some]): [string, number] => [item, lastOf(some)]);
    for (const [item, n] of [...Object.entries(seen.items), ...Object.entries(index?.items ?? {}), ...short]) {
      if (!counts.has(item) && !this.holds(item)) lacks[item] = either(lacks[item] ?? [], copies(1, n));
    }
    for (const [item, some] of Object.entries(lacks)) {
      if (!this.holds(item) && (counts.get(item) ?? 0) >= lastOf(some)) delete lacks[item];
    }
    seen.lacks = lacks;
    for (const item of Object.keys(seen.items)) if (!counts.has(item) && !this.holds(item)) delete seen.items[item];
  }

  /// Whether this device can put `item` back.
  private holds(item: string): boolean {
    return item in this.lists.kept ? this.lists.kept[item](null) !== null : this.counted(item);
  }

  private isList(item: string): boolean {
    return (this.lists.names as readonly string[]).includes(item);
  }

  /// Whether this app gives `item` a counter: not one of a later app's.
  private counted(item: string): boolean {
    return this.isList(item) || item in this.lists.kept;
  }

  /// Brings the index up to date after the syncs under way.
  private tendSoon() {
    if (this.tending) return;
    this.tending = true;
    this.idle = this.idle.then(() => {
      this.tending = false;
      return this.tendOnce();
    });
  }

  private tendOnce(read?: Listing) {
    return this.tend(read).catch((error: unknown) => console.warn("moose: the vault's index wasn't saved:", error));
  }

  /// Reads the vault, takes each list another device changed since this one
  /// last did or that this one couldn't save, gives what has no counter one,
  /// puts back what is older, and brings the index up to date.
  /// Resolves whether the home said what the vault holds.
  async readAll(): Promise<boolean> {
    const listing = await this.list();
    if (!listing) return false;
    for (const item of this.lists.names) if (this.stale(item, listing)) void this.sync(item, listing);
    for (const item of Object.keys(this.lists.kept)) if (this.stale(item, listing)) void this.keep(item, listing);
    this.idle = this.idle.then(async () => {
      // What was saved meanwhile has it read anew.
      if (!this.tending) await this.tendOnce(listing);
    });
    for (let idle: unknown; idle !== this.idle; ) await (idle = this.idle);
    return true;
  }

  private async tend(read?: Listing) {
    const first = read ?? (await this.list());
    for (let attempt = 0, now = first; attempt < ATTEMPTS && now; attempt++, now = await this.list()) {
      const { index, counts, since, me } = now;
      const seen = await this.lists.seen();
      const older = isIndexOlder(now);
      this.noteLacking(now, seen);
      const short = allGaps(index?.short, older ? seen.lacks : {});
      for (const [item, some] of Object.entries(short)) {
        const found = now.items.find((i) => i.item === item);
        // The list there is the one here: it holds what this device does.
        const merged = !!found && copyOf(found) === this.seen.get(item);
        if (!this.isList(item)) short[item] = (counts.get(item) ?? 0) >= lastOf(some) ? [] : some;
        else if (merged) short[item] = both(some, notHeld(seen, item));
        if (short[item].length === 0) delete short[item];
      }
      // One that opens again, or is gone, is looked at anew the next time.
      const shut = Object.fromEntries(
        Object.entries(index?.shut ?? {}).filter(([item]) => !counts.has(item) && now.items.some((i) => i.item === item)),
      );
      const times = { ...index?.times };
      for (const [item, sum] of now.times) if (sum > (times[item] ?? 0)) times[item] = sum;
      const items = { ...index?.items };
      for (const [item, n] of counts) if (n > (items[item] ?? 0)) items[item] = n;
      const risen = Object.keys(items).some((item) => items[item] !== index?.items[item]);
      const noted = isSame(short, index?.short ?? {});
      // Each item this app can count has a counter.
      const all = now.items.every(({ item }) => !this.counted(item) || (counts.get(item) ?? 0) > 0);
      const document = me && all ? Math.max(me.version, index?.document ?? 0) : (index?.document ?? 0);
      const joins = !!me && all && me.devices.includes(me.device) && !index?.apps[me.device];
      const saw = () => {
        for (const [item, n] of counts) {
          // A list is seen as it is merged.
          if (n > 0 && !this.isList(item)) {
            seen.items[item] = this.holds(item) ? Math.max(seen.items[item] ?? 0, n) : n;
          }
        }
      };
      const whole =
        Object.keys(short).length === 0 &&
        Object.keys(seen.lacks ?? {}).length === 0 &&
        [...Object.entries(items), ...Object.entries(seen.items)].every(([item, n]) => (counts.get(item) ?? 0) >= n);
      const before = index?.olderStarts ?? [];
      const olderStarts = (this.lists.olderStarts?.(before) ?? before).filter((d) => !me || me.version < document || me.devices.includes(d));
      if (!older && !risen && !joins && noted && isSame(before, olderStarts) && document === (index?.document ?? 0)) {
        if (index) this.lists.changed(index.at);
        seen.n = Math.max(seen.n, index?.n ?? 0);
        saw();
        if (whole) await this.lists.whole();
        this.noteMissing(now);
        return this.lists.keepSeen();
      }
      const apps = { ...index?.apps, ...(joins ? { [me!.device]: 1 } : {}) };
      // Those off the account go, but not by a document older than the one
      // the index was last written for.
      if (me && me.version >= document) for (const d of Object.keys(apps)) if (!me.devices.includes(d)) delete apps[d];
      const next: VaultIndex = {
        ...index,
        ...{ n: after(index?.n ?? 0, since.n, seen.n), items, apps, document, short, times, shut },
        ...(before.length + olderStarts.length > 0 ? { olderStarts } : {}),
        at: risen || !index?.at ? Date.now() : index.at,
      };
      if (!(await this.saveIndex(now, next))) continue;
      saw();
      this.lists.changed(next.at);
      if (older) await this.lists.older(true);
      if (whole) await this.lists.whole();
      this.noteMissing(now);
      return this.lists.keepSeen();
    }
  }
}

/// Which copy of an item this is. A home put back from a backup gives a
/// version again with other content, which its first 32 characters, chosen
/// afresh at each sealing, tell.
const copyOf = (i: VaultItem) => `${i.version} ${i.ciphertext.slice(0, 32)}`;
