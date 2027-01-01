// What a song keeps of its notes (src/song.ts), judged by every byte that is
// left. All files are made here.

import { test, expect } from "@playwright/test";
import { deflateSync } from "node:zlib";
import { isSong, lookInto, Uncleanable, withoutHidden } from "../src/shared/hidden";
import { watchConsole } from "./console";

watchConsole();

const SECRET = "GPS 52.3702N 4.8952E";
const text = (s: string) => Buffer.from(s, "latin1");
const wide = (s: string) => Buffer.from(s, "utf16le");
const u32 = (n: number) => Buffer.from([n >>> 24, (n >> 16) & 255, (n >> 8) & 255, n & 255]);
const le32 = (n: number) => Buffer.from(u32(n)).reverse();
const seven = (n: number) => Buffer.from([(n >> 21) & 127, (n >> 14) & 127, (n >> 7) & 127, n & 127]);
const cat = (...parts: Uint8Array[]) => Buffer.concat(parts);

async function clean(bytes: Uint8Array, name: string, songs = true): Promise<Buffer> {
  const type = name.endsWith(".flac") ? "audio/flac" : name.endsWith(".aac") ? "audio/aac" : "audio/mpeg";
  const file = new File([new Uint8Array(bytes)], name, { type });
  const how = await lookInto(file);
  if (how === null || typeof how === "string") throw new Error(`not cleaned: ${how}`);
  const made = await withoutHidden(file, how, name, songs);
  const left = Buffer.from(await made.arrayBuffer());
  // Cleaned already, it stays as it is.
  expect(Buffer.from(await (await withoutHidden(made, how, name, songs)).arrayBuffer()).equals(left)).toBe(true);
  return left;
}

// -- Sound ----------------------------------------------------------------------------

const frame = cat(Buffer.from([0xff, 0xfb, 0x90, 0]), Buffer.alloc(413, 7));
const SOUND = cat(frame, frame, frame);
/// Its last frame is silent, whatever stood after it.
const HEARD = cat(frame, frame, Buffer.from([0xff, 0xfb, 0x90, 0]), Buffer.alloc(413));

function summed(head: number[], body: Buffer) {
  const sum = (b: Uint8Array, bits: number, by: number) =>
    b.reduce((sum, byte) => {
      sum ^= byte << (bits - 8);
      for (let i = 0; i < 8; i++) sum = (sum << 1) ^ (sum & (1 << (bits - 1)) ? by : 0);
      return sum & ((1 << bits) - 1);
    }, 0);
  const all = cat(Buffer.from([...head, sum(Buffer.from(head), 8, 7)]), body);
  const end = sum(all, 16, 0x8005);
  return cat(all, Buffer.from([end >> 8, end & 255]));
}
const FLAC = cat(...[0, 1, 2].map((n) => summed([0xff, 0xf8, 0xc9, 0x18, n], Buffer.alloc(300, n + 1))));
const block = (kind: number, body: Buffer) => cat(Buffer.from([kind]), u32(body.length).subarray(1), body);
const flac = (...blocks: Buffer[]) => cat(text("fLaC"), block(0, Buffer.alloc(34, 1)), ...blocks, block(0x81, Buffer.alloc(9)), FLAC);
const INFO = cat(Buffer.alloc(18, 1), Buffer.alloc(16));

// -- Covers ---------------------------------------------------------------------------

const part = (marker: number, body: Buffer) => cat(Buffer.from([0xff, marker, (body.length + 2) >> 8, (body.length + 2) & 255]), body);
const DQT = part(0xdb, cat(Buffer.from([0]), Buffer.alloc(64, 1)));
const SOF = part(0xc0, Buffer.from([8, 0, 8, 0, 8, 1, 1, 0x11, 0]));
const DHT = part(0xc4, cat(Buffer.from([0, 1]), Buffer.alloc(15), Buffer.from([0])));
const SOS = part(0xda, Buffer.from([1, 1, 0, 0, 63, 0]));
const SCAN = Buffer.from([0x2a, 0xff, 0, 0x2a]);
const [SOI, EOI] = [Buffer.from([0xff, 0xd8]), Buffer.from([0xff, 0xd9])];
const JPEG = cat(SOI, DQT, SOF, DHT, SOS, SCAN, EOI);
/// The same as a phone writes it.
const PHOTO = cat(SOI, part(0xe1, text(`Exif\0\0${SECRET}`)), part(0xe2, text(`ICC_PROFILE\0\x01\x01${SECRET}`)), part(0xfe, text(SECRET)), DQT, SOF, DHT, part(0xed, text(SECRET)), SOS, SCAN, EOI, text(SECRET), JPEG);

