// From which copy of the saved lists each of the account's devices started
// (`device_starts`). A device new to the account holds nothing to compare
// with what its server gives it; one that was there before does, and tells
// both where that was an older copy.

/// The index's counter as this device saw it rise: each with when (Unix ms).
export type Rises = [n: number, at: number][];

const KEPT = 40;
/// How far a new device's clock may be ahead of this one's.
const CLOCKS_MS = 10 * 60_000;

/// `rises` once the counter is `n`.
export function risen(rises: Rises | undefined, n: number, now: number): Rises {
  const kept = rises ?? [];
  return n > (kept.at(-1)?.[0] ?? 0) ? [...kept, [n, now] as Rises[number]].slice(-KEPT) : kept;
}

/// The devices given older lists than there were when they were added, by
/// what this one had seen by then. `starts` has the counter of each that
/// says one, and `issuedAt` is in seconds.
export function startedOlder(starts: Record<string, number>, devices: { device: string; issuedAt: number }[], rises: Rises | undefined, now: number): string[] {
  return devices
    .filter(({ device, issuedAt }) => {
      const start = starts[device];
      const added = Math.min(issuedAt * 1000, now) - CLOCKS_MS;
      const before = (rises ?? []).filter(([, at]) => at <= added).at(-1);
      return start !== undefined && before !== undefined && start < before[0];
    })
    .map(({ device }) => device);
}
