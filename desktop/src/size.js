// @ts-check
// How large the window opens, and whether it can be seen.

/// The least it can have.
export const LEAST = { minWidth: 420, minHeight: 520 };

/** The window's size on a screen that has `room` for windows. */
export const sizeOn = (/** @type {{ width: number, height: number }} */ room) => ({
  width: Math.max(Math.min(1200, room.width), LEAST.minWidth),
  height: Math.max(Math.min(800, room.height), LEAST.minHeight),
});

/// How much of the window's top has to be on a screen to take hold of it.
const HOLD = { width: 100, height: 30 };

/** Whether a window at `at` can be taken hold of on one of `screens`.
 * @param {{ x: number, y: number, width: number, height: number }} at
 * @param {{ x: number, y: number, width: number, height: number }[]} screens
 */
export const inSight = (at, screens) =>
  screens.some(
    (one) =>
      Math.min(at.x + at.width, one.x + one.width) - Math.max(at.x, one.x) >= HOLD.width && at.y >= one.y - HOLD.height && at.y + HOLD.height <= one.y + one.height,
  );
