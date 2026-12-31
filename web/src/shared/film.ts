// Films say where and when they were taken and with what, in notes and in
// tracks of their own beside the picture and the sound. All of that is
// written over where it stands, so nothing the film is played from moves or
// is compressed anew.

import { ascii, type Box, boxes, boxesAndRest, type Bytes, bytesOf, clearName, clearTimes, Damaged, MOST_NUMBERS, need, overwriteBetween, viewOf } from "./bytes";
import { clearCoder, onlyColoursOf } from "./profile";
import { emptyFlac, emptyNotesOf } from "./sound";

// -- MP4 and MOV, also with sound alone ---------------------------------------------

const TOP_KEPT = ["ftyp", "styp", "moov", "moof", "mdat", "sidx", "ssix", "mfra", "wide"];
const MOOV_KEPT = ["mvhd", "trak", "mvex", "iods"];
const TRAK_KEPT = ["tkhd", "edts", "mdia", "tref", "tapt", "load", "txas"];
const NOTES = ["udta", "meta", "uuid"];
/// Pictures and sound. Places, a camera's movements and the time of day stand
/// in tracks of other kinds, some drones' among the words to read along.
const PLAYED = ["vide", "soun", "auxv", "pict"];

export function mp4(b: Bytes): Bytes[] {
  const tops: Box[] = [];
  try {
    for (const top of boxes(b, 0, b.length)) tops.push(top);
  } catch (e) {
    if (!(e instanceof Damaged)) throw e;
    // What a maker put after the film isn't in a box: it is cut off. A film
    // that is itself cut short isn't.
    const at = tops.at(-1)?.end ?? 0;
    need(!TOP_KEPT.includes(ascii(b, at + 4, 4)));
  }
  need(tops.length > 0);
  const kept = b.subarray(0, tops.at(-1)!.end);
  const films = tops.filter((t) => t.kind === "moov");
  need(films.length === 1);
  const pieces = tops.some((t) => t.kind === "moof");
  const tracks: Track[] = [];
  const left = new Set<number>();
  for (const part of boxes(kept, films[0].from, films[0].end)) {
    // Packed, it can't be read here.
    need(part.kind !== "cmov");
    if (!MOOV_KEPT.includes(part.kind)) empty(kept, part);
    else if (part.kind === "mvhd") clearTimes(kept, part);
    else if (part.kind === "trak") {
      const track = trackOf(kept, part);
      tracks.push(track);
      if (track.played) continue;
      left.add(track.id);
    }
  }
  need(tracks.some((t) => t.played));
  // Where a film comes in pieces, those of one track aren't looked for.
  need(!pieces || left.size === 0);
  // All tracks together, as all are held at once.
  let many = 0;
  const chunks = tracks.map((t) => {
    const of = chunksOf(kept, t, MOST_NUMBERS - many);
    many += of.length;
    return of;
  });
  const starts = [...new Set(chunks.flatMap((c) => c.map(([from]) => from)))].sort((x, y) => x - y);
  const played = pieces ? inPieces(kept, films[0], tops, tracks, MOST_NUMBERS - many) : [];
  const rooms = tops.filter((t) => t.kind === "mdat");
  let searched = 0;
  let read = 0;
  tracks.forEach((track, i) => {
    if (!track.played) return;
    if (!track.one.sure) searched += rooms.length * chunks[i].length;
    need(searched <= 100 * MOST_NUMBERS);
    for (const [from, to] of chunks[i]) {
      need(to <= kept.length);
      played.push([from, to]);
      if (track.one.sure) continue;
      // Up to what follows there may be more of it, or what no table names,
      // such as a car camera's places: which of them can't be told.
      const room = rooms.find((t) => t.from <= from && from < t.end);
      need(!!room);
      const next = Math.min(after(starts, from) ?? room.end, room.end);
      // Each is looked at once, unless many are said to lie in one place.
      read += Math.max(next - to, 0);
      need(read <= kept.length && kept.subarray(to, next).every((n) => n === 0));
    }
  });
  overwriteBetween(kept, rooms, played);
  for (const track of tracks) {
    if (track.played) cleanTrack(kept, track.box, left);
    else empty(kept, track.box);
  }
  for (const top of tops) {
    if (top.kind === "moof") emptyNotes(kept, top);
    else if (!TOP_KEPT.includes(top.kind)) empty(kept, top);
  }
  return [kept];
}

