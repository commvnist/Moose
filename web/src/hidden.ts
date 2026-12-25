// What a file says besides what it shows or plays: found by its first bytes
// and, before it is sent, taken out where Moose can. The person chooses that
// for each message.

import { ascii, type Bytes, Damaged, viewOf } from "./bytes";
import { matroska, mp4 } from "./film";
import { gif, HEIF_BRAND, heif, JXL, jpeg, jxl, png, tiff, webp } from "./photo";
import { isRecording } from "./song";
import { ogg, flac, tagged, wav } from "./sound";

/// The largest file cleaned here, in bytes.
const MOST = 512 * 1024 * 1024;
/// What tells the kind of a file is within its first bytes.
const START = 1024;

/// A file's hidden data can't be taken out.
export class Uncleanable extends Error {}

export interface Cleaner {
  sort: "photo" | "video" | "recording";
  /// What its name can end in; the first where it ends in none of them.
  ends: string[];
  /// With `songs`, an MP3 or a FLAC keeps its title, artist, album, number and cover.
  clean: (b: Bytes, songs: boolean) => Bytes[];
}
/// What is hidden in a file that stays there: who wrote it, or anything a
/// camera notes.
export type Stays = "author" | "camera";

const RAW = "3fr arw cr2 cr3 crw dcr dng erf gpr iiq kdc mos mrw nef nrw orf pef raf rw2 rwl sr2 srf srw x3f".split(" ");
/// Of these a browser may not know that they are pictures, films or sound.
const OTHERS = "mts m2ts m2t ts avi wmv asf wma flv mpg mpeg vob dv amr caf aif aiff ape wv mka mxf psd jp2".split(" ");
const WRITTEN = "pdf doc docx docm dot dotx dotm xls xlsx xlsm xlsb xlt xltx xltm ppt pptx pptm pps ppsx ppsm pot potx potm odt ods odp odg rtf pages numbers key epub".split(" ");

const endOf = (name: string) => /\.([a-z0-9]+)$/i.exec(name)?.[1].toLowerCase() ?? "";

/// How `file` is cleaned, what stays in it, or null where nothing of the kind
/// is known of it.
export async function lookInto(file: File): Promise<Cleaner | Stays | null> {
  const start = new Uint8Array(await file.slice(0, START).arrayBuffer());
  const end = endOf(file.name);
  if (RAW.includes(end)) return "camera";
  const cleaner = cleanerOf(start, file, end);
  if (cleaner) return cleaner;
  if (WRITTEN.includes(end) || ascii(start, 0, 5) === "%PDF-") return "author";
  return /^(image|video|audio)\//.test(file.type) && !/svg/.test(file.type) || OTHERS.includes(end) ? "camera" : null;
}

const of = (sort: Cleaner["sort"], ends: string, clean: Cleaner["clean"]): Cleaner => ({ sort, ends: ends.split(" "), clean });

