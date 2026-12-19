// When a call that dropped is joined again by itself, and how long each
// try waits. Kept apart from call.ts so the rule can be tested alone.

/// The waits before each automatic rejoin: five tries over about half a
/// minute, then the call ends and says so.
export const REJOIN_DELAYS_MS = [1_000, 2_000, 4_000, 8_000, 15_000] as const;

/// LiveKit's disconnect reasons that say someone meant the call to end
/// here: this device left, the call server removed it or ended the room,
/// or another session took its place. Every other ending (a lost
/// connection, LiveKit giving up its own reconnecting, the call server
/// restarting or moving) is a drop the app rejoins after.
const MEANT = new Set([
  "CLIENT_INITIATED",
  "DUPLICATE_IDENTITY",
  "PARTICIPANT_REMOVED",
  "ROOM_DELETED",
  "ROOM_CLOSED",
  "USER_REJECTED",
  "USER_UNAVAILABLE",
]);

/// Whether a call LiveKit ended with `reason` (its DisconnectReason, or
/// undefined when it gave none) is joined again. `names` is LiveKit's
/// DisconnectReason enum, which maps each number to its name.
export function rejoins(reason: number | undefined, names: Record<number, string>): boolean {
  return reason === undefined || !MEANT.has(names[reason]);
}

/// A call that stays connected this long starts its rejoin tries afresh
/// on its next drop.
export const STEADY_MS = 30_000;

/// How long a dropped call waits offline for the network before it ends.
export const OFFLINE_LIMIT_MS = 120_000;

/// Resolves true after `ms` while the browser is online; offline, it waits
/// for the network to come back, which ends the wait at once. Resolves
/// false if the network isn't back within `limit` of the start.
export function waitToRejoin(ms: number, limit: number = OFFLINE_LIMIT_MS): Promise<boolean> {
  return new Promise((done) => {
    const finish = (online: boolean) => {
      clearTimeout(timer);
      clearTimeout(giveUp);
      removeEventListener("online", back);
      done(online);
    };
    const back = () => finish(true);
    const timer = setTimeout(() => {
      if (navigator.onLine) finish(true);
    }, ms);
    const giveUp = setTimeout(() => finish(false), limit);
    addEventListener("online", back);
  });
}

/// Counts a call's automatic rejoins. The count carries on across rejoins
/// that connect and drop again, and starts afresh only once a call has
/// stayed connected STEADY_MS. `now` reads a monotonic clock in ms.
export class RejoinTries {
  private connectedAt: number | null = null;

  /// `tries`: the rejoins already made, 0 for a call joined by hand.
  constructor(
    private readonly tries: number,
    private readonly now: () => number = () => performance.now(),
  ) {}

  /// The call connected now.
  connected() {
    this.connectedAt = this.now();
  }

  /// The number of the next rejoin try, from 1, or null when no try is
  /// left.
  next(): number | null {
    const steady = this.connectedAt !== null && this.now() - this.connectedAt >= STEADY_MS;
    const next = (steady ? 0 : this.tries) + 1;
    return next > REJOIN_DELAYS_MS.length ? null : next;
  }
}
