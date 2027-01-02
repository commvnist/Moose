// Whose profiles are asked for together, so that a request says little of
// whom this person looks at.

/// As many as the server gives at once.
const MOST = 50;
/// Fewer than this are never asked for, where there are as many members.
const FEWEST = 8;

/// `all` in a random order.
function shuffled<T>(all: readonly T[]): T[] {
  const out = [...all];
  for (let i = out.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [out[i], out[j]] = [out[j]!, out[i]!];
  }
  return out;
}

/// Those of `wanted` who are among `members`, in random order, in parts that
/// each go as one request; a small one is filled with other members.
export function profileBatches(wanted: readonly string[], members: readonly string[]): string[][] {
  const there = new Set(members);
  const asked = shuffled([...new Set(wanted)].filter((id) => there.has(id)));
  if (!asked.length) return [];
  const batches: string[][] = [];
  for (let at = 0; at < asked.length; at += MOST) batches.push(asked.slice(at, at + MOST));
  const last = batches.at(-1)!;
  if (last.length < FEWEST) {
    const others = shuffled([...there].filter((id) => !last.includes(id)));
    last.push(...others.slice(0, FEWEST - last.length));
  }
  // Else those that fill would all come last.
  return batches.map(shuffled);
}
