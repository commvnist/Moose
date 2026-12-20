// How the pictures of a call share the room they have.

/// A picture: a person (their camera, or their avatar while it is off) or
/// a shared screen.
export interface Picture {
  device: string;
  kind: "camera" | "screen";
}

export const keyOf = (p: Picture) => `${p.kind} ${p.device}`;

/// Every picture is this much wider than high.
const SHAPE = 16 / 9;
/// Narrower than this, a picture no longer tells who is in it: more people
/// than fit are scrolled to.
export const NARROWEST = 104;

export interface Grid {
  columns: number;
  /// One tile, in pixels.
  width: number;
  height: number;
}

/// The columns that make `count` equal tiles as large as `width` by
/// `height` allows, `gap` apart.
export function grid(width: number, height: number, count: number, gap: number): Grid {
  let best = { columns: 1, width: 0, height: 0 };
  for (let columns = 1; columns <= Math.max(count, 1); columns++) {
    const rows = Math.ceil(count / columns);
    const across = (width - gap * (columns - 1)) / columns;
    const down = (height - gap * (rows - 1)) / rows;
    const w = Math.floor(Math.min(across, down * SHAPE));
    if (w > best.width) best = { columns, width: w, height: Math.floor(w / SHAPE) };
  }
  if (best.width >= NARROWEST) return best;
  const columns = Math.max(1, Math.floor((width + gap) / (NARROWEST + gap)));
  const w = Math.floor((width - gap * (columns - 1)) / columns);
  return { columns, width: w, height: Math.floor(w / SHAPE) };
}

/// The picture to show large among `pictures`, if any: the one chosen
/// while it is there, else the screen someone else shared last.
export function largeOf(
  pictures: readonly Picture[],
  chosen: string | null,
  mine: string | undefined,
  /// The devices sharing one, the last to start at the end.
  screens: readonly string[],
): string | null {
  if (chosen === "equal") return null;
  if (chosen && pictures.some((p) => keyOf(p) === chosen)) return chosen;
  const screen = screens.findLast((d) => d !== mine);
  return screen ? keyOf({ device: screen, kind: "screen" }) : null;
}
