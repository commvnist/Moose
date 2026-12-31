// What films and sound lose before they are sent (src/film.ts, src/sound.ts):
// made here with hidden data put in, cleaned, and played again by a browser.

import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test, expect, chromium, type Page } from "@playwright/test";
import { cameraKind, lookInto, plainName, Uncleanable, type Cleaner, withoutHidden } from "../src/shared/hidden";
import { watchConsole } from "./console";
import { CHROMIUM, FIREFOX, RECORDS, WEBKIT } from "./engine";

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

/// The processor time this process took so far, in ms: unlike the time that
/// passes, it hardly grows while others keep the machine busy.
const worked = () => {
  const { user, system } = process.cpuUsage();
  return (user + system) / 1000;
};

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
  const av01 = box("av01", Buffer.alloc(6), u16(1), Buffer.alloc(4), text("GoPr"), Buffer.alloc(8), u16(64), u16(64), u32(0x480000), u32(0x480000), u32(0), u16(1), coder, u16(24), u16(0xffff), box("av1C", Buffer.from([0x81, 0, 0x0c, 0])), box("colr", text("prof"), text(SECRET)));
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
    // Neither Firefox nor WebKit opens this one before it is cleaned either.
    if (how.sizes && !CHROMIUM) continue;
    const dirty = film(picture, how);
    const before = await seen(page, dirty, "video/mp4");
    const left = await clean(dirty, "video/mp4");
    for (const gone of [SECRET, "WHEN", "mebx", "GoPr", "appl", "cdsc"]) expect(left.includes(gone), gone).toBe(false);
    expect(left.length).toBe(dirty.length);
    expect(left.includes(picture)).toBe(true);
    expect(await seen(page, left, "video/mp4")).toBe(before);
  }
  // So does a track of pictures that isn't the film itself: how much shows through, or a cover.
  for (const kind of ["auxv", "pict"]) {
    const other = film(picture);
    other.write(kind, other.indexOf("vide"), "latin1");
    const left = await clean(other, "video/mp4");
    for (const gone of [SECRET, "GoPr", "appl"]) expect(left.includes(gone), `${kind} ${gone}`).toBe(false);
  }
  const whole = film(picture);
  // What stands after the film in no box is cut off; a film cut short is refused.
  expect((await clean(cat(whole, text(`${SECRET}SEFT`)), "video/mp4")).equals(await clean(whole, "video/mp4"))).toBe(true);
  await expect(clean(whole.subarray(0, whole.length - 200), "video/mp4")).rejects.toBeInstanceOf(Uncleanable);
});

/// A film that comes in two pieces, as a browser or a stream has it: a frame in
/// each, and beside it what none of their heads names. `says` where the size
/// of a frame stands, and `from` what its place is counted.
function inPieces(picture: Buffer, says: "sample" | "piece" | "film", from: "piece" | "file" | "before") {
  const whole = film(picture);
  const head = whole.subarray(0, whole.indexOf("mdat") - 4);
  const entry = head.subarray(head.indexOf("av01", head.indexOf("stsd")) - 4);
  const size = u32(picture.length);
  const flagged = (kind: string, flags: number, ...body: Buffer[]) => box(kind, u32(flags), ...body);
  const track = box(
    "trak",
    full("tkhd", 0, WHEN, u32(1), u32(0), u32(0), Buffer.alloc(16), IDENTITY, u32(64 << 16), u32(64 << 16)),
    box(
      "mdia",
      full("mdhd", 0, WHEN, u32(1000), u32(0), u32(0)),
      full("hdlr", 0, u32(0), text("vide"), Buffer.alloc(13)),
      box(
        "minf",
        full("vmhd", 0, Buffer.alloc(8)),
        box("dinf", full("dref", 0, u32(1), cat(u32(12), text("url "), u32(1)))),
        box("stbl", full("stsd", 0, u32(1), entry.subarray(0, entry.readUInt32BE(0))), full("stts", 0, u32(0)), full("stsc", 0, u32(0)), full("stsz", 0, u32(0), u32(0)), full("stco", 0, u32(0))),
      ),
    ),
  );
  const moov = box("moov", full("mvhd", 0, WHEN, u32(1000), u32(0), u32(0x10000), u16(0x100), Buffer.alloc(10), IDENTITY, Buffer.alloc(24), u32(2)), track, box("mvex", full("trex", 0, u32(1), u32(1), u32(1000), says === "film" ? size : u32(0), u32(0))));
  const start = cat(box("ftyp", text("isom"), u32(0), text("isomav01")), moov);
  const hidden = text(`named by nothing: ${SECRET}`);
  const piece = (nth: number, at: number) => {
    const build = (data: number) =>
      box(
        "moof",
        full("mfhd", 0, u32(nth)),
        box(
          "traf",
          flagged("tfhd", (from === "piece" ? 0x020000 : from === "file" ? 1 : 0) | (says === "piece" ? 16 : 0), u32(1), ...(from === "file" ? [u32(0), u32(0)] : []), ...(says === "piece" ? [size] : [])),
          full("tfdt", 0, u32((nth - 1) * 1000)),
          flagged("trun", 1 | (says === "sample" ? 0x300 : 0), u32(1), u32(data), ...(says === "sample" ? [u32(1000), size] : [])),
          box("uuid", text(SECRET)),
        ),
      );
    const { length } = build(0);
    const data = length + 8 + hidden.length;
    return cat(build(from === "file" ? at + data : data), box("mdat", hidden, picture, hidden));
  };
  const one = piece(1, start.length);
  return cat(start, one, piece(2, start.length + one.length));
}

