// People this account blocked, as the vault item `blocked` every device of
// the account shares holds them.

import type { BlockedEntry } from "./shared/store";

/// Everybody blocked by `list` (the entries that stand), hex.
export function blockedKeys(list: BlockedEntry[]): Set<string> {
  return new Set(list.map((e) => e.identity));
}

/// Each person blocked, by name.
export function blockedPeople(list: BlockedEntry[]): BlockedEntry[] {
  return [...list].sort((a, b) => a.name.localeCompare(b.name));
}
