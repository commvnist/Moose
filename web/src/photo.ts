// Photos carry more than their picture: where and when they were taken, with
// what, by whom, a small copy from before they were cut. Before one is sent,
// all of that is left out and the picture itself copied as it is, never
// compressed anew. What a kind of file may keep is listed, so that whatever
// isn't known here goes too; only of the properties of a HEIC or AVIF is it
// listed what goes.

type Bytes = Uint8Array<ArrayBuffer>;

/// Why a photo isn't sent, after its name.
export const UNCLEANABLE =
  "Its hidden data, such as where it was taken, can't be removed, so it wasn't added. To send it with that data, put it in a ZIP file.";

/// The largest photo read here, in bytes.
const MOST = 512 * 1024 * 1024;
const TOO_LARGE = "It's too large for its hidden data to be removed, so it wasn't added. To send it with that data, put it in a ZIP file.";
/// What tells the kind of a file is within its first bytes.
const START = 1024;

const ascii = (b: Uint8Array, at: number, length: number) => String.fromCharCode(...b.subarray(at, at + length));
const bytesOf = (text: string) => Uint8Array.from(text, (c) => c.charCodeAt(0));
const viewOf = (b: Uint8Array) => new DataView(b.buffer, b.byteOffset, b.byteLength);

/// Something in a photo isn't as its kind of file has it.
class Damaged extends Error {}
function need(holds: boolean): asserts holds {
  if (!holds) throw new Damaged();
}

/// `file` without its hidden data where it is a photo of a kind known here,
/// by its first bytes and not by its name; any other file as it is. Throws
/// words for the person where a photo can't be read well enough for that.
export async function withoutHiddenData(file: File): Promise<File> {
  const clean = cleanerOf(new Uint8Array(await file.slice(0, START).arrayBuffer()));
  if (!clean) return file;
  if (file.size > MOST) throw new Error(TOO_LARGE);
  try {
    return new File(clean(new Uint8Array(await file.arrayBuffer())), file.name, { type: file.type });
  } catch (e) {
    if (e instanceof Damaged || e instanceof RangeError) throw new Error(UNCLEANABLE);
    throw e;
  }
}

function cleanerOf(start: Uint8Array): ((b: Bytes) => Bytes[]) | null {
  if (start[0] === 0xff && start[1] === 0xd8 && start[2] === 0xff) return jpeg;
  if (ascii(start, 0, 8) === "\x89PNG\r\n\x1a\n") return png;
  if (/^GIF8[79]a$/.test(ascii(start, 0, 6))) return gif;
  if (ascii(start, 0, 4) === "RIFF" && ascii(start, 8, 4) === "WEBP") return webp;
  if (ascii(start, 4, 4) === "ftyp") {
    // Its own brand, a version, and the others it can be read as.
    const end = Math.min(start.length, viewOf(start).getUint32(0));
    for (let at = 8; at + 4 <= end; at += 4) if (at !== 12 && HEIF_BRAND.test(ascii(start, at, 4))) return heif;
  }
  return null;
}

const HEIF_BRAND = /^(hei[cxmsf]|hev[cxms]|mif[123]|msf1|miaf|avi[fs]|avci)$/;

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

function jpeg(b: Bytes): Bytes[] {
  const v = viewOf(b);
  const kept: Bytes[] = [];
  let way = 1;
  let at = 2;
  let scanned = false;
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
      kept.push(jfif);
    } else if (keeps(marker, body)) kept.push(b.subarray(at, end));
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
    kept.push(b.subarray(from, at));
  }
  need(scanned);
  const exif = onlyTurned(way);
  const said = way === 1 ? [] : [new Uint8Array([0xff, 0xe1, 0, 8 + exif.length]), bytesOf(EXIF), exif];
  return [new Uint8Array([0xff, 0xd8]), ...said, ...kept, new Uint8Array([0xff, 0xd9])];
}

/// What the picture is drawn from: tables and frames, and of the parts apps
/// add its colours (ICC, Adobe).
function keeps(marker: number, body: Uint8Array): boolean {
  if (marker < 0xe0) return true;
  if (marker === 0xe2) return ascii(body, 0, 12) === "ICC_PROFILE\0";
  return marker === 0xee && ascii(body, 0, 5) === "Adobe";
}

