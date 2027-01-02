// What this account's person is called, which they choose themselves and which
// everyone they share a place with reads. Its home and every other server never
// do: it is in the vault, and sealed wherever else it goes.

/// The one entry of the vault item `called`, which all devices of the account
/// share.
export interface CalledEntry {
  id: "own";
  name: string;
  /// When it was chosen (Unix ms).
  addedAt: number;
  removedAt?: number;
}

/// The longest one, in characters: every log takes the same.
export const NAME_MAX = 32;

/// `typed` as such a name.
export const asName = (typed: string): string => [...typed.trim()].slice(0, NAME_MAX).join("").trimEnd();

/// The name in `entries`, or "" where none was chosen or has come yet.
export const nameIn = (entries: readonly CalledEntry[] | undefined): string => entries?.find((e) => e.id === "own")?.name ?? "";