/// Where in the file the samples lie of a film that comes in pieces, each with
/// a head of its own that says so. Every piece's tracks are among `tracks`.
function inPieces(b: Uint8Array, film: Box, tops: Box[], tracks: Track[], most: number): [number, number][] {
  const v = viewOf(b);
  const flagsOf = (box: Box) => v.getUint32(box.from) & 0xffffff;
  // What a track's samples weigh where neither they nor their piece say.
  const usual = new Map<number, number>();
  const more = inside(b, film, "mvex");
  for (const part of more ? boxes(b, more.from, more.end) : []) {
    if (part.kind !== "trex") continue;
    need(part.from + 24 <= part.end);
    usual.set(v.getUint32(part.from + 4), v.getUint32(part.from + 16));
  }
  const out: [number, number][] = [];
  let samples = 0;
  for (const piece of tops) {
    if (piece.kind !== "moof") continue;
    // Where nothing says from where a track's samples are counted, it is from
    // the piece's start, or from where those of the track before end.
    let last = piece.at;
    for (const run of boxes(b, piece.from, piece.end)) {
      if (run.kind !== "traf") continue;
      const head = within(b, run, "tfhd");
      const flags = flagsOf(head);
      let at = head.from + 8;
      need(at <= head.end);
      const id = v.getUint32(head.from + 4);
      need(tracks.some((t) => t.id === id));
      let base = flags & 0x020000 ? piece.at : last;
      let each = usual.get(id) ?? 0;
      const next = (bytes: number) => {
        at += bytes;
        need(at <= head.end);
        return at - bytes;
      };
      if (flags & 1) base = Number(v.getBigUint64(next(8)));
      if (flags & 2) next(4);
      if (flags & 8) next(4);
      if (flags & 16) each = v.getUint32(next(4));
      let start = base;
      for (const list of boxes(b, run.from, run.end)) {
        if (list.kind !== "trun") continue;
        const has = flagsOf(list);
        need(list.from + 8 + (has & 1 ? 4 : 0) + (has & 4 ? 4 : 0) <= list.end);
        const count = v.getUint32(list.from + 4);
        samples += count;
        need(samples <= most);
        if (has & 1) start = base + v.getInt32(list.from + 8);
        const fields = [0x100, 0x200, 0x400, 0x800].filter((f) => has & f);
        let sizes = list.from + 8 + (has & 1 ? 4 : 0) + (has & 4 ? 4 : 0);
        need(sizes + count * fields.length * 4 <= list.end);
        sizes += fields.indexOf(0x200) * 4;
        let end = start;
        if (has & 0x200) for (let i = 0; i < count; i++) end += v.getUint32(sizes + i * fields.length * 4);
        else end += count * each;
        need(start >= 0 && end <= b.length);
        out.push([start, end]);
        start = end;
      }
      last = start;
    }
  }
  return out;
}

/// The first of `starts`, in order, past `at`.
function after(starts: number[], at: number): number | undefined {
  let [low, high] = [0, starts.length];
  while (low < high) {
    const mid = (low + high) >> 1;
    if (starts[mid] > at) high = mid;
    else low = mid + 1;
  }
  return starts[low];
}

interface Track {
  box: Box;
  id: number;
  played: boolean;
  /// The bytes of each sample, where all have as many; 0 where they are given
  /// one by one. Old sound can say 1 whatever it is: not `sure`, then.
  one: { bytes: number; sure: boolean };
  /// How they lie in the file.
  table: Box[];
}