// -- PNG ----------------------------------------------------------------------------

const PNG_KEPT = new Set("IHDR PLTE IDAT IEND tRNS cHRM gAMA iCCP sBIT sRGB cICP mDCV cLLI bKGD hIST pHYs sPLT acTL fcTL fdAT".split(" "));

function png(b: Bytes): Bytes[] {
  const v = viewOf(b);
  const kept: Bytes[] = [b.subarray(0, 8)];
  let at = 8;
  let drawn = false;
  while (at < b.length) {
    need(at + 8 <= b.length);
    const kind = ascii(b, at + 4, 4);
    const end = at + 12 + v.getUint32(at);
    if (end > b.length) {
      // Cut short in the middle of the picture: shown as far as it goes.
      need(kind === "IDAT");
      kept.push(b.subarray(at));
      break;
    }
    if (PNG_KEPT.has(kind)) kept.push(b.subarray(at, end));
    else if (kind === "eXIf") {
      const way = turned(b.subarray(at + 8, end - 4));
      if (way !== 1) kept.push(pngPart("eXIf", onlyTurned(way)));
    }
    drawn ||= kind === "IDAT";
    at = end;
    if (kind === "IEND") break;
  }
  need(drawn);
  return kept;
}

function pngPart(kind: string, body: Uint8Array): Bytes {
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
const GIF_KEPT = ["NETSCAPE2.0", "ANIMEXTS1.0", "ICCRGBG1012"];

function gif(b: Bytes): Bytes[] {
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
      // How a frame is shown, or a part named above.
      if (label !== 0xf9 && !(label === 0xff && GIF_KEPT.includes(ascii(b, from + 3, 11)))) continue;
    }
    kept.push(b.subarray(from, at));
  }
  need(drawn);
  return [...kept, new Uint8Array([0x3b])];
}

// -- WebP ---------------------------------------------------------------------------

const WEBP_KEPT = ["VP8X", "VP8 ", "VP8L", "ALPH", "ANIM", "ANMF", "ICCP"];
const WEBP_EXIF = 0x08;
const WEBP_XMP = 0x04;

function webp(b: Bytes): Bytes[] {
  const v = viewOf(b);
  const kept: Bytes[] = [];
  let features: Bytes | null = null;
  let way = 1;
  let drawn = false;
  const last = Math.min(b.length, 8 + v.getUint32(4, true));
  for (let at = 12; at + 8 <= last; ) {
    const kind = ascii(b, at, 4);
    const size = v.getUint32(at + 4, true);
    const end = at + 8 + size + (size & 1);
    // Some writers leave out the last byte that makes the length even.
    need(at + 8 + size <= b.length);
    const part = b.slice(at, Math.min(end, b.length));
    if (kind === "VP8X") {
      need(size >= 10);
      features = part;
      part[8] &= ~(WEBP_EXIF | WEBP_XMP);
    }
    if (WEBP_KEPT.includes(kind)) kept.push(part, new Uint8Array(end - at - part.length));
    else if (kind === "EXIF") {
      const body = part.subarray(8, 8 + size);
      way = turned(ascii(body, 0, 6) === EXIF ? body.subarray(6) : body);
    }
    drawn ||= kind === "VP8 " || kind === "VP8L" || kind === "ANMF";
    at = end;
  }
  need(drawn);
  if (way !== 1 && features) {
    features[8] |= WEBP_EXIF;
    const exif = onlyTurned(way);
    kept.push(bytesOf("EXIF"), new Uint8Array([exif.length, 0, 0, 0]), exif);
  }
  const head = b.slice(0, 12);
  viewOf(head).setUint32(4, 4 + kept.reduce((sum, p) => sum + p.length, 0), true);
  return [head, ...kept];
}

// -- HEIC and AVIF ------------------------------------------------------------------

interface Box {
  kind: string;
  /// Where it starts, where what it holds starts, and where it ends.
  at: number;
  from: number;
  end: number;
}

