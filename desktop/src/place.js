// @ts-check
// Where the window was when it was last open, and whether it can be put
// there again: a screen may be gone since, or be smaller now.

/** @typedef {{ x: number, y: number, width: number, height: number }} Box */
/** @typedef {Box & { maximized: boolean }} Place */

/// The window's own size where nothing is known, and the least it can have.
const FIRST = { width: 1200, height: 800 };
export const LEAST = { minWidth: 420, minHeight: 520 };
/// So much of its top has to be on a screen for the person to move it by.
const HOLD = { width: 120, height: 32 };

/** What was kept, or null where it isn't a place. @returns {Place | null} */
export function readPlace(/** @type {any} */ said) {
  const whole = [said?.x, said?.y, said?.width, said?.height].every((n) => Number.isSafeInteger(n) && Math.abs(n) < 100_000);
  if (!whole || said.width < 1 || said.height < 1) return null;
  const { x, y, width, height } = said;
  return { x, y, width, height, maximized: said.maximized === true };
}

const shared = (/** @type {number} */ a, /** @type {number} */ aLong, /** @type {number} */ b, /** @type {number} */ bLong) => Math.min(a + aLong, b + bLong) - Math.max(a, b);

/** The box to open the window in. Without `x` and `y` the system puts it in
 * the middle. `screens`: the room each has for windows, the main one first.
 * @param {Place | null} place
 * @param {Box[]} screens
 * @returns {{ x?: number, y?: number, width: number, height: number }}
 */
export function boxFor(place, screens) {
  const on = place && screens.find((s) => shared(place.x, place.width, s.x, s.width) >= HOLD.width && place.y >= s.y - 8 && place.y + HOLD.height <= s.y + s.height);
  const room = on || screens[0];
  const { width, height } = place ?? FIRST;
  const fits = room ? { width: Math.min(width, room.width), height: Math.min(height, room.height) } : { width, height };
  const size = { width: Math.max(fits.width, LEAST.minWidth), height: Math.max(fits.height, LEAST.minHeight) };
  return place && on ? { x: place.x, y: place.y, ...size } : size;
}