const inside = (b: Uint8Array, box: Box, kind: string) => [...boxes(b, box.from, box.end)].find((p) => p.kind === kind);
function within(b: Uint8Array, box: Box, kind: string): Box {
  const found = inside(b, box, kind);
  need(!!found);
  return found;
}

function trackOf(b: Uint8Array, box: Box): Track {
  const v = viewOf(b);
  const head = within(b, box, "tkhd");
  const media = within(b, box, "mdia");
  const kind = ascii(b, within(b, media, "hdlr").from + 8, 4);
  const table = [...(() => {
    const tables = within(b, within(b, media, "minf"), "stbl");
    return boxes(b, tables.from, tables.end);
  })()];
  const sizes = table.find((t) => t.kind === "stsz");
  return {
    box,
    id: v.getUint32(head.from + (b[head.from] === 1 ? 20 : 12)),
    played: PLAYED.includes(kind),
    one: sizes ? sizeOfEach(b, kind, table, v.getUint32(sizes.from + 4)) : { bytes: 0, sure: true },
    table,
  };
}

/// Bytes for one sample of sound that isn't compressed; 0 is as it says itself.
const PLAIN: Record<string, number> = { "raw ": 0, "NONE": 0, twos: 0, sowt: 0, lpcm: 0, ulaw: 1, alaw: 1, in24: 3, in32: 4, fl32: 4, fl64: 8 };

/// Compressed sound of old that may say any size for all its samples and mean
/// another: without the true one, where it ends can't be told.
const PACKED = ["ima4", "MAC3", "MAC6"];

function sizeOfEach(b: Uint8Array, kind: string, table: Box[], given: number): Track["one"] {
  const described = table.find((t) => t.kind === "stsd");
  if (given === 0 || kind !== "soun" || !described) return { bytes: given, sure: true };
  const v = viewOf(b);
  const [entry] = boxes(b, described.from + 8, described.end);
  need(!!entry && entry.end - entry.from >= 28);
  const version = v.getUint16(entry.from + 8);
  if (version === 1 && given === 1 && entry.end - entry.from >= 44) {
    const [samples, bytes] = [v.getUint32(entry.from + 28), v.getUint32(entry.from + 36)];
    if (samples > 0 && bytes > 0) return { bytes: bytes / samples, sure: bytes === samples };
  }
  need(!PACKED.includes(entry.kind));
  const plain = PLAIN[entry.kind];
  // Compressed, it can take less than the 1 said, and what stands after it
  // would pass for sound.
  need(given > 1 || (plain !== undefined && version !== 2));
  if (plain === undefined || version === 2) return { bytes: given, sure: true };
  const bytes = v.getUint16(entry.from + 16) * (plain || Math.ceil(v.getUint16(entry.from + 18) / 8));
  return { bytes: Math.max(given, bytes), sure: given === bytes };
}

