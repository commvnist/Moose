// @ts-check
// How long this computer hasn't been used, for the page to show its person
// as away (web/src/shared/status.ts).

/**
 * @param {{ getSystemIdleTime(): number, getSystemIdleState(threshold: number): string }} monitor Electron's powerMonitor
 * @param {{ now?: () => number, wayland?: boolean }} [on] `now` in milliseconds
 */
export function idleClock(monitor, { now = Date.now, wayland = false } = {}) {
  let counted = false;
  // The last input before the screen was locked: what is typed at the lock isn't use.
  /** @type {number | null} */
  let lockedAt = null;

  const locked = () => {
    lockedAt ??= now() - 1000 * monitor.getSystemIdleTime();
  };
  return {
    /** For the system's own word of it, which comes sooner than the page asks. */
    locked,
    unlocked: () => void (lockedAt = null),
    /**
     * Seconds since the last input anywhere on the computer, or since before
     * the screen was locked; null where the system doesn't tell. One that
     * doesn't says 0 for good, so nothing counts until it has said more. On
     * Wayland what it says, if anything, is of some windows only.
     * @returns {number | null}
     */
    seconds() {
      const idle = monitor.getSystemIdleTime();
      if (monitor.getSystemIdleState(1) === "locked") {
        locked();
        return Math.max(0, Math.round((now() - /** @type {number} */ (lockedAt)) / 1000));
      }
      lockedAt = null;
      counted ||= idle > 0;
      return counted && !wayland ? idle : null;
    },
  };
}