function* boxes(b: Uint8Array, from: number, end: number): Generator<Box> {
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

const HEIF_KEPT = ["ftyp", "meta", "mdat", "moov"];
const META_KEPT = ["hdlr", "pitm", "iloc", "iinf", "iprp", "iref", "idat", "dinf", "grpl", "ipro"];
/// What a picture is made of. Everything else it holds is a note.
const HEIF_PICTURE = "hvc1 hev1 lhv1 av01 avc1 vvc1 jpeg j2k1 unci grid iovl iden tmap".split(" ");
/// Properties that say something of a picture: words, times.
const HEIF_SAID = ["udes", "altt", "crtt", "mdft", "itai", "uuid"];

/// These name where each part lies in the file, so nothing is moved: hidden
/// data is written over. Which way up the picture is stands elsewhere.
function heif(b: Bytes): Bytes[] {
  const tops: Box[] = [];
  try {
    for (const top of boxes(b, 0, b.length)) tops.push(top);
  } catch (e) {
    // What a maker put after the picture isn't in a box: it is cut off.
    if (!(e instanceof Damaged)) throw e;
  }
  need(tops.some((t) => t.kind === "meta"));
  const kept = b.subarray(0, tops.at(-1)!.end);
  for (const top of tops) {
    if (top.kind === "meta") {
      const drawn = overwriteItems(kept, top);
      // Frames of a moving picture are found otherwise.
      if (!tops.some((t) => t.kind === "moov")) overwriteBetween(kept, tops.filter((t) => t.kind === "mdat"), drawn);
    }
    // Frames of a moving picture, with notes of their own.
    else if (top.kind === "moov") overwriteNotes(b, top);
    else if (!HEIF_KEPT.includes(top.kind)) b.fill(0, top.from, top.end);
  }
  return [kept];
}

/// What no picture is made of in `room` goes: notes an app no longer names.
function overwriteBetween(b: Uint8Array, room: Box[], drawn: [number, number][]) {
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

/// Boxes with notes in a film become empty room, and it loses its times.
function overwriteNotes(b: Uint8Array, within: Box) {
  for (const box of boxes(b, within.from, within.end)) {
    if (box.kind === "trak" || box.kind === "mdia") overwriteNotes(b, box);
    else if (box.kind === "mvhd" || box.kind === "tkhd" || box.kind === "mdhd") {
      const times = b[box.from] === 1 ? 16 : 8;
      need(box.from + 4 + times <= box.end);
      b.fill(0, box.from + 4, box.from + 4 + times);
    }
    else if (box.kind === "udta" || box.kind === "meta" || box.kind === "uuid") {
      b.set(bytesOf("free"), box.at + 4);
      b.fill(0, box.from, box.end);
    }
  }
}

/// Answers where in the file the pictures lie.
function overwriteItems(b: Uint8Array, meta: Box): [number, number][] {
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
    if (part.kind !== "iprp") continue;
    for (const list of boxes(b, part.from, part.end)) {
      if (list.kind !== "ipco") continue;
      for (const said of boxes(b, list.from, list.end)) if (HEIF_SAID.includes(said.kind)) b.fill(0, said.from, said.end);
    }
  }
  const drawn: [number, number][] = [];
  const pictures = new Set<number>();
  const exifs = new Set<number>();
  for (const item of boxes(b, named.from + (b[named.from] === 0 ? 6 : 8), named.end)) {
    const version = b[item.from];
    if (item.kind !== "infe" || version < 2) continue;
    const wide = version > 2;
    const id = wide ? v.getUint32(item.from + 4) : v.getUint16(item.from + 4);
    const kind = ascii(b, item.from + (wide ? 10 : 8), 4);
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
  for (let i = 0; i < count; i++) {
    const id = number(version < 2 ? 2 : 4);
    const method = version > 0 ? number(2) & 15 : 0;
    const elsewhere = number(2);
    const base = number(bases);
    const pieces = number(2);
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
      need(length > 0);
      b.fill(exifs.has(id) ? 0 : 0x20, from, from + length);
      // Four bytes, then Exif data that says nothing.
      if (exifs.has(id) && p === 0 && length >= 18) b.set([0x4d, 0x4d, 0, 42, 0, 0, 0, 8], from + 4);
    }
  }
  return drawn;
}
