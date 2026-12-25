// What films and sound lose before they are sent (src/film.ts, src/sound.ts):
// made here with hidden data put in, cleaned, and played again by a browser.

import { test, expect, type Page } from "@playwright/test";
import { cameraKind, lookInto, plainName, Uncleanable, type Cleaner, withoutHidden } from "../src/hidden";
import { watchConsole } from "./console";

watchConsole();

const SECRET = "GPS 52.3702N 4.8952E";
const text = (s: string) => Buffer.from(s, "latin1");
const u16 = (n: number) => Buffer.from([n >> 8, n & 255]);
const u32 = (n: number) => Buffer.from([n >>> 24, (n >> 16) & 255, (n >> 8) & 255, n & 255]);
const le32 = (n: number) => Buffer.from(u32(n)).reverse();
const cat = (...parts: Uint8Array[]) => Buffer.concat(parts);
const box = (kind: string, ...body: Uint8Array[]) => cat(u32(8 + cat(...body).length), text(kind), ...body);
const full = (kind: string, version: number, ...body: Uint8Array[]) => box(kind, Buffer.from([version, 0, 0, 0]), ...body);

const fileOf = (bytes: Uint8Array, name: string, type: string) => new File([new Uint8Array(bytes)], name, { type });
async function clean(bytes: Uint8Array, type: string, name = "x"): Promise<Buffer> {
  const file = fileOf(bytes, name, type);
  const how = await lookInto(file);
  if (how === null || typeof how === "string") throw new Error(`not cleaned: ${how}`);
  const left = Buffer.from(await (await withoutHidden(file, how, name)).arrayBuffer());
  // Cleaned already, it stays as it is.
  expect(Buffer.from(await (await withoutHidden(fileOf(left, name, type), how, name)).arrayBuffer()).equals(left)).toBe(true);
  return left;
}

/// What a browser hears in `bytes`: how long, and a sum of it.
const heard = (page: Page, bytes: Uint8Array) =>
  page.evaluate(async (bytes) => {
    const sound = await new OfflineAudioContext(1, 1, 48_000).decodeAudioData(new Uint8Array(bytes).buffer);
    return `${sound.length} ${sound.getChannelData(0).reduce((sum, x, i) => sum + x * ((i % 97) + 1), 0)}`;
  }, [...bytes]);
/// What it sees at the start of a film: its size and every pixel.
const seen = (page: Page, bytes: Uint8Array, type: string) =>
  page.evaluate(
    async ([bytes, type]) => {
      const film = document.createElement("video");
      film.muted = true;
      const ready = new Promise((done, fail) => ((film.oncanplaythrough = done), (film.onerror = () => fail(new Error(film.error?.message)))));
      film.src = URL.createObjectURL(new Blob([new Uint8Array(bytes as number[])], { type: type as string }));
      await ready;
      const canvas = new OffscreenCanvas(film.videoWidth, film.videoHeight);
      const c = canvas.getContext("2d")!;
      c.drawImage(film, 0, 0);
      return `${canvas.width}x${canvas.height} ${c.getImageData(0, 0, canvas.width, canvas.height).data.join()}`;
    },
    [[...bytes], type] as const,
  );
/// Half a second of moving colours and a tone, as a browser records them.
async function recorded(page: Page, type: string): Promise<Buffer> {
  if (!page.url().startsWith("http")) await page.goto("/");
  return Buffer.from(
    await page.evaluate(async (type) => {
      const canvas = document.createElement("canvas");
      [canvas.width, canvas.height] = [64, 48];
      const c = canvas.getContext("2d")!;
      const sound = new AudioContext();
      const tone = sound.createOscillator();
      const out = sound.createMediaStreamDestination();
      tone.connect(out);
      tone.start();
      const tracks = [...(type.startsWith("video") ? canvas.captureStream(20).getTracks() : []), ...out.stream.getTracks()];
      const recorder = new MediaRecorder(new MediaStream(tracks), { mimeType: type });
      const parts: Blob[] = [];
      recorder.ondataavailable = (e) => parts.push(e.data);
      const over = new Promise((done) => (recorder.onstop = done));
      let n = 0;
      const draw = setInterval(() => {
        c.fillStyle = ["red", "lime", "blue"][n++ % 3];
        c.fillRect(0, 0, 64, 48);
      }, 40);
      recorder.start(100);
      await new Promise((done) => setTimeout(done, 700));
      recorder.stop();
      await over;
      clearInterval(draw);
      await sound.close();
      return [...new Uint8Array(await new Blob(parts).arrayBuffer())];
    }, type),
  );
}

