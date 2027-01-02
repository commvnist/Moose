// Messages that can't be opened: nothing says who wrote them, and any number
// may come. Whoever moderates is told once there are many.

/// One of them, as an engine told it.
export interface Unopened {
  channel: number;
  id: number;
  /// When the server says it came, in Unix seconds.
  serverTime: number;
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

/// The ids of those of one channel, `seen`, of the ten minutes up to `now`
/// (Unix seconds, by the server's clock).
export function unopenedIn(seen: readonly Unopened[], now: number): number[] {
  return seen.filter((u) => u.serverTime >= now - UNOPENED_SECONDS).map((u) => u.id);
}
