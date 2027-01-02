// Reading files of pictures, films and sound as bytes, to take out of them
// what they needn't say (photo.ts, film.ts, sound.ts). And bytes to base64url
// and back, for the worker and its services.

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

/// The browser's own way to and from base64, where it has one: for the state
/// of a large community it takes a tenth of the time.
type Native = { toBase64?(how: { alphabet: "base64url"; omitPadding: true }): string };
const fromNative = (Uint8Array as { fromBase64?(text: string, how: { alphabet: "base64url" }): Uint8Array<ArrayBuffer> }).fromBase64?.bind(Uint8Array);

export function b64(bytes: Uint8Array): string {
  const native = (bytes as Native).toBase64?.({ alphabet: "base64url", omitPadding: true });
  if (native !== undefined) return native;
  // In chunks: a string grown a character at a time made this most of the
  // cost of saving an engine's state.
  const CHUNK = 0x8000;
  let s = "";
  for (let i = 0; i < bytes.length; i += CHUNK) {
    // `apply` takes any array-like; its declared type asks for a number[].
    s += String.fromCharCode.apply(null, bytes.subarray(i, i + CHUNK) as unknown as number[]);
  }
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function unb64(text: string): Uint8Array {
  // Plain base64 too, which the native way refuses as base64url.
  if (fromNative && !/[+/]/.test(text)) return fromNative(text, { alphabet: "base64url" });
  const s = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  // A plain loop: through a function for each character this took most of
  // the time of reading an engine's state.
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

/// An identity's key as hex, as views name members.
export function hexOf(identity: string): string {
  return [...unb64(identity)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/// The hex id of an account as base64url, or null if it isn't one.
export function b64OfHex(hex: string): string | null {
  if (!/^[0-9a-f]{64}$/.test(hex)) return null;
  return b64(Uint8Array.from(hex.match(/../g)!.map((h) => parseInt(h, 16))));
}

/// A size as it is written for people.
export function sizeText(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  if (bytes < 1_000_000) return `${(bytes / 1000).toFixed(1)} KB`;
  if (bytes < 1_000_000_000) return `${(bytes / 1_000_000).toFixed(1)} MB`;
  return `${(bytes / 1_000_000_000).toFixed(1)} GB`;
}
