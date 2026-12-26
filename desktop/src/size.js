// @ts-check
// How large the window opens.

/// The least it can have.
export const LEAST = { minWidth: 420, minHeight: 520 };

/** The window's size on a screen that has `room` for windows. */
export const sizeOn = (/** @type {{ width: number, height: number }} */ room) => ({
  width: Math.max(Math.min(1200, room.width), LEAST.minWidth),
  height: Math.max(Math.min(800, room.height), LEAST.minHeight),
});
