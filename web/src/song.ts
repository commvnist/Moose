// What a song keeps when its hidden data goes: its title, artist, album,
// track number and cover, where it has both a title and an artist. They are
// read out of the notes it came with and written into notes made anew, so
// that nothing else in the old ones comes along. Where anything in those
// isn't as it should be, the song keeps none.

import { type Bytes, bytesOf, Damaged, keep, need, says, viewOf } from "./bytes";
import { cut, visible } from "./clean";
import { pngPart } from "./photo";

export interface Song {
  title: string;
  artist: string;
  album: string;
  track: number | null;
  cover: Cover | null;
}

export interface Cover {
  type: "image/jpeg" | "image/png";
  width: number;
  height: number;
  /// Bits of a pixel.
  depth: number;
  /// How many colours its palette has, 0 without one.
  colours: number;
  data: Bytes;
}

/// The longest text kept, in letters, and how much of one is read, in bytes.
const MOST_TEXT = 150;
const MOST_READ = 4096;
/// How much a JPEG's tables take: several to each of its scans.
const MOST_TABLES = 32_768;
/// The largest cover kept, and the largest notes looked into, in bytes.
const MOST_COVER = 10_000_000;
const MOST_NOTES = 64 << 20;
/// How many notes are looked through: a song has some dozens.
const MOST_ENTRIES = 10_000;

// -- What counts as a song ----------------------------------------------------------