/// One frame of 64 by 64 in AV1.
async function frame(page: Page): Promise<Buffer> {
  if (!page.url().startsWith("http")) await page.goto("/");
  return Buffer.from(
    await page.evaluate(async () => {
      const canvas = new OffscreenCanvas(64, 64);
      const c = canvas.getContext("2d")!;
      c.fillStyle = "red";
      c.fillRect(0, 0, 64, 64);
      c.fillStyle = "blue";
      c.fillRect(0, 0, 32, 20);
      const out: number[] = [];
      const encoder = new VideoEncoder({
        output(chunk) {
          const bytes = new Uint8Array(chunk.byteLength);
          chunk.copyTo(bytes);
          out.push(...bytes);
        },
        error: console.error,
      });
      encoder.configure({ codec: "av01.0.00M.08", width: 64, height: 64 });
      const shown = new VideoFrame(canvas, { timestamp: 0 });
      encoder.encode(shown, { keyFrame: true });
      shown.close();
      await encoder.flush();
      return out;
    }),
  );
}

const IDENTITY = cat(...[0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000].map(u32));
const WHEN = text("WHENWHEN");

/// A film as a phone writes it: a picture, a track of places beside it, and
/// notes at every level.
function film(picture: Buffer, { far = false, sizes = "stsz" } = {}) {
  const places = text(`a place: ${SECRET}`);
  const between = text(`named by nothing: ${SECRET}`);
  const notes = [box("udta", box("\xa9xyz", text(SECRET))), box("meta", text(SECRET)), box("uuid", text(SECRET)), box("abcd", text(SECRET))];
  const track = (id: number, kind: string, entry: Buffer, head: Buffer, at: number, size: number, ...more: Buffer[]) =>
    box(
      "trak",
      full("tkhd", 0, WHEN, u32(id), u32(0), u32(1000), Buffer.alloc(16), IDENTITY, u32(64 << 16), u32(64 << 16)),
      ...more,
      box(
        "mdia",
        full("mdhd", 0, WHEN, u32(1000), u32(1000), u32(0)),
        full("hdlr", 0, u32(0), text(kind), text("appl"), Buffer.alloc(8), text(`Core Media ${SECRET}\0`)),
        box(
          "minf",
          head,
          box("dinf", full("dref", 0, u32(1), cat(u32(12), text("url "), u32(1)))),
          box(
            "stbl",
            full("stsd", 0, u32(1), entry),
            full("stts", 0, u32(1), u32(1), u32(1000)),
            full("stsc", 0, u32(1), u32(1), u32(1), u32(1)),
            sizes === "stsz" ? full("stsz", 0, u32(0), u32(1), u32(size)) : full("stz2", 0, u32(16), u32(1), u16(size)),
            far ? full("co64", 0, u32(1), u32(0), u32(at)) : full("stco", 0, u32(1), u32(at)),
          ),
        ),
      ),
    );
  const coder = Buffer.alloc(32);
  coder.set(text(`\x14${SECRET}`));
  const av01 = box("av01", Buffer.alloc(6), u16(1), Buffer.alloc(4), text("GoPr"), Buffer.alloc(8), u16(64), u16(64), u32(0x480000), u32(0x480000), u32(0), u16(1), coder, u16(24), u16(0xffff), box("av1C", Buffer.from([0x81, 0, 0x0c, 0])));
  const build = (start: number) =>
    box(
      "moov",
      full("mvhd", 0, WHEN, u32(1000), u32(1000), u32(0x10000), u16(0x100), Buffer.alloc(10), IDENTITY, Buffer.alloc(24), u32(3)),
      track(1, "vide", av01, full("vmhd", 0, Buffer.alloc(8)), start, picture.length, box("tref", box("cdsc", u32(2))), ...notes),
      track(2, "meta", box("mebx", Buffer.alloc(8), text(SECRET)), full("nmhd", 0), start + picture.length + between.length, places.length),
      ...notes,
    );
  const ftyp = box("ftyp", text("isom"), u32(0), text("isomav01"));
  const head = cat(ftyp, build(ftyp.length + build(0).length + 8));
  return cat(head, box("mdat", picture, between, places), box("free", text(SECRET)), box("uuid", text(SECRET)));
}

