// Keeping the account's lists the same on this device and in the vault its
// home holds, which every device of the account shares.
//
// Each item holds a counter `n`, the account's own, inside its seal, and
// the item `index`, sealed too, holds every item's. A device knows by them,
// and by the highest it saw, whether its home gives it an older copy of an
// item, or leaves one out: it then puts the newer one back. Apps up to 0.9.x
// write items without a counter and never read the index.

export interface VaultItem {
  item: string;
  ciphertext: string;
  version: number;
}

type Counts = Record<string, number>;

/// What the item `index` holds.
export interface VaultIndex {
  /// Its own counter.
  n: number;
  /// Each item's, but for the wrapped keys, which are read before it can be.
  items: Counts;
  /// The devices known to write counters, by their keys.
  apps: Record<string, 1>;
  /// The version of the account's document whose devices were all looked at
  /// while each item had a counter: at a later one, a device that writes none
  /// may have come and gone.
  document: number;
  /// When a counter in `items` last rose (Unix ms).
  at: number;
}

/// The highest counters a device saw, kept with its account.
export interface VaultSeen {
  /// The vault key they are of, by a short hash: another starts anew.
  of: string;
  /// The index's.
  n: number;
  items: Counts;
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
  /// What this device had seen, and who it was, as it asked. What it saved
  /// since may be missing here without being missing there.
  since: VaultSeen;
  me: VaultDevice | null;
}

const INDEX = "index";
/// The counter past all of `counts`. One a faulty device sent to the end of
/// the numbers stays there.
const after = (...counts: number[]) => Math.min(Number.MAX_SAFE_INTEGER, 1 + Math.max(...counts));
/// How far a counter jumps over a copy without one: the save it replaced may
/// be of a device that is still about to name its counter in the index.
const JUMP = 1000;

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

/// `text`, an item's, with the counter `n` in place of the one it has.
export function withCounter(text: string, n: number): string {
  const held = JSON.parse(text) as unknown;
  if (Array.isArray(held)) return JSON.stringify([...held.filter((e) => !isMarker(e)), { vault: { n } }]);
  return JSON.stringify({ ...(held as object), n });
}