/// Recorders call what they made so, in the languages asked for here, and
/// often themselves the artist. A guess: a piece for the recorder, or an album
/// of historical recordings, isn't one, and a recorder can call it anything.
const RECORDED = [
  /\b(dictaphone|diktiergerät|dictation|diktat|m[eé]mos?|voice ?(notes?|record\w*|\d+)|call record\w*|(nota|grabación|gravação) de voz|sprach(memo|notiz|aufnahme)\w*)(?!\p{L})/iu,
  /^(\S+ )?(record(ing|er)|\p{L}*(opname|aufnahme|aufzeichnung)|enregistrement|grabación|registrazione|gravação|nagranie|запись|inspelning|optagelse|opptak|rekaman|kayıt|تسجيل|\p{L}{0,3}(录音|録音|녹음))( (vocale?|audio|sonore|голоса|suara))?[\s\d().#]*$/iu,
  /^(sound|audio|my|your|phone) record(ings|ed)\b/i,
  /^(rec|dvt|dvf|aud|audio|ptt|vn|zoom|ds|dm|ws|dw|dr|ste|mic|tascam|sound|voix|voz|voce|głos|sprache|stimme) ?\d+[\s\d()]*$/iu,
  /^r\d\d \d{4}$/i,
];

const MONTH = "(?:jan|feb|fév|mar|mär|mrt|maa|apr|avr|abr|may|mai|mei|mag|jun|jui|giu|jul|lug|aug|aoû|ago|sep|set|oct|okt|out|ott|nov|dec|déc|dez|dic|ene|gen)\\p{L}*\\.?";
const [M, D, YEAR] = ["(?:0?[1-9]|1[0-2])", "(?:0?[1-9]|[12]\\d|3[01])", "(?:19|20)\\d\\d"];
const [MM, DD] = ["(?:0[1-9]|1[0-2])", "(?:0[1-9]|[12]\\d|3[01])"];
/// Or by when that was: a day, or its seconds counted from 1970.
const DATED = new RegExp(
  [
    `(?<!\\d)${YEAR}([-_. /:–])${M}\\1${D}(?!\\d)`,
    `(?<!\\d)(?:${D}([-_. /:–])${M}\\2|${M}([-_. /:–])${D}\\3)${YEAR}(?!\\d)`,
    // With two digits of the year, only in the ways a day alone is written.
    `(?<!\\d)(?:${D}([-_./:–])${M}\\4|${M}([-_./:–])${D}\\5)[0-3]\\d(?!\\d)`,
    `(?<!\\d)(?:${YEAR}${MM}${DD}|${DD}${MM}${YEAR}|${MM}${DD}${YEAR})(?:\\d{4}|\\d{6})?(?!\\d)`,
    `(?<!\\d)(?:\\d\\d${MM}${DD}|${DD}${MM}\\d\\d|1\\d{9}|1\\d{12})(?!\\d)`,
    `(?<!\\d)${D}(?:st|nd|rd|th|\\.)?[-_. ]?(?:de )?${MONTH}(?: de)?,?[-_. ]?${YEAR}(?!\\d)`,
    `(?<!\\d)${D}[-_. ]${MONTH}[-_. ](?:'?[0-3]\\d|\\d{1,2}[.:h]\\d\\d)(?!\\d)`,
    `\\d{1,2} ?(?:月|월) ?\\d{1,2} ?(?:日|일)`,
    `(?<!\\p{L})${MONTH}[-_. ]?${D}(?:st|nd|rd|th)?,?[-_. ]?${YEAR}(?!\\d)`,
  ].join("|"),
  "iu",
);

const isDated = (text: string) => DATED.test(text);
/// Whether `text`, a name, reads as that of something somebody recorded.
export function isRecording(text: string): boolean {
  // Some systems write é as two letters.
  text = text.normalize("NFC");
  const name = text.replace(/\.\w{2,4}$/, "").replace(/[-_]+/g, " ").trim();
  return RECORDED.some((r) => r.test(name)) || isDated(text);
}

type Found = Partial<Record<"title" | "artist" | "album" | "track", string>> & { cover?: Bytes | null };

/// The song `found` tells of, or null where it isn't one.
function songOf(found: Found): Song | null {
  const [title, artist, named] = [line(found.title), line(found.artist), line(found.album)];
  if (!title || !artist) return null;
  // A concert's album is often named by its day: that goes alone.
  const album = isDated(named) ? "" : named;
  if ([title, artist, album].some(isRecording) || /\brecord(ing|er)$/i.test(artist)) return null;
  const track = Number(/^\s*(\d{1,3})\s*(\/|\0|$)/.exec(found.track ?? "")?.[1] ?? 0);
  return { title, artist, album, track: track || null, cover: found.cover ? coverOf(found.cover) : null };
}

/// The first line of `text`, as it is seen.
function line(text = ""): string {
  return cut(visible(text.split(/[\0\n\v\f\r\x85\u2028\u2029]/, 1)[0]), MOST_TEXT);
}

const decode = (b: Bytes, as: string) => new TextDecoder(as).decode(b.subarray(0, MOST_READ));

/// `read`, or null where what it reads is damaged.
function orNone<T>(read: () => T): T | null {
  try {
    return read();
  } catch (e) {
    if (e instanceof Damaged || e instanceof RangeError) return null;
    throw e;
  }
}

// -- An MP3's notes (ID3v2) ---------------------------------------------------------

/// The notes that are read, as version 2 names them and as the later ones do.
const NAMES: Record<string, "title" | "artist" | "album" | "track" | "cover"> = {
  ...{ TT2: "title", TP1: "artist", TAL: "album", TRK: "track", PIC: "cover" },
  ...{ TIT2: "title", TPE1: "artist", TALB: "album", TRCK: "track", APIC: "cover" },
};

/// The song by the notes that `b` starts with.
export const songInId3 = (b: Bytes) => (says(b, 0, "ID3") ? orNone(() => readId3(b)) : says(b, b.length - 128, "TAG") ? songOf(readId3v1(b.subarray(b.length - 128))) : null);

/// The oldest notes, at an MP3's end: fields of 30 bytes, and a number in the
/// last byte of the comment where the one before it is 0.
function readId3v1(b: Bytes): Found {
  const field = (from: number) => decode(b.subarray(from, from + 30), "latin1");
  return { title: field(3), artist: field(33), album: field(63), track: b[125] === 0 && b[126] ? `${b[126]}` : "" };
}

function readId3(b: Bytes): Song | null {
  const [version, flags] = [b[3], b[5]];
  const size = seven(b, 6);
  need(version >= 2 && version <= 4 && size !== null && size <= MOST_NOTES && 10 + size <= b.length);
  let notes: Bytes = b.subarray(10, 10 + size);
  // Before version 4 all of them are unsynchronised at once.
  if (flags & 0x80 && version < 4) notes = synchronised(notes);
  let at = 0;
  if (flags & 0x40) {
    // Of version 2, packed in a way nobody has written down.
    need(version > 2);
    const longer = version === 3 ? 4 + viewOf(notes).getUint32(0) : seven(notes, 0);
    need(longer !== null && longer >= 6);
    at = longer;
  }
  const found: Found = {};
  const pictures = { front: null as Bytes | null, other: null as Bytes | null, count: 0 };
  const letters = version === 2 ? 3 : 4;
  const head = version === 2 ? 6 : 10;
  for (let n = 0; at < notes.length && notes[at] !== 0; n++) {
    need(n < MOST_ENTRIES && at + head <= notes.length && named(notes, at, letters));
    const long = version === 2 ? (notes[at + 3] << 16) | (notes[at + 4] << 8) | notes[at + 5] : version === 3 ? viewOf(notes).getUint32(at + 4) : sizeIn4(notes, at);
    const from = at + head;
    at = from + long;
    need(at <= notes.length);
    const kind = NAMES[String.fromCharCode(...notes.subarray(from - head, from - head + letters))];
    if (!kind) continue;
    const body = version === 2 ? notes.subarray(from, at) : bodyOf(notes, from, at, version, (flags & 0x80) !== 0);
    if (!body?.length) continue;
    if (kind !== "cover") found[kind] ??= wordsIn(body);
    else {
      pictures.count++;
      const picture = pictureIn(body, version);
      if (picture?.kind === 3) pictures.front ??= picture.data;
      else if (picture?.kind === 0) pictures.other ??= picture.data;
    }
  }
  // Some apps call the only picture there is "other". Any other kind isn't
  // the cover: there is one of the artist, and one of where it was recorded.
  found.cover = pictures.front ?? (pictures.count === 1 ? pictures.other : null);
  return songOf(found);
}

/// A number of four bytes with seven bits each, null where it isn't one.
function seven(b: Bytes, at: number): number | null {
  const [w, x, y, z] = [b[at], b[at + 1], b[at + 2], b[at + 3]];
  return z === undefined || (w | x | y | z) & 0x80 ? null : (w << 21) | (x << 14) | (y << 7) | z;
}

/// How long the note at `at` is in version 4. Some apps write all eight bits
/// of a byte, as in version 3: that counts where only so the next one follows.
function sizeIn4(notes: Bytes, at: number): number {
  const ends = (size: number) => {
    const next = at + 10 + size;
    return next === notes.length || (next < notes.length && (notes[next] === 0 || (next + 10 <= notes.length && named(notes, next, 4))));
  };
  const [right, wrong] = [seven(notes, at + 4), viewOf(notes).getUint32(at + 4)];
  if (right !== null && ends(right)) return right;
  need(ends(wrong));
  return wrong;
}

/// Whether a note's name of so many `letters` stands at `at`. Some apps write
/// one of version 2 in a later one, with nothing or a space as its last.
function named(b: Bytes, at: number, letters: number): boolean {
  for (let i = at; i < at + letters; i++) {
    if ((b[i] >= 0x41 && b[i] <= 0x5a) || (b[i] >= 0x30 && b[i] <= 0x39)) continue;
    if (i !== at + 3 || (b[i] !== 0 && b[i] !== 0x20)) return false;
  }
  return true;
}

/// What a note of version 3 or 4 holds, null for one packed or encrypted.
function bodyOf(notes: Bytes, from: number, end: number, version: number, all: boolean): Bytes | null {
  const how = notes[from - 1];
  if (version === 3) return how & 0xdf ? null : notes.subarray(from + (how & 0x20 ? 1 : 0), end);
  if (how & 0xbc) return null;
  const body = notes.subarray(from + (how & 0x40 ? 1 : 0) + (how & 1 ? 4 : 0), end);
  return how & 2 || all ? synchronised(body) : body;
}

/// `b` without the empty byte put after each 0xff in it, so that no player
/// took it for sound.
function synchronised(b: Bytes): Bytes {
  const out = new Uint8Array(b.length);
  let to = 0;
  for (let i = 0; i < b.length; i++) if (b[i] !== 0 || i === 0 || b[i - 1] !== 0xff) out[to++] = b[i];
  return out.subarray(0, to);
}

/// A note's words: how they are written, then they.
function wordsIn(body: Bytes): string {
  const words = body.subarray(1);
  if (body[0] === 0) return decode(words, "latin1");
  if (body[0] === 3) return decode(words, "utf-8");
  need(body[0] < 3);
  return decode(words, body[0] === 1 && !(words[0] === 0xfe && words[1] === 0xff) ? "utf-16le" : "utf-16be");
}

/// A picture and what it shows, after its type and before its description.
function pictureIn(body: Bytes, version: number): { kind: number; data: Bytes } | null {
  let at = version === 2 ? 4 : body.indexOf(0, 1) + 1;
  if (at === 0 || at >= body.length) return null;
  const kind = body[at++];
  if (body[0] === 0 || body[0] === 3) at = body.indexOf(0, at) + 1;
  else {
    while (at + 1 < body.length && (body[at] !== 0 || body[at + 1] !== 0)) at += 2;
    at = at + 1 < body.length ? at + 2 : 0;
  }
  return at === 0 ? null : { kind, data: body.subarray(at) };
}

/// Notes that say `song` and nothing else, in the version all players read.
export function id3Of({ title, artist, album, track, cover }: Song): Bytes[] {
  const note = (name: string, ...body: Bytes[]) => {
    const head = new Uint8Array(10);
    head.set(bytesOf(name));
    viewOf(head).setUint32(4, lengthOf(body));
    return [head, ...body];
  };
  const words = (name: string, text: string) => {
    const body = new Uint8Array(3 + 2 * text.length);
    body.set([1, 0xff, 0xfe]);
    for (let i = 0; i < text.length; i++) viewOf(body).setUint16(3 + 2 * i, text.charCodeAt(i), true);
    return note(name, body);
  };
  const notes = [
    ...words("TIT2", title),
    ...words("TPE1", artist),
    ...(album ? words("TALB", album) : []),
    ...(track ? note("TRCK", bytesOf(`\0${track}`)) : []),
    ...(cover ? note("APIC", bytesOf(`\0${cover.type}\0\x03\0`), cover.data) : []),
  ];
  const size = lengthOf(notes);
  return [new Uint8Array([0x49, 0x44, 0x33, 3, 0, 0, size >> 21, (size >> 14) & 127, (size >> 7) & 127, size & 127]), ...notes];
}

const lengthOf = (parts: Bytes[]) => parts.reduce((sum, p) => sum + p.length, 0);

// -- A FLAC's notes -----------------------------------------------------------------

const [WORDS, PICTURE] = [4, 6];

/// The song by the blocks before the sound of `b`, a FLAC.
export const songInFlac = (b: Bytes) => orNone(() => readFlac(b));

function readFlac(b: Bytes): Song | null {
  const found: Found = {};
  const pictures = { front: null as Bytes | null, other: null as Bytes | null, count: 0 };
  let words = false;
  for (let at = 4, n = 0, last = false; !last; n++) {
    need(n < MOST_ENTRIES && at + 4 <= b.length);
    last = (b[at] & 0x80) !== 0;
    const kind = b[at] & 0x7f;
    const from = at + 4;
    at = from + ((b[at + 1] << 16) | (b[at + 2] << 8) | b[at + 3]);
    need(at <= b.length);
    const body = b.subarray(from, at);
    if (kind === WORDS && !words) {
      words = true;
      wordsOfFlac(body, found);
    } else if (kind === PICTURE) {
      pictures.count++;
      // One that can't be read costs the song its cover alone.
      const picture = orNone(() => pictureOfFlac(body));
      if (picture?.kind === 3) pictures.front ??= picture.data;
      else if (picture?.kind === 0) pictures.other ??= picture.data;
    }
  }
  found.cover = pictures.front ?? (pictures.count === 1 ? pictures.other : null);
  return songOf(found);
}

function pictureOfFlac(body: Bytes): { kind: number; data: Bytes } {
  const v = viewOf(body);
  let to = 8 + v.getUint32(4);
  to += 4 + v.getUint32(to);
  // How large it is said to be, which the picture itself says too.
  to += 16;
  const size = v.getUint32(to);
  need(to + 4 + size <= body.length);
  return { kind: v.getUint32(0), data: body.subarray(to + 4, to + 4 + size) };
}

const KEYS = { TITLE: "title", ARTIST: "artist", ALBUM: "album", TRACKNUMBER: "track" } as const;

function wordsOfFlac(body: Bytes, found: Found) {
  const v = viewOf(body);
  let at = 4 + v.getUint32(0, true);
  const count = v.getUint32(at, true);
  need(count <= MOST_ENTRIES);
  at += 4;
  for (let i = 0; i < count; i++) {
    const from = at + 4;
    at = from + v.getUint32(at, true);
    need(at <= body.length);
    const key = decode(body.subarray(from, Math.min(from + 12, at)), "latin1").split("=", 1)[0];
    const kind = from + key.length < at ? KEYS[key.toUpperCase() as keyof typeof KEYS] : undefined;
    if (kind) found[kind] ??= decode(body.subarray(from + key.length + 1, at), "utf-8");
  }
}

/// Blocks that say `song` and nothing else, the last ones before the sound.
export function blocksOf({ title, artist, album, track, cover }: Song): Bytes[] {
  const words = [`TITLE=${title}`, `ARTIST=${artist}`, ...(album ? [`ALBUM=${album}`] : []), ...(track ? [`TRACKNUMBER=${track}`] : [])].map((w) => new TextEncoder().encode(w));
  const number = (n: number, little = false) => {
    const four = new Uint8Array(4);
    viewOf(four).setUint32(0, n, little);
    return four;
  };
  const block = (kind: number, last: boolean, ...body: Bytes[]) => {
    const head = number(lengthOf(body));
    head[0] = kind | (last ? 0x80 : 0);
    return [head, ...body];
  };
  // Nobody's name for the app that wrote it.
  const said = block(WORDS, !cover, number(0), number(words.length, true), ...words.flatMap((w) => [number(w.length, true), w]));
  if (!cover) return said;
  const about = [number(3), number(cover.type.length), bytesOf(cover.type), number(0), number(cover.width), number(cover.height), number(cover.depth), number(cover.colours)];
  return [...said, ...block(PICTURE, true, ...about, number(cover.data.length), cover.data)];
}

// -- The cover ----------------------------------------------------------------------

/// A picture that goes with a song, of only what it is drawn from, or null
/// for what isn't one. Stricter than a photo is cleaned (photo.ts): each part
/// is as long as it has to be, and a colour profile, which can hold words,
/// goes as well.
export function coverOf(b: Bytes): Cover | null {
  if (b.length > MOST_COVER) return null;
  return orNone(() => (says(b, 0, "\xff\xd8\xff") ? jpegCover(b) : says(b, 0, "\x89PNG\r\n\x1a\n") ? pngCover(b) : null));
}

function joined(parts: Bytes[]): Bytes {
  const all = new Uint8Array(lengthOf(parts));
  let at = 0;
  for (const part of parts) {
    all.set(part, at);
    at += part.length;
  }
  return all;
}

/// What is drawn can't take more than this: noise takes less.
const mostDrawn = (width: number, height: number, depth: number) => Math.ceil((width + 16) * (height + 16) * (depth / 8) * 1.5) + 4096;

function jpegCover(b: Bytes): Cover {
  const v = viewOf(b);
  const kept: Bytes[] = [b.subarray(0, 2)];
  let frame: Pick<Cover, "width" | "height" | "depth"> | null = null;
  /// Tables of how coarse it is: there is room for four.
  let coarse = 0;
  let drawn = 0;
  /// What it takes to say how it is drawn.
  let said = 0;
  const say = (part: Bytes) => {
    said += part.length;
    need(said <= MOST_TABLES);
    keep(kept, part);
  };
  for (let at = 2; at < b.length; ) {
    need(b[at] === 0xff);
    const marker = b[at + 1];
    if (marker === 0xff) {
      at++;
      continue;
    }
    // Its end, or that of one cut short.
    if (marker === 0xd9 || marker === undefined) break;
    need(marker >= 0xc0 && (marker < 0xd0 || marker > 0xd8));
    const end = at + 2 + v.getUint16(at + 2);
    need(end >= at + 4 && end <= b.length);
    const part = b.subarray(at, end);
    at = end;
    if (marker === 0xc0 || marker === 0xc1 || marker === 0xc2) {
      need(!frame && part[9] >= 1 && part[9] <= 4 && part.length === 10 + 3 * part[9]);
      frame = { width: v.getUint16(end - part.length + 7), height: v.getUint16(end - part.length + 5), depth: 8 * part[9] };
      need(frame.width > 0 && frame.height > 0);
      keep(kept, part);
    } else if (marker === 0xc4 || marker === 0xdb) {
      let to = 4;
      while (to < part.length) {
        // Which of the four it is, and of which kind.
        need((part[to] & 0xec) === 0);
        if (marker === 0xdb) {
          need(++coarse <= 4);
          to += part[to] >> 4 ? 129 : 65;
        }
        else {
          const codes = part.subarray(to + 1, to + 17).reduce((sum, n) => sum + n, 0);
          need(codes <= 256);
          to += 17 + codes;
        }
      }
      need(to === part.length);
      say(part);
    } else if (marker === 0xdd) {
      need(part.length === 6);
      say(part);
    } else if (marker === 0xee && says(part, 4, "Adobe") && part.length === 16) {
      // Which of its colours is which; not the version of who wrote it.
      const adobe = part.slice();
      adobe.fill(0, 9, 15);
      adobe[10] = 100;
      say(adobe);
    } else if (marker === 0xda) {
      need(!!frame && part.length === 8 + 2 * part[4]);
      say(part);
      while (at < b.length && !(b[at] === 0xff && b[at + 1] !== 0 && !(b[at + 1] >= 0xd0 && b[at + 1] <= 0xd7))) at++;
      drawn += at - end;
      need(at > end && drawn <= mostDrawn(frame.width, frame.height, frame.depth));
      keep(kept, b.subarray(end, at));
    } else need(marker >= 0xe0);
  }
  need(!!frame && drawn > 0);
  return { type: "image/jpeg", ...frame, colours: 0, data: joined([...kept, new Uint8Array([0xff, 0xd9])]) };
}

/// How many numbers a pixel has, by its kind of colour.
const PNG_CHANNELS: Record<number, number> = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 };

