// Recordings and music carry notes too: who, when, where, with what, pictures.
// They are left out and the sound copied as it is.

import { ascii, type Bytes, bytesOf, need, viewOf } from "./bytes";

// -- MP3 and AAC --------------------------------------------------------------------

/// Sound with notes put before and after it. A FLAC may have them too.
export function tagged(b: Bytes): Bytes[] {
  const v = viewOf(b);
  let from = 0;
  const end = b.length;
  const is = (at: number, what: string) => at >= from && ascii(b, at, what.length) === what;
  for (;;) {
    if (is(from, "ID3") && from + 10 <= end) {
      const size = (b[from + 6] << 21) | (b[from + 7] << 14) | (b[from + 8] << 7) | b[from + 9];
      from += 10 + size + (b[from + 5] & 0x10 ? 10 : 0);
    } else if (is(from, "APETAGEX") && from + 32 <= end) from += 32 + v.getUint32(from + 12, true);
    // Room some apps leave after their notes.
    else if (b[from] === 0 && from < end) from++;
    else break;
    need(from < end);
  }
  const sound = b.subarray(from, beforeNotes(b, from));
  if (ascii(sound, 0, 4) === "fLaC") return flac(sound);
  need(sound[0] === 0xff && (sound[1] & 0xe0) === 0xe0 && !notedWithin(sound));
  return [sound];
}

/// Where the sound ends that starts at `from`: before the notes put after it.
function beforeNotes(b: Uint8Array, from: number): number {
  let end = b.length;
  const is = (at: number, what: string) => at >= from && ascii(b, at, what.length) === what;
  for (;;) {
    end = beforeRoom(b, from, end);
    if (is(end - 128, "TAG") && !is(end - 131, "APETAGEX")) end -= is(end - 355, "TAG+") ? 355 : 128;
    else if (is(end - 32, "APETAGEX")) {
      const size = viewOf(b).getUint32(end - 20, true);
      const headed = (b[end - 9] & 0x80) !== 0;
      need(size >= 32 && (b[end - 9] & 0x20) === 0); // of the 32 bytes that say it, too, which stand at the end
      end -= size + (headed ? 32 : 0);
      need(!headed || is(end, "APETAGEX"));
    } else if (is(end - 10, "3DI")) end -= 20 + ((b[end - 4] << 21) | (b[end - 3] << 14) | (b[end - 2] << 7) | b[end - 1]);
    else if (is(end - 9, "LYRICS200")) {
      const size = ascii(b, end - 15, 6);
      need(/^\d{6}$/.test(size));
      end -= Number(size) + 15;
    } else if (is(end - 9, "LYRICSEND")) {
      const at = ascii(b, Math.max(from, end - 5100), Math.min(5100, end - from)).lastIndexOf("LYRICSBEGIN");
      need(at >= 0);
      end = Math.max(from, end - 5100) + at;
    } else return end;
    need(end > from);
  }
}

/// Where the notes before `end` end, if only empty room some apps leave stands
/// after them; else `end`. They can end in up to 125 empty bytes of their own.
/// A name in them can hold the letters they are known by ("VINTAGE"): where
/// more than one end fits, nobody can say which it is.
function beforeRoom(b: Uint8Array, from: number, end: number): number {
  let filled = end;
  while (filled > from && b[filled - 1] === 0) filled--;
  const is = (at: number, what: string) => at >= from && ascii(b, at, what.length) === what;
  const fits: number[] = [];
  for (let to = Math.min(end, filled + 125); to >= filled; to--) {
    if (is(to - 128, "TAG") && !is(to - 131, "APETAGEX")) fits.push(to);
    if (is(to - 32, "APETAGEX") || is(to - 10, "3DI") || is(to - 9, "LYRICS200") || is(to - 9, "LYRICSEND")) fits.push(to);
  }
  need(fits.length < 2);
  return fits[0] ?? end;
}

