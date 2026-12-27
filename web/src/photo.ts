// Photos carry more than their picture: where and when they were taken, with
// what, by whom, a small copy from before they were cut. Before one is sent,
// all of that is left out and the picture itself copied as it is, never
// compressed anew. What a kind of file may keep is listed, so that whatever
// isn't known here goes too; only of the properties of a HEIC or AVIF is it
// listed what goes.

import { clearCoder, onlyColours, onlyColoursIn, onlyColoursOf, packed, unpacked } from "./profile";
import { framesOf } from "./film";
import { ascii, type Box, boxes, boxesAndRest, type Bytes, bytesOf, clearName, clearTimes, Damaged, keep, MOST_NUMBERS, MOST_PIECES, need, overwriteBetween, viewOf } from "./bytes";

// -- Which way up -------------------------------------------------------------------

/// How a photo was held, 1 to 8, by its Exif data (a TIFF file): the one
/// thing in there that the picture needs.
function turned(tiff: Uint8Array): number {
  const v = viewOf(tiff);
  if (tiff.length < 14) return 1;
  const little = v.getUint16(0) === 0x4949;
  const first = v.getUint32(4, little);
  if (first + 2 > tiff.length) return 1;
  const count = v.getUint16(first, little);
  for (let i = 0, at = first + 2; i < count && at + 12 <= tiff.length; i++, at += 12) {
    if (v.getUint16(at, little) !== 0x0112) continue;
    const way = v.getUint16(at + 8, little);
    return way >= 1 && way <= 8 ? way : 1;
  }
  return 1;
}

/// Exif data that says `way` and nothing else.
const onlyTurned = (way: number): Bytes =>
  new Uint8Array([0x4d, 0x4d, 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, way, 0, 0, 0, 0, 0, 0]);

// -- JPEG ---------------------------------------------------------------------------

const EXIF = "Exif\0\0";

export function jpeg(b: Bytes): Bytes[] {
  const v = viewOf(b);
  const kept: Bytes[] = [];
  let way = 1;
  let at = 2;
  let scanned = false;
  /// Its colour profile, in pieces that say which of how many they are, and
  /// where it goes among those kept.
  const profile: Bytes[] = [];
  let pieces = 0;
  let place = 0;
  while (at < b.length) {
    if (b[at] !== 0xff) {
      // Bytes that belong to nothing, as some apps leave: passed over.
      at = b.indexOf(0xff, at);
      if (at < 0) break;
    }
    const marker = b[at + 1];
    // Any number of 0xff may stand before a marker.
    if (marker === 0xff) {
      at++;
      continue;
    }
    // The picture's end. A second one, a film or a maker's notes may follow.
    if (marker === 0xd9 || marker === undefined) break;
    if (marker === 0 || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7)) {
      at += 2;
      continue;
    }
    need(marker >= 0xc0 && marker !== 0xd8 && at + 4 <= b.length);
    const end = at + 2 + v.getUint16(at + 2);
    need(end >= at + 4 && end <= b.length);
    const body = b.subarray(at + 4, end);
    if (marker === 0xe1 && ascii(body, 0, 6) === EXIF) {
      if (way === 1) way = turned(body.subarray(6));
    } else if (marker === 0xe0 && ascii(body, 0, 5) === "JFIF\0") {
      // Without the small copy it may hold.
      need(body.length >= 14);
      const jfif = b.slice(at, at + 18);
      jfif.set([0, 16], 2);
      jfif.set([0, 0], 16);
      keep(kept, jfif);
    } else if (marker === 0xe2 && ascii(body, 0, 12) === "ICC_PROFILE\0") {
      if (pieces++ === 0) place = kept.length;
      if (body.length > 14 && body[12] > 0) profile[body[12] - 1] ??= body.subarray(14);
    } else if (keeps(marker, body)) keep(kept, b.subarray(at, end));
    at = end;
    if (marker !== 0xda) continue;
    scanned = true;
    const from = at;
    for (;;) {
      at = b.indexOf(0xff, at);
      if (at < 0 || at + 1 >= b.length) at = b.length;
      else if (b[at + 1] === 0 || (b[at + 1] >= 0xd0 && b[at + 1] <= 0xd7)) {
        at += 2;
        continue;
      } else if (b[at + 1] === 0xff) {
        at++;
        continue;
      }
      break;
    }
    keep(kept, b.subarray(from, at));
  }
  need(scanned);
  if (pieces > 0) kept.splice(place, 0, ...profileParts(profile, pieces));
  const exif = onlyTurned(way);
  const said = way === 1 ? [] : [new Uint8Array([0xff, 0xe1, 0, 8 + exif.length]), bytesOf(EXIF), exif];
  return [new Uint8Array([0xff, 0xd8]), ...said, ...kept, new Uint8Array([0xff, 0xd9])];
}

