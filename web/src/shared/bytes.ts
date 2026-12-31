// Reading files of pictures, films and sound as bytes, to take out of them
// what they needn't say (photo.ts, film.ts, sound.ts).

export type Bytes = Uint8Array<ArrayBuffer>;

/// Asked for each of millions of pieces, so it makes no list of its own.
export function ascii(b: Uint8Array, at: number, length: number): string {
  let text = "";
  for (let i = Math.max(at, 0); i < Math.min(at + length, b.length); i++) text += String.fromCharCode(b[i]);
  return text;
}
/// Whether `letters` stand at `at`. Asked of every byte, so it makes no text.
export function says(b: Uint8Array, at: number, letters: string): boolean {
  for (let i = 0; i < letters.length; i++) if (b[at + i] !== letters.charCodeAt(i)) return false;
  return true;
}
export const bytesOf = (text: string) => Uint8Array.from(text, (c) => c.charCodeAt(0));
export const viewOf = (b: Uint8Array) => new DataView(b.buffer, b.byteOffset, b.byteLength);

/// Something in a file isn't as its kind of file has it.
export class Damaged extends Error {}
export function need(holds: boolean): asserts holds {
  if (!holds) throw new Damaged();
}

export interface Box {
  kind: string;
  /// Where it starts, where what it holds starts, and where it ends.
  at: number;
  from: number;
  end: number;
}

/// How many pieces a file may have side by side: a film recorded for hours, or
/// a large picture in small parts, has some ten thousands. Kept in lists, the
/// millions a file made for it can have fill the memory.
export const MOST_PIECES = 500_000;
/// How many of what is counted in numbers alone: the places of a film's sound.
export const MOST_NUMBERS = 2_000_000;

/// Adds `parts` to those of a file that stay.
export function keep(kept: Bytes[], ...parts: Bytes[]) {
  need(kept.length < MOST_PIECES);
  kept.push(...parts);
}

export function* boxes(b: Uint8Array, from: number, end: number): Generator<Box> {
  const v = viewOf(b);
  let count = 0;
  for (let at = from; at < end; ) {
    need(++count <= MOST_PIECES);
    need(at + 8 <= end);
    let size = v.getUint32(at);
    let head = 8;
    if (size === 1) {
      need(at + 16 <= end);
      size = Number(v.getBigUint64(at + 8));
      head = 16;
    } else if (size === 0) size = end - at;
    need(size >= head && at + size <= end);
    yield { kind: ascii(b, at + 4, 4), at, from: at + head, end: at + size };
    at += size;
  }
}

/// The same where a few bytes that are no box may stand at the end: they go.
export function* boxesAndRest(b: Uint8Array, from: number, end: number): Generator<Box> {
  let at = from;
  try {
    for (const box of boxes(b, from, end)) {
      at = box.end;
      yield box;
    }
  } catch (e) {
    if (!(e instanceof Damaged) || at === from || end - at >= 8) throw e;
    b.fill(0, at, end);
  }
}

/// Of an `hdlr`, after what kind it is: who makes it and what they call it.
export function clearName(b: Uint8Array, box: Box) {
  need(box.from + 12 <= box.end);
  b.fill(0, box.from + 12, box.end);
}

/// What lies in `room`, in the file's order, and isn't `drawn` goes: notes an
/// app no longer names.
export function overwriteBetween(b: Uint8Array, room: Box[], drawn: [number, number][]) {
  drawn.sort(([a], [b]) => a - b);
  let first = 0;
  for (const { from, end } of room) {
    let at = from;
    while (first < drawn.length && drawn[first][1] <= from) first++;
    for (let i = first; i < drawn.length; i++) {
      const [start, stop] = drawn[i];
      if (start > at) b.fill(0, at, Math.min(start, end));
      at = Math.max(at, stop);
      if (at >= end) break;
    }
    if (at < end) b.fill(0, at, end);
  }
}


/// When it was made and changed: the first of a head's numbers.
export function clearTimes(b: Uint8Array, box: Box) {
  const times = b[box.from] === 1 ? 16 : 8;
  need(box.from + 4 + times <= box.end);
  b.fill(0, box.from + 4, box.from + 4 + times);
}
