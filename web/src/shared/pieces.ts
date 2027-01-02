// The vault as the home keeps it: sealed pieces of one size under random
// names (crates/identity/src/pieces.rs). Which items they hold shows only once
// they are opened. What changes is put there as new pieces, and the old ones
// are dropped with it, in one request that is taken whole or not at all.

export interface Piece {
  name: string;
  sealed: string;
}

/// The vault key sealed for each way into the account, and the recovery key's
/// word on whose it is.
export interface Wraps {
  password?: string;
  recovery?: string;
  said?: string;
  /// For the device that asks: the vault key as the account's last renewal
  /// sealed it to that one. Only read.
  device?: string;
}

/// The vault as its home has it.
export interface Vault {
  version: number;
  pieces: Piece[];
  wraps: Wraps;
  /// The recovery key that the account had as `wraps.recovery` was stored.
  recovery_key?: string;
}

/// The same as the home answers it: without what the device has from a
/// version before.
export interface GivenVault extends Omit<Vault, "pieces"> {
  pieces: { name: string; sealed?: string }[];
}

export interface VaultItem {
  item: string;
  /// Null where a part of it is missing, or it doesn't open.
  text: string | null;
  /// The names of its pieces.
  pieces: string[];
}

export interface OpenedVault {
  items: VaultItem[];
  /// The names of the pieces that don't open.
  unopened: string[];
}

/// A change made from the version `base`.
export interface VaultChange {
  base: number;
  put: Piece[];
  drop: string[];
}

/// Reads the vault, by what `ask` answers for the version after which it is
/// to give the pieces; null where it doesn't say. `had` is the vault as it was
/// last read.
export async function readPieces(ask: (after: number) => Promise<GivenVault | null>, had: Vault | null): Promise<Vault | null> {
  const given = await ask(had?.version ?? 0);
  if (!given) return null;
  const kept = new Map(had?.pieces.map((p) => [p.name, p.sealed]));
  const pieces = given.pieces.flatMap(({ name, sealed = kept.get(name) }) => (sealed === undefined ? [] : [{ name, sealed }]));
  // A home put back to a backup may have others by the same versions.
  if (had && pieces.length < given.pieces.length) return readPieces(ask, null);
  return { ...given, pieces };
}

/// How a changed vault is saved.
export interface PieceHome {
  /// The vault as last read, or read now where it wasn't yet.
  vault(): Promise<Vault | null>;
  /// Reads it again.
  read(): Promise<Vault | null>;
  open(vault: Vault): OpenedVault;
  /// The vault key now: a reading can bring another.
  key(): string;
  seal(item: string, text: string): Piece[];
  /// The vault's new version, or null where it changed since `change.base`.
  /// Throws where the home refused it or can't be reached.
  change(change: VaultChange): Promise<number | null>;
}

const ATTEMPTS = 10;
const isSame = (one: string[], other: string[]) => one.length === other.length && one.every((name) => other.includes(name));

/// Saves `text` as `item` in place of its pieces `over`, and drops those of
/// `clear` too. Null where another device changed the item meanwhile. What
/// it changed of other items doesn't matter.
export async function replaceItem(home: PieceHome, item: string, text: string, over: string[], clear: string[] = []): Promise<VaultItem | null> {
  let vault = await home.vault();
  let key = home.key();
  let put = home.seal(item, text);
  for (let attempt = 0; attempt < ATTEMPTS && vault; attempt++) {
    if (home.key() !== key) [key, put] = [home.key(), home.seal(item, text)];
    const there = home.open(vault).items.find((i) => i.item === item)?.pieces ?? [];
    if (!isSame(there, over)) return null;
    const names = new Set(vault.pieces.map((p) => p.name));
    const drop = [...new Set([...over, ...clear])].filter((name) => names.has(name));
    if ((await home.change({ base: vault.version, put, drop })) !== null) return { item, text, pieces: put.map((p) => p.name) };
    vault = await home.read();
  }
  return null;
}

/// `vault` after `change`, which gave it the version `version`; null where
/// another change came between, so that it is to be read anew.
export function changedVault(vault: Vault, { base, put, drop }: VaultChange, version: number): Vault | null {
  if (vault.version !== base || version !== base + 1) return null;
  return { ...vault, version, pieces: [...vault.pieces.filter((p) => !drop.includes(p.name)), ...put] };
}
