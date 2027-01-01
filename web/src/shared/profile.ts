// A picture's colour profile (ICC) says how its colours are to be shown. It
// also names what it was made for and with, which can be somebody's monitor by
// its serial number, and when. Of one that goes along, only what the colours
// are worked out from is taken, and written into a profile made anew.

import { ascii, type Box, boxes, type Bytes, bytesOf, Damaged, need, says, viewOf } from "./bytes";

/// The largest one read: those of printing presses take two or three.
const MOST = 8 << 20;
const MOST_TAGS = 200;

const CURVES = ["rTRC", "gTRC", "bTRC", "kTRC"];
/// From the picture's colours to those shown; the way back is for printers.
const TABLES = ["A2B0", "A2B1", "A2B2"];
/// What a colour is worked out from. Words, a maker's own and how a monitor
/// was set aren't in it.
const KEPT = ["rXYZ", "gXYZ", "bXYZ", "wtpt", "chad", "cicp", ...CURVES, ...TABLES];
/// Which of them there have to be, by the kind of colours.
const NEEDED: Record<string, string[]> = { "RGB ": ["rXYZ", "gXYZ", "bXYZ", "rTRC", "gTRC", "bTRC"], GRAY: ["kTRC"], CMYK: ["A2B0"] };

/// `b`, a profile, with nothing in it but numbers for colours; null for one
/// that can't be read, or would take more than `room`.
export function onlyColours(b: Bytes, room = Infinity): Bytes | null {
  try {
    return anew(b, room);
  } catch (e) {
    if (e instanceof Damaged || e instanceof RangeError) return null;
    throw e;
  }
}

function anew(b: Bytes, room: number): Bytes {
  const v = viewOf(b);
  need(b.length >= 132 && b.length <= MOST && says(b, 36, "acsp"));
  const [version, kind, space, between] = [b[8], ascii(b, 12, 4), ascii(b, 16, 4), ascii(b, 20, 4)];
  need((version === 2 || version === 4) && ["mntr", "scnr", "prtr", "spac"].includes(kind) && space in NEEDED && ["XYZ ", "Lab "].includes(between));
  const count = v.getUint32(128);
  need(count <= MOST_TAGS);
  const found = new Map<string, Bytes>();
  /// One that stands at the same place is written once.
  const read = new Map<string, Bytes | null>();
  for (let at = 132; at < 132 + 12 * count; at += 12) {
    const tag = ascii(b, at, 4);
    if (!KEPT.includes(tag) || found.has(tag)) continue;
    const [from, size] = [v.getUint32(at + 4), v.getUint32(at + 8)];
    need(from + size <= b.length);
    const place = `${from} ${size} ${TABLES.includes(tag) ? "table" : tag.slice(1)}`;
    if (!read.has(place)) read.set(place, numbers(tag, b.subarray(from, from + size)));
    const body = read.get(place);
    if (body) found.set(tag, body);
  }
  need(NEEDED[space].every((tag) => found.has(tag)) || found.has("A2B0"));

  // Both have to be there, and say nothing.
  const nothing = version === 4 ? new Uint8Array(28) : new Uint8Array(91);
  nothing.set(bytesOf(version === 4 ? "mluc" : "desc"));
  if (version === 4) {
    nothing.set([1], 11);
    nothing.set([12], 15);
    nothing.set(bytesOf("enUS"), 16);
    nothing.set([28], 27);
  } else nothing[11] = 1;
  const both: [string, Bytes][] = [["desc", nothing], ["cprt", version === 4 ? nothing : bytesOf("text\0\0\0\0\0")]];
  let tags: [string, Bytes][];
  let places: Map<Bytes, number>;
  let end: number;
  do {
    tags = [...both, ...found];
    places = new Map();
    end = 132 + 12 * tags.length;
    for (const [, body] of tags) {
      if (places.has(body)) continue;
      places.set(body, end);
      end += (body.length + 3) & ~3;
    }
    // One made as small as can be has less than these take: programs do
    // without them, though they shouldn't have to.
  } while (end > room && both.pop());
  need(end <= room);
  const out = new Uint8Array(end);
  const o = viewOf(out);
  o.setUint32(0, end);
  out.set(b.subarray(8, 10), 8);
  out.set(bytesOf(kind + space + between), 12);
  out.set(bytesOf("acsp"), 36);
  o.setUint32(64, Math.min(v.getUint32(64), 3));
  // The light all of them are told for.
  for (const [i, n] of [0xf6d6, 0x10000, 0xd32d].entries()) o.setUint32(68 + 4 * i, n);
  o.setUint32(128, tags.length);
  for (const [i, [tag, body]] of tags.entries()) {
    out.set(bytesOf(tag), 132 + 12 * i);
    o.setUint32(136 + 12 * i, places.get(body)!);
    o.setUint32(140 + 12 * i, body.length);
    out.set(body, places.get(body)!);
  }
  return out;
}

/// How many bytes the two kinds that are numbers alone have.
const NUMBERS: Record<string, number> = { nclx: 11, nclc: 10 };

/// Leaves of the colours a HEIC, AVIF or MP4 tells in `box` only numbers, in
/// the same place, so that nothing after it moves. Those that can't be read
/// become empty room, and it answers false.
export function onlyColoursIn(b: Bytes, { at, from, end }: Box): boolean {
  const kind = from + 4 <= end ? ascii(b, from, 4) : "";
  if (kind in NUMBERS) {
    b.fill(0, Math.min(from + NUMBERS[kind], end), end);
    return true;
  }
  const start = from + 4;
  const colours = kind === "prof" || kind === "rICC" ? onlyColours(b.slice(start, end), end - start) : null;
  b.fill(0, colours ? start : from, end);
  if (!colours) {
    b.set(bytesOf("free"), at + 4);
    return false;
  }
  b.set(colours, start);
  viewOf(b).setUint32(start, end - start);
  return true;
}