test("a film that comes in pieces loses what none of them names, and plays the same", async ({ page }) => {
  const picture = await frame(page);
  for (const says of ["sample", "piece", "film"] as const)
    for (const from of ["piece", "file", "before"] as const) {
      const dirty = inPieces(picture, says, from);
      const left = await clean(dirty, "video/mp4");
      const how = `${says} ${from}`;
      expect([left.includes(SECRET), left.includes("named by nothing"), left.length], how).toEqual([false, false, dirty.length]);
      const first = left.indexOf(picture);
      expect([first > 0, left.indexOf(picture, first + 1) > 0], how).toEqual([true, true]);
      expect(await seen(page, left, "video/mp4"), how).toBe(await seen(page, dirty, "video/mp4"));
    }
  // A piece of a track the film doesn't have, or that lies past its end.
  const film = inPieces(picture, "sample", "piece");
  const strange = Buffer.from(film);
  strange.writeUInt32BE(9, strange.indexOf("tfhd") + 8);
  const far = Buffer.from(film);
  far.writeUInt32BE(film.length, far.indexOf("trun") + 12);
  for (const wrong of [strange, far]) await expect(clean(wrong, "video/mp4")).rejects.toBeInstanceOf(Uncleanable);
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
  test.skip(WEBKIT, RECORDS);
  // Firefox built for Linux records no MP4.
  for (const type of FIREFOX ? ["video/webm"] : ["video/webm", "video/mp4"]) {
    const plain = await recorded(page, type);
    const left = await clean(plain, type);
    expect(left.length, type).toBeGreaterThan(plain.length / 2);
    expect(await seen(page, left, type), type).toBe(await seen(page, plain, type));
    expect(await heard(page, left), type).toBe(await heard(page, plain));
    const maker = FIREFOX ? "QTmuxingAppLibWebM" : "Chrome";
    if (type === "video/webm") expect([plain.includes(maker), left.includes(maker)]).toEqual([true, false]);
  }
});

test("a WebM as ffmpeg writes it loses its title, tags and maker, and plays the same", async ({ page }, info) => {
  test.skip(WEBKIT, RECORDS);
  // The one that comes with the browsers.
  const all = chromium.executablePath().split(/[\\/]chromium[^\\/]*[\\/]/)[0];
  const its = readdirSync(all).find((name) => name.startsWith("ffmpeg-"));
  const [from, to] = [info.outputPath("from.webm"), info.outputPath("to.webm")];
  writeFileSync(from, await recorded(page, "video/webm"));
  const notes = ["title", "comment", "location"].flatMap((name) => ["-metadata", `${name}=${SECRET}`]);
  const ffmpeg = join(all, its!, readdirSync(join(all, its!)).find((name) => name.startsWith("ffmpeg"))!);
  execFileSync(ffmpeg, ["-loglevel", "error", "-i", from, "-c", "copy", ...notes, "-metadata:s:v", `title=${SECRET}`, to]);
  const made = readFileSync(to);
  const left = await clean(made, "video/webm");
  expect([SECRET, "Lavf"].map((word) => [made.includes(word), left.includes(word)])).toEqual([[true, false], [true, false]]);
  expect(await seen(page, left, "video/webm")).toBe(await seen(page, made, "video/webm"));
  expect(await heard(page, left)).toBe(await heard(page, made));
});

