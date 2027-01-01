// Messages that can't be opened: nothing says who wrote them but the server,
// and any number may come. Whoever moderates is told once there are many.

/// One of them, as an engine told it.
export interface Unopened {
  channel: number;
  id: number;
  /// When the server says it came, in Unix seconds.
  serverTime: number;
  /// Whose device the server says sent it, by the log; null where it says
  /// none, as of one that went sealed.
  member: string | null;
}

/// So many of the last ten minutes are worth a moderator's attention.
export const UNOPENED_MANY = 10;
const UNOPENED_SECONDS = 600;
/// So many are kept of one channel: any app can send any number.
const UNOPENED_KEPT = 500;

/// `seen` with `next`, each message once, the newest by the server's clock.
export function noteUnopened(seen: readonly Unopened[] | undefined, next: Unopened): Unopened[] {
  const others = (seen ?? []).filter((u) => u.id !== next.id);
  return [...others, next].sort((a, b) => a.serverTime - b.serverTime).slice(-UNOPENED_KEPT);
}

/// Those of one channel, `seen`, of the ten minutes up to `now` (Unix
/// seconds, by the server's clock), and by whom the server says they are.
export function unopenedIn(seen: readonly Unopened[], now: number): { count: number; by: { member: string | null; messages: number[] }[] } {
  const by = new Map<string | null, number[]>();
  let count = 0;
  for (const u of seen) {
    if (u.serverTime < now - UNOPENED_SECONDS) continue;
    count++;
    const messages = by.get(u.member);
    if (messages) messages.push(u.id);
    else by.set(u.member, [u.id]);
  }
  return { count, by: [...by].map(([member, messages]) => ({ member, messages })) };
}
