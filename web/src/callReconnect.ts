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

/// Resolves after `ms` while the browser is online; offline, it waits for
/// the network to come back. Coming back online ends the wait at once.
export function waitToRejoin(ms: number): Promise<void> {
  return new Promise((done) => {
    const finish = () => {
      clearTimeout(timer);
      removeEventListener("online", finish);
      done();
    };
    const timer = setTimeout(() => {
      if (navigator.onLine) finish();
    }, ms);
    addEventListener("online", finish);
  });
}