/// Where in the file each run of a track's samples lies.
function chunksOf(b: Uint8Array, { table, one }: Track, most: number): [number, number][] {
  const v = viewOf(b);
  const of = (kind: string) => table.find((t) => t.kind === kind);
  const [runs, places, far, sizes, small] = [of("stsc"), of("stco"), of("co64"), of("stsz"), of("stz2")];
  const placed = places ?? far;
  need(!!runs && !!placed && (!!sizes || !!small));
  const count = v.getUint32(placed.from + 4);
  const step = places ? 4 : 8;
  need(placed.from + 8 + count * step <= placed.end && count <= most);
  const samples = v.getUint32((sizes ?? small)!.from + 8);
  const bits = small ? b[small.from + 7] : 32;
  const from = (sizes ?? small)!.from + 12;
  need(one.bytes > 0 || ([4, 8, 16, 32].includes(bits) && from + Math.ceil((samples * bits) / 8) <= (sizes ?? small)!.end));
  const sizeOf = (i: number) => {
    if (bits === 32) return v.getUint32(from + i * 4);
    if (bits === 16) return v.getUint16(from + i * 2);
    if (bits === 8) return b[from + i];
    return i & 1 ? b[from + (i >> 1)] & 15 : b[from + (i >> 1)] >> 4;
  };
  const kinds = v.getUint32(runs.from + 4);
  need(runs.from + 8 + kinds * 12 <= runs.end && (count === 0 || kinds > 0));
  const out: [number, number][] = [];
  let sample = 0;
  for (let chunk = 0, run = 0; chunk < count; chunk++) {
    while (run + 1 < kinds && v.getUint32(runs.from + 8 + (run + 1) * 12) <= chunk + 1) run++;
    const holds = Math.min(v.getUint32(runs.from + 12 + run * 12), samples - sample);
    const at = placed.from + 8 + chunk * step;
    const start = step === 4 ? v.getUint32(at) : Number(v.getBigUint64(at));
    let length = 0;
    if (one.bytes > 0) length = Math.ceil(holds * one.bytes);
    else for (let i = 0; i < holds; i++) length += sizeOf(sample + i);
    sample += holds;
    out.push([start, start + length]);
  }
  // Samples no place is given for: the tables don't fit each other.
  need(sample === samples);
  return out;
}

/// Where in the file the frames lie of a picture that moves, whose film `film`
/// (a `moov`) is: those of its pictures and sound. A track that names none
/// has none.
export function framesOf(b: Uint8Array, film: Box): [number, number][] {
  const v = viewOf(b);
  const find = (box: Box | undefined, kind: string) => box && [...boxesAndRest(b, box.from, box.end)].find((p) => p.kind === kind);
  const out: [number, number][] = [];
  for (const track of boxesAndRest(b, film.from, film.end)) {
    if (track.kind !== "trak") continue;
    const media = find(track, "mdia");
    const head = find(media, "hdlr");
    const tables = find(find(media, "minf"), "stbl");
    const kind = head ? ascii(b, head.from + 8, 4) : "pict";
    if (!tables || !PLAYED.includes(kind)) continue;
    const table = [...boxesAndRest(b, tables.from, tables.end)];
    if (!table.some((t) => t.kind === "stco" || t.kind === "co64")) continue;
    const sizes = table.find((t) => t.kind === "stsz");
    const one = sizes ? sizeOfEach(b, kind, table, v.getUint32(sizes.from + 4)) : { bytes: 0, sure: true };
    need(one.sure);
    const frames = chunksOf(b, { box: track, id: 0, played: true, one, table }, MOST_NUMBERS - out.length);
    need(frames.every(([, to]) => to <= b.length));
    for (const each of frames) out.push(each);
  }
  return out;
}

function cleanTrack(b: Bytes, track: Box, left: Set<number>) {
  const v = viewOf(b);
  for (const part of boxes(b, track.from, track.end)) {
    if (!TRAK_KEPT.includes(part.kind)) empty(b, part);
    else if (part.kind === "tkhd") clearTimes(b, part);
    else if (part.kind === "tref") {
      // It no longer names a track that is gone.
      for (const ref of boxes(b, part.from, part.end)) {
        const ids = Array.from({ length: (ref.end - ref.from) >> 2 }, (_, i) => v.getUint32(ref.from + i * 4));
        if (ids.some((id) => left.has(id))) empty(b, ref);
      }
    }
  }
  const media = within(b, track, "mdia");
  for (const part of boxes(b, media.from, media.end)) {
    if (part.kind === "mdhd") clearTimes(b, part);
    else if (part.kind === "hdlr") clearName(b, part);
    else if (NOTES.includes(part.kind)) empty(b, part);
  }
  const how = within(b, media, "minf");
  for (const part of boxes(b, how.from, how.end)) if (part.kind === "hdlr") clearName(b, part);
  const tables = within(b, how, "stbl");
  for (const part of boxes(b, tables.from, tables.end)) {
    if (NOTES.includes(part.kind)) empty(b, part);
    if (part.kind !== "stsd") continue;
    const film = ascii(b, within(b, media, "hdlr").from + 8, 4) !== "soun";
    for (const entry of boxes(b, part.from + 8, part.end)) {
      // Whose coder made it.
      if (entry.end - entry.from >= 16) b.fill(0, entry.from + 12, entry.from + 16);
      if (entry.kind === "fLaC") for (const part of boxes(b, entry.from + 28, entry.end)) if (part.kind === "dfLa") emptyFlac(b, part.from + 4, part.end);
      if (film && entry.end - entry.from >= 78) {
        clearCoder(b, entry);
        onlyColoursOf(b, entry);
      }
    }
  }
}