/// A JPEG's colour profile written anew, from its `count` pieces; none where
/// some are missing.
function profileParts(pieces: Bytes[], count: number): Bytes[] {
  if (pieces.length !== count || pieces.includes(undefined as unknown as Bytes)) return [];
  const whole = new Uint8Array(pieces.reduce((sum, p) => sum + p.length, 0));
  let at = 0;
  for (const p of pieces) {
    whole.set(p, at);
    at += p.length;
  }
  const colours = onlyColours(whole);
  if (!colours) return [];
  const most = 65_519;
  const of = Math.ceil(colours.length / most);
  return Array.from({ length: of }, (_, i) => {
    const body = colours.subarray(i * most, (i + 1) * most);
    const part = new Uint8Array(18 + body.length);
    part.set([0xff, 0xe2, (16 + body.length) >> 8, (16 + body.length) & 255]);
    part.set(bytesOf("ICC_PROFILE\0"), 4);
    part.set([i + 1, of], 16);
    part.set(body, 18);
    return part;
  });
}

/// What the picture is drawn from: tables and frames, and of the parts apps
/// add how its colours are written (Adobe).
function keeps(marker: number, body: Uint8Array): boolean {
  if (marker < 0xe0) return true;
  return marker === 0xee && ascii(body, 0, 5) === "Adobe";
}

// -- PNG ----------------------------------------------------------------------------

const PNG_KEPT = new Set("IHDR PLTE IDAT IEND tRNS cHRM gAMA sBIT sRGB cICP mDCV cLLI bKGD hIST pHYs sPLT acTL fcTL fdAT".split(" "));

export async function png(b: Bytes): Promise<Bytes[]> {
  const v = viewOf(b);
  const kept: Bytes[] = [b.subarray(0, 8)];
  let at = 8;
  let drawn = false;
  let coloured = false;
  while (at < b.length) {
    need(at + 8 <= b.length);
    const kind = ascii(b, at + 4, 4);
    const end = at + 12 + v.getUint32(at);
    if (end > b.length) {
      // Cut short in the middle of the picture: shown as far as it goes.
      need(kind === "IDAT");
      keep(kept, b.subarray(at));
      break;
    }
    if (PNG_KEPT.has(kind)) keep(kept, b.subarray(at, end));
    else if (kind === "iCCP" && !coloured) {
      coloured = true;
      // After its name and how it is packed.
      const body = b.subarray(at + 8, end - 4);
      const named = body.indexOf(0);
      const whole = named > 0 && body[named + 1] === 0 ? await unpacked(body.subarray(named + 2)) : null;
      const colours = whole && onlyColours(whole);
      if (colours) {
        const small = await packed(colours);
        const part = new Uint8Array(5 + small.length);
        part.set(bytesOf("icc"));
        part.set(small, 5);
        keep(kept, pngPart("iCCP", part));
      }
    } else if (kind === "eXIf") {
      const way = turned(b.subarray(at + 8, end - 4));
      if (way !== 1) keep(kept, pngPart("eXIf", onlyTurned(way)));
    }
    drawn ||= kind === "IDAT";
    at = end;
    if (kind === "IEND") break;
  }
  need(drawn);
  return kept;
}

