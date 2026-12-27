// Recordings and music carry notes too: who, when, where, with what, pictures.
// They are left out and the sound copied as it is. A song keeps what it is
// known by (song.ts), where that is wanted.

import { ascii, type Bytes, bytesOf, need, says, viewOf } from "./bytes";
import { fits } from "./huffman";
import { blocksOf, id3Of, songInFlac, songInId3 } from "./song";

// -- MP3 and AAC --------------------------------------------------------------------

/// Sound with notes put before and after it. A FLAC may have them too.
export function tagged(b: Bytes, songs = false): Bytes[] {
  const v = viewOf(b);
  let from = 0;
  const end = b.length;
  const is = (at: number, what: string) => says(b, at, what);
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
  if (is(from, "fLaC")) return flac(b.subarray(from), songs);
  // Of the kinds of sound told by frames, an MP3 alone: layer 3.
  const song = songs && (b[from + 1] & 6) === 2 ? songInId3(b) : null;
  return [...(song ? id3Of(song) : []), ...frames(b, from)];
}

/// A frame, a piece of sound of some milliseconds: how long it is, and what
/// all of one recording have alike.
interface Frame {
  size: number;
  alike: number;
}

/// Thousands of bits a second, by what a frame's head says.
const RATES = {
  first: [
    [32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
    [32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
    [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
  ],
  later: [
    [32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
    [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
  ],
};

/// The frame of an MP3 (ISO 11172-3, 13818-3) or an AAC (ADTS, 13818-7) that
/// starts at `at`. One that doesn't say its rate has no length to go by.
function frameAt(b: Uint8Array, at: number): Frame | null {
  if (at + 7 > b.length || b[at] !== 0xff || (b[at + 1] & 0xe0) !== 0xe0) return null;
  const one = b[at + 1];
  const two = b[at + 2];
  if ((one & 0xf6) === 0xf0) {
    const size = ((b[at + 3] & 3) << 11) | (b[at + 4] << 3) | (b[at + 5] >> 5);
    return size > 7 ? { size, alike: ((one & 0xf8) << 8) | (two & 0xfc) } : null;
  }
  const version = (one >> 3) & 3;
  const layer = 4 - ((one >> 1) & 3);
  const rate = two >> 4;
  const pitch = (two >> 2) & 3;
  if (version === 1 || layer === 4 || rate === 0 || rate === 15 || pitch === 3) return null;
  const bits = 1000 * RATES[version === 3 ? "first" : "later"][layer - 1][rate - 1];
  const hertz = [44_100, 48_000, 32_000][pitch] >> [2, 0, 1, 0][version];
  const padded = (two >> 1) & 1;
  const size = layer === 1 ? 4 * (Math.floor((12 * bits) / hertz) + padded) : Math.floor(((layer === 3 && version !== 3 ? 72 : 144) * bits) / hertz) + padded;
  return { size, alike: ((one & 0xfe) << 8) | (two & 0x0c) };
}

/// Where the sound of an MP3's frame lies, which can start in the frames
/// before it and end before it does.
interface Held {
  /// Where in the frame its room for sound starts.
  from: number;
  /// How many bytes before that its own sound starts.
  back: number;
  bytes: number;
}

/// What the frame at `at` says of its sound; null for one that isn't layer 3,
/// or has no room for that.
function heldBy(b: Uint8Array, at: number, end: number): Held | null {
  const one = b[at + 1];
  if ((one & 6) !== 2) return null;
  const start = at + ((one & 1) === 0 ? 6 : 4);
  const channels = b[at + 3] >> 6 === 3 ? 1 : 2;
  const first = ((one >> 3) & 3) === 3;
  const from = start + (first ? [17, 32] : [9, 17])[channels - 1];
  if (from > end) return null;
  const number = (bit: number, bits: number) => {
    const i = start + (bit >> 3);
    return (((b[i] << 16) | (b[i + 1] << 8) | b[i + 2]) >> (24 - (bit & 7) - bits)) & ((1 << bits) - 1);
  };
  // After it, each channel's length, in bits, once or twice.
  const [lengths, apart, count] = first ? [16 + 2 * channels, 59, 2 * channels] : [8 + channels, 63, channels];
  let bits = 0;
  for (let i = 0; i < count; i++) bits += number(lengths + i * apart, 12);
  return { from, back: number(0, first ? 9 : 8), bytes: Math.ceil(bits / 8) };
}

/// Whether the frame at `at` holds no sound but how long the whole MP3 is, as
/// only the first of one does.
const isFirst = (b: Uint8Array, at: number, { from }: Held) =>
  ["Xing", "Info"].some((name) => says(b, from, name) || says(b, from - 2, name)) || says(b, at + 36, "VBRI");
/// What the longest of these takes, with who wrote it. The third has none
/// after it.
const FIRST_SAYS = 156;

/// Frames that follow each other, three numbers each: where one starts, where
/// its room for sound does, and where it ends.
type Near = number[];
/// As many of them as sound can reach back over, at least.
const NEAR = 32;

/// Empties the `left` bytes of room that end `back` bytes before the end of
/// `near`'s last.
function emptyRoom(b: Bytes, near: Near, back: number, left: number) {
  for (let i = near.length - 3; i >= 0 && left > 0; i -= 3) {
    const [from, end] = [near[i + 1], near[i + 2]];
    if (back >= end - from) {
      back -= end - from;
      continue;
    }
    const to = end - back;
    const start = Math.max(from, to - left);
    b.fill(0, start, to);
    left -= to - start;
    back = 0;
  }
}

/// Empties what belongs to no sound before that of a frame which starts
/// `back` bytes before the end of `near`'s last, and answers how much it was:
/// less than none where the last one's own sound would go on into that frame,
/// so that part of it is something else.
function emptyRest(b: Bytes, near: Near, back: number): number {
  const [at, , end] = near.slice(-3);
  const held = heldBy(b, at, end)!;
  const left = held.back + end - held.from - held.bytes - back;
  emptyRoom(b, near, back, left);
  return left;
}

/// How many letters in a row are words, signs among them, and how many where
/// hardly any is a sign; and how many different ones at least. A gigabyte of
/// sound hardly has them by chance.
const MIXED = 24;
const WORDS = 20;
const LETTERS = 8;
/// How many letters of other scripts than ours, in UTF-8.
const OTHERS = 8;

/// Whether most letters from `at` to `end` are those a few places before: the
/// same sound over and over is written so.
function repeats(b: Uint8Array, at: number, end: number, step: number): boolean {
  for (let apart = 1; apart <= 8; apart++) {
    let same = 0;
    for (let k = at + apart * step; k < end; k += step) if (b[k] === b[k - apart * step]) same++;
    if (2 * same * step >= end - at) return true;
  }
  return false;
}

/// Whether words stand from `at` to `end`, their letters side by side or with
/// an empty byte between them.
function wordsIn(b: Uint8Array, at: number, end: number): boolean {
  const letter = (i: number) => b[i] >= 0x20 && b[i] < 0x7f;
  const wide = (i: number) => letter(i) && (b[i + 1] === 0 || b[i - 1] === 0);
  for (const [first, step, is] of [[at, 1, letter], [at, 2, wide], [at + 1, 2, wide]] as const)
    for (let i = first; i + (WORDS - 1) * step < end; ) {
      // From behind, so that most of the bytes needn't be looked at.
      let n = WORDS - 1;
      while (n >= 0 && is(i + n * step)) n--;
      if (n >= 0) {
        i += (n + 1) * step;
        continue;
      }
      // All that goes on from there, so that none is looked at twice.
      const from = i;
      while (i < end && is(i)) i += step;
      const kinds = new Set<number>();
      for (let k = from; k < i && kinds.size < LETTERS; k += step) kinds.add(b[k]);
      let signs = 0;
      for (let k = from; k < i; k += step) if (!/[A-Za-z0-9 ]/.test(String.fromCharCode(b[k]))) signs++;
      const chance = i - from < MIXED * step && 10 * signs * step > i - from;
      if (!chance && kinds.size === LETTERS && !repeats(b, from, i, step)) return true;
    }
  for (let i = at; i < end; i++) {
    let others = 0;
    for (; i < end; i++) {
      if (letter(i)) continue;
      const more = b[i] >= 0xc3 && b[i] < 0xe0 ? 1 : b[i] >= 0xe0 && b[i] < 0xf0 ? 2 : b[i] >= 0xf0 && b[i] < 0xf5 ? 3 : 0;
      if (more === 0 || i + more >= end) break;
      let n = 0;
      while (n < more && (b[i + n + 1] & 0xc0) === 0x80) n++;
      if (n < more) break;
      i += more;
      if (++others >= OTHERS) return true;
    }
  }
  return false;
}

/// Whether the sound of `near`'s last frame, which starts `back` bytes before
/// its room, is that of a frame ([`fits`]).
function isSound(b: Bytes, near: Near, back: number): boolean {
  const [at, from, end] = near.slice(-3);
  let start = near.length - 3;
  let before = 0;
  for (; start > 0 && before < back; before += near[start + 2] - near[start + 1]) start -= 3;
  const sound = new Uint8Array(before + end - from);
  let to = 0;
  for (let i = start; i < near.length; i += 3) {
    sound.set(b.subarray(near[i + 1], near[i + 2]), to);
    to += near[i + 2] - near[i + 1];
  }
  return fits(b, at, sound.subarray(Math.max(0, before - back)), Math.max(0, back - before));
}

/// How many files put together an MP3 may be of, by the room between them.
const MOST_JOINTS = 20;

/// How many of an MP3's frames can have been cut short, one of so many and
/// that many in all, as in one put together of hundreds; in a short one, one
/// of four. With more, it was made by a coder that writes its frames otherwise.
const CUT_OF = 20;
const MOST_CUT = 2_000;
/// Under how many bytes a frame at `at` reaches back little: a quarter of what
/// it can. A coder that had room to spare lends the next frame more.
const littleBack = (b: Uint8Array, at: number) => (((b[at + 1] >> 3) & 3) === 3 ? 128 : 64);

/// With so many bits a second or more a coder can lend the next frame hardly any.
const FULL = 0xd0;

/// The whole frames that start at `from`, one right after the other. All after
/// them is no sound, whatever it is, and goes; more sound after that would go
/// with it, so then the file can't be cleaned. A frame that was cut short may
/// have taken its last bytes from notes after it, which can't be told from
/// sound, so the last one is made silent. So is one before room or with notes
/// in it, where a file that was cut may have been joined to another. An MP3
/// tells more of such places: another one's first frame, sound that would go
/// on into the next frame's, and a frame that uses next to nothing of the room
/// the one before left. Each of these was held against what real coders write.
/// What can stay is a note of numbers or of few words, or that much of one,
/// before an MP3 that doesn't say how long it is: where that one begins in its
/// middle, or has a coder that lends no room, or the highest rate. Nothing
/// tells it from sound.
function frames(b: Bytes, from: number): Bytes[] {
  const alike = frameAt(b, from)?.alike;
  let end = from;
  let last = from;
  const aac = (b[from + 1] & 0xf6) === 0xf0;
  const near: Near = [];
  let [count, joints, reaching] = [0, 0, 0];
  /// Those cut short, those in which something else stands in the sound's
  /// place, and those before a likely start, which counts only where
  /// most frames use the room before them; more than a few are how this one
  /// was made.
  const [cut, likely, other]: Near[][] = [[], [], []];
  const silence = (near: Near, at: number, end: number) => {
    b.set(silent(b.slice(at, end)), at);
    // What of its sound stood in those before belongs to nothing now.
    if (near.length > 3 && near.at(-3) === at) emptyRest(b, near.slice(0, -3), 0);
  };
  for (let at = from; ; ) {
    const frame = frameAt(b, at);
    if (!frame || frame.alike !== alike || at + frame.size > b.length) break;
    last = at;
    end = at += frame.size;
    count++;
    const own = aac ? null : heldBy(b, last, end);
    const first = own !== null && isFirst(b, last, own);
    if (first) near.length = 0;
    else if (own) {
      near.push(last, own.from, end);
      if (near.length > 6 * NEAR) near.splice(0, 3 * NEAR);
      if (other.length <= MOST_CUT && !isSound(b, near, own.back)) other.push(near.slice(-3 * NEAR));
    }
    // Empty bytes between frames say nothing.
    while (b[at] === 0) at++;
    const next = frameAt(b, at);
    const follows = next !== null && next.alike === alike && at + next.size <= b.length;
    if (at === end && !notesIn(b, last, end)) {
      if (!follows || aac) continue;
      const held = heldBy(b, at, at + next.size);
      if (!held || !isFirst(b, at, held)) {
        if (first) {
          if (!says(b, last + 36, "VBRI") && own.from + FIRST_SAYS < end) b.fill(0, own.from + FIRST_SAYS, end);
          continue;
        }
        const left = held && own ? emptyRest(b, near, held.back) : 0;
        if (held && held.back > 0) reaching++;
        // Before silence made here, it went on into the sound that was there.
        const silentNext = held?.back === 0 && held.bytes === 0 && b.subarray(at + 4, at + next.size).every((n) => n === 0);
        if (left < 0 && !silentNext && own!.bytes > 0) {
          if (cut.length <= MOST_CUT) cut.push(near.slice(-3 * NEAR));
        }
        // Silence takes no room, and leaves what there was.
        if (left > 0 && own!.bytes > 0 && held!.bytes > 0 && held!.back < littleBack(b, at) && (b[last + 2] & 0xf0) < FULL && likely.length <= MOST_JOINTS) likely.push(near.slice(-3 * NEAR));
        continue;
      }
    }
    if (!follows) continue;
    // An AAC's silence is shorter than what it takes the place of.
    // Room after frame upon frame is no joint, and most would go silent.
    need(!aac && ++joints <= MOST_JOINTS);
    silence(near, last, end);
  }
  const few = (them: Near[]) => (them.length <= Math.min(MOST_CUT, count / 4, Math.max(MOST_JOINTS, count / CUT_OF)) ? them : []);
  const joined = [
    ...few(cut),
    ...few(other),
    // Not before the last frame, with which a coder ends as it can.
    ...(2 * reaching > count && likely.length <= MOST_JOINTS ? likely.filter((near) => near.at(-1) !== last) : []),
  ];
  for (const near of joined) silence(near, near.at(-3)!, near.at(-1)!);
  need(last > from);
  if (!aac) silence(near, last, end);
  // Only now: until the sound after it was looked at, a frame holds what its
  // coder filled up with its name.
  let worded = 0;
  for (let at = from; !aac && at < end; ) {
    const { size } = frameAt(b, at)!;
    const own = heldBy(b, at, at + size);
    if (!(own && isFirst(b, at, own)) && wordsIn(b, at + 4, at + size)) {
      need(++worded <= MOST_JOINTS);
      b.set(silent(b.slice(at, at + size)), at);
    }
    at += size;
    while (b[at] === 0) at++;
  }
  // Whether three frames follow each other from `at` on, or fewer to the end.
  const sounds = (at: number) => {
    for (let n = 0; n < 3; n++) {
      const frame = frameAt(b, at);
      if (!frame) return n > 0 && at === b.length;
      at += frame.size;
    }
    return at <= b.length;
  };
  for (let at = b.indexOf(0xff, end); at >= 0; at = b.indexOf(0xff, at + 1)) need(!sounds(at));
  needNoFlac(b, end);
  end = last + frameAt(b, last)!.size;
  return aac ? [b.subarray(from, last), silent(b.slice(last, end))] : [b.subarray(from, end)];
}

/// Whether a frame from `at` to `end` holds notes whose start is known by
/// more than chance.
function notesIn(b: Uint8Array, at: number, end: number): boolean {
  if (end - at >= 128 && says(b, end - 128, "TAG")) return true;
  for (let i = at + 4; i < end; i++) if ((b[i] === 0x49 || b[i] === 0x41) && notesStart(b, i)) return true;
  return false;
}

/// Whether an ID3v2 or an APE tag starts or ends at `at`.
function notesStart(b: Uint8Array, at: number): boolean {
  if (b[at] === 0x41) return says(b, at, "APETAGEX");
  if (!says(b, at, "ID3") || at + 10 > b.length) return false;
  return b[at + 3] >= 2 && b[at + 3] <= 4 && b[at + 4] === 0 && (b[at + 5] & 15) === 0 && ((b[at + 6] | b[at + 7] | b[at + 8] | b[at + 9]) & 0x80) === 0;
}

/// Silence for an AAC's frame of one and of two channels (ISO 14496-3,
/// raw_data_block): a single band, with nothing in it.
const SILENCE = [
  [0x00, 0xc8, 0x00, 0x80, 0x23, 0x80],
  [0x21, 0x00, 0x49, 0x90, 0x02, 0x19, 0x00, 0x23, 0x80],
];

/// `frame` with no sound in it; nothing where its silence isn't known.
function silent(frame: Bytes): Bytes {
  const aac = (frame[1] & 0xf6) === 0xf0;
  // No sum of what it held.
  frame[1] |= 1;
  if (!aac) return frame.fill(0, 4);
  const nothing = SILENCE[(((frame[2] & 1) << 2) | (frame[3] >> 6)) - 1];
  if (!nothing) return frame.slice(0, 0);
  const size = 7 + nothing.length;
  const left = new Uint8Array(size);
  left.set(frame.subarray(0, 7));
  left.set(nothing, 7);
  left[3] &= 0xfc;
  left[4] = size >> 3;
  left[5] = (left[5] & 0x1f) | ((size & 7) << 5);
  // One block.
  left[6] &= 0xfc;
  return left;
}

/// Whether notes that are known by their first letters start at `at`.
function noted(b: Uint8Array, at: number): boolean {
  const name = { 0x54: "TAG", 0x41: "APETAGEX", 0x49: "ID3", 0x4c: "LYRICSBEGIN" }[b[at]];
  if (!name || !says(b, at, name)) return false;
  // The same letters stand at the end of such notes, which say which it is.
  if (name === "APETAGEX") return (b[at + 23] & 0x20) !== 0;
  return !says(b, at - 3, "APETAGEX");
}

/// No FLAC starts after `at`, as where files were joined.
function needNoFlac(b: Uint8Array, at: number) {
  for (let i = b.indexOf(0x4c, at); i >= 0; i = b.indexOf(0x4c, i + 1)) need(b[i - 1] !== 0x66 || b[i + 1] !== 0x61 || b[i + 2] !== 0x43);
}

// -- FLAC ---------------------------------------------------------------------------

/// How long the block is that says how it is played, always the first. The
/// others can hold words, the one with places to jump to included, which
/// players do without.
const FLAC_INFO = 34;
/// Where in it the sum of the whole sound starts, to its end. Nothing but
/// zeros says that it isn't known.
const FLAC_SUM = 18;

export function flac(b: Bytes, songs = false): Bytes[] {
  need(b.length > 8 + FLAC_INFO && (b[4] & 0x7f) === 0 && b[5] === 0 && b[6] === 0 && b[7] === FLAC_INFO);
  const info = b.slice(4, 8 + FLAC_INFO);
  const song = songs ? songInFlac(b) : null;
  info[0] = song ? 0 : 0x80;
  info.fill(0, 4 + FLAC_SUM);
  let at = 4;
  for (let last = false; !last; ) {
    need(at + 4 <= b.length);
    last = (b[at] & 0x80) !== 0;
    const end = at + 4 + (b[at + 1] << 16) + (b[at + 2] << 8) + b[at + 3];
    need(end < b.length);
    at = end;
  }
  return [bytesOf("fLaC"), info, ...(song ? blocksOf(song) : []), b.subarray(at, endOfFlac(b, at))];
}

/// How often something may look like a frame's start or end by chance: half a
/// gigabyte of noise does 8,000 times. More was made to take up the memory.
const MOST_CHANCES = 100_000;

interface FlacFrame {
  /// Its number, or that of its first sample where frames differ in length,
  /// and the one the next has.
  number: number;
  next: number;
  /// What all of one recording have alike.
  alike: number;
}

/// The frame of a FLAC that starts at `at` (RFC 9639, section 9.1), whose head
/// ends in a sum of it. It doesn't say how long it is.
function flacFrameAt(b: Uint8Array, at: number): FlacFrame | null {
  if (b[at] !== 0xff || (b[at + 1] & 0xfe) !== 0xf8 || at + 6 > b.length) return null;
  const block = b[at + 2] >> 4;
  const pitch = b[at + 2] & 15;
  if (block === 0 || pitch === 15 || b[at + 3] >> 4 > 10 || (b[at + 3] & 1) !== 0) return null;
  // Written as UTF-8 writes a letter, in up to seven bytes.
  const wide = Math.clz32(~(b[at + 4] << 24));
  if (wide === 1 || wide > 7) return null;
  let number = wide === 0 ? b[at + 4] : b[at + 4] & (0x7f >> wide);
  let to = at + 5;
  for (; to < at + 4 + wide; to++) {
    if ((b[to] & 0xc0) !== 0x80) return null;
    number = number * 64 + (b[to] & 0x3f);
  }
  let samples = block === 1 ? 192 : block < 6 ? 144 << block : 1 << block;
  if (block === 6) samples = b[to++] + 1;
  else if (block === 7) samples = ((b[to++] << 8) | b[to++]) + 1;
  if (pitch === 12) to++;
  else if (pitch > 12) to += 2;
  if (to >= b.length) return null;
  let sum = 0;
  for (let i = at; i <= to; i++) sum = SUMS_8[sum ^ b[i]];
  if (sum !== 0) return null;
  const varies = b[at + 1] & 1;
  // Two channels can be written in four ways, chosen for each frame.
  const channels = b[at + 3] >> 4 > 7 ? 1 : b[at + 3] >> 4;
  return { number, next: number + (varies ? samples : 1), alike: (varies << 16) | (pitch << 12) | (channels << 4) | (b[at + 3] & 14) };
}

/// As `endOfFrames`. A frame ends in a sum of all of it, so that the sum with
/// it is 0 there, and by chance in one place of 65,536: the next frame right
/// after it tells which it is, and for the last one the end of the file or
/// known notes do. Where nothing does, the last one goes too.
function endOfFlac(b: Uint8Array, from: number): number {
  let frame = flacFrameAt(b, from);
  need(!!frame);
  for (let at = from; ; ) {
    const ends: number[] = [];
    let next: FlacFrame | null = null;
    let sum = 0;
    let to = at;
    let before = 0;
    while (to < b.length && !next) {
      sum = ((sum << 8) & 0xffff) ^ SUMS_16[(sum >> 8) ^ b[to++]];
      if (sum !== 0) continue;
      const follows = flacFrameAt(b, to);
      if (follows && follows.number === frame.next && follows.alike === frame.alike) next = follows;
      // Empty bytes after an end leave the sum as it is.
      else if (b[to - 1] !== 0 || before !== to - 1) need(ends.push(to) < MOST_CHANCES);
      before = to;
    }
    if (next) {
      [frame, at] = [next, to];
      continue;
    }
    // More sound: a frame like these, two in a row of another kind, or a
    // file of its own.
    const awaited = new Set<string>();
    for (let i = b.indexOf(0xff, at + 1); i >= 0; i = b.indexOf(0xff, i + 1)) {
      const more = flacFrameAt(b, i);
      if (!more) continue;
      need(more.alike !== frame.alike && !awaited.has(`${more.alike} ${more.number}`));
      need(awaited.size < MOST_CHANCES);
      awaited.add(`${more.alike} ${more.next}`);
    }
    needNoFlac(b, at);
    const known = ends.filter((end) => {
      while (b[end] === 0) end++;
      return end === b.length || noted(b, end);
    });
    need(known.length < 2);
    // Its sum is two bytes, which can be empty and not be told from room.
    let end = known[0] ?? at;
    for (let i = 0; i < 2 && known.length > 0 && b[end] === 0; i++) end++;
    need(end > from);
    return end;
  }
}

/// Of each byte, for a sum of `bits` bits by `by`.
const sumsOf = (bits: number, by: number) =>
  Uint16Array.from({ length: 256 }, (_, n) => {
    let sum = n << (bits - 8);
    for (let i = 0; i < 8; i++) sum = (sum << 1) ^ (sum & (1 << (bits - 1)) ? by : 0);
    return sum & ((1 << bits) - 1);
  });
const SUMS_8 = sumsOf(8, 0x07);
const SUMS_16 = sumsOf(16, 0x8005);

/// Blocks from `at` to `end` that say more than how it is played become room.
export function emptyFlac(b: Uint8Array, at: number, end: number) {
  for (const first = at; at < end; ) {
    need(at + 4 <= end);
    const next = at + 4 + (b[at + 1] << 16) + (b[at + 2] << 8) + b[at + 3];
    need(next <= end);
    if (at === first) {
      need((b[at] & 0x7f) === 0 && next === at + 4 + FLAC_INFO);
      b.fill(0, at + 4 + FLAC_SUM, next);
    } else {
      b[at] = (b[at] & 0x80) | 1;
      b.fill(0, at + 4, next);
    }
    at = next;
  }
}

// -- WAV ----------------------------------------------------------------------------

/// Samples as whole numbers, and as fractions.
const PLAIN = [1, 3];
/// One that names its kind further on.
const EXTENSIBLE = 0xfffe;
/// From this length on, a WAV means that it doesn't know it.
const UNKNOWN = 0x7ff00000;

/// Chunks that hold notes.
const WAV_NOTES = ["LIST", "bext", "iXML", "_PMX", "cart", "id3 ", "ID3 "];

/// Where samples of unknown length end that start at `from`: before the
/// chunks after them, if the file ends in such, and before an ID3v1. With
/// notes left before that, where they start or end can't be told.
function endOfSamples(b: Uint8Array, from: number): number {
  const v = viewOf(b);
  let end = b.length;
  if (end - from >= 128 && says(b, end - 128, "TAG")) end -= 128;
  const letter = (at: number) => b[at] >= 0x20 && b[at] < 0x7f;
  // As all names in use are made: less often there by chance.
  const plain = (at: number) => b[at] === 0x20 || b[at] === 0x5f || /[A-Za-z0-9]/.test(String.fromCharCode(b[at]));
  const named = (at: number) => letter(at) && letter(at + 1) && letter(at + 2) && letter(at + 3);
  for (let at = end - 8; at >= from; at--) {
    const over = end - at - 8 - v.getUint32(at + 4, true);
    if ((over === 0 || over === 1) && named(at)) end = at;
    // One with a few stray bytes after it: a name, and where it ends, are too
    // much for chance.
    else if (over > 1 && over <= 16) need(!(plain(at) && plain(at + 1) && plain(at + 2) && plain(at + 3)));
  }
  const first = new Uint8Array(256);
  for (const name of [...WAV_NOTES, "APE", "TAG"]) first[name.charCodeAt(0)] = 1;
  for (let at = from; at < end; at++) {
    if (!first[b[at]]) continue;
    need(!((b[at] === 0x49 || b[at] === 0x41) && notesStart(b, at)));
    // Of a length notes have: four letters alone come by chance.
    if (at + 8 <= end && b[at + 7] === 0 && b[at + 6] < 16) need(!WAV_NOTES.some((name) => says(b, at, name)));
    if (at + 192 > end && at + 128 <= end) need(!says(b, at, "TAG"));
  }
  return end;
}

export function wav(b: Bytes): Bytes[] {
  const v = viewOf(b);
  // One of each: how it is played, how long it is, and the sound.
  const kept = new Map<string, Bytes>();
  for (let at = 12; at + 8 <= b.length; ) {
    const kind = ascii(b, at, 4);
    const size = v.getUint32(at + 4, true);
    // One recorded as it came may not know its length, and says one no file
    // has. One cut short may have notes for its last sound.
    const end = kind === "data" && size >= UNKNOWN ? endOfSamples(b, at + 8) : at + 8 + size;
    need(end <= b.length);
    if (kind === "fmt " || kind === "fact" || kind === "data") {
      need(!kept.has(kind));
      let to = end;
      if (kind === "fmt " && size !== 16) {
        need(size >= 18 && size <= 52);
        // What a kind of sound says more of itself is as long as it says.
        // Plain samples have nothing more to say.
        // Some that say more forget how much.
        if (v.getUint16(at + 8, true) === EXTENSIBLE && size === 40) v.setUint16(at + 24, 22, true);
        const more = v.getUint16(at + 24, true);
        need(size === 18 || size === 18 + more || size === 18 + more + (more & 1));
        to = PLAIN.includes(v.getUint16(at + 8, true)) ? at + 26 : Math.min(end, at + 26 + more);
      }
      if (kind === "fact") {
        need(size >= 4);
        to = at + 12;
      }
      const part = b.slice(at, to);
      if (kind === "fmt " && part.length === 26) part.fill(0, 24);
      viewOf(part).setUint32(4, part.length - 8, true);
      kept.set(kind, part);
    }
    if (kind === "data" && size >= UNKNOWN) break;
    at = end + (size & 1);
  }
  need(kept.has("fmt ") && kept.has("data"));
  const parts = [...kept.values()].flatMap((part) => [part, new Uint8Array(part.length & 1)]);
  const head = b.slice(0, 12);
  viewOf(head).setUint32(4, 4 + parts.reduce((sum, p) => sum + p.length, 0), true);
  return [head, ...parts];
}

// -- Ogg ----------------------------------------------------------------------------

/// How the first packet of a stream starts, how long it is, and what its
/// second, the notes, becomes: nobody's words, none of them.
const OGG = [
  // Which speaker each channel is for, where it says so.
  { starts: "OpusHead", size: (b: Uint8Array, at: number) => opusSize(b[at + 18], b[at + 9], b[at + 19] + b[at + 20]), notes: "OpusTags\0\0\0\0\0\0\0\0" },
  { starts: "\x01vorbis", size: () => 30, notes: "\x03vorbis\0\0\0\0\0\0\0\0\x01" },
  { starts: "\x80theora", size: () => 42, notes: "\x81theora\0\0\0\0\0\0\0\0" },
];

/// By how the channels are mapped to speakers (RFC 7845, RFC 8486).
function opusSize(mapping: number, channels: number, coded: number): number {
  if (mapping === 0) return 19;
  return 21 + (mapping === 3 ? 2 * coded * channels : channels);
}

/// Of an Ogg, one after another or at once: far more than any has.
const MOST_STREAMS = 1000;

export function ogg(b: Bytes): Bytes[] {
  const v = viewOf(b);
  const streams = new Map<number, { notes: string; packet: number; emptied: number }>();
  let at = 0;
  let begun = 0;
  let cut = 0;
  while (at + 27 <= b.length && says(b, at, "OggS")) {
    const count = b[at + 26];
    const from = at + 27 + count;
    const lengths = b.subarray(at + 27, from);
    const end = from + lengths.reduce((sum, n) => sum + n, 0);
    // A recording that was cut may have notes for the end of its last page,
    // whose sum is wrong then: it goes, as players leave it out.
    if (end > b.length || (!says(b, end, "OggS") && !summedRight(b.subarray(at, end)))) {
      cut = 1;
      break;
    }
    const serial = v.getUint32(at + 14, true);
    if (b[at + 5] & 2) {
      const kind = OGG.find((k) => says(b, from, k.starts));
      // Joined files can use one number, one after the other.
      need(!!kind && (streams.get(serial)?.packet ?? 2) > 1 && begun++ < MOST_STREAMS && end - from === kind.size(b, from));
      streams.set(serial, { notes: kind.notes, packet: 0, emptied: 0 });
    }
    const stream = streams.get(serial);
    need(!!stream);
    let changed = false;
    for (let i = 0, piece = from; i < count && stream.packet < 2; i++) {
      const next = piece + lengths[i];
      if (stream.packet === 1) {
        // Written as it comes: the start of the notes, then nothing.
        const done = stream.emptied;
        stream.emptied += lengths[i];
        if (done === 0) need(says(b, piece, stream.notes.slice(0, 7)) && lengths[i] >= stream.notes.length);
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
  // Or cut within what a page says of itself.
  if (says(b, at, "OggS")) cut = 1;
  need(streams.size > 0 && [...streams.values()].every((s) => s.packet > 1));
  // What follows the last page is no sound, unless more pages come.
  for (let next = b.indexOf(0x4f, at + cut); next >= 0; next = b.indexOf(0x4f, next + 1)) need(b[next + 1] !== 0x67 || b[next + 2] !== 0x67 || b[next + 3] !== 0x53);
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

/// Whether an Ogg's page has the sum it says, taken with none in its place.
function summedRight(page: Uint8Array): boolean {
  const v = viewOf(page);
  const said = v.getUint32(22, true);
  v.setUint32(22, 0, true);
  const right = sumOf(page) === said;
  v.setUint32(22, said, true);
  return right;
}

/// What a WebM gives a track's coder to start with can hold the notes an Ogg
/// or a FLAC has: they are emptied.
export function emptyNotesOf(b: Uint8Array, from: number, end: number) {
  if (says(b, from, "fLaC")) return emptyFlac(b, from + 4, end);
  const opus = OGG[0];
  if (says(b, from, opus.starts)) {
    const said = from + opus.size(b, from);
    need(said <= end);
    b.fill(0, said, end);
    return;
  }
  // Three packets: how long the first two are, then all of them.
  if (b[from] !== 2) return;
  let at = from + 1;
  const [first, second] = [0, 0].map(() => {
    let length = 0;
    do length += b[at];
    while (b[at++] === 255 && at < end);
    return length;
  });
  const kind = OGG.find((k) => says(b, at, k.starts));
  if (!kind) return;
  const notes = at + first;
  need(first === kind.size(b, at) && notes + second <= end && second >= kind.notes.length && says(b, notes, kind.notes.slice(0, 7)));
  b.fill(0, notes, notes + second);
  b.set(bytesOf(kind.notes), notes);
}