/// Whether notes stand in the middle, as where files were joined.
function notedWithin(b: Uint8Array): boolean {
  const is = (at: number, what: string) => ascii(b, at, what.length) === what;
  for (let at = 0; at + 10 <= b.length; at++) {
    // "I", "A", "L", "f" and "T"; looked at closer only where one stands.
    const first = b[at];
    if (first === 0x49 && is(at, "ID3") && b[at + 3] < 5 && b[at + 3] > 1 && b.subarray(at + 6, at + 10).every((n) => n < 128)) return true;
    if (first === 0x41 && is(at, "APETAGEX")) return true;
    if (first === 0x4c && is(at, "LYRICSBEGIN")) return true;
    // Another FLAC, with notes of its own: what it is played by comes first.
    if (first === 0x66 && is(at, "fLaC") && (b[at + 4] & 0x7f) === 0 && b[at + 5] === 0 && b[at + 6] === 0 && b[at + 7] === 34) return true;
    // Words alone, for as long as such notes are, before the numbers of the
    // track and of the kind of music.
    if (first === 0x54 && is(at, "TAG") && at + 128 <= b.length && b.subarray(at + 3, at + 126).every((n) => n === 0 || n >= 32 || (n >= 9 && n <= 13))) return true;
  }
  return false;
}

// -- FLAC ---------------------------------------------------------------------------

/// What it is played by, and where to jump to.
const FLAC_KEPT = [0, 3];

export function flac(b: Bytes): Bytes[] {
  const kept: Bytes[] = [];
  for (let at = 4, last = false; !last; ) {
    need(at + 4 <= b.length);
    last = (b[at] & 0x80) !== 0;
    const end = at + 4 + (b[at + 1] << 16) + (b[at + 2] << 8) + b[at + 3];
    need(end < b.length);
    if (FLAC_KEPT.includes(b[at] & 0x7f)) {
      const part = b.slice(at, end);
      part[0] &= 0x7f;
      kept.push(part);
    }
    at = end;
    if (last) {
      need(kept.length > 0 && (kept[0][0] & 0x7f) === 0 && b[at] === 0xff);
      kept.at(-1)![0] |= 0x80;
      const sound = b.subarray(at, beforeNotes(b, at));
      need(!notedWithin(sound));
      kept.push(sound);
    }
  }
  return [bytesOf("fLaC"), ...kept];
}

/// Blocks from `at` to `end` that say more than how it is played become room.
export function emptyFlac(b: Uint8Array, at: number, end: number) {
  while (at < end) {
    need(at + 4 <= end);
    const next = at + 4 + (b[at + 1] << 16) + (b[at + 2] << 8) + b[at + 3];
    need(next <= end);
    if (!FLAC_KEPT.includes(b[at] & 0x7f)) {
      b[at] = (b[at] & 0x80) | 1;
      b.fill(0, at + 4, next);
    }
    at = next;
  }
}

// -- WAV ----------------------------------------------------------------------------

export function wav(b: Bytes): Bytes[] {
  const v = viewOf(b);
  const kept: Bytes[] = [];
  let played = false;
  for (let at = 12; at + 8 <= b.length; ) {
    const kind = ascii(b, at, 4);
    const size = v.getUint32(at + 4, true);
    // One recorded as it came may not know its length: all there is.
    const end = kind === "data" ? Math.min(at + 8 + size, b.length) : at + 8 + size;
    need(end <= b.length);
    if (kind === "fmt " || kind === "fact" || kind === "data") {
      const part = b.slice(at, end);
      viewOf(part).setUint32(4, part.length - 8, true);
      kept.push(part, new Uint8Array(part.length & 1));
    }
    played ||= kind === "data";
    at = end + (size & 1);
  }
  need(played);
  const head = b.slice(0, 12);
  viewOf(head).setUint32(4, 4 + kept.reduce((sum, p) => sum + p.length, 0), true);
  return [head, ...kept];
}

// -- Ogg ----------------------------------------------------------------------------