test("a film loses its places, times, maker and names, where they stand, and plays the same", async ({ page }) => {
  const picture = await frame(page);
  for (const how of [{}, { far: true }, { sizes: "stz2" }]) {
    const dirty = film(picture, how);
    const left = await clean(dirty, "video/mp4");
    for (const gone of [SECRET, "WHEN", "mebx", "GoPr", "appl", "cdsc"]) expect(left.includes(gone), gone).toBe(false);
    expect(left.length).toBe(dirty.length);
    expect(left.includes(picture)).toBe(true);
    expect(await seen(page, left, "video/mp4")).toBe(await seen(page, dirty, "video/mp4"));
  }
  const whole = film(picture);
  // What stands after the film in no box is cut off; a film cut short is refused.
  expect((await clean(cat(whole, text(`${SECRET}SEFT`)), "video/mp4")).equals(await clean(whole, "video/mp4"))).toBe(true);
  await expect(clean(whole.subarray(0, whole.length - 200), "video/mp4")).rejects.toBeInstanceOf(Uncleanable);
});

/// A film with sound that isn't compressed, or is as `kind` says, each sample
/// said to be of `one` byte or bytes, and what a car's camera puts after it.
function driven(picture: Buffer, one: number, after: string, kind = "sowt") {
  const whole = film(picture);
  const sound = Buffer.alloc(400, 5);
  const sowt = box(kind, Buffer.alloc(6), u16(1), Buffer.alloc(8), u16(1), u16(16), u32(0), u32(48_000 * 65_536));
  const build = (at: number) =>
    box(
      "trak",
      full("tkhd", 0, WHEN, u32(3), u32(0), u32(4), Buffer.alloc(16), IDENTITY, u32(0), u32(0)),
      box(
        "mdia",
        full("mdhd", 0, WHEN, u32(48_000), u32(200), u32(0)),
        full("hdlr", 0, u32(0), text("soun"), Buffer.alloc(13)),
        box("minf", full("smhd", 0, u32(0)), box("stbl", full("stsd", 0, u32(1), sowt), full("stts", 0, u32(1), u32(200), u32(1)), full("stsc", 0, u32(1), u32(1), u32(200), u32(1)), full("stsz", 0, u32(one), u32(200)), full("stco", 0, u32(1), u32(at)))),
      ),
    );
  // The track goes into the film's head; what it plays, after the film.
  const at = whole.indexOf("moov") - 4;
  const size = whole.readUInt32BE(at);
  const grown = build(0).length;
  const out = cat(whole.subarray(0, at), u32(size + grown), whole.subarray(at + 4, at + size), build(whole.length + grown + 8), whole.subarray(at + size), box("mdat", sound, text(after)));
  for (let i = out.indexOf("stco"); i >= 0 && i < at + size; i = out.indexOf("stco", i + 1)) out.writeUInt32BE(out.readUInt32BE(i + 12) + grown, i + 12);
  return out;
}

test("what a car's camera hides after sound that isn't compressed goes, or the film isn't sent", async ({ page }) => {
  const picture = await frame(page);
  const left = await clean(driven(picture, 2, `freeGPS ${SECRET}`), "video/mp4");
  expect([left.includes(SECRET), left.includes("freeGPS"), left.includes(Buffer.alloc(400, 5)), left.includes(picture)]).toEqual([false, false, true, true]);
  // Where the samples' size is only said to be 1, more of the sound could follow.
  expect((await clean(driven(picture, 1, ""), "video/mp4")).includes(Buffer.alloc(400, 5))).toBe(true);
  await expect(clean(driven(picture, 1, `freeGPS ${SECRET}`), "video/mp4")).rejects.toBeInstanceOf(Uncleanable);
  // Compressed as in the 1990s it takes less than it says, whatever follows.
  for (const kind of ["ima4", "MAC3", "MAC6"])
    for (const one of [1, 2, 34]) await expect(clean(driven(picture, one, "", kind), "video/mp4"), `${kind} ${one}`).rejects.toBeInstanceOf(Uncleanable);
});