/// `box` becomes empty room.
function empty(b: Uint8Array, box: Box) {
  b.set(bytesOf("free"), box.at + 4);
  b.fill(0, box.from, box.end);
}

function emptyNotes(b: Uint8Array, box: Box) {
  for (const part of boxes(b, box.from, box.end)) {
    if (NOTES.includes(part.kind)) empty(b, part);
    else if (part.kind === "traf") emptyNotes(b, part);
  }
}

// -- WebM and Matroska --------------------------------------------------------------

const HEAD = 0x1a45dfa3;
const [SEGMENT, CLUSTER, INFO, TRACKS, TAGS, ATTACHED, VOID] = [0x18538067, 0x1f43b675, 0x1549a966, 0x1654ae6b, 0x1254c367, 0x1941a469, 0xec];
/// A sum of what stands beside it, which no longer holds.
const SUM = 0xbf;
const CHAPTERS = 0x1043a770;
/// What stands in a segment: the above, where to find what, places to jump to.
const IN_SEGMENT = [CLUSTER, INFO, TRACKS, TAGS, ATTACHED, CHAPTERS, 0x114d9b74, 0x1c53bb6b];
/// What a cluster is played from.
const IN_CLUSTER = [0xe7, 0xa7, 0xab, 0xa3, 0xa0, 0xaf, 0x5854];
/// A frame with more said of it: the frame, how long it stays, what it is
/// drawn from, what goes with it (what shows through), what is cut off it.
const GROUP = 0xa0;
const IN_GROUP = [0xa1, 0x9b, 0xfa, 0xfb, 0x75a1, 0xa4, 0x75a2, 0x8e];
/// A title, a time, names of files, numbers that tell this film from others.
const INFO_NOTES = [0x7ba9, 0x4461, 0x7384, 0x3c83ab, 0x3e83bb, 0x73a4, 0x3cb923, 0x3eb923, 0x4444, 0x6924];
/// The apps that wrote it, which must be there.
const INFO_APPS = [0x4d80, 0x5741];
/// A track's name, its coder's and what is attached to it.
const TRACK_NOTES = [0x536e, 0x258688, 0x7446];
const [TRACK, TRACK_KIND, CODER_START] = [0xae, 0x83, 0x63a2];

interface Element {
  id: number;
  at: number;
  from: number;
  /// Not known for one written as it came.
  end: number | null;
}

function elementAt(b: Uint8Array, at: number): Element {
  const width = Math.clz32(b[at]) - 23;
  need(b[at] > 0 && width <= 4 && at + width < b.length);
  let id = 0;
  for (let i = 0; i < width; i++) id = id * 256 + b[at + i];
  const from = at + width;
  const wide = Math.clz32(b[from]) - 23;
  need(b[from] > 0 && from + wide <= b.length);
  let size = b[from] & (0xff >> wide);
  let open = size === 0xff >> wide;
  for (let i = 1; i < wide; i++) {
    size = size * 256 + b[from + i];
    open &&= b[from + i] === 0xff;
  }
  return { id, at, from: from + wide, end: open ? null : from + wide + size };
}

