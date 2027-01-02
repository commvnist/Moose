// When the app asks whether the recovery key is still at hand. It keeps
// nothing of the key, so it can only ask.

const DAY_MS = 24 * 60 * 60 * 1000;
/// Days until the first, the second and every later time it asks.
const AFTER_DAYS = [30, 90, 180];

/// When the account last showed that it has its recovery key, as the one entry
/// of the vault item `keyasks`, which all its devices share.
export interface KeyAskEntry {
  id: "asked";
  /// The public half of that recovery key.
  of: string;
  /// How often it said so since it saved the key.
  times: number;
  /// When it last did (Unix ms).
  addedAt: number;
  removedAt?: number;
}

/// When to ask about `recovery`, the public half of the account's recovery
/// key; null where it never said that it has this one.
export function keyAskAt(entries: KeyAskEntry[], recovery: string): number | null {
  const entry = entries.find((e) => e.of === recovery);
  return entry ? entry.addedAt + AFTER_DAYS[Math.min(entry.times, AFTER_DAYS.length - 1)] * DAY_MS : null;
}