test("a browser's own recordings are cleaned and play the same", async ({ page }) => {
  for (const type of ["video/webm", "video/mp4"]) {
    const plain = await recorded(page, type);
    const left = await clean(plain, type);
    expect(left.length, type).toBeGreaterThan(plain.length / 2);
    expect(await seen(page, left, type), type).toBe(await seen(page, plain, type));
    expect(await heard(page, left), type).toBe(await heard(page, plain));
    if (type === "video/webm") expect([plain.includes("Chrome"), left.includes("Chrome")]).toEqual([true, false]);
  }
});

test("a WebM loses its title, time, tags, attachments and what isn't known", async ({ page }) => {
  const size = (n: number) => cat(Buffer.from([0x10 | (n >>> 24)]), u32(n).subarray(1));
  const element = (id: string, ...body: Buffer[]) => cat(Buffer.from(id, "hex"), size(cat(...body).length), ...body);
  const long = Buffer.alloc(400, SECRET);
  const plain = await recorded(page, "video/webm");
  // The notes go before the info the browser wrote.
  const at = plain.indexOf(Buffer.from("1549a966", "hex"));
  const notes = cat(
    element("1549a966", element("7ba9", text(SECRET)), element("4461", Buffer.alloc(8, "T")), element("2ad7b1", Buffer.from([0x0f, 0x42, 0x40])), element("4d80", text(SECRET)), element("5741", text(SECRET))),
    element("1254c367", long),
    element("1941a469", long),
    element("1043a770", long),
    element("ec", text(SECRET)),
    element("4321", text(SECRET)),
  );
  const dirty = cat(plain.subarray(0, at), notes, plain.subarray(at));
  const left = await clean(dirty, "video/webm");
  expect([left.includes(SECRET), left.includes("TTTTTTTT"), left.length]).toEqual([false, false, dirty.length]);
  expect(await seen(page, left, "video/webm")).toBe(await seen(page, plain, "video/webm"));
  // Two joined are refused: the second would be lost.
  await expect(clean(cat(plain, plain), "video/webm")).rejects.toBeInstanceOf(Uncleanable);
  // What its coder starts with can hold an Ogg's notes, or a FLAC's.
  const vorbis = cat(Buffer.from([2, 30, 40]), text("\x01vorbis"), Buffer.alloc(23), text("\x03vorbis"), text(SECRET), Buffer.alloc(13), text("\x05vorbis setup"));
  const flac = cat(text("fLaC"), Buffer.from([0, 0, 0, 4, 1, 2, 3, 4, 0x84, 0, 0, SECRET.length]), text(SECRET));
  for (const start of [vorbis, flac]) {
    const film = cat(plain.subarray(0, at), element("1654ae6b", element("ae", element("83", Buffer.from([2])), element("63a2", start))), plain.subarray(at));
    const without = await clean(film, "video/webm");
    expect([without.includes(SECRET), without.length]).toEqual([false, film.length]);
    if (start === vorbis) expect([without.includes("\x01vorbis"), without.includes("\x05vorbis setup")]).toEqual([true, true]);
  }
  // Words to read along lie among the pictures: such a film is refused.
  const words = element("1654ae6b", element("ae", element("d7", Buffer.from([3])), element("83", Buffer.from([0x11]))));
  await expect(clean(cat(plain.subarray(0, at), words, plain.subarray(at)), "video/webm")).rejects.toBeInstanceOf(Uncleanable);
});

/// A tone of `rate` samples, as WAV.
function wave(...more: Buffer[]) {
  const samples = Buffer.alloc(9600);
  for (let i = 0; i < 4800; i++) samples.writeInt16LE(Math.round(9000 * Math.sin(i / 9)), i * 2);
  const part = (kind: string, body: Buffer) => cat(text(kind), le32(body.length), body, Buffer.alloc(body.length & 1));
  const fmt = cat(Buffer.from([1, 0, 1, 0]), le32(48_000), le32(96_000), Buffer.from([2, 0, 16, 0]));
  const body = cat(text("WAVE"), part("fmt ", fmt), ...more, part("data", samples), ...more);
  return cat(text("RIFF"), le32(body.length), body);
}