/// How the first packet of a stream starts, and what its second, the notes,
/// becomes: nobody's words, none of them.
const OGG = [
  { starts: "OpusHead", notes: "OpusTags\0\0\0\0\0\0\0\0" },
  { starts: "\x01vorbis", notes: "\x03vorbis\0\0\0\0\0\0\0\0\x01" },
  { starts: "\x80theora", notes: "\x81theora\0\0\0\0\0\0\0\0" },
];

export function ogg(b: Bytes): Bytes[] {
  const v = viewOf(b);
  const streams = new Map<number, { notes: string; packet: number; pieces: [number, number][] }>();
  let at = 0;
  while (at + 27 <= b.length && ascii(b, at, 4) === "OggS") {
    const count = b[at + 26];
    const from = at + 27 + count;
    const lengths = b.subarray(at + 27, from);
    const end = from + lengths.reduce((sum, n) => sum + n, 0);
    need(end <= b.length);
    const serial = v.getUint32(at + 14, true);
    if (b[at + 5] & 2) {
      const kind = OGG.find((k) => ascii(b, from, k.starts.length) === k.starts);
      need(!!kind);
      streams.set(serial, { notes: kind.notes, packet: 0, pieces: [] });
    }
    const stream = streams.get(serial);
    need(!!stream);
    let changed = false;
    for (let i = 0, piece = from; i < count && stream.packet < 2; i++) {
      const next = piece + lengths[i];
      if (stream.packet === 1) {
        // Written as it comes: the start of the notes, then nothing.
        const done = stream.pieces.reduce((sum, [f, t]) => sum + t - f, 0);
        stream.pieces.push([piece, next]);
        if (done === 0) need(ascii(b, piece, 7) === stream.notes.slice(0, 7) && lengths[i] >= stream.notes.length);
        b.fill(0, piece, next);
        if (done === 0) b.set(bytesOf(stream.notes), piece);
        changed = true;
      }
      if (lengths[i] < 255) stream.packet++;
      piece = next;
    }
    if (changed) {
      v.setUint32(at + 22, 0, true);
      v.setUint32(at + 22, sumOf(b.subarray(at, end)), true);
    }
    at = end;
  }
  need(streams.size > 0 && [...streams.values()].every((s) => s.packet > 1));
  // What follows the last page is no sound, unless more pages come.
  for (let next = b.indexOf(0x4f, at); next >= 0; next = b.indexOf(0x4f, next + 1)) need(ascii(b, next, 4) !== "OggS");
  return [b.subarray(0, at)];
}

const SUMS = Uint32Array.from({ length: 256 }, (_, n) => {
  let sum = n << 24;
  for (let i = 0; i < 8; i++) sum = (sum << 1) ^ (sum & 0x80000000 ? 0x04c11db7 : 0);
  return sum >>> 0;
});
function sumOf(page: Uint8Array): number {
  let sum = 0;
  for (const byte of page) sum = (sum << 8) ^ SUMS[(sum >>> 24) ^ byte];
  return sum >>> 0;
}

/// What a WebM gives a track's coder to start with can hold the notes an Ogg
/// or a FLAC has: they are emptied.
export function emptyNotesOf(b: Uint8Array, from: number, end: number) {
  if (ascii(b, from, 4) === "fLaC") return emptyFlac(b, from + 4, end);
  // Three packets: how long the first two are, then all of them.
  if (b[from] !== 2) return;
  let at = from + 1;
  const [first, second] = [0, 0].map(() => {
    let length = 0;
    do length += b[at];
    while (b[at++] === 255 && at < end);
    return length;
  });
  const kind = OGG.find((k) => ascii(b, at, k.starts.length) === k.starts);
  if (!kind) return;
  const notes = at + first;
  need(notes + second <= end && second >= kind.notes.length && ascii(b, notes, 7) === kind.notes.slice(0, 7));
  b.fill(0, notes, notes + second);
  b.set(bytesOf(kind.notes), notes);
}