function* elements(b: Uint8Array, from: number, end: number): Generator<Element & { end: number }> {
  for (let at = from; at < end; ) {
    const e = elementAt(b, at);
    need(e.end !== null && e.end <= end);
    yield { ...e, end: e.end };
    at = e.end;
  }
}

export function matroska(b: Bytes): Bytes[] {
  const head = elementAt(b, 0);
  need(head.end !== null && head.end < b.length);
  const segment = elementAt(b, head.end);
  need(segment.id === SEGMENT);
  const end = Math.min(segment.end ?? b.length, b.length);
  let played = false;
  let at = segment.from;
  while (at < end) {
    const e = elementAt(b, at);
    if (e.id === CLUSTER) {
      played = true;
      at = cleanCluster(b, e.from, e.end === null ? end : Math.min(e.end, end), e.end === null);
      continue;
    }
    need(e.end !== null && e.end <= end && e.id !== HEAD);
    if (e.id === INFO) {
      for (const part of elements(b, e.from, e.end)) {
        if (INFO_NOTES.includes(part.id) || part.id === SUM) toVoid(b, part.at, part.end);
        else if (INFO_APPS.includes(part.id)) b.fill(0x20, part.from, part.end);
        else if (part.id === VOID) b.fill(0, part.from, part.end);
      }
    } else if (e.id === TRACKS) {
      for (const track of elements(b, e.from, e.end)) {
        if (track.id !== TRACK) {
          toVoid(b, track.at, track.end);
          continue;
        }
        for (const part of elements(b, track.from, track.end)) {
          // Film or sound. Words to read along can be places, and lie among
          // the others.
          if (part.id === TRACK_KIND) need([1, 2, 3].includes(b[part.end - 1]));
          if (part.id === CODER_START) emptyNotesOf(b, part.from, part.end);
          if (part.id === VOID || TRACK_NOTES.includes(part.id) || part.id === SUM) toVoid(b, part.at, part.end);
        }
      }
    } else if ([TAGS, ATTACHED, CHAPTERS].includes(e.id) || !IN_SEGMENT.includes(e.id)) toVoid(b, e.at, e.end);
    at = e.end;
  }
  need(played);
  // Another film joined to this one would be lost.
  for (let next = b.indexOf(0x1a, end); next >= 0; next = b.indexOf(0x1a, next + 1)) need(ascii(b, next, 4) !== "\x1a\x45\xdf\xa3");
  return [b.subarray(0, end)];
}

/// Answers where it ends: for an `open` one, where the next part starts.
function cleanCluster(b: Uint8Array, from: number, end: number, open: boolean): number {
  for (let at = from; at < end; ) {
    const e = elementAt(b, at);
    if (open && IN_SEGMENT.includes(e.id)) return at;
    need(e.end !== null && e.id !== HEAD);
    if (!IN_CLUSTER.includes(e.id)) toVoid(b, at, Math.min(e.end, end));
    else if (e.id === GROUP) cleanGroup(b, e.from, Math.min(e.end, end), e.end > end);
    // The last one may be cut short, as the recording ended.
    at = e.end;
  }
  return end;
}

/// `cut`: the recording ended within it.
function cleanGroup(b: Uint8Array, from: number, end: number, cut: boolean) {
  for (let at = from; at < end; ) {
    const e = elementAt(b, at);
    need(e.end !== null && (cut || e.end <= end));
    if (!IN_GROUP.includes(e.id)) toVoid(b, at, Math.min(e.end, end));
    at = e.end;
  }
}

/// What stands from `at` to `end` becomes empty room.
function toVoid(b: Uint8Array, at: number, end: number) {
  const size = end - at;
  b.fill(0, at, end);
  b[at] = VOID;
  if (size < 129) b[at + 1] = 0x80 | (size - 2);
  else {
    b[at + 1] = 0x01;
    // Seven bytes, of which files here need the last six.
    for (let i = 0, rest = size - 9; i < 6; i++, rest = Math.floor(rest / 256)) b[at + 8 - i] = rest % 256;
  }
}