test("sound loses its notes and sounds the same", async ({ page }) => {
  await page.goto("/");
  const list = cat(text("LIST"), le32(SECRET.length), text(SECRET));
  expect((await clean(wave(list), "audio/wav")).equals(wave())).toBe(true);

  // Ogg, its notes over two pages; and its pages' sums are right, or no browser plays it.
  const webm = await recorded(page, "audio/webm");
  const packets = opusIn(webm);
  const tags = (words: string) => cat(text("OpusTags"), le32(words.length), text(words), le32(0));
  const plain = oggOf([packets.head, tags("someone"), ...packets.sound]);
  const dirty = oggOf([packets.head, tags(SECRET.repeat(4000)), ...packets.sound]);
  for (const one of [plain, dirty]) {
    const left = await clean(cat(one, text(`TAG ${SECRET}`)), "audio/ogg");
    expect([left.includes(SECRET), left.includes("someone"), left.length]).toEqual([false, false, one.length]);
    expect(await heard(page, left)).toBe(await heard(page, plain));
  }
  // Stray bytes between its pages don't cost the rest of the sound.
  const second = plain.indexOf("OggS", 4);
  await expect(clean(cat(plain.subarray(0, second), text("????"), plain.subarray(second)), "audio/ogg")).rejects.toBeInstanceOf(Uncleanable);

  // MP3 and AAC are known here by how a frame starts.
  const frames = cat(Buffer.from([0xff, 0xfb, 0x90, 0]), Buffer.alloc(413, 7));
  const id3 = cat(text("ID3\x04\0\0"), Buffer.from([0, 0, 0, SECRET.length]), text(SECRET));
  const v1 = cat(text("TAG"), Buffer.alloc(125, SECRET));
  const ape = (head: number) => cat(text("APETAGEX"), le32(2000), le32(32 + SECRET.length), le32(1), Buffer.from([0, 0, 0, head]), Buffer.alloc(8));
  const lyrics = cat(text(`LYRICSBEGIN${SECRET}`), text(String(11 + SECRET.length).padStart(6, "0")), text("LYRICS200"));
  const noted = cat(id3, id3, Buffer.alloc(9), frames, lyrics, ape(0xa0), text(SECRET), ape(0x80), v1);
  expect((await clean(noted, "audio/mpeg")).equals(frames)).toBe(true);
  const foot = cat(id3, text("3DI\x04\0\x10"), id3.subarray(6, 10));
  expect((await clean(cat(frames, foot, v1), "audio/mpeg")).equals(frames)).toBe(true);
  // Some apps leave empty room after the notes, which can end in empty bytes themselves.
  const short = cat(text(`TAG${SECRET}`), Buffer.alloc(125 - SECRET.length));
  const ends = { v1, short, ape: cat(text(SECRET), ape(0)), lyrics, foot, two: cat(ape(0xa0), text(SECRET), ape(0x80), short) };
  for (const room of [1, 3, 126, 5000])
    for (const [name, notes] of Object.entries(ends))
      expect((await clean(cat(frames, notes, Buffer.alloc(room)), "audio/mpeg")).length, `${name}, ${room}`).toBe(frames.length);
  // A name in them can hold the letters that such notes start with.
  const field = (words: string, size: number) => cat(text(words), Buffer.alloc(size - words.length));
  const words = (title: string, artist: string, album: string, end = Buffer.alloc(35)) => cat(text("TAG"), field(title, 30), field(artist, 30), field(album, 30), end);
  const items = cat(text(SECRET), text("ARTISTVINTAGE"));
  const footer = cat(text("APETAGEX"), le32(2000), le32(32 + items.length), le32(1), Buffer.alloc(12));
  for (const notes of [words(SECRET, "VINTAGE", ""), words(SECRET, "someone", "SABOTAGE"), cat(items, footer)])
    for (const room of [36, 64, 100, 200, 5000])
      for (const sound of [frames, cat(text("fLaC"), Buffer.from([0x80, 0, 0, 34]), Buffer.alloc(34, 1), frames)]) {
        const left = await clean(cat(sound, notes, Buffer.alloc(room)), "audio/mpeg").catch((e: unknown) => e);
        expect(left instanceof Uncleanable || (left as Buffer).equals(sound), `${room} after ${notes.toString("latin1", 0, 60)}`).toBe(true);
      }
  // Whatever stands after them, and with a track's number at their end.
  const fifth = words(SECRET, "someone", "", cat(text("2001"), text("a\tb\n"), Buffer.alloc(24), Buffer.from([0, 5, 17])));
  expect(fifth.length).toBe(128);
  expect((await clean(cat(frames, fifth), "audio/mpeg")).equals(frames)).toBe(true);
  // The same letters stand in the name of such notes, here where the others start.
  for (const [first, next] of [[cat(text(SECRET), ape(0)), 99 - 32], [Buffer.alloc(0), 99 - 32]] as const) {
    const second = cat(Buffer.alloc(next, SECRET), text("APETAGEX"), le32(2000), le32(32 + next), le32(1), Buffer.alloc(12));
    const headed = cat(ape(0xa0), Buffer.alloc(next, SECRET), second.subarray(next, next + 20), Buffer.from([0, 0, 0, 0x80]), Buffer.alloc(8));
    for (const room of [0, 40]) for (const notes of [second, headed]) expect((await clean(cat(frames, first, notes, Buffer.alloc(room)), "audio/mpeg")).equals(frames), `${first.length}, ${notes.length}, ${room}`).toBe(true);
  }
  // Notes that say wrongly whether they have a start would take sound with them.
  for (const [start, end] of [[0xa0, 0xa0], [0, 0x80]]) await expect(clean(cat(frames, start ? ape(start) : frames, text(SECRET), ape(end)), "audio/mpeg")).rejects.toBeInstanceOf(Uncleanable);
  // Lengths that would have it look at the same place for ever.
  for (const notes of [cat(text(SECRET), text("APETAGEX"), Buffer.alloc(24)), text(`${SECRET}-00015LYRICS200`)]) await expect(clean(cat(frames, notes), "audio/mpeg")).rejects.toBeInstanceOf(Uncleanable);
  // Empty bytes that belong to the sound stay.
  const quiet = cat(frames, Buffer.alloc(300));
  expect((await clean(quiet, "audio/mpeg")).equals(quiet)).toBe(true);
  // Files that were joined have notes in the middle.
  for (const notes of [id3, v1, fifth]) await expect(clean(cat(frames, notes, frames), "audio/mpeg")).rejects.toBeInstanceOf(Uncleanable);

  const block = (kind: number, body: Buffer) => cat(Buffer.from([kind]), u32(body.length).subarray(1), body);
  const info = Buffer.alloc(34, 1);
  const flac = cat(text("fLaC"), block(0, info), block(4, text(SECRET)), block(6, text(SECRET)), block(0x81, Buffer.alloc(9)), frames);
  const kept = cat(text("fLaC"), block(0x80, info), frames);
  expect((await clean(flac, "audio/flac")).equals(kept)).toBe(true);
  expect((await clean(cat(id3, flac, v1), "audio/flac")).equals(kept)).toBe(true);
  for (const notes of [cat(v1, Buffer.alloc(7)), short, cat(ape(0xa0), text(SECRET), ape(0x80)), cat(lyrics, v1), foot])
    expect((await clean(cat(flac, notes), "audio/flac")).equals(kept)).toBe(true);
  for (const after of [cat(id3, frames), cat(v1, frames), cat(fifth, text("\n")), flac]) await expect(clean(cat(flac, after), "audio/flac")).rejects.toBeInstanceOf(Uncleanable);
  // The letters of its name can come up in the sound.
  const letters = cat(frames, text("fLaC"), frames);
  expect((await clean(cat(kept.subarray(0, kept.length - frames.length), letters), "audio/flac")).subarray(-letters.length).equals(letters)).toBe(true);
});