function cleanerOf(start: Uint8Array, { type }: File, end: string): Cleaner | "camera" | null {
  const starts = (what: string, at = 0) => ascii(start, at, what.length) === what;
  if (start[0] === 0xff && start[1] === 0xd8 && start[2] === 0xff) return of("photo", "jpg jpeg jpe jfif", jpeg);
  if (starts("\x89PNG\r\n\x1a\n")) return of("photo", "png apng", png);
  if (starts("GIF87a") || starts("GIF89a")) return of("photo", "gif", gif);
  if (starts("RIFF") && starts("WEBP", 8)) return of("photo", "webp", webp);
  if (starts(JXL)) return of("photo", "jxl", jxl);
  // A bare one holds nothing but its picture; only its name says more.
  if (starts("\xff\x0a")) return of("photo", "jxl", (b) => [b]);
  if (starts("II*\0") || starts("MM\0*")) return starts("CR", 8) || isDng(start) ? "camera" : of("photo", "tif tiff", tiff);
  if (starts("ftyp", 4)) {
    if (starts("crx ", 8)) return "camera";
    // Its own brand, a version, and the others it can be read as.
    const last = Math.min(start.length, viewOf(start).getUint32(0));
    for (let at = 8; at + 4 <= last; at += 4)
      if (at !== 12 && HEIF_BRAND.test(ascii(start, at, 4))) return of("photo", /avi[fs]/.test(ascii(start, 8, 4)) ? "avif heic heif" : "heic heif hif avif", heif);
    const sound = /^M4[AB] $/.test(ascii(start, 8, 4)) || type.startsWith("audio/");
    return sound ? of("recording", "m4a m4b aac mp4 3gp", mp4) : of("video", "mp4 mov m4v 3gp 3g2 qt", mp4);
  }
  // Films from before a file said its kind.
  if ((type === "video/quicktime" || end === "mov") && ["moov", "mdat", "wide", "free", "skip"].includes(ascii(start, 4, 4))) return of("video", "mov qt", mp4);
  if (starts("\x1a\x45\xdf\xa3")) return type.startsWith("audio/") ? of("recording", "webm weba mka", matroska) : of("video", "webm mkv", matroska);
  if (starts("RIFF") && starts("WAVE", 8)) return of("recording", "wav", wav);
  if (starts("fLaC")) return of("recording", "flac", flac);
  if (starts("OggS")) return type.startsWith("video/") || end === "ogv" ? of("video", "ogv ogg", ogg) : of("recording", "ogg oga opus", ogg);
  const sound = type.startsWith("audio/") || end === "mp3" || end === "aac";
  if (starts("ID3") || (sound && start[0] === 0xff && (start[1] & 0xe0) === 0xe0)) return of("recording", "mp3 aac flac", tagged);
  return null;
}

/// A camera's raw picture in a TIFF.
function isDng(start: Uint8Array): boolean {
  const v = viewOf(start);
  const little = start[0] === 0x49;
  if (start.length < 8) return false;
  const at = v.getUint32(4, little);
  for (let e = at + 2; e + 12 <= start.length && e < at + 2 + 12 * v.getUint16(at, little); e += 12) if (v.getUint16(e, little) === 50706) return true;
  return false;
}

/// `file` without its hidden data, called `name`; with `songs`, a song keeps
/// what it is known by, and something somebody recorded doesn't.
export async function withoutHidden(file: File, { clean }: Cleaner, name: string, songs = false): Promise<File> {
  if (file.size > MOST) throw new Uncleanable();
  try {
    return new File(clean(new Uint8Array(await file.arrayBuffer()), songs && !isRecording(file.name)), name, { type: file.type });
  } catch (e) {
    if (e instanceof Damaged || e instanceof RangeError) throw new Uncleanable();
    throw e;
  }
}

/// Whether `file`, which was cleaned, kept what a song is known by.
export async function isSong(file: File): Promise<boolean> {
  const start = new Uint8Array(await file.slice(0, 5).arrayBuffer());
  return ascii(start, 0, 3) === "ID3" || (ascii(start, 0, 4) === "fLaC" && (start[4] & 0x80) === 0);
}

/// What a camera's `file` that can't be cleaned is, for its name.
export function cameraKind(file: File): Pick<Cleaner, "sort" | "ends"> {
  const end = endOf(file.name);
  const sort = RAW.includes(end) || file.type.startsWith("image/") || /^(jp2|psd)$/.test(end)
    ? "photo"
    : file.type.startsWith("audio/") || /^(amr|caf|aif|aiff|ape|wv|mka)$/.test(end)
      ? "recording"
      : "video";
  return { sort, ends: end ? [end] : [] };
}

/// A name that says only what `file` is, unlike all `taken`. Cameras and apps
/// put the time into names, or the street a voice memo was made in; music, by
/// the kinds of file that is mostly in, keeps its own.
export function plainName(file: File, { sort, ends }: Pick<Cleaner, "sort" | "ends">, taken: string[]): string {
  const end = ends.includes(endOf(file.name)) ? endOf(file.name) : (ends[0] ?? "");
  if (sort === "recording" && /^(mp3|flac)$/.test(end) && !/\d{4}|record|voice|memo/i.test(file.name) && !isRecording(file.name)) return file.name;
  for (let n = 1; ; n++) {
    const name = `${sort}${n > 1 ? `-${n}` : ""}${end && `.${end}`}`;
    if (!taken.includes(name)) return name;
  }
}
