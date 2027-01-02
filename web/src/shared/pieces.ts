// The vault as the home keeps it: sealed pieces of one size under random
// names (crates/identity/src/pieces.rs). Which items they hold shows only once
// they are opened. What changes is put there as new pieces, and the old ones
// are dropped with it, in one request that is taken whole or not at all.

export interface Piece {
  name: string;
  sealed: string;
}

/// The vault key sealed for each way into the account.
export interface Wraps {
  password?: string;
  recovery?: string;
  /// For a recovery key that takes the place of the one there only later.
  waiting?: string;
  /// For the device that asks: the vault key as the account's last renewal
  /// sealed it to that one. Only read.
  device?: string;
}

/// The vault as its home has it.
export interface Vault {
  version: number;
  pieces: Piece[];
  wraps: Wraps;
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

/// The vault item `last-renewal`, which every device keeps: what the home
/// holds of the account's password and the keys sealed for its ways in. A home
/// that was put back to a backup gets it again from any of them.
export interface LastRenewal {
  record: string;
  wraps: Wraps;
}

export interface AccountDevice {
  readonly device: string;
  readonly label: string;
  /// What it says it is.
  readonly kind: "app" | "browser" | "bot";
  /// The counter of the saved lists it started with, where it said so.
  readonly startedFrom: number | null;
  /// In seconds.
  readonly addedAt: number;
  readonly letInBy: string | null;
  readonly gone: { readonly at: number; readonly by: string } | null;
}

/// What an account's steps say, as `read_account` has it. Shared by all who
/// ask, so nobody changes it.
export interface BroughtKey {
  /// Its public half.
  readonly key: string;
  /// The device that brought it.
  readonly by: string;
  /// When it came, and from when it counts (Unix seconds).
  readonly since: number;
  readonly due: number;
}

export interface AccountInfo {
  /// Who it is: this never changes.
  readonly id: string;
  readonly hex: string;
  /// How many steps it has, and the hash of the last.
  readonly number: number;
  readonly head: string;
  /// Every device it ever had.
  readonly all: readonly AccountDevice[];
  /// Those on it now, the oldest first.
  readonly devices: readonly AccountDevice[];
  /// The public keys of its password and its recovery key.
  readonly ways: { readonly password: string | null; readonly recovery: string | null };
  /// A new recovery key that the password alone brought and that doesn't count
  /// yet; and the same also once it counts, until another takes its place.
  readonly waiting: BroughtKey | null;
  readonly byPassword: BroughtKey | null;
  /// A device left it that knows its keys.
  readonly owesRenewal: boolean;
  /// When a browser last came onto it or used one of its ways, in seconds,
  /// unless an app renewed it since.
  readonly browserAt: number | null;
  /// What its last renewal says of the vault's key and of what the home keeps.
  readonly vaultId: string | null;
  readonly kept: string | null;
  readonly ahead: boolean;
}