function pngCover(b: Bytes): Cover {
  const v = viewOf(b);
  const kept: Bytes[] = [b.subarray(0, 8)];
  const [width, height, bits, channels] = [v.getUint32(16), v.getUint32(20), b[24], PNG_CHANNELS[b[25]]];
  need(says(b, 12, "IHDR") && v.getUint32(8) === 13 && width > 0 && height > 0 && width <= 20_000 && height <= 20_000 && bits <= 16 && channels > 0 && b[26] === 0 && b[27] === 0 && b[28] <= 1);
  const lengths: Record<string, (n: number) => boolean> = {
    IHDR: (n) => n === 13,
    PLTE: (n) => n > 0 && n <= 768 && n % 3 === 0,
    tRNS: (n) => n > 0 && n <= 256,
    gAMA: (n) => n === 4,
    sRGB: (n) => n === 1,
    IDAT: (n) => n > 0 && (drawn += n) <= mostDrawn(width, height, bits * channels),
  };
  let drawn = 0;
  let colours = 0;
  const seen = new Set<string>();
  for (let at = 8; ; ) {
    const kind = String.fromCharCode(...b.subarray(at + 4, at + 8));
    const end = at + 12 + v.getUint32(at);
    need(end <= b.length);
    if (kind === "IEND") break;
    if (kind in lengths) {
      need(lengths[kind](end - at - 12) && (kind === "IDAT" || !seen.has(kind)));
      seen.add(kind);
      if (kind === "PLTE" && b[25] === 3) colours = (end - at - 12) / 3;
      // With a sum of its own: the one it had can be anything.
      keep(kept, pngPart(kind, b.subarray(at + 8, end - 4)));
    }
    at = end;
  }
  need(drawn > 0);
  return { type: "image/png", width, height, depth: bits * channels, colours, data: joined([...kept, pngPart("IEND", new Uint8Array())]) };
}
