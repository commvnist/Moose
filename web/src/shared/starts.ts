// From which copy of the saved lists each of the account's devices started
// (`startedFrom`, which its step says). A device new to the account holds nothing to compare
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

/// Looks at the devices on the account once each, as this one first hears
/// of them: `judged` has those it did. Later than that, what was saved since
/// they were added would count, where their clock and this one's differ. The
/// answer has which were given older lists, and what `judged` is now.
export function judgeStarts(devices: Started[], judged: string[], rises: Rises | undefined, now: number): { older: string[]; judged: string[] } {
  const fresh = devices.filter(({ device }) => !judged.includes(device));
  return { older: startedOlder(fresh, rises, now), judged: devices.map(({ device }) => device) };
}

/// A device, when it was added, in seconds, and the counter of the lists it
/// started with, where it says one.
export interface Started {
  device: string;
  addedAt: number;
  startedFrom: number | null;
}

/// The devices given older lists than there were when they were added, by
/// what this one had seen by then.
function startedOlder(devices: Started[], rises: Rises | undefined, now: number): string[] {
  return devices
    .filter(({ addedAt, startedFrom }) => {
      const added = Math.min(addedAt * 1000, now) - CLOCKS_MS;
      const before = (rises ?? []).filter(([, at]) => at <= added).at(-1);
      return startedFrom !== null && before !== undefined && startedFrom < before[0];
    })
    .map(({ device }) => device);
}