/// The sound in a WebM of Opus: its head, and each packet.
function opusIn(webm: Buffer) {
  const at = webm.indexOf("OpusHead");
  const sound: Buffer[] = [];
  // Simple blocks of track 1, whose sizes are written in one or two bytes.
  for (let i = webm.indexOf(Buffer.from("1f43b675", "hex")); i < webm.length - 8; i++) {
    if (webm[i] !== 0xa3) continue;
    const wide = Math.clz32(webm[i + 1]) - 23;
    if (wide > 2) continue;
    const size = wide === 1 ? webm[i + 1] & 0x7f : ((webm[i + 1] & 0x3f) << 8) | webm[i + 2];
    const from = i + 1 + wide;
    if (webm[from] !== 0x81 || webm[from + 3] !== 0x80 || from + size > webm.length) continue;
    sound.push(webm.subarray(from + 4, from + size));
    i = from + size - 1;
  }
  expect(sound.length).toBeGreaterThan(3);
  return { head: webm.subarray(at, at + 19), sound };
}

/// Ogg pages of one packet each, or of as much of one as fits.
function oggOf(packets: Buffer[]) {
  const pages: Buffer[] = [];
  let heard = 0;
  packets.forEach((packet, p) => {
    if (p > 1) heard += 960;
    const laces = [...Array.from({ length: Math.floor(packet.length / 255) }, () => 255), packet.length % 255];
    for (let i = 0; i < laces.length; i += 255) {
      const some = laces.slice(i, i + 255);
      const flags = (i > 0 ? 1 : 0) | (pages.length === 0 ? 2 : 0) | (p === packets.length - 1 ? 4 : 0);
      const page = cat(text("OggS\0"), Buffer.from([flags]), le32(heard), le32(0), le32(7), le32(pages.length), le32(0), Buffer.from([some.length, ...some]), packet.subarray(i * 255, (i + 255) * 255));
      let sum = 0;
      for (const byte of page) {
        sum ^= byte << 24;
        for (let b = 0; b < 8; b++) sum = (sum << 1) ^ (sum & 0x80000000 ? 0x04c11db7 : 0);
      }
      page.writeUInt32LE(sum >>> 0, 22);
      pages.push(page);
    }
  });
  return cat(...pages);
}

