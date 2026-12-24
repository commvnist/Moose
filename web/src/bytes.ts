// Reading files of pictures, films and sound as bytes, to take out of them
// what they needn't say (photo.ts, film.ts, sound.ts).

export type Bytes = Uint8Array<ArrayBuffer>;

export const ascii = (b: Uint8Array, at: number, length: number) => String.fromCharCode(...b.subarray(at, at + length));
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

export function* boxes(b: Uint8Array, from: number, end: number): Generator<Box> {
  const v = viewOf(b);
  for (let at = from; at < end; ) {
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

/// What lies in `room` and isn't `drawn` goes: notes an app no longer names.
export function overwriteBetween(b: Uint8Array, room: Box[], drawn: [number, number][]) {
  drawn.sort(([a], [b]) => a - b);
  for (const { from, end } of room) {
    let at = from;
    for (const [start, stop] of drawn) {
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