export function pngPart(kind: string, body: Uint8Array): Bytes {
  const part = new Uint8Array(12 + body.length);
  part.set(bytesOf(kind), 4);
  part.set(body, 8);
  viewOf(part).setUint32(0, body.length);
  let crc = ~0;
  for (const byte of part.subarray(4, 8 + body.length)) {
    crc ^= byte;
    for (let i = 0; i < 8; i++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  viewOf(part).setUint32(8 + body.length, ~crc >>> 0);
  return part;
}

// -- GIF ----------------------------------------------------------------------------

/// How often it plays, and its colours.
const GIF_KEPT = ["NETSCAPE2.0", "ANIMEXTS1.0"];
const GIF_COLOURS = "ICCRGBG1012";

/// `b` as a GIF holds what is longer than a byte can say.
function gifBlocks(b: Bytes): Bytes {
  const out = new Uint8Array(b.length + Math.ceil(b.length / 255) + 1);
  for (let from = 0, at = 0; from < b.length; from += 255, at += 256) {
    const part = b.subarray(from, from + 255);
    out[at] = part.length;
    out.set(part, at + 1);
  }
  return out;
}

export function gif(b: Bytes): Bytes[] {
  need(b.length > 13);
  const colours = (flags: number) => (flags & 0x80 ? 3 << ((flags & 7) + 1) : 0);
  /// Past the blocks that start at `at`, or the end of a file cut short.
  const past = (at: number) => {
    while (at < b.length && b[at] !== 0) at += b[at] + 1;
    return Math.min(at + 1, b.length);
  };
  let at = 13 + colours(b[10]);
  const kept: Bytes[] = [b.subarray(0, at)];
  let drawn = false;
  let coloured = false;
  while (at < b.length && b[at] !== 0x3b) {
    const from = at;
    if (b[at] === 0) {
      at++;
      continue;
    }
    if (b[at] === 0x2c) {
      need(at + 11 <= b.length);
      at = past(at + 11 + colours(b[at + 9]));
      drawn = true;
    } else {
      need(b[at] === 0x21);
      const label = b[at + 1];
      at = past(at + 2);
      if (label === 0xff && ascii(b, from + 3, 11) === GIF_COLOURS) {
        if (coloured) continue;
        coloured = true;
        const whole = new Uint8Array(at - from);
        let length = 0;
        for (let i = from + 14; i < at && b[i] !== 0; i += b[i] + 1) {
          const part = b.subarray(i + 1, Math.min(i + 1 + b[i], at));
          whole.set(part, length);
          length += part.length;
        }
        const colours = onlyColours(whole.subarray(0, length));
        if (colours) keep(kept, b.subarray(from, from + 14), gifBlocks(colours));
        continue;
      }
      // How a frame is shown, or a part named above.
      if (label !== 0xf9 && !(label === 0xff && GIF_KEPT.includes(ascii(b, from + 3, 11)))) continue;
    }
    keep(kept, b.subarray(from, at));
  }
  need(drawn);
  return [...kept, new Uint8Array([0x3b])];
}

// -- WebP ---------------------------------------------------------------------------

const WEBP_KEPT = ["VP8X", "VP8 ", "VP8L", "ALPH", "ANIM"];
const WEBP_EXIF = 0x08;
const WEBP_XMP = 0x04;
const WEBP_ICC = 0x20;

/// What a frame of one that moves is drawn from.
const WEBP_DRAWN = ["ALPH", "VP8 ", "VP8L"];

/// The frame `part`, an `ANMF`, with nothing in it but where and how long it
/// shows and what it is drawn from.
function onlyFrame(part: Bytes): Bytes[] {
  const v = viewOf(part);
  const end = 8 + v.getUint32(4, true);
  need(end >= 24 && end <= part.length);
  const kept: Bytes[] = [part.slice(0, 24)];
  let drawn = false;
  // Fewer bytes than a part's head are none.
  for (let at = 24; at + 8 <= end; ) {
    const kind = ascii(part, at, 4);
    const size = v.getUint32(at + 4, true);
    need(at + 8 + size <= end);
    if (WEBP_DRAWN.includes(kind)) keep(kept, part.subarray(at, at + 8 + size), ...(size & 1 ? [new Uint8Array(1)] : []));
    drawn ||= kind === "VP8 " || kind === "VP8L";
    at += 8 + size + (size & 1);
  }
  need(drawn);
  viewOf(kept[0]).setUint32(4, kept.reduce((sum, p) => sum + p.length, 0) - 8, true);
  return kept;
}

export function webp(b: Bytes): Bytes[] {
  const v = viewOf(b);
  const kept: Bytes[] = [];
  let features: Bytes | null = null;
  let way = 1;
  let drawn = false;
  let coloured = false;
  const last = Math.min(b.length, 8 + v.getUint32(4, true));
  for (let at = 12; at + 8 <= last; ) {
    const kind = ascii(b, at, 4);
    const size = v.getUint32(at + 4, true);
    const end = at + 8 + size + (size & 1);
    // Some writers leave out the last byte that makes the length even.
    need(at + 8 + size <= b.length);
    const part = b.subarray(at, Math.min(end, b.length));
    if (kind === "VP8X") {
      need(size >= 10);
      features = part;
      part[8] &= ~(WEBP_EXIF | WEBP_XMP);
    }
    if (kind === "ANMF") for (const piece of onlyFrame(part)) keep(kept, piece);
    else if (WEBP_KEPT.includes(kind)) keep(kept, part, ...(part.length < end - at ? [new Uint8Array(1)] : []));
    else if (kind === "ICCP" && !coloured) {
      const colours = onlyColours(part.slice(8, 8 + size));
      if (colours) {
        coloured = true;
        const head = new Uint8Array(8);
        head.set(bytesOf("ICCP"));
        viewOf(head).setUint32(4, colours.length, true);
        keep(kept, head, colours);
      }
    } else if (kind === "EXIF") {
      const body = part.subarray(8, 8 + size);
      way = turned(ascii(body, 0, 6) === EXIF ? body.subarray(6) : body);
    }
    drawn ||= kind === "VP8 " || kind === "VP8L" || kind === "ANMF";
    at = end;
  }
  need(drawn);
  if (features && !coloured) features[8] &= ~WEBP_ICC;
  if (way !== 1 && features) {
    features[8] |= WEBP_EXIF;
    const exif = onlyTurned(way);
    keep(kept, bytesOf("EXIF"), new Uint8Array([exif.length, 0, 0, 0]), exif);
  }
  const head = b.slice(0, 12);
  viewOf(head).setUint32(4, 4 + kept.reduce((sum, p) => sum + p.length, 0), true);
  return [head, ...kept];
}

// -- HEIC and AVIF ------------------------------------------------------------------

const HEIF_KEPT = ["ftyp", "meta", "mdat", "moov"];
const META_KEPT = ["hdlr", "pitm", "iloc", "iinf", "iprp", "iref", "idat", "dinf", "grpl", "ipro"];
/// What a picture is made of. Everything else it holds is a note.
const HEIF_PICTURE = "hvc1 hev1 lhv1 av01 avc1 vvc1 jpeg j2k1 unci grid iovl iden tmap".split(" ");
/// Properties that say something of a picture: words, times.
const HEIF_SAID = ["udes", "altt", "crtt", "mdft", "itai", "uuid"];

/// Whether a file that starts so, with what kinds it can be read as, is one.
export const HEIF_BRAND = /^(hei[cxmsf]|hev[cxms]|mif[123]|msf1|miaf|avi[fs]|avci)$/;

/// These name where each part lies in the file, so nothing is moved: hidden
/// data is written over. Which way up the picture is stands elsewhere.
export function heif(b: Bytes): Bytes[] {
  const tops: Box[] = [];
  try {
    for (const top of boxes(b, 0, b.length)) tops.push(top);
  } catch (e) {
    // What a maker put after the picture isn't in a box: it is cut off.
    if (!(e instanceof Damaged)) throw e;
  }
  need(tops.filter((t) => t.kind === "meta").length === 1);
  const kept = b.subarray(0, tops.at(-1)!.end);
  for (const top of tops) {
    if (top.kind === "meta") {
      const drawn = overwriteItems(kept, top);
      // One that moves has frames besides.
      for (const film of tops) if (film.kind === "moov") for (const frame of framesOf(kept, film)) drawn.push(frame);
      overwriteBetween(kept, tops.filter((t) => t.kind === "mdat"), drawn);
    }
    // Frames of a moving picture, with notes of their own.
    else if (top.kind === "moov") overwriteNotes(b, top);
    else if (!HEIF_KEPT.includes(top.kind)) b.fill(0, top.from, top.end);
  }
  return [kept];
}

/// Boxes with notes in a film become empty room, and it loses its times.
function overwriteNotes(b: Bytes, within: Box) {
  for (const box of boxesAndRest(b, within.from, within.end)) {
    if (["trak", "mdia", "minf", "stbl"].includes(box.kind)) overwriteNotes(b, box);
    else if (box.kind === "stsd") {
      for (const entry of boxesAndRest(b, box.from + 8, box.end)) {
        if (!HEIF_PICTURE.includes(entry.kind) || entry.end - entry.from < 78) continue;
        clearCoder(b, entry);
        onlyColoursOf(b, entry);
      }
    }
    else if (box.kind === "hdlr") clearName(b, box);
    else if (box.kind === "mvhd" || box.kind === "tkhd" || box.kind === "mdhd") clearTimes(b, box);
    else if (box.kind === "udta" || box.kind === "meta" || box.kind === "uuid") {
      b.set(bytesOf("free"), box.at + 4);
      b.fill(0, box.from, box.end);
    }
  }
}

/// Answers where in the file the pictures lie.
function overwriteItems(b: Bytes, meta: Box): [number, number][] {
  const v = viewOf(b);
  const parts = [...boxes(b, meta.from + 4, meta.end)];
  const only = (kind: string) => {
    const found = parts.filter((p) => p.kind === kind);
    need(found.length < 2);
    return found.at(0);
  };
  const named = only("iinf");
  const placed = only("iloc");
  const inside = only("idat");
  need(!!named && !!placed);
  for (const part of parts) {
    if (!META_KEPT.includes(part.kind)) b.fill(0, part.from, part.end);
    if (part.kind === "hdlr") clearName(b, part);
    if (part.kind !== "iprp") continue;
    const inside = [...boxes(b, part.from, part.end)];
    for (const list of inside) {
      if (list.kind !== "ipco") continue;
      const gone = new Set<number>();
      let number = 0;
      for (const said of boxes(b, list.from, list.end)) {
        number++;
        if (HEIF_SAID.includes(said.kind)) b.fill(0, said.from, said.end);
        else if (said.kind === "colr" && !onlyColoursIn(b, said)) gone.add(number);
      }
      // A picture isn't shown where it needs what a reader doesn't know.
      if (gone.size > 0) for (const use of uses(b, inside)) if (gone.has(use.number)) b[use.at] &= 0x7f;
    }
  }
  const drawn: [number, number][] = [];
  const pictures = new Set<number>();
  const left = previews(b, parts);
  const exifs = new Set<number>();
  for (const item of boxes(b, named.from + (b[named.from] === 0 ? 6 : 8), named.end)) {
    const version = b[item.from];
    if (item.kind !== "infe" || version < 2) continue;
    const wide = version > 2;
    const id = wide ? v.getUint32(item.from + 4) : v.getUint16(item.from + 4);
    const at = item.from + (wide ? 10 : 8);
    if (left.has(id)) {
      // Hidden, and of no kind a reader knows.
      b[item.from + 3] |= 1;
      b.set(bytesOf("free"), at);
    }
    const kind = ascii(b, at, 4);
    if (HEIF_PICTURE.includes(kind)) pictures.add(id);
    else if (kind === "Exif") exifs.add(id);
  }

  const version = b[placed.from];
  let at = placed.from + 4;
  const sizes = [b[at] >> 4, b[at] & 15, b[at + 1] >> 4, version > 0 ? b[at + 1] & 15 : 0];
  need(version <= 2 && sizes.every((s) => s === 0 || s === 4 || s === 8));
  at += 2;
  const number = (size: number) => {
    at += size;
    need(at <= placed.end);
    if (size === 0) return 0;
    return size === 2 ? v.getUint16(at - 2) : size === 4 ? v.getUint32(at - 4) : Number(v.getBigUint64(at - 8));
  };
  const [offsets, lengths, bases, indexes] = sizes;
  const count = number(version < 2 ? 2 : 4);
  // Parts can be said to lie anywhere, any number of times.
  let [placedPieces, emptied] = [0, 0];
  for (let i = 0; i < count; i++) {
    const id = number(version < 2 ? 2 : 4);
    const method = version > 0 ? number(2) & 15 : 0;
    const elsewhere = number(2);
    const base = number(bases);
    const pieces = number(2);
    placedPieces += pieces;
    need(placedPieces <= MOST_PIECES);
    for (let p = 0; p < pieces; p++) {
      number(indexes);
      const offset = base + number(offsets);
      const length = number(lengths);
      const picture = pictures.has(id);
      // Made from other items, which are looked at themselves.
      if (picture && method === 2) continue;
      need(method < 2 && elsewhere === 0 && (method === 0 || !!inside));
      const from = method === 0 ? offset : inside!.from + offset;
      // A picture cut short is no picture.
      need(from + length <= (method === 0 ? b.length : inside!.end));
      if (picture) {
        // No length: all there is.
        if (method === 0) drawn.push([from, length > 0 ? from + length : b.length]);
        continue;
      }
      // No length: all there is, which can't be told here.
      emptied += length;
      need(length > 0 && emptied <= b.length);
      b.fill(exifs.has(id) ? 0 : 0x20, from, from + length);
      // Four bytes, then Exif data that says nothing.
      if (exifs.has(id) && p === 0 && length >= 18) b.set([0x4d, 0x4d, 0, 42, 0, 0, 0, 8], from + 4);
    }
  }
  return drawn;
}

/// The pictures beside the main one that it doesn't need and that may show it
/// as it was before an edit: its small copy, and how far away things were.
/// What refers to them no longer does.
function previews(b: Uint8Array, parts: Box[]): Set<number> {
  const v = viewOf(b);
  const refs = parts.find((p) => p.kind === "iref");
  const main = parts.find((p) => p.kind === "pitm");
  const left = new Set<number>();
  if (!refs) return left;
  const wide = b[refs.from] > 0;
  const id = (at: number) => (wide ? v.getUint32(at) : v.getUint16(at));
  const step = wide ? 4 : 2;
  let named = 0;
  const all = [...boxes(b, refs.from + 4, refs.end)].map((ref) => {
    const count = v.getUint16(ref.from + step);
    named += count;
    need(ref.from + step + 2 + count * step <= ref.end && named <= MOST_NUMBERS);
    return { ref, from: id(ref.from), to: Array.from({ length: count }, (_, i) => id(ref.from + step + 2 + i * step)) };
  });
  const says = auxiliary(b, parts);
  for (const { ref, from } of all) if (ref.kind === "thmb" || (ref.kind === "auxl" && !NEEDED.test(says.get(from) ?? ""))) left.add(from);
  if (main) left.delete(b[main.from] === 0 ? v.getUint16(main.from + 4) : v.getUint32(main.from + 4));
  // The tiles a picture left out is made of, where no other is.
  const made = new Map<number, number[]>();
  /// How many made pictures that stay need each tile.
  const needs = new Map<number, number>();
  for (const { ref, from, to } of all) {
    if (ref.kind !== "dimg") continue;
    const tiles = made.get(from) ?? [];
    made.set(from, tiles);
    for (const tile of to) {
      tiles.push(tile);
      needs.set(tile, (needs.get(tile) ?? 0) + 1);
    }
  }
  // A set goes on with what is added to it meanwhile.
  for (const from of left)
    for (const tile of made.get(from) ?? []) {
      const more = needs.get(tile)! - 1;
      needs.set(tile, more);
      if (more === 0) left.add(tile);
    }
  for (const { ref, from } of all) if (left.has(from)) b.set(bytesOf("free"), ref.at + 4);
  return left;
}

/// What can be seen through, and how bright it is.
const NEEDED = /(auxid:1|alpha|hdrgainmap)$/;

/// What each picture that goes with another says it is.
function auxiliary(b: Uint8Array, parts: Box[]): Map<number, string> {
  const says = new Map<number, string>();
  const props = parts.find((p) => p.kind === "iprp");
  if (!props) return says;
  const inside = [...boxes(b, props.from, props.end)];
  const list = inside.find((p) => p.kind === "ipco");
  // Read once: they can be named any number of times.
  const known = (list ? [...boxes(b, list.from, list.end)] : []).map((prop) =>
    prop.kind === "auxC" ? ascii(b, prop.from + 4, Math.min(200, prop.end - prop.from - 4)).split("\0")[0] : null,
  );
  for (const { id, number } of uses(b, inside)) {
    const prop = known[number - 1];
    need(says.size <= MOST_PIECES);
    if (typeof prop === "string") says.set(id, prop);
  }
  return says;
}

/// Which item has which property, by its number in their list, and where that
/// is said: its first bit is whether a reader has to know it.
function* uses(b: Uint8Array, inside: Box[]): Generator<{ id: number; number: number; at: number }> {
  const v = viewOf(b);
  for (const of of inside.filter((p) => p.kind === "ipma")) {
    const [wide, long] = [b[of.from] > 0, (b[of.from + 3] & 1) === 1];
    let at = of.from + 8;
    for (let i = v.getUint32(of.from + 4); i > 0; i--) {
      const id = wide ? v.getUint32(at) : v.getUint16(at);
      at += wide ? 4 : 2;
      const count = b[at++];
      need(at + count * (long ? 2 : 1) <= of.end);
      for (let n = 0; n < count; n++, at += long ? 2 : 1) yield { id, number: long ? v.getUint16(at) & 0x7fff : b[at] & 0x7f, at };
    }
  }
}

// -- TIFF ---------------------------------------------------------------------------

/// What a page of a TIFF is drawn from.
const TIFF_KEPT = new Set([
  ...[254, 256, 257, 258, 259, 262, 266, 273, 274, 277, 278, 279, 280, 281, 282, 283, 284, 290, 291, 292, 293, 296, 297, 301, 317, 318, 319, 320],
  ...[321, 322, 323, 324, 325, 332, 334, 336, 338, 339, 340, 341, 347, 529, 530, 531, 532, 34675],
]);
const TIFF_SIZES = [0, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 4, 8];

/// Written anew from its pages: what no page names stays behind.
export function tiff(b: Bytes): Bytes[] {
  const v = viewOf(b);
  const little = b[0] === 0x49;
  const short = (at: number) => v.getUint16(at, little);
  const long = (at: number) => v.getUint32(at, little);
  need(short(2) === 42);
  // Pages can share a table of colours, which each gets a copy of.
  const most = 2 * b.length + (64 << 20);
  const out: Bytes[] = [b.slice(0, 8)];
  let size = 8;
  const put = (bytes: Bytes) => {
    const at = size;
    // Pages can name the same bytes, over and over.
    need(out.length < MOST_NUMBERS && size <= most);
    out.push(bytes);
    size += bytes.length;
    if (size & 1) out.push(new Uint8Array(1)), size++;
    return at;
  };
  /// Where the place of the next page is written.
  let next = { in: out[0], at: 4 };
  let pages = 0;
  let copied = 0;
  let entries = 0;
  const seen = new Set<number>();
  for (let at = long(4); at !== 0; ) {
    need(!seen.has(at) && at + 2 <= b.length && seen.size < MOST_PIECES);
    seen.add(at);
    const count = short(at);
    const last = at + 2 + count * 12;
    // Pages don't share their entries.
    entries += count;
    need(last + 4 <= b.length && entries * 12 <= b.length);
    const tags = new Map<number, { kind: number; count: number; value: Bytes }>();
    for (let e = at + 2; e < last; e += 12) {
      const [tag, kind, n] = [short(e), short(e + 2), long(e + 4)];
      if (!TIFF_KEPT.has(tag)) continue;
      const length = (TIFF_SIZES[kind] ?? 0) * n;
      const from = length <= 4 ? e + 8 : long(e + 8);
      copied += length;
      need(length > 0 && from + length <= b.length && copied <= most);
      tags.set(tag, { kind, count: n, value: b.slice(from, from + length) });
    }
    at = long(last);
    const numbers = (tag: number) => {
      const t = tags.get(tag);
      if (!t) return null;
      need((t.kind === 3 || t.kind === 4) && t.count <= MOST_NUMBERS);
      const of = viewOf(t.value);
      return Array.from({ length: t.count }, (_, i) => (t.kind === 3 ? of.getUint16(i * 2, little) : of.getUint32(i * 4, little)));
    };
    const profile = tags.get(34675);
    if (profile) {
      const colours = onlyColours(profile.value);
      if (colours) tags.set(34675, { kind: 7, count: colours.length, value: colours });
      else tags.delete(34675);
    }
    // A small copy of another page.
    if ((numbers(254)?.[0] ?? 0) & 1) continue;
    // An old way to hold a JPEG, whose parts lie where other tags say.
    need(numbers(259)?.[0] !== 6);
    const tiled = tags.has(324);
    const [starts, lengths] = [numbers(tiled ? 324 : 273), numbers(tiled ? 325 : 279)];
    need(!!starts && !!lengths && starts.length === lengths.length);
    const places = new Uint8Array(starts.length * 4);
    starts.forEach((start, i) => {
      need(start + lengths[i] <= b.length);
      viewOf(places).setUint32(i * 4, put(b.subarray(start, start + lengths[i])), little);
    });
    tags.set(tiled ? 324 : 273, { kind: 4, count: starts.length, value: places });
    const page = new Uint8Array(6 + tags.size * 12);
    const p = viewOf(page);
    p.setUint16(0, tags.size, little);
    [...tags].sort(([a], [b]) => a - b).forEach(([tag, t], i) => {
      const e = 2 + i * 12;
      p.setUint16(e, tag, little);
      p.setUint16(e + 2, t.kind, little);
      p.setUint32(e + 4, t.count, little);
      if (t.value.length <= 4) page.set(t.value, e + 8);
      else p.setUint32(e + 8, put(t.value), little);
    });
    viewOf(next.in).setUint32(next.at, put(page), little);
    next = { in: page, at: page.length - 4 };
    pages++;
  }
  need(pages > 0);
  return out;
}

// -- JPEG XL ------------------------------------------------------------------------

export const JXL = "\0\0\0\x0cJXL \r\n\x87\n";

/// Reads a picture's own heads, bit by bit, the lowest of a byte first
/// (ISO/IEC 18181-1, annexes D to F). Words can stand in a colour profile,
/// packed as tightly as the picture, in the names of its further layers of
/// colour and of its frames, in what later versions of the format may add, and
/// behind its last frame. Only the last can be left out without writing the
/// picture anew, so one that has any of the others can't be cleaned, and its
/// sender is told. Most have none: the usual colours are told by a number.
/// Returns where the picture ends.
function jxlEnd(b: Uint8Array) {
  let bit = 16;
  const bits = (n: number) => {
    let value = 0;
    for (let i = 0; i < n; i++, bit++) {
      need(bit >> 3 < b.length);
      value += ((b[bit >> 3] >> (bit & 7)) & 1) * 2 ** i;
    }
    return value;
  };
  const flag = () => bits(1) === 1;
  /// A number in one of four ways, each so many bits and what is added.
  const number = (...ways: [bits: number, more: number][]) => {
    const [n, more] = ways[bits(2)];
    return bits(n) + more;
  };
  const named = () => number([0, 0], [0, 1], [4, 2], [6, 18]);
  const oneOf = (...of: [number, number, number, number]) => of[bits(2)];
  const long = () => {
    const way = bits(2);
    if (way < 3) return way === 0 ? 0 : way === 1 ? bits(4) + 1 : bits(8) + 17;
    let value = bits(12);
    for (let at = 12; flag(); at += 8) {
      value += bits(at === 60 ? 4 : 8) * 2 ** at;
      if (at === 60) break;
    }
    return value;
  };
  const align = () => {
    bit = (bit + 7) & ~7;
  };
  /// Numbers of 16 bits.
  const parts = (n: number) => bits(16 * n);
  const nothingAdded = () => need(long() === 0);
  const across = (high: number, ratio: number) => {
    const [n, d] = [[1, 1], [12, 10], [4, 3], [3, 2], [16, 9], [5, 4], [2, 1]][ratio - 1];
    return Math.floor((high * n) / d);
  };
  const size = (small: boolean): [number, number] => {
    const side = () => (small ? (bits(5) + 1) * 8 : number([9, 1], [13, 1], [18, 1], [30, 1]));
    const high = side();
    const ratio = bits(3);
    return [ratio === 0 ? side() : across(high, ratio), high];
  };
  const depth = () => {
    if (flag()) {
      number([0, 32], [0, 16], [0, 24], [6, 1]);
      bits(4);
    } else number([0, 8], [0, 10], [0, 12], [6, 1]);
  };
  const point = () => {
    for (let i = 0; i < 2; i++) number([19, 0], [19, 524288], [20, 1048576], [21, 2097152]);
  };

  need(b[0] === 0xff && b[1] === 0x0a);
  const whole = size(flag());
  let small: [number, number] | null = null;
  let [moves, timed, layers, own] = [false, false, 0, true];
  // Unless all is as usual.
  if (!flag()) {
    const more = flag();
    if (more) {
      bits(3);
      if (flag()) size(flag());
      if (flag()) {
        // A small picture of it, a frame of its own before the others.
        const eighths = flag();
        const side = () => (eighths ? number([0, 16], [0, 32], [5, 1], [9, 33]) * 8 : number([6, 1], [8, 65], [10, 321], [12, 1345]));
        const high = side();
        const ratio = bits(3);
        small = [ratio === 0 ? side() : across(high, ratio), high];
      }
      moves = flag();
      if (moves) {
        // How fast.
        number([0, 100], [0, 1000], [10, 1], [30, 1]);
        number([0, 1], [0, 1001], [8, 1], [10, 1]);
        number([0, 0], [3, 0], [16, 0], [32, 0]);
        timed = flag();
      }
    }
    depth();
    flag();
    layers = number([0, 0], [0, 1], [4, 2], [12, 1]);
    for (let i = 0; i < layers; i++) {
      if (flag()) continue;
      const kind = named();
      depth();
      number([0, 0], [0, 3], [0, 4], [3, 1]);
      need(number([0, 0], [4, 0], [5, 16], [10, 48]) === 0);
      if (kind === 0) flag();
      if (kind === 2) parts(4);
      if (kind === 5) number([0, 1], [2, 0], [4, 3], [8, 19]);
    }
    own = flag();
    if (!flag()) {
      // No profile.
      need(!flag());
      const colours = named();
      need(colours < 4);
      if (colours !== 2) {
        if (named() === 2) point();
        if (colours !== 1 && named() === 2) for (let i = 0; i < 3; i++) point();
        if (flag()) bits(24);
        else named();
      }
      named();
    }
    // How bright.
    if (more && !flag()) {
      parts(2);
      flag();
      parts(1);
    }
    nothingAdded();
  }
  // How its colours and its enlargements are worked out.
  if (!flag()) {
    if (own && !flag()) parts(16);
    const weights = bits(3);
    [15, 55, 210].forEach((n, i) => {
      if (weights & (1 << i)) parts(n);
    });
  }

  /// One frame of a picture of this size: whether it is the last.
  const frame = ([wide, high]: [number, number], preview: boolean) => {
    align();
    let [kind, modular, last, enlarged, shift, passes, level] = [0, false, true, 1, 1, 1, 0];
    if (!flag()) {
      kind = bits(2);
      modular = flag();
      const how = long();
      const lower = Math.floor(how / 32) % 2 === 1;
      const jpeg = !own && flag();
      if (jpeg && !lower) bits(6);
      if (!lower) {
        enlarged = oneOf(1, 2, 4, 8);
        for (let i = 0; i < layers; i++) bits(2);
      }
      if (modular) shift = bits(2);
      else if (own) bits(6);
      if (kind !== 2) {
        passes = number([0, 1], [0, 2], [0, 3], [3, 4]);
        if (passes > 1) {
          const steps = number([0, 0], [0, 1], [0, 2], [1, 3]);
          bits(2 * (passes - 1));
          bits(2 * steps);
          for (let i = 0; i < steps; i++) number([0, 0], [0, 1], [0, 2], [3, 0]);
        }
      }
      let part = false;
      if (kind === 1) level = oneOf(1, 2, 3, 4);
      else if (flag()) {
        const side = () => number([8, 0], [11, 256], [14, 2304], [30, 18688]);
        const from = () => {
          const n = side();
          return n % 2 === 1 ? -(n + 1) / 2 : n / 2;
        };
        const [x, y] = kind === 2 ? [0, 0] : [from(), from()];
        const [w, h] = [side(), side()];
        part = x > 0 || y > 0 || x + w < wide || y + h < high;
        [wide, high] = [w, h];
      }
      const shown = kind === 0 || kind === 3;
      let [replaces, lasts] = [true, 0];
      if (shown) {
        for (let i = 0; i <= layers; i++) {
          const mode = number([0, 0], [0, 1], [0, 2], [2, 3]);
          const seen = layers > 0 && (mode === 2 || mode === 3);
          if (seen) number([0, 0], [0, 1], [0, 2], [3, 3]);
          if (seen || mode === 4) flag();
          if (mode !== 0 || part) bits(2);
          if (i === 0) replaces = mode === 0;
        }
        if (moves) {
          lasts = number([0, 0], [0, 1], [8, 0], [32, 0]);
          // A time of day.
          if (timed) need(bits(32) === 0);
        }
        last = flag();
      } else last = false;
      const kept = kind !== 1 && !last ? bits(2) : 0;
      if (kind === 2 || (shown && !last && (lasts === 0 || kept !== 0) && replaces && !part)) flag();
      // Its name.
      need(number([0, 0], [4, 0], [5, 16], [10, 48]) === 0);
      // What smooths it.
      if (!flag()) {
        if (flag() && flag()) parts(6);
        if (bits(2) > 0) {
          if (!modular && flag()) parts(8);
          if (flag()) parts(5);
          if (flag()) parts(modular ? 3 : 4);
          if (modular) parts(1);
        }
        nothingAdded();
      }
      nothingAdded();
    }
    const by = enlarged * 8 ** level;
    const [w, h] = [Math.ceil(wide / by), Math.ceil(high / by)];
    const pieces = (side: number) => Math.ceil(w / side) * Math.ceil(h / side);
    const side = 128 << shift;
    const groups = pieces(side);
    const count = groups === 1 && passes === 1 ? 1 : 2 + pieces(side * 8) + groups * passes;
    // Not in another order, which is packed too.
    need(!flag());
    align();
    let length = 0;
    for (let i = 0; i < count; i++) length += number([10, 0], [14, 1024], [22, 17408], [30, 4211712]);
    align();
    bit += length * 8;
    need(bit / 8 <= b.length);
    return last || preview;
  };
  if (small) frame(small, true);
  while (!frame(whole, false));
  return bit / 8;
}

/// One without boxes.
export function bareJxl(b: Bytes): Bytes[] {
  return [b.subarray(0, jxlEnd(b))];
}

/// The boxes a picture can stand in hold notes too.
export function jxl(b: Bytes): Bytes[] {
  const kept: Bytes[] = [];
  const picture: Bytes[] = [];
  for (const box of boxes(b, 0, b.length)) {
    if (["JXL ", "ftyp", "jxll", "jxlc", "jxlp"].includes(box.kind)) kept.push(b.subarray(box.at, box.end));
    if (box.kind === "jxlc") picture.push(b.subarray(box.from, box.end));
    // One of several pieces starts with its number.
    if (box.kind === "jxlp") picture.push(b.subarray(box.from + 4, box.end));
  }
  let [one] = picture;
  need(one !== undefined);
  if (picture.length > 1) {
    one = new Uint8Array(picture.reduce((n, piece) => n + piece.length, 0));
    let at = 0;
    for (const piece of picture) {
      one.set(piece, at);
      at += piece.length;
    }
  }
  need(jxlEnd(one) === one.length);
  return kept;
}