function chunk(kind: string, body: Uint8Array, sum?: Buffer) {
  let crc = ~0;
  for (const byte of cat(text(kind), body)) {
    crc ^= byte;
    for (let i = 0; i < 8; i++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  return cat(u32(body.length), text(kind), body, sum ?? u32(~crc >>> 0));
}
const IHDR = cat(u32(2), u32(2), Buffer.from([8, 2, 0, 0, 0]));
const IDAT = deflateSync(Buffer.alloc(14, 0));
const png = (...more: Buffer[]) => cat(text("\x89PNG\r\n\x1a\n"), chunk("IHDR", IHDR), ...more, chunk("IDAT", IDAT), chunk("IEND", Buffer.alloc(0)));

// -- Notes ----------------------------------------------------------------------------

type Version = 2 | 3 | 4;
const NAMES2: Record<string, string> = { TIT2: "TT2", TPE1: "TP1", TALB: "TAL", TRCK: "TRK", APIC: "PIC", COMM: "COM", TENC: "TEN" };
const note = (version: Version, name: string, body: Buffer, flags = 0) =>
  version === 2 ? cat(text(NAMES2[name]), u32(body.length).subarray(1), body) : cat(text(name), version === 3 ? u32(body.length) : seven(body.length), Buffer.from([0, flags]), body);
const words = (version: Version, name: string, said: string, flags = 0) => note(version, name, cat(Buffer.from([0]), text(said)), flags);
const picture = (version: Version, data: Buffer, kind = 3, about = SECRET) =>
  note(version, "APIC", cat(Buffer.from([0]), text(version === 2 ? "JPG" : `image/jpeg\0`), Buffer.from([kind]), text(`${about}\0`), data));
const id3 = (version: Version, notes: Buffer, flags = 0) => cat(text("ID3"), Buffer.from([version, 0, flags]), seven(notes.length), notes);
const named = (version: Version) => cat(words(version, "TIT2", "Adagio"), words(version, "TPE1", "Anna"));

/// All that is left before the sound where a song keeps these.
function kept(title: string, artist: string, { album = "", track = 0, cover = null as Buffer | null, type = "image/jpeg" } = {}) {
  const says = (name: string, said: string) => note(3, name, cat(Buffer.from([1, 0xff, 0xfe]), wide(said)));
  const notes = [says("TIT2", title), says("TPE1", artist)];
  if (album) notes.push(says("TALB", album));
  if (track) notes.push(words(3, "TRCK", `${track}`));
  if (cover) notes.push(note(3, "APIC", cat(text(`\0${type}\0\x03\0`), cover)));
  return cat(id3(3, cat(...notes)), HEARD);
}
function keptFlac(said: string[], cover: { type: string; about: number[]; data: Buffer } | null = null) {
  const comments = cat(le32(0), le32(said.length), ...said.flatMap((s) => [le32(Buffer.byteLength(s)), Buffer.from(s)]));
  const shown = cover && cat(u32(3), u32(cover.type.length), text(cover.type), u32(0), ...cover.about.map(u32), u32(cover.data.length), cover.data);
  return cat(text("fLaC"), block(0, INFO), block(shown ? 4 : 0x84, comments), ...(shown ? [block(0x86, shown)] : []), FLAC);
}
const comments = (...said: string[]) => cat(le32(SECRET.length), text(SECRET), le32(said.length), ...said.flatMap((s) => [le32(Buffer.byteLength(s)), Buffer.from(s)]));
const shown = (data: Buffer, kind = 3) => cat(u32(kind), u32(10), text("image/jpeg"), u32(SECRET.length), text(SECRET), u32(1), u32(2), u32(3), u32(4), u32(data.length), data);

test("an MP3 keeps five things, written anew, and every other byte of its notes goes", async () => {
  for (const version of [2, 3, 4] as const) {
    const notes = cat(
      words(version, "COMM", `eng${SECRET}`),
      words(version, "TIT2", "Adagio"),
      words(version, "TENC", SECRET),
      words(version, "TPE1", "Anna"),
      words(version, "TALB", "Slow"),
      words(version, "TRCK", `3/12 ${SECRET}`),
      picture(version, PHOTO),
      Buffer.alloc(50),
    );
    const whole = cat(id3(version, notes), SOUND, text(`TAG${SECRET}`), Buffer.alloc(125 - SECRET.length));
    expect((await clean(whole, "a.mp3")).equals(kept("Adagio", "Anna", { album: "Slow", track: 3, cover: JPEG })), `${version}`).toBe(true);
    // Nothing at all where the person chose so.
    expect((await clean(whole, "a.mp3", false)).equals(HEARD)).toBe(true);
  }
  // Every way of writing words.
  const said = "Ánna 李";
  for (const written of [cat(Buffer.from([1, 0xff, 0xfe]), wide(said)), cat(Buffer.from([1]), wide(said)), cat(Buffer.from([2]), wide(said).swap16()), cat(Buffer.from([1, 0xfe, 0xff]), wide(said).swap16()), cat(Buffer.from([3]), Buffer.from(said))])
    expect((await clean(cat(id3(4, cat(words(4, "TIT2", "Adagio"), note(4, "TPE1", written))), SOUND), "a.mp3")).equals(kept("Adagio", said))).toBe(true);
});

test("a FLAC keeps the same five", async () => {
  const said = comments("comment=x", `DESCRIPTION=${SECRET}`, "Title=Ádagio", "ARTIST=Anna", `ARTIST=${SECRET}`, "album=Slow", "TRACKNUMBER=03", `ENCODER=${SECRET}`, `METADATA_BLOCK_PICTURE=${SECRET}`);
  const whole = flac(block(2, text(SECRET)), block(4, said), block(4, comments(`TITLE=${SECRET}`)), block(6, shown(PHOTO)), block(6, shown(JPEG, 4)));
  const left = keptFlac(["TITLE=Ádagio", "ARTIST=Anna", "ALBUM=Slow", "TRACKNUMBER=3"], { type: "image/jpeg", about: [8, 8, 8, 0], data: JPEG });
  expect((await clean(whole, "a.flac")).equals(left)).toBe(true);
  // An MP3's notes before it say nothing.
  expect((await clean(cat(id3(3, cat(words(3, "TIT2", SECRET), words(3, "TPE1", SECRET))), whole), "a.flac")).equals(left)).toBe(true);
  expect((await clean(whole, "a.flac", false)).equals(cat(text("fLaC"), block(0x80, INFO), FLAC))).toBe(true);
  expect((await clean(flac(block(4, comments("TITLE=a", "ARTIST=b"))), "a.flac")).equals(keptFlac(["TITLE=a", "ARTIST=b"]))).toBe(true);
});

test("what isn't a song with a title and an artist keeps nothing", async () => {
  const by = (title: string, artist = "Anna", album = "") => cat(words(3, "TIT2", title), words(3, "TPE1", artist), album ? words(3, "TALB", album) : Buffer.alloc(0));
  // What recorders write among them.
  const recorded = [["2026-12-25 Main St"], ["Voice 001"], ["Main St", "Easy Voice Recorder"], ["Recording 5"], ["261225_1012", "My Recording"], ["Memo"], ["Main St", "Hi-Q MP3 Recorder"], ["5-3-2026"], ["25 Dec 2026 10h12"], ["Dec 25, 2026 at 10:12"], ["25 décembre 2026"], ["12.25.26"], ["20261225101200"], ["1766657520123"], ["REC0001"], ["REC_0012"], ["DVT_0001"], ["Opname 12"], ["Aufnahme 3"], ["Enregistrement (3)"], ["Audio 3"], ["Main St", "Anna", "Voice Memos"], ["Main St", "Anna", "Sound recordings"]];
  for (const notes of [words(3, "TIT2", "Adagio"), words(3, "TPE1", "Anna"), by(" \t"), by("\x01"), by("Adagio", ""), ...recorded.map(([title, artist, album]) => by(title, artist, album))]) expect((await clean(cat(id3(3, notes), SOUND), "a.mp3")).equals(HEARD), notes.toString("latin1")).toBe(true);
  const spoken = ["Mémo vocal 3", "Enregistrement vocal 3", "Registrazione vocale 3", "Grabación de voz 3", "Voz 001", "Sprache 001", "Audioaufnahme 3", "Spraakopname 3", "Запись голоса 3", "Inspelning 3", "新录音 3", "新規録音 3", "تسجيل 3", "2026年12月25日 10:12", "12월 25일", "2026:12:25 10:12:00", "25–12–2026", "25 December 26", "25 Dec 10.12", "DR0000_0001", "R09_0001", "TASCAM_0123"];
  const wideBy = (title: string) => cat(note(3, "TIT2", cat(Buffer.from([1, 0xff, 0xfe]), wide(title))), words(3, "TPE1", "Anna"));
  for (const title of spoken) expect((await clean(cat(id3(3, wideBy(title)), SOUND), "a.mp3")).equals(HEARD), title).toBe(true);
  for (const name of ["Grabación 3.mp3", "Diktiergerät 3.mp3", "25 déc 2026.mp3"]) for (const form of ["NFC", "NFD"]) expect((await clean(cat(id3(3, named(3)), SOUND), name.normalize(form))).equals(HEARD), `${form} ${name}`).toBe(true);
  for (const name of ["Voice_001.mp3", "2026-12-25 10.12.mp3", "New Recording 4.mp3", "my voice memo.mp3", "5-3-2026.mp3", "25-12-26.mp3", "REC_0012.mp3", "Aufnahme 3.mp3", "AUD-20261225-WA0001.mp3"]) expect((await clean(cat(id3(3, named(3)), SOUND), name)).equals(HEARD), name).toBe(true);
  // Titles that only look a little like one.
  for (const title of ["1999", "The Voice Within", "24/7", "4:44", "1-800-273-8255", "Symphony No. 9 in D minor, Op. 125", "Recorder Sonata in F, HWV 369", "Recording Angel", "525600 Minutes", "867-5309", "Maybe 2020", "Summer of 69", "Memories", "R2-D2", "Memorial", "8 Days a Week", "Voices"]) expect((await clean(cat(id3(3, by(title)), SOUND), "a.mp3")).equals(kept(title, "Anna")), title).toBe(true);
  for (const name of ["03 4_44.mp3", "12 7_11.mp3", "10 1-800-273-8255.mp3", "01 - Recorder Sonata.mp3", "Anna - 07 - Adagio (2026).mp3"]) expect((await clean(cat(id3(3, named(3)), SOUND), name)).equals(kept("Adagio", "Anna")), name).toBe(true);
  // An album may be named by a day, which goes; the song stays one.
  expect((await clean(cat(id3(3, by("Adagio", "Anna", "Historical Recordings")), SOUND), "a.mp3")).equals(kept("Adagio", "Anna", { album: "Historical Recordings" }))).toBe(true);
  expect((await clean(cat(id3(3, by("Adagio", "Anna", "1977-05-08 Barton Hall")), SOUND), "a.mp3")).equals(kept("Adagio", "Anna"))).toBe(true);
  // An AAC isn't one of the two kinds, nor is an MP2.
  const aac = cat(Buffer.from([0xff, 0xf1, 0x50, 0x80, 400 >> 3, ((400 & 7) << 5) | 31, 0xfc]), Buffer.alloc(393, 7));
  const mp2 = cat(Buffer.from([0xff, 0xfd, 0x80, 0]), Buffer.alloc(413, 7));
  for (const sound of [aac, mp2]) {
    const left = await clean(cat(id3(3, named(3)), sound, sound, sound), sound === aac ? "a.aac" : "a.mp3");
    expect(left.subarray(0, 100).equals(sound.subarray(0, 100))).toBe(true);
  }
});

test("the oldest notes, at an MP3's end, are read where there are no others", async () => {
  const field = (said: string) => cat(text(said), Buffer.alloc(30)).subarray(0, 30);
  const end = (title: string, about = cat(text(SECRET), Buffer.alloc(30)).subarray(0, 28), last = [0, 7]) => cat(text("TAG"), field(title), field("Anna"), field("Slow"), text("2026"), about, Buffer.from([...last, 9]));
  expect(end("Adagio").length).toBe(128);
  expect((await clean(cat(SOUND, end("Adagio")), "a.mp3")).equals(kept("Adagio", "Anna", { album: "Slow", track: 7 }))).toBe(true);
  expect((await clean(cat(SOUND, end("Adagio", undefined, [65, 66])), "a.mp3")).equals(kept("Adagio", "Anna", { album: "Slow" }))).toBe(true);
  expect((await clean(cat(SOUND, end("Adagio", undefined, [65, 66])), "a.mp3", false)).equals(HEARD)).toBe(true);
  for (const title of ["", "2026-12-25 Main St"]) expect((await clean(cat(SOUND, end(title)), "a.mp3")).equals(HEARD)).toBe(true);
  // Newer ones say it is a recording, or are damaged: these don't say otherwise.
  expect((await clean(cat(id3(3, words(3, "TIT2", "Memo")), SOUND, end("Adagio")), "a.mp3")).equals(HEARD)).toBe(true);
});

test("a note hidden in a field that stays doesn't come along", async () => {
  const of = (title: string, artist = "Anna") => clean(cat(id3(3, cat(words(3, "TIT2", title), words(3, "TPE1", artist))), SOUND), "a.mp3");
  for (const between of ["\0", "\n", "\r\n", "\x0b"]) expect((await of(`Adagio${between}${SECRET}`)).equals(kept("Adagio", "Anna")), JSON.stringify(between)).toBe(true);
  expect((await of(`Ada\x01g\x07io${" ".repeat(400)}`, "  Anna ")).equals(kept("Adagio", "Anna"))).toBe(true);
  // Letters nobody sees, which can spell anything.
  const unseen = Buffer.from(`Adagio${[...SECRET].map((c) => String.fromCodePoint(0xe0000 + c.charCodeAt(0))).join("")}\u200b\u2060\u202e`);
  expect((await clean(cat(id3(4, cat(note(4, "TIT2", cat(Buffer.from([3]), unseen)), words(4, "TPE1", "Anna"))), SOUND), "a.mp3")).equals(kept("Adagio", "Anna"))).toBe(true);
  // A long one is cut.
  const cut = kept(`${"x".repeat(149)}…`, "Anna");
  expect((await of("x".repeat(149) + SECRET)).equals(cut)).toBe(true);
  expect((await of("x".repeat(3_000_000))).equals(cut)).toBe(true);
  // The second of a kind goes, all notes after the first ones, and numbers that aren't a track's.
  const twice = cat(named(3), words(3, "TIT2", SECRET), words(3, "TRCK", "523702"));
  expect((await clean(cat(id3(3, twice), id3(3, words(3, "TALB", SECRET)), SOUND), "a.mp3")).equals(kept("Adagio", "Anna"))).toBe(true);
});

test("a cover is a picture of nothing but what it is drawn from, or goes", async () => {
  const of = (...pictures: Buffer[]) => clean(cat(id3(3, cat(named(3), ...pictures)), SOUND), "a.mp3");
  const withIt = (cover: Buffer, type?: string) => kept("Adagio", "Anna", { cover, type });
  const none = kept("Adagio", "Anna");
  expect((await of(picture(3, PHOTO))).equals(withIt(JPEG))).toBe(true);
  // The only one there is, called "other"; not one of the artist or of where it was recorded.
  expect((await of(picture(3, JPEG, 0))).equals(withIt(JPEG))).toBe(true);
  expect((await of(picture(3, JPEG, 0), picture(3, JPEG, 8))).equals(none)).toBe(true);
  for (const kind of [1, 8, 13, 14, 17]) expect((await of(picture(3, JPEG, kind))).equals(none)).toBe(true);
  // A PNG without its words, and with sums that are right.
  const noted = png(chunk("tEXt", text(SECRET)), chunk("eXIf", text(SECRET)), chunk("iCCP", text(SECRET)), chunk("gAMA", u32(45455), text("GPS!")));
  expect((await of(picture(3, noted))).equals(withIt(png(chunk("gAMA", u32(45455))), "image/png"))).toBe(true);
  expect((await of(picture(3, cat(png(), text(SECRET))))).equals(withIt(png(), "image/png"))).toBe(true);
  // Who wrote it goes from the one of an app's parts that its colours need.
  const adobe = (version: Buffer) => cat(SOI, part(0xee, cat(text("Adobe"), version, Buffer.from([1]))), JPEG.subarray(2));
  expect((await of(picture(3, adobe(text("GPS!!!"))))).equals(withIt(adobe(Buffer.from([0, 100, 0, 0, 0, 0]))))).toBe(true);
  const nones: Record<string, Buffer> = {
    words: text(SECRET),
    nothing: Buffer.alloc(0),
    "a link": text(`https://example.com/${SECRET}`),
    "a JPEG in name": cat(SOI, Buffer.from([0xff]), text(SECRET)),
    "a scan alone": cat(SOI, SOS, text(SECRET), EOI),
    "no scan": cat(SOI, DQT, SOF, DHT, EOI),
    "words in its tables": cat(SOI, part(0xdb, cat(Buffer.from([0]), Buffer.alloc(64, 1), text(SECRET))), SOF, DHT, SOS, SCAN, EOI),
    "words after its size": cat(SOI, DQT, part(0xc0, cat(Buffer.from([8, 0, 8, 0, 8, 1, 1, 0x11, 0]), text(SECRET))), DHT, SOS, SCAN, EOI),
    "words in how often it starts again": cat(SOI, part(0xdd, text(SECRET)), JPEG.subarray(2)),
    "more tables than any has": cat(SOI, ...Array.from({ length: 600 }, () => DQT), SOF, DHT, SOS, SCAN, EOI),
    "more than can be drawn": cat(SOI, DQT, SOF, DHT, SOS, Buffer.alloc(60_000, SECRET), EOI),
    "five tables where there is room for four": cat(SOI, DQT, DQT, DQT, DQT, JPEG.subarray(2)),
    "words in tables of a kind there isn't": cat(SOI, part(0xdb, cat(text("G"), Buffer.alloc(64, SECRET))), JPEG.subarray(2)),
    "tables of more than there can be": cat(SOI, part(0xc4, cat(Buffer.from([0]), Buffer.alloc(16, 255), Buffer.alloc(16 * 255, SECRET))), JPEG.subarray(2)),
    "words between": cat(SOI, text(SECRET), JPEG.subarray(2)),
    "a PNG in name": cat(text("\x89PNG\r\n\x1a\n"), text(SECRET)),
    "two palettes": png(chunk("PLTE", Buffer.alloc(3)), chunk("PLTE", text("GPS"))),
    "a PNG of more than can be drawn": png(chunk("IDAT", Buffer.alloc(60_000, SECRET))),
    "a GIF": text(`GIF89a${SECRET}`),
    "too large": cat(SOI, ...Array.from({ length: 160 }, () => part(0xfe, Buffer.alloc(65_000))), JPEG.subarray(2)),
  };
  for (const [name, data] of Object.entries(nones)) {
    expect((await of(picture(3, data))).equals(none), name).toBe(true);
    expect((await clean(flac(block(4, comments("TITLE=a", "ARTIST=b")), block(6, shown(data))), "a.flac")).equals(keptFlac(["TITLE=a", "ARTIST=b"])), name).toBe(true);
  }
  // One in a great many parts is one all the same.
  const parts = Buffer.concat(Array.from({ length: 300_000 }, () => chunk("IDAT", Buffer.from([1]), u32(0))));
  const head = cat(text("\x89PNG\r\n\x1a\n"), chunk("IHDR", cat(u32(2000), u32(2000), Buffer.from([8, 2, 0, 0, 0]))));
  for (const left of [await of(picture(3, cat(head, parts, chunk("IEND", Buffer.alloc(0))))), await clean(flac(block(4, comments("TITLE=a", "ARTIST=b")), block(6, shown(cat(head, parts, chunk("IEND", Buffer.alloc(0)))))), "a.flac")]) expect(left.length).toBeGreaterThan(3_900_000);
  // A FLAC's that says it is longer than it is costs only itself.
  const long = shown(JPEG);
  long.writeUInt32BE(99_999, long.length - JPEG.length - 4);
  expect((await clean(flac(block(4, comments("TITLE=a", "ARTIST=b")), block(6, long)), "a.flac")).equals(keptFlac(["TITLE=a", "ARTIST=b"]))).toBe(true);
  // Cut anywhere, it is a picture still or goes; the song stays what it is.
  for (let at = 0; at < PHOTO.length; at++) {
    const left = await of(picture(3, PHOTO.subarray(0, at)));
    expect([left.includes(SECRET), left.subarray(-HEARD.length).equals(HEARD)], `${at}`).toEqual([false, true]);
  }
});

test("notes put another way are read, or none of them is kept", async () => {
  const all = kept("Adagio", "Anna", { cover: JPEG });
  const none = kept("Adagio", "Anna");
  const of = (notes: Buffer) => clean(cat(notes, SOUND), "a.mp3");
  /// With an empty byte after each 0xff.
  const apart = (b: Buffer) => Buffer.from([...b].flatMap((n) => (n === 0xff ? [n, 0] : [n])));
  const body = cat(text("\0image/jpeg\0\x03\0"), PHOTO);
  expect(body.length).toBeGreaterThan(127);
  const read: Record<string, Buffer> = {
    "unsynchronised, version 3": id3(3, apart(cat(named(3), picture(3, PHOTO))), 0x80),
    "unsynchronised, version 2": id3(2, apart(cat(named(2), picture(2, PHOTO))), 0x80),
    "each by itself": id3(4, cat(named(4), note(4, "APIC", cat(seven(body.length), apart(body)), 3))),
    "each, said once": id3(4, cat(named(4), note(4, "APIC", apart(body))), 0x80),
    "in a group": id3(3, cat(named(3), note(3, "APIC", cat(Buffer.from([9]), body), 0x20))),
    // As some apps write sizes in version 4.
    "sizes of eight bits": id3(4, cat(named(4), text("APIC"), u32(body.length), Buffer.alloc(2), body, words(4, "TENC", SECRET))),
  };
  for (const [name, notes] of Object.entries(read)) expect((await of(notes)).equals(all), name).toBe(true);
  // A name of version 2 among those of version 3.
  expect((await of(id3(3, cat(note(3, "TS2\0", text(SECRET)), named(3))))).equals(none)).toBe(true);
  // More said before them.
  expect((await of(id3(3, cat(u32(6), Buffer.alloc(6), named(3)), 0x40))).equals(none)).toBe(true);
  expect((await of(id3(4, cat(seven(6), Buffer.from([1, 0]), named(4)), 0x40))).equals(none)).toBe(true);
  // Packed or encrypted ones aren't read: a cover is left out, a title leaves none.
  const packed = cat(u32(20), deflateSync(text(`\0${SECRET}`)));
  for (const [version, flags] of [[3, 0x80], [3, 0x40], [4, 8], [4, 9], [4, 4]] as const) {
    expect((await of(id3(version, cat(named(version), note(version, "APIC", packed, flags))))).equals(none)).toBe(true);
    expect((await of(id3(version, cat(note(version, "TIT2", packed, flags), words(version, "TPE1", "Anna"))))).equals(HEARD)).toBe(true);
  }
  // Lengths that lie, and whatever isn't a note.
  const lies = [
    cat(text("TALB"), u32(0xffffffff), Buffer.alloc(2), text(SECRET)),
    cat(text("TALB"), u32(4000), Buffer.alloc(2), text(SECRET)),
    text(SECRET),
    text("TAL"),
    words(3, "talb", SECRET),
  ];
  for (const more of lies) expect((await of(id3(3, cat(named(3), more)))).equals(HEARD)).toBe(true);
  for (const version of [0, 1, 5, 255]) expect((await of(id3(version as Version, named(3)))).equals(HEARD)).toBe(true);
  const good = comments("TITLE=a", "ARTIST=b");
  for (const hurt of [cat(le32(0xffffffff), good), cat(le32(0), le32(3), good.subarray(-23)), good.subarray(0, -1), cat(le32(0), le32(0xffffffff)), Buffer.alloc(0)]) expect((await clean(flac(block(4, hurt)), "a.flac")).equals(cat(text("fLaC"), block(0x80, INFO), FLAC))).toBe(true);
});

test("a song damaged anywhere tells no more than one that isn't", async () => {
  const mp3 = cat(id3(4, cat(words(4, "COMM", SECRET), named(4), picture(4, PHOTO), words(4, "TENC", SECRET))), SOUND);
  const whole = flac(block(4, comments("TITLE=a", "ARTIST=b", `COMMENT=${SECRET}`)), block(6, shown(PHOTO)));
  let cleaned = 0;
  for (const [bytes, name, from, until] of [[mp3, "a.mp3", 3, mp3.length - SOUND.length], [whole, "a.flac", 4, whole.length - FLAC.length]] as const)
    for (let at = from; at < until; at++)
      for (const by of [0x01, 0x80, 0xff]) {
        const hurt = Buffer.from(bytes);
        hurt[at] ^= by;
        const left = await clean(hurt, name).catch((e) => e);
        if (left instanceof Uncleanable) continue;
        cleaned++;
        expect(Buffer.isBuffer(left) && !left.includes(SECRET) && !left.includes(wide(SECRET)), `${name} ${at} ${by}: ${left}`).toBe(true);
      }
  expect(cleaned).toBeGreaterThan(1000);
});

test("songs of half a gigabyte, of millions of pieces, are cleaned about as fast as without their names", async () => {
  test.setTimeout(300_000);
  /// `one`, over and over, to so many bytes.
  const many = (size: number, one: Buffer) => Buffer.alloc(size - (size % one.length), one);
  const tag = (...notes: Buffer[]) => id3(3, cat(named(3), ...notes));
  const tiny = words(3, "TXXX", "");
  const said = block(4, comments("TITLE=a", "ARTIST=b"));
  const made: Record<string, () => Buffer> = {
    "tiny notes": () => cat(tag(many(250 << 20, tiny)), SOUND),
    "less tiny notes": () => cat(tag(many(60 << 20, tiny)), SOUND),
    covers: () => cat(tag(many(60 << 20, picture(3, JPEG))), SOUND),
    "a cover of one letter": () => cat(tag(picture(3, cat(SOI, Buffer.alloc(9_000_000, 0xff)))), SOUND),
    "a cover of tiny parts": () => cat(tag(picture(3, cat(SOI, many(9_000_000, part(0xe0, Buffer.alloc(1)))))), SOUND),
    "a PNG of tiny parts": () => cat(tag(picture(3, cat(png().subarray(0, 33), many(9_000_000, chunk("aaaa", Buffer.alloc(0)))))), SOUND),
    tags: () => cat(many(511 << 20, id3(3, tiny)), SOUND),
    "an unsynchronised tag": () => cat(id3(3, many(63 << 20, Buffer.from([0xff, 0])), 0x80), SOUND),
    "a tag of a quarter of a gigabyte": () => cat(tag(note(3, "TALB", Buffer.alloc(250 << 20, "a"))), SOUND),
    "empty blocks": () => flac(said, many(500 << 20, block(1, Buffer.alloc(0)))),
    "tiny words": () => flac(block(4, cat(le32(0), le32(4_000_000), Buffer.alloc(16_000_000)))),
    "blocks of words": () => flac(many(500 << 20, said)),
  };
  for (const [what, make] of Object.entries(made)) {
    const bytes = new Uint8Array(make());
    const name = bytes[0] === 0x66 ? "a.flac" : "a.mp3";
    const file = new File([bytes], name, { type: "audio/x" });
    const how = await lookInto(file);
    if (how === null || typeof how === "string") throw new Error("not cleaned");
    const took = async (songs: boolean) => {
      const began = performance.now();
      const left = await withoutHidden(file, how, name, songs);
      return { ms: performance.now() - began, left };
    };
    const without = await took(false);
    let { ms, left } = await took(true);
    // Slower while the machine does something else: the best of three counts.
    for (let again = 0; again < 2 && ms - without.ms >= 3_000; again++) ({ ms, left } = await took(true));
    console.log(`${what}: ${bytes.length >> 20} MB, ${Math.round(without.ms)} ms without, ${Math.round(ms)} ms with, song ${await isSong(left)}`);
    expect(ms - without.ms, what).toBeLessThan(3_000);
    expect(left.size, what).toBeLessThan(5_000);
  }
});