/// The index in `text`; null where it is none, as where it is missing.
export function indexOf(text: string): VaultIndex | null {
  try {
    const { n, items, apps, document, at } = JSON.parse(text) as Partial<VaultIndex>;
    if (!isCount(n)) return null;
    return {
      n,
      items: Object.fromEntries(Object.entries(items ?? {}).filter(([, count]) => isCount(count))),
      apps: Object.fromEntries(Object.keys(apps ?? {}).map((device) => [device, 1])),
      document: isCount(document) ? document : 0,
      at: isCount(at) ? at : 0,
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
  let index: VaultIndex | null = null;
  for (const { item, ciphertext } of items) {
    if (item.startsWith("wrap/")) continue;
    try {
      const text = open(item, ciphertext);
      if (item === INDEX) index = indexOf(text);
      else counts.set(item, counterOf(text));
    } catch {
      // As one the home didn't give.
    }
  }
  return { items, index, counts, since, me };
}

/// The texts of a vault made whole by `me`, each with a counter past those
/// in `seen`, and its index. `carried` are the counters of items that go into
/// it as they are.
export function wholeVault(
  texts: Record<string, string>,
  me: { device: string; version: number },
  seen: Pick<VaultSeen, "n" | "items"> = { n: 0, items: {} },
  carried: Counts = {},
): Record<string, string> {
  const items: Counts = { ...carried };
  const made: Record<string, string> = {};
  for (const [item, text] of Object.entries(texts)) {
    items[item] = after(seen.items[item] ?? 0, counterOf(text));
    made[item] = withCounter(text, items[item]);
  }
  const index: VaultIndex = { n: after(seen.n), items, apps: { [me.device]: 1 }, document: me.version, at: Date.now() };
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

/// The items `listing` lacks or has an older copy of, by the index and by
/// what this device, or the one that linked it, saw. `index` stands for them
/// all: a counter is only ever written where there is one.
export function olderIn(listing: Listing): string[] {
  const { index, counts, since } = listing;
  if (!index && (since.n > 0 || [...counts.values()].some((n) => n > 0))) return [INDEX];
  const sure = allCount(listing) || (index?.n ?? 0) < since.n;
  return [...new Set([...Object.keys(index?.items ?? {}), ...Object.keys(since.items)])].filter((item) => {
    const n = counts.get(item);
    return n === undefined ? !leftByOldApp(listing, item) : sure && n < knownOf(listing, item);
  });
}

/// The items a vault made from `listing` and what this device `holds` would
/// lack, or have an older copy of.
export function lostFrom(listing: Listing, holds: (item: string) => boolean): string[] {
  const { index, counts, since } = listing;
  return [...new Set([...Object.keys(index?.items ?? {}), ...Object.keys(since.items)])].filter((item) => {
    const [n, known] = [counts.get(item), knownOf(listing, item)];
    if (n === undefined ? leftByOldApp(listing, item) : n === 0 || n >= known) return false;
    return !holds(item) || (since.items[item] ?? 0) < known;
  });
}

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
  /// When the lists last changed, as the index says.
  changed(at: number): void;
}

const ATTEMPTS = 3;

export class VaultSync<Item extends string> {
  /// Resolves once the syncs asked for so far are over.
  idle: Promise<unknown> = Promise.resolve();

  /// The copy of each item last read or saved here, for those whose changes
  /// here the vault has.
  private readonly seen = new Map<string, string>();
  private tending = false;
  private readonly lists: VaultLists<Item>;

  constructor(lists: VaultLists<Item>) {
    this.lists = lists;
  }

  /// Whether `item`, as the vault holds it in `listing`, is to be merged
  /// here: another device saved it since, the last sync here failed, it is an
  /// older copy or left out, or it has no counter yet.
  stale(item: string, listing: Listing): boolean {
    const found = listing.items.find((i) => i.item === item);
    const n = listing.counts.get(item);
    if (found ? copyOf(found) !== this.seen.get(item) : !this.seen.has(item)) return true;
    return found ? n !== undefined && n < Math.max(1, knownOf(listing, item)) : knownOf(listing, item) > 0;
  }

  /// Has the next reading merge `item`, whatever the vault holds then.
  forget(item: string) {
    this.seen.delete(item);
  }

  /// The vault as the home gives it now; null where it doesn't say. `read`
  /// asks it, where not as every other time.
  async list(read = () => this.lists.read()): Promise<Listing | null> {
    const seen = await this.lists.seen();
    const since = { ...seen, items: { ...seen.items } };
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

  private next(item: string, once: () => Promise<boolean>): Promise<boolean> {
    const done = this.idle.then(async () => {
      const synced = await once().catch((error: unknown) => {
        console.warn(`moose: ${item} didn't sync:`, error);
        return false;
      });
      // What changed here may be missing there, whatever its version says.
      if (!synced) this.seen.delete(item);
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
      const text = current ? this.lists.open(item, current.ciphertext) : null;
      const n = text === null ? 0 : counterOf(text);
      const known = knownOf(listing, item);
      const behind = current ? n > 0 && n < known : known > 0;
      if (behind && (current ? allCount(listing) : !leftByOldApp(listing, item))) {
        older = true;
        newest = (listing.since.items[item] ?? 0) >= known;
      } else if (n > 0) newest = true;
      if (current) this.seen.set(item, copyOf(current));
      else this.seen.set(item, "");
      const made = await make(text, behind);
      if (!made) return true;
      if (made.same && !behind && (n > 0 || !current)) {
        await this.saw(item, n);
        return this.put(older, newest);
      }
      // A counter is only written where the vault has an index, so that one
      // left out is told from an account that never had one.
      const indexed = listing.index !== null || (await this.makeIndex(listing));
      if (indexed === null) {
        listing = await this.list();
        continue;
      }
      if (made.same && !behind && !indexed) return true;
      const { items } = await this.lists.seen();
      const next = after(n, known, items[item] ?? 0) + (current && n === 0 ? JUMP : 0);
      const saved = await this.lists.save(item, indexed ? withCounter(made.text, next) : made.text, current?.version ?? 0);
      if (saved !== null) {
        this.seen.set(item, copyOf(saved));
        if (indexed) await this.saw(item, next);
        this.tendSoon();
        return this.put(older, newest);
      }
      listing = await this.list();
    }
    if (listing && older) await this.lists.older(false);
    return false;
  }

  private async put(older: boolean, newest: boolean): Promise<boolean> {
    if (older) await this.lists.older(newest);
    return true;
  }

  private async saw(item: string, n: number) {
    const { items } = await this.lists.seen();
    if (n > (items[item] ?? 0)) items[item] = n;
  }

  /// Makes the vault's index, which names nothing yet. Resolves whether it
  /// has one, and null where another device made it.
  private async makeIndex(listing: Listing): Promise<boolean | null> {
    const seen = await this.lists.seen();
    const index: VaultIndex = { n: after(seen.n, listing.since.n), items: {}, apps: {}, document: 0, at: 0 };
    let saved: VaultItem | null;
    try {
      saved = await this.lists.save(INDEX, JSON.stringify(index), listing.items.find((i) => i.item === INDEX)?.version ?? 0);
    } catch (error) {
      console.warn("moose: the vault has no index:", error);
      return false;
    }
    if (saved === null) return null;
    seen.n = index.n;
    // The syncs after this one are given the same listing.
    listing.items = [...listing.items.filter((i) => i.item !== INDEX), saved];
    listing.index = index;
    if (listing.since.n > 0) await this.lists.older(true);
    return true;
  }

  /// Whether this app gives `item` a counter: not one of a later app's.
  private counted(item: string): boolean {
    return (this.lists.names as readonly string[]).includes(item) || item in this.lists.kept;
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
  async readAll() {
    const listing = await this.list();
    if (!listing) return;
    for (const item of this.lists.names) if (this.stale(item, listing)) void this.sync(item, listing);
    for (const item of Object.keys(this.lists.kept)) if (this.stale(item, listing)) void this.keep(item, listing);
    this.idle = this.idle.then(async () => {
      // What was saved meanwhile has it read anew.
      if (!this.tending) await this.tendOnce(listing);
    });
    for (let idle: unknown; idle !== this.idle; ) await (idle = this.idle);
  }

  private async tend(read?: Listing) {
    const first = read ?? (await this.list());
    for (let attempt = 0, now = first; attempt < ATTEMPTS && now; attempt++, now = await this.list()) {
      const { index, counts, since, me } = now;
      const seen = await this.lists.seen();
      const older = since.n > (index?.n ?? 0);
      const items = { ...index?.items };
      for (const [item, n] of counts) if (n > (items[item] ?? 0)) items[item] = n;
      const risen = Object.keys(items).some((item) => items[item] !== index?.items[item]);
      // Each item this app can count has a counter.
      const all = now.items.every(({ item }) => !this.counted(item) || (counts.get(item) ?? 0) > 0);
      const document = me && all ? Math.max(me.version, index?.document ?? 0) : (index?.document ?? 0);
      const joins = !!me && all && me.devices.includes(me.device) && !index?.apps[me.device];
      const saw = () => {
        // What this device can't put back goes by what the home has of it.
        const holds = (item: string) => (item in this.lists.kept ? this.lists.kept[item](null) !== null : this.counted(item));
        for (const [item, n] of counts) if (n > 0) seen.items[item] = holds(item) ? Math.max(seen.items[item] ?? 0, n) : n;
        for (const item of Object.keys(seen.items)) if (!counts.has(item) && !holds(item)) delete seen.items[item];
      };
      if (!older && !risen && !joins && document === (index?.document ?? 0)) {
        if (index) this.lists.changed(index.at);
        seen.n = Math.max(seen.n, index?.n ?? 0);
        saw();
        return this.lists.keepSeen();
      }
      const apps = { ...index?.apps, ...(joins ? { [me!.device]: 1 as const } : {}) };
      // Those off the account go, but not by a document older than the one
      // the index was last written for.
      if (me && me.version >= document) for (const d of Object.keys(apps)) if (!me.devices.includes(d)) delete apps[d];
      const next: VaultIndex = {
        ...{ n: after(index?.n ?? 0, since.n, seen.n), items, apps, document },
        at: risen || !index?.at ? Date.now() : index.at,
      };
      const over = now.items.find((i) => i.item === INDEX)?.version ?? 0;
      if ((await this.lists.save(INDEX, JSON.stringify(next), over)) === null) continue;
      seen.n = next.n;
      saw();
      this.lists.changed(next.at);
      if (older) await this.lists.older(true);
      return this.lists.keepSeen();
    }
  }
}

/// Which copy of an item this is. A home put back from a backup gives a
/// version again with other content, which its first 32 characters, chosen
/// afresh at each sealing, tell.
const copyOf = (i: VaultItem) => `${i.version} ${i.ciphertext.slice(0, 32)}`;
