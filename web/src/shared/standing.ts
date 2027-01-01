// Of the shared lists' entries, which stand: added since they were last removed.

export function present<T extends { addedAt: number; removedAt?: number }>(list: T[]): T[] {
  return list.filter((e) => e.addedAt > (e.removedAt ?? 0));
}