/// The same for a film's or a moving picture's `entry`, which says how its
/// pictures are coded.
export function onlyColoursOf(b: Bytes, entry: Box) {
  try {
    for (const part of boxes(b, entry.from + 78, entry.end)) if (part.kind === "colr") onlyColoursIn(b, part);
  } catch (e) {
    // Some end with bytes that are no part.
    if (!(e instanceof Damaged)) throw e;
  }
}

/// Whose coder made the pictures of a film's `entry`, and that one's name.
export function clearCoder(b: Bytes, entry: Box) {
  b.fill(0, entry.from + 12, entry.from + 16);
  b.fill(0, entry.from + 42, entry.from + 74);
}

/// The numbers of one part, as long as their kind makes them; null for what
/// holds something else.
function numbers(tag: string, b: Bytes): Bytes | null {
  const v = viewOf(b);
  const kind = ascii(b, 0, 4);
  let length = 0;
  if (tag.endsWith("XYZ") || tag === "wtpt") length = kind === "XYZ " ? 20 : 0;
  else if (tag === "chad") length = kind === "sf32" ? 44 : 0;
  else if (tag === "cicp") length = kind === "cicp" ? 12 : 0;
  else if (CURVES.includes(tag)) {
    if (kind === "curv") length = 12 + 2 * v.getUint32(8);
    else if (kind === "para") length = 12 + 4 * ([1, 3, 4, 5, 7][v.getUint16(8)] ?? NaN);
  } else if (kind === "mft1" || kind === "mft2") {
    const [ins, outs, points] = [b[8], b[9], b[10]];
    const table = points ** ins * outs;
    length = kind === "mft1" ? 48 + 256 * ins + table + 256 * outs : 52 + 2 * (ins * v.getUint16(48) + table + outs * v.getUint16(50));
  } else if (kind === "mAB ") return steps(b);
  if (!(length > 0 && length <= b.length)) return null;
  const out = b.slice(0, length);
  // Room that has to be empty.
  out.fill(0, 4, 8);
  if (kind === "para") out.fill(0, 10, 12);
  if (kind === "mft1" || kind === "mft2") out[11] = 0;
  return out;
}

/// A table of version 4: up to five parts, each at a place it tells, with
/// whatever between them.
function steps(b: Bytes): Bytes | null {
  const v = viewOf(b);
  const [ins, outs] = [b[8], b[9]];
  if (ins < 1 || ins > 15 || outs !== 3) return null;
  const out: Bytes[] = [new Uint8Array(32)];
  out[0].set(b.subarray(0, 4));
  out[0].set([ins, outs], 8);
  let end = 32;
  const add = (part: Bytes) => {
    const whole = new Uint8Array((part.length + 3) & ~3);
    whole.set(part);
    out.push(whole);
    end += whole.length;
  };
  /// Where what stood at a place is now: curves can be those of more than one part.
  const placed = new Map<number, number>();
  /// As many as the largest part takes that has them.
  const many = (from: number) => (from === v.getUint32(28) ? Math.max(ins, outs) : outs);
  /// Curves, one after the other.
  const curves = (from: number, count: number) => {
    for (let at = from; count > 0; count--) {
      const curve = numbers("rTRC", b.subarray(at));
      need(curve !== null);
      add(curve);
      at += (curve.length + 3) & ~3;
    }
  };
  for (const [entry, part] of [
    [12, (from: number) => curves(from, many(from))],
    [16, (from: number) => (need(from + 48 <= b.length), add(b.slice(from, from + 48)))],
    [20, (from: number) => curves(from, many(from))],
    [
      24,
      (from: number) => {
        const [grid, wide] = [b.subarray(from, from + ins), b[from + 16]];
        const length = grid.reduce((n, points) => n * points, 1) * outs * wide;
        need((wide === 1 || wide === 2) && length > 0 && from + 20 + length <= b.length);
        const table = b.slice(from, from + 20 + length);
        table.fill(0, ins, 16);
        table.fill(0, 17, 20);
        add(table);
      },
    ],
    [28, (from: number) => curves(from, ins)],
  ] as [number, (from: number) => void][]) {
    const from = v.getUint32(entry);
    if (from === 0) continue;
    const there = placed.get(from);
    viewOf(out[0]).setUint32(entry, there ?? end);
    if (there !== undefined) continue;
    placed.set(from, end);
    part(from);
  }
  const whole = new Uint8Array(end);
  let at = 0;
  for (const part of out) {
    whole.set(part, at);
    at += part.length;
  }
  return whole;
}

/// What `b`, packed as in a PNG, holds; null where it isn't that, or more
/// than a profile takes.
export async function unpacked(b: Bytes): Promise<Bytes | null> {
  const parts: Bytes[] = [];
  let length = 0;
  try {
    const reader = new Blob([b]).stream().pipeThrough(new DecompressionStream("deflate")).getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      length += value.length;
      if (length > MOST) {
        void reader.cancel().catch(() => {});
        return null;
      }
      parts.push(value as Bytes);
    }
  } catch {
    return null;
  }
  return new Uint8Array(await new Blob(parts).arrayBuffer());
}

export const packed = async (b: Bytes): Promise<Bytes> =>
  new Uint8Array(await new Response(new Blob([b]).stream().pipeThrough(new CompressionStream("deflate"))).arrayBuffer());
