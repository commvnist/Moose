// Keeping the account's lists the same on this device and in the vault its
// home holds, which every device of the account shares.

export interface VaultItem {
  item: string;
  ciphertext: string;
  version: number;
}

/// What the lists are kept in, and how two copies of one merge. Lists are
/// JSON, in one form: merging the same entries gives the same text.
export interface VaultLists<Item extends string> {
  /// The vault's items, or null where the home didn't say.
  read(): Promise<VaultItem[] | null>;
  /// The version saved, or the item another device saved meanwhile. Throws
  /// where the home refused it or can't be reached.
  save(item: Item, list: string, over: number): Promise<{ version: number } | { current: VaultItem | null }>;
  open(item: Item, ciphertext: string): string;
  merge(item: Item, one: string, other: string): string;
  own(item: Item): string;
  /// Takes `merged` as this device's list. `same`: the vault holds just that.
  take(item: Item, merged: string, same: boolean): Promise<void>;
}

const ATTEMPTS = 3;

export class VaultSync<Item extends string> {
  /// The version of each item as last read or saved here, for those whose
  /// changes here the vault has.
  readonly seen = new Map<string, number>();
  /// Resolves once the syncs asked for so far are over.
  idle: Promise<unknown> = Promise.resolve();

  private readonly lists: VaultLists<Item>;

  constructor(lists: VaultLists<Item>) {
    this.lists = lists;
  }

  /// Whether `item`, as the vault holds it among `items`, is to be merged
  /// here: another device saved it since, or the last sync here failed.
  stale(item: string, items: VaultItem[]): boolean {
    const found = items.find((i) => i.item === item);
    return found ? found.version !== this.seen.get(item) : !this.seen.has(item);
  }

  /// Merges this device's list with the vault's and saves the merge to both,
  /// after any sync under way. Resolves whether both hold it. `read` is the
  /// item, where it was just read (null: the vault has none).
  sync(item: Item, read?: VaultItem | null): Promise<boolean> {
    const done = this.idle.then(async () => {
      const synced = await this.once(item, read).catch((error: unknown) => {
        console.warn(`comvoip: ${item} didn't sync:`, error);
        return false;
      });
      // What changed here may be missing there, whatever its version says.
      if (!synced) this.seen.delete(item);
      return synced;
    });
    this.idle = done;
    return done;
  }

  private async once(item: Item, read?: VaultItem | null): Promise<boolean> {
    let current = read ?? null;
    if (read === undefined) {
      const items = await this.lists.read();
      if (!items) return false;
      current = items.find((i) => i.item === item) ?? null;
    }
    for (let attempt = 0; attempt < ATTEMPTS; attempt++) {
      const version = current?.version ?? 0;
      this.seen.set(item, version);
      const remote = current ? this.lists.open(item, current.ciphertext) : "[]";
      const merged = this.lists.merge(item, this.lists.own(item), remote);
      const same = merged === this.lists.merge(item, remote, "[]");
      await this.lists.take(item, merged, same);
      if (same) return true;
      const saved = await this.lists.save(item, merged, version);
      if ("version" in saved) {
        this.seen.set(item, saved.version);
        return true;
      }
      current = saved.current;
    }
    return false;
  }
}