test("a film or a sound damaged anywhere is refused or cleaned, and it ends", async ({ page }) => {
  const kinds: [Buffer, string][] = [[film(await frame(page)), "video/mp4"], [await recorded(page, "video/webm"), "video/webm"], [wave(), "audio/wav"]];
  // Nothing in it is whole.
  await expect(clean(cat(u32(999), text("free")), "video/quicktime")).rejects.toBeInstanceOf(Uncleanable);
  for (const [whole, type] of kinds) {
    for (let at = 12; at < Math.min(whole.length, 4000); at += 5) {
      const hurt = Buffer.from(whole);
      hurt[at] ^= 0xff;
      const file = fileOf(hurt, "x", type);
      const how = await lookInto(file);
      if (how !== null && typeof how !== "string") await withoutHidden(file, how, "x").catch((e: Error) => expect(e, `${type} ${at}`).toBeInstanceOf(Uncleanable));
    }
  }
});

test("a name says only the kind of file; music keeps its own", () => {
  const how = (sort: Cleaner["sort"], ...ends: string[]): Cleaner => ({ sort, ends, clean: () => [] });
  const named = (name: string, by: Cleaner, ...taken: string[]) => plainName(new File([], name), by, taken);
  expect(named("PXL_20261224_170811.JPG", how("photo", "jpg", "jpeg"))).toBe("photo.jpg");
  expect(named("Anna's house.jpeg", how("photo", "jpg", "jpeg"), "photo.jpeg", "photo-2.jpeg")).toBe("photo-3.jpeg");
  expect(named("GX010042.exe", how("video", "mp4", "mov"))).toBe("video.mp4");
  expect(named("Voice Memo.m4a", how("recording", "m4a"))).toBe("recording.m4a");
  expect(named("Main Street 12.m4a", how("recording", "m4a"))).toBe("recording.m4a");
  expect(named("Adagio in G.mp3", how("recording", "mp3"))).toBe("Adagio in G.mp3");
  // Those that can't be cleaned lose their name at least.
  const camera = (name: string, type = "", ...taken: string[]) => plainName(new File([], name, { type }), cameraKind(new File([], name, { type })), taken);
  expect(camera("DSC_20261224.NEF")).toBe("photo.nef");
  expect(camera("20261224_170811.mts", "", "video.mts")).toBe("video-2.mts");
  expect(camera("Main Street.amr", "audio/amr")).toBe("recording.amr");
  expect(camera("clip", "video/x-new")).toBe("video");
});