test("a WebM loses its title, time, tags, attachments and what isn't known", async ({ page }) => {
  test.skip(WEBKIT, RECORDS);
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
  // Beside a frame, in the group that says more of it; and no sum is left that no longer holds.
  const block = Buffer.from([0x81, 0, 0, 0x80, 1, 2, 3, 4]);
  const group = (...more: Buffer[]) => element("a0", element("a1", block), element("9b", Buffer.from([40])), ...more);
  const cluster = (...more: Buffer[]) => element("1f43b675", element("bf", text("SUM!")), element("e7", Buffer.from([0x7f, 0xff])), ...more);
  const beside = cat(plain, cluster(group(element("ec", text(SECRET)), element("4321", long), element("75a1", element("a6", element("a5", text("shows through")))))));
  // Only a segment that says no length takes one more.
  expect(plain.subarray(plain.indexOf(Buffer.from("18538067", "hex")) + 4)[0]).toBe(1);
  const freed = await clean(beside, "video/webm");
  expect([freed.includes(SECRET), freed.includes("SUM!"), freed.length]).toEqual([false, false, beside.length]);
  expect([freed.includes(element("a1", block)), freed.includes("shows through")]).toEqual([true, true]);
  // Two joined are refused: the second would be lost.
  await expect(clean(cat(plain, plain), "video/webm")).rejects.toBeInstanceOf(Uncleanable);
  // What its coder starts with can hold an Ogg's notes, or a FLAC's.
  const vorbis = cat(Buffer.from([2, 30, 40]), text("\x01vorbis"), Buffer.alloc(23), text("\x03vorbis"), text(SECRET), Buffer.alloc(13), text("\x05vorbis setup"));
  const flac = cat(text("fLaC"), Buffer.from([0, 0, 0, 34]), Buffer.alloc(34, 1), Buffer.from([3, 0, 0, SECRET.length]), text(SECRET), Buffer.from([0x84, 0, 0, SECRET.length]), text(SECRET));
  const opus = cat(text("OpusHead\x01\x01"), Buffer.alloc(9), text(SECRET));
  for (const start of [vorbis, flac, opus]) {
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
  return waveOf(Buffer.alloc(0), ...more);
}
/// The same, that says `longer` of how it is played.
function waveOf(longer: Buffer, ...more: Buffer[]) {
  const samples = Buffer.alloc(9600);
  for (let i = 0; i < 4800; i++) samples.writeInt16LE(Math.round(9000 * Math.sin(i / 9)), i * 2);
  const part = (kind: string, body: Buffer) => cat(text(kind), le32(body.length), body, Buffer.alloc(body.length & 1));
  const fmt = cat(Buffer.from([1, 0, 1, 0]), le32(48_000), le32(96_000), Buffer.from([2, 0, 16, 0]), longer);
  const body = cat(text("WAVE"), part("fmt ", fmt), ...more, part("data", samples), ...more);
  return cat(text("RIFF"), le32(body.length), body);
}

test("sound loses its notes and sounds the same", async ({ page }) => {
  test.skip(!CHROMIUM, "its sound is cut out of a recording as Chromium lays it out");
  await page.goto("/");
  const list = cat(text("LIST"), le32(SECRET.length), text(SECRET));
  expect((await clean(wave(list), "audio/wav")).equals(wave())).toBe(true);
  // What is kept says how it is played, once, and no more than its kind has to say.
  const more = cat(u16(22).reverse(), Buffer.alloc(22, 1));
  expect((await clean(waveOf(more, list), "audio/wav")).equals(waveOf(u16(0)))).toBe(true);
  const kindOf = (made: Buffer) => {
    made.writeUInt16LE(0xfffe, 20);
    return made;
  };
  expect((await clean(kindOf(waveOf(more, list)), "audio/wav")).equals(kindOf(waveOf(more)))).toBe(true);
  // An odd length has room after it, which can hold a letter.
  const odd = (last: string) => kindOf(waveOf(cat(u16(5).reverse(), Buffer.alloc(5, 1), text(last))));
  expect((await clean(odd("S"), "audio/wav")).equals(kindOf(waveOf(cat(u16(5).reverse(), Buffer.alloc(5, 1)))))).toBe(true);
  const fact = (words: string) => cat(text("fact"), le32(4 + words.length), le32(4800), text(words));
  // One that forgets how much more it says.
  expect((await clean(kindOf(waveOf(cat(u16(0), Buffer.alloc(22, 1)))), "audio/wav")).equals(kindOf(waveOf(more)))).toBe(true);
  // Recorded as it came, its length unknown, with notes put after it; and one that was cut.
  const endless = (length: number, ...after: Buffer[]) => {
    const made = cat(wave(), ...after);
    made.writeUInt32LE(length, 40);
    return made;
  };
  const v1 = cat(text("TAG"), text(SECRET), Buffer.alloc(125 - SECRET.length));
  for (const after of [[], [list], [list, fact(""), list], [list, v1], [v1]]) expect((await clean(endless(0xffffffff, ...after), "audio/wav")).equals(wave())).toBe(true);
  const id3 = cat(text("ID3\x04\0\0"), Buffer.from([0, 0, 0, SECRET.length]), text(SECRET));
  const apeEnd = cat(text("APETAGEX"), le32(2000), Buffer.alloc(20));
  for (const after of [[list, Buffer.alloc(2)], [list, text("\r\n")], [list, text(SECRET), apeEnd], [id3], [v1, text("\r\n")], [list.subarray(0, 20)]]) await expect(clean(endless(0xffffffff, ...after), "audio/wav")).rejects.toBeInstanceOf(Uncleanable);
  await expect(clean(endless(20_000, list), "audio/wav")).rejects.toBeInstanceOf(Uncleanable);
  const half = wave().subarray(0, 36);
  expect((await clean(cat(half, fact(SECRET), wave().subarray(36)), "audio/wav")).includes(SECRET)).toBe(false);
  for (const made of [waveOf(text(SECRET)), waveOf(cat(u16(0), text(SECRET))), wave(half.subarray(12)), wave(fact("")), wave(Buffer.alloc(8_000_000, fact("")))]) await expect(clean(made, "audio/wav")).rejects.toBeInstanceOf(Uncleanable);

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
  // Cut, with notes for the end of its last page: that page goes.
  const lastPage = plain.lastIndexOf("OggS");
  for (const words of [text(SECRET), Buffer.alloc(3000, SECRET)])
    for (const left of [4, 26, 27, 40, 60, plain.length - lastPage - 5]) expect((await clean(cat(plain.subarray(0, lastPage + left), words), "audio/ogg")).equals(await clean(plain.subarray(0, lastPage), "audio/ogg"))).toBe(true);
  // Two joined, of one number.
  const twice = await clean(cat(dirty, plain), "audio/ogg");
  expect([twice.includes(SECRET), twice.length]).toEqual([false, dirty.length + plain.length]);
  // Channels mixed by numbers it brings: 4 of them, from 2 and 1.
  const mixed = cat(packets.head.subarray(0, 9), Buffer.from([4]), packets.head.subarray(10, 18), Buffer.from([3, 2, 1]), Buffer.alloc(24, 1));
  expect((await clean(oggOf([mixed, tags(SECRET), ...packets.sound]), "audio/ogg")).includes(SECRET)).toBe(false);
  // Words after what says how it is played; and many notes, which take no longer for each.
  await expect(clean(oggOf([cat(packets.head, text(SECRET)), tags("someone"), ...packets.sound]), "audio/ogg")).rejects.toBeInstanceOf(Uncleanable);
  const began = worked();
  const large = await clean(oggOf([packets.head, tags(SECRET.repeat(400_000)), ...packets.sound]), "audio/ogg");
  expect([large.includes(SECRET), worked() - began < 5_000]).toEqual([false, true]);
});

/// `body` with the sum a FLAC's frame ends in, its head's own put at `at`.
function summed(head: number[], body: Buffer) {
  const sum = (b: Uint8Array, bits: number, by: number) =>
    b.reduce((sum, byte) => {
      sum ^= byte << (bits - 8);
      for (let i = 0; i < 8; i++) sum = (sum << 1) ^ (sum & (1 << (bits - 1)) ? by : 0);
      return sum & ((1 << bits) - 1);
    }, 0);
  const all = cat(Buffer.from([...head, sum(Buffer.from(head), 8, 7)]), body);
  return cat(all, u16(sum(all, 16, 0x8005)));
}

test("of an MP3, an AAC or a FLAC only the sound is left, whatever stands around it", async () => {
  // What a frame says of itself is all that is looked at, so these hold no real sound.
  // An MP3's say that each is full of it.
  const mp3 = mp3Frame(0, 381, 7);
  const aac = cat(Buffer.from([0xff, 0xf1, 0x50, 0x80, 400 >> 3, ((400 & 7) << 5) | 31, 0xfc]), Buffer.alloc(393, 7));
  const three = (one: Buffer) => cat(one, one, one);
  // The last one's place, silent.
  const quiet = (one: Buffer) => (one[1] === 0xfb ? cat(one.subarray(0, 4), Buffer.alloc(one.length - 4)) : cat(one.subarray(0, 4), Buffer.from([16 >> 3, ((16 & 7) << 5) | 31, 0xfc, 0x21, 0, 0x49, 0x90, 2, 0x19, 0, 0x23, 0x80])));
  const id3 = cat(text("ID3\x04\0\0"), Buffer.from([0, 0, 0, SECRET.length]), text(SECRET));
  const field = (words: string, size: number) => cat(text(words), Buffer.alloc(size - words.length));
  const v1 = cat(text("TAG"), field(SECRET, 30), field("VINTAGE", 30), field("SABOTAGE", 30), text("2001a\tb\n"), Buffer.alloc(24), Buffer.from([0, 5, 17]));
  expect(v1.length).toBe(128);
  const ape = (head: number, size = 32 + SECRET.length) => cat(text("APETAGEX"), le32(2000), le32(size), le32(1), Buffer.from([0, 0, 0, head]), Buffer.alloc(8));
  const headed = cat(ape(0xa0), text(SECRET), ape(0x80));
  const lyrics = cat(text(`LYRICSBEGIN${SECRET}`), text(String(11 + SECRET.length).padStart(6, "0")), text("LYRICS200"));
  const foot = cat(id3, text("3DI\x04\0\x10"), id3.subarray(6, 10));
  // Its title goes on as the name of another kind does.
  const exit = cat(text("TAG"), field("EXIT", 30), text(SECRET), Buffer.alloc(75));
  expect(exit.length).toBe(128);
  const known = { v1, exit, headed, lyrics, foot, "all of them": cat(lyrics, headed, text(SECRET), ape(0x80), v1), "a wrong size": cat(ape(0xa0, 0), text(SECRET)) };
  // Those without a start of their own, those cut or changed, and of a kind nobody knows.
  const unknown = { headless: cat(text(SECRET), ape(0)), numbers: text(`${SECRET}-00015LYRICS200`), cut: v1.subarray(3), "a kind of its own": cat(Buffer.from([1, 2, 3]), text(`NEWNOTES${SECRET}`), Buffer.alloc(3000, SECRET)) };

  for (const [type, one] of [["audio/mpeg", mp3], ["audio/aac", aac]] as const) {
    const whole = three(one);
    const sound = cat(one, one, quiet(one));
    expect((await clean(whole, type)).equals(sound)).toBe(true);
    await expect(clean(one, type)).rejects.toBeInstanceOf(Uncleanable);
    // With the sum of what it held, which its silence hasn't.
    const checked = cat(Buffer.from([one[0], one[1] & 0xfe]), one.subarray(2, 4), ...(one === mp3 ? [Buffer.alloc(2, 7), mp3Frame(0, 379).subarray(4, 36), one.subarray(38)] : [one.subarray(4)]));
    expect((await clean(three(checked), type)).equals(cat(checked, checked, quiet(one)))).toBe(true);
    expect((await clean(cat(id3, id3, Buffer.alloc(9), headed, whole), type)).equals(sound)).toBe(true);
    for (const room of [0, 1, 36, 126, 5000])
      for (const after of [Buffer.alloc(0), text("\n"), text("stray")]) {
        for (const [name, notes] of [...Object.entries(known), ...Object.entries(unknown)]) expect((await clean(cat(whole, notes, after, Buffer.alloc(room)), type)).equals(sound), `${type}, ${name}, ${room}, ${after}`).toBe(true);
      }
    // A recording that was cut, with notes put after it, which its last frame then seems to hold.
    for (const room of [0, 1, 128, 1000])
      for (const [name, notes] of [...Object.entries(known), ...Object.entries(unknown)])
        for (let left = 8; left < one.length; left += room ? 7 : 1) {
          const cut = await clean(cat(whole, one.subarray(0, left), notes, Buffer.alloc(room)), type);
          expect(cut.equals(sound) || cut.equals(cat(whole, quiet(one))), `${type}, ${name}, ${left}, ${room}`).toBe(true);
        }
    // A recording that was cut, joined to one with notes that end within its last frame: that one is
    // silent, or an AAC refused.
    const room = Buffer.from([0, 0, 1, 0]);
    for (const notes of [cat(id3.subarray(0, 6), room, text(SECRET), Buffer.alloc(128 - SECRET.length)), v1, cat(headed, Buffer.alloc(200))])
      for (let left = 8; left < one.length; left += 3) {
        const made = cat(one, one.subarray(0, left), notes, whole);
        const joined = await clean(made, type).catch((e) => e);
        if (joined instanceof Uncleanable) continue;
        expect(joined.includes(SECRET.slice(-8)), `${type}, ${left}`).toBe(false);
        expect(one === mp3 && joined.length <= made.length).toBe(true);
      }
    // One whose room starts right where its frame ends.
    const roomy = clean(cat(one, one, Buffer.alloc(50), whole), type);
    if (one === aac) await expect(roomy).rejects.toBeInstanceOf(Uncleanable);
    else expect((await roomy).equals(cat(one, quiet(one), Buffer.alloc(50), sound))).toBe(true);
    // Room after each frame.
    await expect(clean(cat(...Array.from({ length: 30 }, () => cat(one, Buffer.alloc(1)))), type)).rejects.toBeInstanceOf(Uncleanable);
    // Files that were joined: what is sound and what isn't can't be told.
    for (const notes of [id3, v1, headed, text(SECRET)]) await expect(clean(cat(whole, notes, whole), type)).rejects.toBeInstanceOf(Uncleanable);
    for (const more of [one === mp3 ? three(aac) : three(mp3), cat(text("fLaC"), Buffer.from([0x80, 0, 0, 34]), Buffer.alloc(34, 1))]) await expect(clean(cat(whole, more), type)).rejects.toBeInstanceOf(Uncleanable);
  }

  const block = (kind: number, body: Buffer) => cat(Buffer.from([kind]), u32(body.length).subarray(1), body);
  // Its last 16 are the sum of the whole sound, which goes.
  const info = Buffer.alloc(34, 1);
  const infoKept = cat(info.subarray(0, 18), Buffer.alloc(16));
  // By number, with one whose sum comes out by chance half way through it too.
  // Each writes its two channels in another way, as real ones do.
  const flacFrame = (n: number, body = Buffer.alloc(300, n + 1)) => summed([0xff, 0xf8, 0xc9, [0x18, 0x88, 0x98, 0xa8][n], n], body);
  const chance = cat(flacFrame(2).subarray(6), Buffer.alloc(300, 9));
  const plain = cat(...[0, 1, 2].map((n) => flacFrame(n)));
  // One whose sum ends in an empty byte.
  const empty = Array.from({ length: 5000 }, (_, i) => flacFrame(2, Buffer.concat([Buffer.alloc(300, 5), u16(i)]))).find((f) => f.at(-1) === 0 && f.at(-2) !== 0)!;
  const bothEmpty = flacFrame(2, flacFrame(2).subarray(6));
  expect([bothEmpty.at(-1), bothEmpty.at(-2)]).toEqual([0, 0]);
  const last = flacFrame(2).length;
  for (const [sound, end] of [[plain, last], [cat(flacFrame(0), flacFrame(1), flacFrame(2, chance)), flacFrame(2, chance).length], [cat(flacFrame(0), flacFrame(1), empty), empty.length], [cat(flacFrame(0), flacFrame(1), bothEmpty), bothEmpty.length]] as const) {
    const whole = cat(text("fLaC"), block(0, info), block(4, text(SECRET)), block(3, text(SECRET)), block(0, cat(info, text(SECRET))), block(6, text(SECRET)), block(0x81, Buffer.alloc(9)), sound);
    const kept = cat(text("fLaC"), block(0x80, infoKept), sound);
    expect((await clean(whole, "audio/flac")).equals(kept)).toBe(true);
    for (const room of [0, 1, 36, 5000]) {
      for (const [name, notes] of Object.entries(known))
        for (const after of ["", "\n"]) {
          const left = await clean(cat(id3, whole, Buffer.alloc(room), notes, text(after), Buffer.alloc(room)), "audio/flac");
          // Empty bytes after it may be its sum.
          const over = left.subarray(kept.length);
          expect([left.subarray(0, kept.length).equals(kept), over.length <= Math.min(room, 2), over.every((n) => n === 0)], `${name}, ${room}`).toEqual([true, true, true]);
        }
      for (const notes of Object.values(unknown)) expect((await clean(cat(whole, notes, Buffer.alloc(room)), "audio/flac")).equals(kept.subarray(0, kept.length - end))).toBe(true);
    }
    for (const notes of [v1, cat(id3, Buffer.from(Array.from({ length: 200_000 }, (_, i) => (i * i * 7919) >> 5)))]) expect((await clean(cat(whole, flacFrame(3).subarray(0, 200), notes), "audio/flac")).equals(kept)).toBe(true);
    // At another pitch, or going on with one channel.
    const other = [0, 1].map((n) => summed([0xff, 0xf8, 0xca, 0x18, n], Buffer.alloc(300, n + 1)));
    const mono = [3, 4].map((n) => summed([0xff, 0xf8, 0xc9, 0x08, n], Buffer.alloc(300, n + 1)));
    // Made to look like a frame's start or end at every few bytes.
    const heads = cat(...Array.from({ length: 110_000 }, (_, i) => summed([0xff, 0xf8, 0xca, 0x08, 0xf0 | (i >> 17), 0x80 | ((i >> 11) & 63), 0x80 | ((i >> 5) & 63), 0x80 | ((i << 1) & 63)], Buffer.alloc(0)).subarray(0, 9)));
    for (const first of [cat(info, text(SECRET)), Buffer.alloc(18)]) await expect(clean(cat(text("fLaC"), block(0x80, first), sound), "audio/flac")).rejects.toBeInstanceOf(Uncleanable);
    for (const made of [heads, Buffer.alloc(330_000, Buffer.from([1, 0x80, 5]))]) await expect(clean(cat(whole, made), "audio/flac")).rejects.toBeInstanceOf(Uncleanable);
    for (const more of [whole, cat(v1, whole), cat(text(SECRET), flacFrame(3)), cat(text("fLaC"), block(0x80, info), ...other), cat(...other), cat(...mono)]) await expect(clean(cat(whole, more), "audio/flac")).rejects.toBeInstanceOf(Uncleanable);
  }
});

/// A frame of an MP3 whose sound starts `back` bytes before it and takes
/// `bytes`: tones of nothing and what coders fill up with, which are ones, or
/// `sound` over and over.
function mp3Frame(back: number, bytes: number, sound = 0xff) {
  const b = Buffer.alloc(417);
  b.set([0xff, 0xfb, 0x90, 0]);
  for (let i = 4; i < Math.min(36 + bytes - back, 417); i++) b[i] = i < 36 ? 0 : sound;
  // Nine bits of where it starts, eleven of other things, then the length in
  // bits of each half of each channel, 59 apart.
  b[4] = back >> 1;
  b[5] = (back & 1) << 7;
  for (let i = 0; i < 4; i++)
    for (let bit = 0; bit < 12; bit++) if ((bytes * 2) & (0x800 >> bit)) b[4 + ((20 + 59 * i + bit) >> 3)] |= 0x80 >> ((20 + 59 * i + bit) & 7);
  return b;
}

test("nothing is left in the frame before the place where another MP3 was joined on", async () => {
  const sound = () => [mp3Frame(0, 300), mp3Frame(81, 400), mp3Frame(62, 440), mp3Frame(3, 370)];
  const info = mp3Frame(0, 0);
  info.write("Info\0\0\0\x07", 36, "latin1");
  // Where in the file each hundredth of it is: rising numbers, letters among them.
  for (let i = 0; i < 100; i++) info[52 + i] = Math.round(i * 2.55);
  info.write("LAME3.100", 156, "latin1");
  const cut = (note: Buffer, frame = mp3Frame(14, 390)) => cat(frame.subarray(0, 417 - note.length), note);
  const quiet = cat(Buffer.from([0xff, 0xfb, 0x90, 0]), Buffer.alloc(413));
  // Of no kind that is known: by numbers alone, in letters, and in wide ones.
  const numbers = Buffer.from([1, 9, ...Array.from({ length: 58 }, (_, i) => (i * 37) | 0x80)]);
  const words = text(`\x05made by Anna, ${SECRET}\x01`);
  const wide = Buffer.from(`Anna's phone, ${SECRET}`, "utf16le");
  const last = (made: Buffer) => cat(made.subarray(0, -417), quiet);
  const silenced = async (...parts: Buffer[]) => clean(cat(...parts), "audio/mpeg");

  // Before one that says how long it is, whatever it was.
  for (const note of [numbers, words, wide]) {
    const [one, two] = [sound(), sound()];
    const left = await silenced(...one, cut(note), info, ...two);
    expect(left.equals(last(cat(...one, quiet, info, ...two)))).toBe(true);
  }
  // Before one that doesn't, by where the sound ends.
  const script = Buffer.from("Запись сделала Анна Петрова");
  for (const note of [numbers, words, wide, script]) {
    const [one, two] = [sound(), sound()];
    expect((await silenced(...one, cut(note), ...two)).equals(last(cat(...one, quiet, ...two)))).toBe(true);
  }
  // And where it takes all the room there is.
  for (const note of [words, wide, script, text("Anna Visser 0612345678")]) {
    const [one, two] = [sound(), sound()];
    expect((await silenced(...one, cut(note, mp3Frame(14, 395)), ...two)).equals(last(cat(...one, quiet, ...two)))).toBe(true);
  }
  // Of so many that not all could be told, none goes with words in it.
  const joined = (n: number, note: Buffer) => Array.from({ length: n }, () => [...sound(), cut(note, mp3Frame(14, 395))]).flat();
  expect((await silenced(...joined(20, words), ...sound())).includes(SECRET)).toBe(false);
  await expect(silenced(...joined(21, words), ...sound())).rejects.toBeInstanceOf(Uncleanable);
  // Room that reaches back over more than one frame is emptied in each.
  const reach = [mp3Frame(0, 100), mp3Frame(281, 20)];
  for (const [i, from] of [[0, 136], [1, 36]]) reach[i].fill(0xff, from);
  // The second one's sound is in the first; what lies after it, up to where the third one's starts, is nobody's.
  const [one, two] = [sound(), sound()];
  const emptied = await silenced(...one.slice(0, 1), reach[0], reach[1], mp3Frame(300, 681), ...two);
  const at = 417;
  expect(emptied.subarray(at + 136, at + 156).every((n) => n === 0xff)).toBe(true);
  expect(emptied.subarray(at + 156, at + 417).every((n) => n === 0)).toBe(true);
  expect(emptied.subarray(at + 417 + 36, at + 417 + 117).every((n) => n === 0)).toBe(true);
  expect(emptied.subarray(at + 417 + 117, at + 834).every((n) => n === 0xff)).toBe(true);
  // One whose sound would go on into the next, which starts anew.
  expect((await silenced(...one, mp3Frame(14, 420), ...two)).equals(last(cat(...one, quiet, ...two)))).toBe(true);

  // Alone, all of its sound stays, and what says how long it is.
  const long = Array.from({ length: 30 }, sound).flat();
  expect((await silenced(info, ...long)).equals(last(cat(info, ...long)))).toBe(true);
  // As in LAME's: silence uses none of the room before it, and its name fills room up that is only
  // known to be nobody's a frame later. Nothing but the name goes.
  const reached = [mp3Frame(0, 100).fill(0xff, 287), mp3Frame(281, 0).fill(0xff, 36)];
  const paused = cat(...long, mp3Frame(0, 100), mp3Frame(0, 0), ...long, ...reached, mp3Frame(511, 700), ...long);
  const [named, bare] = [Buffer.from(paused), Buffer.from(paused)];
  for (const [frame, from, end] of [[long.length, 136, 417], [2 * long.length + 2, 136, 287]]) {
    named.fill("LAME3.100" + "U".repeat(300), frame * 417 + from, frame * 417 + end, "latin1");
    bare.fill(0, frame * 417 + from, frame * 417 + end);
  }
  expect((await silenced(named)).equals(last(bare))).toBe(true);
  // So it does in one that starts each frame anew, and fills it up with its coder's name.
  const filled = () => mp3Frame(0, 340).fill("LAME3.100UUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUUU", 376, 417, "latin1");
  const each = Array.from({ length: 30 }, filled);
  expect((await silenced(...each)).equals(last(cat(...each.map((f) => Buffer.from(f).fill(0, 376)))))).toBe(true);
});

/// Thirteen frames of clicks, written by LAME 3.100 at a rate that varies.
const CLICKS = Buffer.from("//sQxFqDwAABpAAAACAAADSAAAAE/0NC6Cb6FZEAOvxTc1xTTThQcUNkZYQ01izjQBA0M2hL41EC4v/////0U1ZA4AAaAIWuxBUiqIYAGbAquZqRpemiWTyaEAthjIlpmZiOWauiphr/+xDEhAPAAAGkAAAAIAAANIAAAASnKNGlwVx///////oRsQjbpsyRwQMXfWgJpJnpj1mAcLEY4wfBnNnpmgmgiZ65GZotFNGIYDGYfIP5lwG7Gfsg1/////////+hugeuSQO65SOBfv/7MMStgAAAAaQUAAAnUULi9z3gABgbbs2cVK9CteBmBDbGc+TSYtYT5gJgDmMKSOZbJiZmAjameYV8Y9wpRhxA+GFQOgZShdBlzDSGe+X+ZLY6///////////////////skXC3ydCVi+1Y//////////////zDVBzMEALMxRRiTGRDdMjgdIxjBTjEcCcVhFAyFY7Hg8GYqEIgDP/7oMQGgDnN3xO574AAAAA0g4AABAMZ0nAxWw3VbX4/zMQQTMo1Z6nhr/OU+fQ618cm4ocv8woYQrMNKBVwuAALP/zB8Q24w7IiPMtyMvYSl6vr/8zj5B/MTbIZjHpxSowtUIaFABEKAAqbC7v//MLdHSDKbzCgzf1BUMU4JazJTh2sEgASf4yAICEAASC///zEghJMwWYRfMb2InTKPjBExCkfKMgpHGlbS3K+CQADWitX///8xOcVEMBDCMDEUxdQxz0icMM0GOTG1hlMxhQa3Wkhk4as0BMuT1////8wHsCBMJYDszE4BeMwmUTQMWFFWjFZRgwwQAD5MEjCwDEAxPJW12Gj13dXkpU77wf/////mEiCXJi0QtiYvcNdmC3hABgT4MqYXoHlmEIiPRiyou0YyWOaGDjBapg/AAjZhpmLKYpK41EWZNKi///////+YJ+DmGCtBkZiDQj2YnoLcmDHhVhhJIKUYBiAnmCMhXhh54iwYneLgGDbBi5heARWYMAC0mBiBHphsQgnYhmJM9cGQUztR1nzpSKMuDHP/////////zCIAoMwMUF+MGHBQjBEQSAwBsCuME/BnjB/Qlz/////////////9or6xV9mVRNsSh//////////////5+P/8227zg8PMopg0WcH4cQ3yfTsU0M7p4mBsFuOcgjBwJEGNS4ZvP/7EMQZg8AAAaQAAAAgAAA0gAAABODJ3QOvwU2WszGSXNnOl1G0ds1KWTaBeEAXOBSczK3DgsMn56cl5MIzJCQNiNY2IWjktaMyMs2kxza0JjcedRpjxnJY2chkJwtEncpccKfRjkvG//sQxEMDwAABpAAAACAAADSAAAAEOwkYLFgBIxoVTNPZO6ECPJD5uY9HM2aaFMZl0ZgZmmXT6a9Zxkxfm8oKceppmtwG+352tLYfd+DHEM3ic102jfEEN3HQ6vMzksfOEos4jRjKynP/+xDEbIPAAAGkAAAAIAAANIKAAARPIs0kvzCoQMID8ycSWSOm67buxIJNL6Q7REjbzGNcGI3afx4jl9zC5zNXsU1mUTFKENgtw3rFDMDZOBQ85NWzNLSNwtg3THMKtuXzEslk3bn6Q//7cMSWAD8iFzm5zgABOIalc5IwAIdDjjUcODIQ7jMzisHN5oE6I4DTyAM7EA0aDzHReMgHUywNzGhZHBaZsSJqRZmRVobpfxxmhGaHCcAgv//MN9z1zm+98ykFDTLFN1vk3GbzpEsOSSA4Uijt8fN3ts2WbTgyaMjB4w4EjAJSNLK441UTLq0NZqA1W2DEQvGA4YrDRhw5mrmabkgJltpG/4YcnrBmpsm6nP//zDff/////////////w4AGDwiYVCoGEZiIMGFAkBhB/////////////+YQDKApBYvdKEExZIy6b71AwAHihQocWFSLCIVBpq4xwKAgJQ6AhtZ2DUGnlTolDUOlga2cSysseER6Cqw1/5U6VDUGlA1yv6j3BWCrix4RP/8GoilTolOyM9VAABBBDDCBAD/+xDEBAPAAAGkAAAAIAAANIAAAAQA8SxH8XmeAgAzzws/8ZMkxSH+GCBBgN5wsf/8N/AcANAWOAP//wtPDBYN5AscC0wG6f/+GMwxmGQAwQF9AwOGC///w6cQgDpA5QQjDpwxmHsB0v/7EMQtg8AAAaQAAAAgAAA0gAAABH///hjAPbDpwxmHsB0gXUB7YdOF9xCD////8OkC+ghGIBhdWIQCAAXUCMxAMLqxPAnAMYCe/////////8TmHLi0ClA5QZ8WP//////////////j//sQxFcDwAABpAAAACAAADSCgAAE8fg4PCzh8BNKxQ5DKmktqbJJpt52HXd0ackrAmlG9HMauHhzSfnbOS2zATWbLNsss1HMDo9OaS2ppEVmgFIa4Vh3vpGpp2dUrrAmlPMZyCxkc+n/+5DEgIAUUhcTOHgAB6k75rc5wACl0SAk+eG7ZqmhHX7QeP7jAW4vKwIEE4zgYhokmLguZFG5qqknaLieS7pqmlHbbs6TzMBdF5RUFGbQSAhAYbEJqAhGCAseV6xqilncLyeS55qWkHcbwyp0oU0l9YSZGGRs85mPySZrIpvhOGajkaKKh4/iGoKGdsu54bamm50dntx33ROE+0icGIyZ2jj7DNJpc1SYzoDkNaLg2EbjsMFNqtc22ezSUxOvWc7dizRckOp1o67cDQEVOiUs6RVdfv/1/+d8kBvJ4G8EIeTnJw2FnA0aeopxyKQHFEoe5sJzeZmdYEcznBzOZGZnecekpxiHmWWwcJhhvtzGSF+buef//////+cjTZ8a4HSKEcuTx9G/nV6ic3UJ9bDHYq0c8UR9nHnbbGdBUp9bIHcrQbaXJjdRG02sa3QxiRBmslqaOJ5g8wGkUkZjAwgHJmo1mMBMBAQY/Hn///z9d3vmtdMOAIxmKTEojMNgExgKDEgiMNAD/////////////9ROHoyKgBhr+hQE/+skKD3/+xDEAAPAAAGkHAAAIAAANIAAAAQBg0Hh8Lh8Tg4HAQBgH/gZupphojmcaTf/l00NzEbD2N6Fkn/RkDgADrXy7PVF83/AQB4CQAM2JZUkNOoTQv/2hjQAW000LYiMNWfS9TQ1TpP//w==", "base64");
const CLICK_SIZES = [104, 104, 156, 522, 104, 104, 104, 313, 104, 104, 104, 417, 104];

test("a note in the sound's place shows where another MP3 was joined on in its middle", async () => {
  let at = 0;
  const frames = CLICK_SIZES.map((size) => CLICKS.subarray(at, (at += size)));
  const silence = (frame: Buffer) => Buffer.from(frame).fill(0, 4);
  const made = await clean(CLICKS, "audio/mpeg");
  expect(made.equals(cat(...frames.slice(0, -1), silence(frames.at(-1)!)))).toBe(true);
  // Of numbers alone, which nothing tells from sound but that it doesn't end where it should.
  const note = Buffer.from([1, 9, ...Array.from({ length: 14 }, (_, i) => (i * 37) | 0x80)]);
  const joined = cat(...frames.slice(0, 9), frames[9].subarray(0, -note.length), note, ...frames.slice(4));
  const left = await clean(joined, "audio/mpeg");
  expect(left.length).toBe(joined.length);
  expect(left.includes(note)).toBe(false);
  // What belongs to neither place is still there. The two before the cut lose
  // what they held of the cut one's sound.
  const first = cat(...frames.slice(0, 7));
  expect(left.subarray(0, first.length).equals(first)).toBe(true);
  expect(left.subarray(-frames[12].length - frames[11].length, -frames[12].length).equals(frames[11])).toBe(true);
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

test("a large sound made of what looks like notes takes no minutes", async () => {
  const size = 32 << 20;
  const endless = cat(wave().subarray(0, 40), le32(0xffffffff));
  const mp3 = cat(Buffer.from([0xff, 0xfb, 0x90, 0]), Buffer.alloc(413, "APETAGE"));
  const began = worked();
  for (const fill of ["A", "APETAGE", "LIS", "L\0\0\0", "ID3", "\0"]) await clean(cat(endless, Buffer.alloc(size, fill, "latin1")), "audio/wav").catch((e) => expect(e).toBeInstanceOf(Uncleanable));
  await clean(Buffer.alloc(mp3.length * 80_000, mp3), "audio/mpeg");
  // 12 seconds on a busy machine, where each letter once took minutes.
  expect(worked() - began).toBeLessThan(40_000);
});

test("a picture or a film made of millions of pieces is refused before they fill the memory", async () => {
  const many = (head: Uint8Array, piece: Uint8Array) => cat(head, Buffer.alloc(piece.length * 600_000, piece));
  const riff = many(cat(text("RIFF"), le32(8 * 600_000 + 4), text("WEBP")), cat(text("ANMF"), le32(0)));
  const made: [Buffer, string][] = [
    [many(box("ftyp", text("isom\0\0\0\0")), box("mdat")), "video/mp4"],
    [many(box("ftyp", text("heic\0\0\0\0")), box("free")), "image/heic"],
    [many(Buffer.from([0xff, 0xd8]), Buffer.from([0xff, 0xdb, 0, 2])), "image/jpeg"],
    [many(text("GIF89a\x01\0\x01\0\0\0\0"), Buffer.from([0x21, 0xf9, 0])), "image/gif"],
    [many(text("\x89PNG\r\n\x1a\n"), cat(u32(0), text("IDAT"), u32(0))), "image/png"],
    [riff, "image/webp"],
  ];
  for (const [bytes, type] of made) await expect(clean(bytes, type), type).rejects.toBeInstanceOf(Uncleanable);
});

test("a picture or a film that names the same place over and over is refused, or cleaned at once", async () => {
  const heic = box("ftyp", text("heic\0\0\0\0"));
  const empty = [full("iinf", 0, u16(0)), full("iloc", 0, Buffer.from([0x44, 0]), u16(0))];
  const metas = cat(heic, ...Array.from({ length: 3000 }, () => full("meta", 0, ...empty)), box("mdat", Buffer.alloc(50_000_000)));
  // One name, said of one picture some millions of times.
  const said = cat(u16(1), Buffer.from([255]), Buffer.alloc(255, 1));
  const named = box("iprp", box("ipco", full("auxC", 0, text("urn:".padEnd(300, "x")))), full("ipma", 0, u32(40_000), Buffer.alloc(said.length * 40_000, said)));
  const names = cat(heic, full("meta", 0, ...empty, full("iref", 0), named), box("mdat", Buffer.alloc(8)));
  // Pages that start one entry after the other and share thousands, one of which says that each is a
  // small copy. The place of the next stands where a tag would: only those are used that are none.
  const tiff = Buffer.alloc(8 + 12 * (20_000 + 65_000) + 6);
  const starts = Array.from({ length: 19_950 }, (_, k) => 8 + 12 * (k + 50)).filter((at) => (at & 0xffff) > 540 && (at & 0xffff) !== 34675);
  tiff.write("II*\0", "latin1");
  tiff.writeUInt32LE(starts[0], 4);
  cat(u16(254).reverse(), u16(4).reverse(), le32(1), le32(1)).copy(tiff, 10 + 12 * 40_000);
  starts.forEach((at, k) => {
    tiff.writeUInt16LE(65_000, at);
    tiff.writeUInt32LE(starts[k + 1] ?? 0, at + 2 + 65_000 * 12);
  });
  // A film's sound, all of it at one place; and more places than are kept in mind.
  const track = (kind: string, bytes: number, chunks: number, at: number) => {
    const entry = box("twos", Buffer.alloc(6), u16(1), Buffer.alloc(8), u16(2), u16(16), Buffer.alloc(4), u32(48_000 << 16 >>> 0));
    const table = box("stbl", full("stsd", 0, u32(1), entry), full("stsc", 0, u32(1), u32(1), u32(1), u32(1)), full("stsz", 0, u32(bytes), u32(chunks)), full("stco", 0, u32(chunks), Buffer.alloc(chunks * 4, u32(at))));
    return box("trak", full("tkhd", 0, Buffer.alloc(80)), box("mdia", full("mdhd", 0, Buffer.alloc(20)), full("hdlr", 0, u32(0), text(kind), Buffer.alloc(13)), box("minf", table)));
  };
  const film = (room: number, ...tracks: Buffer[]) => cat(box("ftyp", text("isom\0\0\0\0")), box("mdat", Buffer.alloc(room)), box("moov", full("mvhd", 0, Buffer.alloc(96)), ...tracks));
  const same = film(50_000_000, track("soun", 1, 500, 24));
  const places = film(1000, ...Array.from({ length: 6 }, () => track("soun", 4, 1_000_000, 24)));
  // Alone and few, such a track is cleaned.
  expect((await clean(film(1000, track("soun", 4, 1, 24)), "video/mp4")).length).toBeGreaterThan(1000);
  let began = worked();
  await expect(clean(tiff, "image/tiff")).rejects.toBeInstanceOf(Uncleanable);
  expect(worked() - began).toBeLessThan(1_500);
  // Small pages that share a table of colours aren't taken for such.
  const shared = 8 + 40 * (2 + 5 * 12 + 4);
  const entry = (tag: number, kind: number, count: number, value: number) => cat(u16(tag).reverse(), u16(kind).reverse(), le32(count), le32(value));
  const page = (k: number) => cat(u16(5).reverse(), entry(256, 4, 1, 1), entry(257, 4, 1, 1), entry(273, 4, 1, shared), entry(279, 4, 1, 1), entry(320, 3, 768, shared), le32(k < 39 ? 8 + (k + 1) * 66 : 0));
  const small = cat(text("II*\0"), le32(8), ...Array.from({ length: 40 }, (_, k) => page(k)), Buffer.alloc(1536, 1));
  expect((await clean(small, "image/tiff")).length).toBeGreaterThan(40 * 1536);
  began = worked();
  for (const [bytes, type] of [[metas, "image/heic"], [same, "video/mp4"], [places, "video/mp4"]] as const) await expect(clean(bytes, type), type).rejects.toBeInstanceOf(Uncleanable);
  await clean(names, "image/heic").catch((e) => expect(e).toBeInstanceOf(Uncleanable));
  expect(worked() - began).toBeLessThan(10_000);
});

test("a film or a sound damaged anywhere is refused or cleaned, and it ends", async ({ page }) => {
  test.skip(WEBKIT, RECORDS);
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

test("a name says only the kind of file", () => {
  const how = (sort: Cleaner["sort"], ...ends: string[]): Cleaner => ({ sort, ends, clean: () => [] });
  const named = (name: string, by: Cleaner, ...taken: string[]) => plainName(new File([], name), by, taken);
  expect(named("PXL_20261224_170811.JPG", how("photo", "jpg", "jpeg"))).toBe("photo.jpg");
  expect(named("Anna's house.jpeg", how("photo", "jpg", "jpeg"), "photo.jpeg", "photo-2.jpeg")).toBe("photo-3.jpeg");
  expect(named("GX010042.exe", how("video", "mp4", "mov"))).toBe("video.mp4");
  expect(named("Voice Memo.m4a", how("recording", "m4a"))).toBe("recording.m4a");
  expect(named("Main Street 12.m4a", how("recording", "m4a"))).toBe("recording.m4a");
  for (const name of ["Adagio in G.mp3", "Interview Jane Doe, Kyiv.mp3", "25-12-26 Main St.mp3", "5-3-26.mp3", "Aufnahme 3.mp3"]) expect(named(name, how("recording", "mp3"))).toBe("recording.mp3");
  // Those that can't be cleaned lose their name at least.
  const camera = (name: string, type = "", ...taken: string[]) => plainName(new File([], name, { type }), cameraKind(new File([], name, { type })), taken);
  expect(camera("DSC_20261224.NEF")).toBe("photo.nef");
  expect(camera("20261224_170811.mts", "", "video.mts")).toBe("video-2.mts");
  expect(camera("Main Street.amr", "audio/amr")).toBe("recording.amr");
  expect(camera("clip", "video/x-new")).toBe("video");
});
