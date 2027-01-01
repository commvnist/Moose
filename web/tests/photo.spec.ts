// What a photo loses before it is sent (src/hidden.ts): made here in each
// kind, with hidden data put in, cleaned, and drawn again by a browser.

import { test, expect, type Page } from "@playwright/test";
import { deflateSync, inflateSync } from "node:zlib";
import { lookInto, Uncleanable, withoutHidden } from "../src/shared/hidden";
import { watchConsole } from "./console";
import { CHROMIUM } from "./engine";

watchConsole();

const SECRET = "GPS 52.3702N 4.8952E";
const text = (s: string) => Buffer.from(s, "latin1");
const u16 = (n: number) => Buffer.from([n >> 8, n & 255]);
const u32 = (n: number) => Buffer.from([n >>> 24, (n >> 16) & 255, (n >> 8) & 255, n & 255]);
const le32 = (n: number) => Buffer.from(u32(n)).reverse();
const cat = (...parts: Uint8Array[]) => Buffer.concat(parts);

/// Exif data as a camera writes it, little-endian: held `way`, and a secret.
const exif = (way: number) =>
  cat(text("II*\0"), le32(8), Buffer.from([2, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, way, 0, 0, 0, 0x0e, 1, 2, 0]), le32(SECRET.length), le32(38), le32(0), text(SECRET));

const clean = async (bytes: Uint8Array, name = "IMG_1.jpg", type = "image/jpeg") => {
  const given = new File([new Uint8Array(bytes)], name, { type });
  const how = await lookInto(given);
  if (how === null || typeof how === "string") throw new Error(`not cleaned: ${how}`);
  const file = await withoutHidden(given, how, name);
  expect([file.name, file.type]).toEqual([name, type]);
  return Buffer.from(await file.arrayBuffer());
};

/// A picture of 40 by 24, each corner of its own colour, as `type`.
const drawn = async (page: Page, type: string) =>
  Buffer.from(
    await page.evaluate(async (type) => {
      const canvas = new OffscreenCanvas(40, 24);
      const c = canvas.getContext("2d")!;
      ["red", "lime", "blue", "white"].forEach((colour, i) => {
        c.fillStyle = colour;
        c.fillRect((i % 2) * 20, i > 1 ? 12 : 0, 20, 12);
      });
      return [...new Uint8Array(await (await canvas.convertToBlob({ type, quality: 0.9 })).arrayBuffer())];
    }, type),
  );
/// How a browser shows `bytes`: its width, height and every pixel.
const seen = (page: Page, bytes: Uint8Array, type: string) =>
  page.evaluate(
    async ([bytes, type]) => {
      const img = new Image();
      img.src = URL.createObjectURL(new Blob([new Uint8Array(bytes as number[])], { type: type as string }));
      await img.decode();
      const canvas = new OffscreenCanvas(img.naturalWidth, img.naturalHeight);
      const c = canvas.getContext("2d")!;
      c.drawImage(img, 0, 0);
      return `${canvas.width}x${canvas.height} ${c.getImageData(0, 0, canvas.width, canvas.height).data.join()}`;
    },
    [[...bytes], type] as const,
  );
/// `dirty` loses its secrets and looks the same; answers what is left.
async function cleans(page: Page, dirty: Buffer, type: string): Promise<Buffer> {
  expect(dirty.includes(SECRET)).toBe(true);
  const left = await clean(dirty, "a photo", type);
  expect(left.includes(SECRET)).toBe(false);
  expect(await seen(page, left, type)).toBe(await seen(page, dirty, type));
  // Cleaned already, it stays as it is.
  expect(await clean(left, "a photo", type)).toEqual(left);
  return left;
}

const segment = (marker: number, body: Buffer) => cat(Buffer.from([0xff, marker]), u16(body.length + 2), body);

test("a JPEG keeps its picture and which way up it is, and nothing else", async ({ page }) => {
  const plain = await drawn(page, "image/jpeg");
  for (const way of [1, 6]) {
    const icc = segment(0xe2, text("ICC_PROFILE\0\x01\x01not colours"));
    const dirty = cat(
      plain.subarray(0, 2),
      segment(0xe1, cat(text("Exif\0\0"), exif(way))),
      segment(0xe1, text(`http://ns.adobe.com/xap/1.0/\0${SECRET}`)),
      segment(0xed, text(`Photoshop 3.0\0${SECRET}`)),
      segment(0xe2, text(`MPF\0${SECRET}`)),
      segment(0xfe, text(SECRET)),
      segment(0xe7, text(`a maker's own ${SECRET}`)),
      // Bytes that belong to nothing.
      text("?>"),
      icc,
      plain.subarray(2),
      // A film after the picture, as phones put there.
      text(`....ftypmp42${SECRET}`),
    );
    const left = await cleans(page, dirty, "image/jpeg");
    // Colours nobody can read go too.
    expect(left.includes("ICC_PROFILE")).toBe(false);
    expect((await seen(page, left, "image/jpeg")).split(" ")[0]).toBe(way === 6 ? "24x40" : "40x24");
  }
});

function pngPart(kind: string, body: Buffer) {
  let crc = ~0;
  for (const byte of cat(text(kind), body)) {
    crc ^= byte;
    for (let i = 0; i < 8; i++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  return cat(u32(body.length), text(kind), body, u32(~crc >>> 0));
}

test("a PNG loses its words, times and unknown parts", async ({ page }) => {
  const plain = await drawn(page, "image/png");
  const parts = [["tEXt", `Comment\0${SECRET}`], ["iTXt", `XML:com.adobe.xmp\0\0\0\0\0${SECRET}`], ["prVt", SECRET]].map(([k, b]) => pngPart(k, text(b)));
  const dirty = (way: number) => cat(plain.subarray(0, 33), ...parts, pngPart("eXIf", exif(way)), plain.subarray(33), text(SECRET));
  expect(await cleans(page, dirty(1), "image/png")).toEqual(plain);
  await cleans(page, dirty(6), "image/png");
});

test("a WebP loses its notes, and says so in its head", async ({ page }) => {
  const plain = await drawn(page, "image/webp");
  const part = (kind: string, body: Buffer) => cat(text(kind), le32(body.length), body, Buffer.alloc(body.length & 1));
  // Exif and XMP, 40 by 24.
  const head = part("VP8X", Buffer.from([0x0c, 0, 0, 0, 39, 0, 0, 23, 0, 0]));
  // The picture's own part, whatever kind of WebP was made.
  let at = 12;
  while (!["VP8 ", "VP8L"].includes(plain.toString("latin1", at, at + 4))) at += 8 + ((plain.readUInt32LE(at + 4) + 1) & ~1);
  const picture = plain.subarray(at, at + 8 + ((plain.readUInt32LE(at + 4) + 1) & ~1));
  for (const way of [1, 6]) {
    const body = cat(text("WEBP"), head, picture, part("EXIF", exif(way)), part("XMP ", text(SECRET)), part("ABCD", text(SECRET)));
    const left = await cleans(page, cat(text("RIFF"), le32(body.length), body), "image/webp");
    expect(left.readUInt32LE(4)).toBe(left.length - 8);
    expect(left[20] & 0x0c).toBe(way === 1 ? 0 : 0x08);
  }
  // One that moves has parts of its own in each frame, 40 by 24 and shown 100 ms.
  const moves = part("VP8X", Buffer.from([0x02, 0, 0, 0, 39, 0, 0, 23, 0, 0]));
  const frame = (...more: Buffer[]) => part("ANMF", cat(Buffer.from([0, 0, 0, 0, 0, 0, 39, 0, 0, 23, 0, 0, 100, 0, 0, 0]), picture, ...more));
  const whole = (...frames: Buffer[]) => {
    const body = cat(text("WEBP"), moves, part("ANIM", Buffer.alloc(6)), ...frames);
    return cat(text("RIFF"), le32(body.length), body);
  };
  const left = await cleans(page, whole(frame(part("ABCD", text(SECRET))), frame(part("EXIF", text(`${SECRET}!`)))), "image/webp");
  expect(left.equals(whole(frame(), frame()))).toBe(true);
  // Chromium draws none that has bytes behind its parts: they go all the same.
  const loose = await clean(whole(frame(), frame(part("ABCD", text(SECRET)), text(SECRET.slice(0, 3)))), "a photo", "image/webp");
  expect(loose.equals(whole(frame(), frame()))).toBe(true);
});

test("a GIF goes on moving, without its comments", async ({ page }) => {
  const plain = Buffer.from("R0lGODlhAQABAIAAAP8AAP///yH/C05FVFNDQVBFMi4wAwEAAAAh+QQAAAAAACwAAAAAAQABAAACAkQBADs=", "base64");
  const block = cat(Buffer.from([SECRET.length]), text(SECRET), Buffer.from([0]));
  const dirty = cat(plain.subarray(0, 19), Buffer.from([0x21, 0xfe]), block, Buffer.from([0x21, 0xff, 11]), text("XMP DataXMP"), block, Buffer.from([0x21, 0x42]), block, plain.subarray(19), text(SECRET));
  expect(await cleans(page, dirty, "image/gif")).toEqual(plain);
  // A byte that belongs to nothing between its parts is passed over.
  expect(await clean(cat(plain.subarray(0, 19), Buffer.from([0]), plain.subarray(19)), "a.gif", "image/gif")).toEqual(plain);
});

const box = (kind: string, ...body: Uint8Array[]) => cat(u32(8 + cat(...body).length), text(kind), ...body);
const full = (kind: string, version: number, ...body: Uint8Array[]) => box(kind, Buffer.from([version, 0, 0, 0]), ...body);

/// A frame of 64 by 64 in AV1, as AVIF, with Exif data and XMP beside it.
async function avif(page: Page, brand = "avif", icc?: Buffer) {
  // Only a page of a server may make video.
  if (!page.url().startsWith("http")) await page.goto("/");
  const frame = Buffer.from(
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
  expect(frame.length).toBeGreaterThan(10);
  const items = [frame, cat(u32(0), exif(1)), text(`<x:xmpmeta>${SECRET}</x:xmpmeta>`), text(`an older kind of caption: ${SECRET}`)];
  const ftyp = box("ftyp", text(brand), u32(0), text(brand === "MiHE" ? "miafheic" : `${brand}mif1`));
  const info = (id: number, kind: string, more = "") => full("infe", 2, u16(id), u16(0), text(`${kind}\0${more}`));
  const build = (start: number) => {
    let at = start;
    const places = items.map((item, i) => {
      const place = cat(u16(i + 1), u16(0), u16(1), u32(at), u32(item.length));
      at += item.length;
      return place;
    });
    return full(
      "meta",
      0,
      full("hdlr", 0, u32(0), text("pict"), Buffer.alloc(12), text("GPS camera\0")),
      full("pitm", 0, u16(1)),
      full("iloc", 0, Buffer.from([0x44, 0]), u16(4), ...places),
      full("iinf", 0, u16(4), info(1, "av01"), info(2, "Exif"), info(3, "mime", "application/rdf+xml\0"), info(4, "iptc")),
      box("xml ", text(SECRET)),
      box(
        "iprp",
        box("ipco", full("ispe", 0, u32(64), u32(64)), box("av1C", Buffer.from([0x81, 0, 0x0c, 0])), full("pixi", 0, Buffer.from([3, 8, 8, 8])), full("udes", 0, text(`en\0${SECRET}\0\0\0`)), ...(icc ? [box("colr", text("prof"), icc)] : [])),
        // The profile as one that a reader has to know.
        full("ipma", 0, u32(1), u16(1), Buffer.from(icc ? [4, 1, 0x82, 3, 0x85] : [3, 1, 0x82, 3])),
      ),
    );
  };
  const start = ftyp.length + build(0).length + 8;
  return cat(ftyp, build(start), box("mdat", ...items));
}

test("an AVIF or HEIC has its notes written over where they stand", async ({ page }) => {
  const dirty = await avif(page);
  // A maker's own part, and a film's notes and bytes after the picture.
  const more = cat(box("mpvd", text(SECRET)), box("moov", box("udta", text(SECRET)), box("trak", box("meta", text(SECRET)))));
  // When it was made, in a film's three heads.
  const made = (kind: string) => full(kind, 0, text("WHENWHEN"), Buffer.alloc(12));
  const film = box("moov", made("mvhd"), box("trak", made("tkhd"), box("mdia", made("mdhd"))));
  expect((await clean(cat(dirty, film), "a.avif", "image/avif")).includes("WHEN")).toBe(false);
  // Old notes that nothing in the file names any more.
  await cleans(page, cat(dirty, box("mdat", text(SECRET))), "image/avif");
  const left = await cleans(page, cat(dirty, more, text(SECRET)), "image/avif");
  expect(left.length).toBe(dirty.length + more.length);
  // Where it moves, its frames stay, and what neither they nor the picture name goes.
  const frames = Buffer.alloc(40, "frame");
  const track = (at: number, kind = "pict") =>
    box("trak", box("mdia", full("hdlr", 0, u32(0), text(kind), Buffer.alloc(13)), box("minf", box("stbl", full("stsc", 0, u32(1), u32(1), u32(2), u32(1)), full("stsz", 0, u32(20), u32(2)), full("stco", 0, u32(1), u32(at))))));
  const old = text(`${SECRET} by nobody`);
  const places = text(`a place: ${SECRET}`);
  const moov = (at: number) => box("moov", track(at + old.length), track(at + old.length + frames.length, "meta"));
  const moving = cat(dirty, moov(dirty.length + moov(0).length + 8), box("mdat", old, frames, places));
  const still = await cleans(page, moving, "image/avif");
  expect([still.includes(frames), still.includes("by nobody"), still.length]).toEqual([true, false, moving.length]);
  for (const brand of ["heic", "MiHE"]) expect((await clean(await avif(page, brand), "IMG_1.HEIC", "image/heic")).includes(SECRET), brand).toBe(false);
  // Cut short in the picture, as by a download that broke off.
  const { length } = dirty;
  for (const less of [1, 200]) await expect(clean(dirty.subarray(0, length - less))).rejects.toBeInstanceOf(Uncleanable);
});

test("a photo is known by its bytes, whatever it is called; other files go as they are", async ({ page }) => {
  const plain = await drawn(page, "image/jpeg");
  const dirty = cat(plain.subarray(0, 2), segment(0xfe, text(SECRET)), plain.subarray(2));
  expect((await clean(dirty, "holiday.bin", "")).includes(SECRET)).toBe(false);
  for (const other of [text(`notes ${SECRET}`), Buffer.alloc(0)]) expect(await lookInto(new File([new Uint8Array(other)], "x"))).toBe(null);
  // What Moose can't clean is told of.
  const told = async (start: string, name: string, type = "") => lookInto(new File([new Uint8Array(text(start))], name, { type }));
  for (const raw of ["a.DNG", "a.cr2", "a.nef"]) expect(await told("II*\0", raw)).toBe("camera");
  expect(await told("RIFF....AVI ", "a.avi", "video/x-msvideo")).toBe("camera");
  // Where the browser doesn't know what it is.
  expect(await told("\0\0\0\0G@", "00001.MTS")).toBe("camera");
  expect(await told("%PDF-1.7", "a", "application/pdf")).toBe("author");
  expect(await told("PK\x03\x04", "Letter.docx")).toBe("author");
});

test("a photo that can't be read isn't sent with its secrets", async ({ page }) => {
  const kinds = [await drawn(page, "image/jpeg"), await drawn(page, "image/png"), await drawn(page, "image/webp"), await avif(page)];
  for (const [i, whole] of kinds.entries()) {
    await expect(clean(whole.subarray(0, 30)), `kind ${i}`).rejects.toBeInstanceOf(Uncleanable);
    // Damaged anywhere, it is refused in words or cleaned, and it ends.
    for (let at = 12; at < whole.length; at += 7) {
      const hurt = Buffer.from(whole);
      hurt[at] ^= 0xff;
      await clean(hurt).catch((e: Error) => expect(e).toBeInstanceOf(Uncleanable));
    }
  }
});

test("a HEIC loses its small copy and what goes with a portrait, and keeps what it is drawn with", async () => {
  const [main, small, depth, alpha] = ["the main picture", "before it was cut", "how far things are", "what can be seen through"].map(text);
  const items = [main, small, depth, alpha];
  const ftyp = box("ftyp", text("heic"), u32(0), text("mif1heic"));
  const says = (what: string) => full("auxC", 0, text(`${what}\0`));
  const build = (start: number) => {
    let at = start;
    const places = items.map((item, i) => {
      const place = cat(u16(i + 1), u16(0), u16(1), u32(at), u32(item.length));
      at += item.length;
      return place;
    });
    const ref = (kind: string, from: number) => box(kind, u16(from), u16(1), u16(1));
    return full(
      "meta",
      0,
      full("hdlr", 0, u32(0), text("pict"), Buffer.alloc(13)),
      full("pitm", 0, u16(1)),
      full("iloc", 0, Buffer.from([0x44, 0]), u16(4), ...places),
      full("iinf", 0, u16(4), ...items.map((_, i) => full("infe", 2, u16(i + 1), u16(0), text("hvc1\0")))),
      full("iref", 0, ref("thmb", 2), ref("auxl", 3), ref("auxl", 4)),
      box("iprp", box("ipco", says("urn:mpeg:hevc:2015:auxid:2"), says("urn:mpeg:hevc:2015:auxid:1")), full("ipma", 0, u32(2), u16(3), Buffer.from([1, 1]), u16(4), Buffer.from([1, 2]))),
    );
  };
  const left = await clean(cat(ftyp, build(ftyp.length + build(0).length + 8), box("mdat", ...items)), "IMG_1.HEIC", "image/heic");
  expect(items.map((i) => left.includes(i))).toEqual([true, false, false, true]);
  expect(left.includes("thmb")).toBe(false);
});

/// A TIFF of `pages`, each its tags as [tag, kind, count, bytes]; tag 273
/// is given its picture.
function tiffOf(...pages: [number, number, number, Buffer][][]) {
  let out = cat(text("II*\0"), le32(0));
  let next = 4;
  const le16 = (n: number) => Buffer.from([n & 255, n >> 8]);
  const put = (b: Buffer) => {
    const at = out.length;
    out = cat(out, b, Buffer.alloc(b.length & 1));
    return at;
  };
  for (const tags of pages) {
    const entries = tags.map(([tag, kind, count, b]) => cat(le16(tag), le16(kind), le32(count), tag === 273 || b.length > 4 ? le32(put(b)) : cat(b, Buffer.alloc(4 - b.length))));
    const at = put(cat(le16(tags.length), ...entries, le32(0)));
    out.writeUInt32LE(at, next);
    next = at + 2 + 12 * tags.length;
  }
  return out;
}

test("a TIFF keeps its pages and nothing said of them", async () => {
  const short = (n: number) => Buffer.from([n, 0]);
  const page = (picture: string, kind = 0, icc?: Buffer): [number, number, number, Buffer][] => [
    [254, 4, 1, le32(kind)],
    [256, 3, 1, short(4)],
    [257, 3, 1, short(2)],
    [262, 3, 1, short(1)],
    [270, 2, SECRET.length, text(SECRET)],
    [273, 4, 1, text(picture)],
    [279, 4, 1, le32(picture.length)],
    [34853, 4, 1, le32(8)],
    ...(icc ? [[34675, 7, icc.length, icc] as [number, number, number, Buffer]] : []),
  ];
  const dirty = cat(tiffOf(page("PAGE-ONE"), page("SMALLCPY", 1), page("PAGE-TWO", 2)), text(SECRET));
  const left = await clean(dirty, "scan.tif", "image/tiff");
  for (const [what, there] of [["PAGE-ONE", true], ["PAGE-TWO", true], ["SMALLCPY", false], [SECRET, false]] as const) expect(left.includes(what), what).toBe(there);
  // Read back by its own numbers.
  const pages: [number[], string][] = [];
  for (let at = left.readUInt32LE(4); at; ) {
    const count = left.readUInt16LE(at);
    const tags = new Map(Array.from({ length: count }, (_, i) => [left.readUInt16LE(at + 2 + i * 12), left.readUInt32LE(at + 10 + i * 12)]));
    const start = tags.get(273)!;
    pages.push([[...tags.keys()], left.toString("latin1", start, start + tags.get(279)!)]);
    at = left.readUInt32LE(at + 2 + count * 12);
  }
  const kept = [254, 256, 257, 262, 273, 279];
  expect(pages).toEqual([[kept, "PAGE-ONE"], [kept, "PAGE-TWO"]]);
  expect(await clean(left, "scan.tif", "image/tiff")).toEqual(left);
  // Its colours' numbers stay, and a profile that can't be read goes.
  const coloured = await clean(tiffOf(page("PAGE-ONE", 0, monitor()), page("PAGE-TWO", 2, text(SECRET.repeat(30)))), "scan.tif", "image/tiff");
  expect([coloured.includes("GPS"), coloured.includes("PAGE-TWO"), coloured.toString("latin1").split("acsp").length]).toEqual([false, true, 2]);
  const at = coloured.indexOf("acsp") - 36;
  const icc = coloured.subarray(at, at + coloured.readUInt32BE(at));
  expect(icc.equals(await onlyNumbers(monitor()))).toBe(true);
  expect(coloured.includes(cat(Buffer.from([0x73, 0x87, 7, 0]), le32(icc.length), le32(at)))).toBe(true);
  expect(await clean(coloured, "scan.tif", "image/tiff")).toEqual(coloured);
  // A JPEG in it as old programs wrote it can't be told apart from its notes.
  const old: [number, number, number, Buffer] = [259, 3, 1, short(6)];
  await expect(clean(tiffOf([...page("PAGE-ONE").slice(0, 3), old, ...page("PAGE-ONE").slice(3)]), "old.tif", "image/tiff")).rejects.toBeInstanceOf(Uncleanable);
});

/// Pictures of 8 by 8, written by libjxl 0.7: a grey one, one stored less
/// exactly, one of colours told by numbers, one that moves, the same with a
/// time of day in both frames, one with a further layer, that one and the first
/// with the layer or the frame named "Anna", and one in colour with a profile.
const jxls = {
  plain: "ff0a414050dc0808020100b8004b188b150a9d80a7fa4ec388888888ce810ae45100b47be502c87ee2140c1cf5b76b5f56fff4993c64666bcaec1c",
  lossy: "ff0a414052dc084013880600c000895f1000800a9551c60d5ecef57cf9a1c362dac67586b6dab6b084b1d95e182424941be5378718d262a82451c8804301",
  colours: "ff0a414050b40808020100b8004b188b150a9d80a7fa4ec388888888ce810ae45100b47be502c87ee2140c1cf5b76b5f56fff4993c64666bcaec1c",
  moves:
    "ff0a41044d0020286e090802000000b8004b188b150a9d80a7fa4ec388888888ce810ae45100b47be502c87ee2140c1cf5b76b5f56fff4993c64666bcaec1c08020500c0004b188b150a1d82dbf4a5c3e0f311111111ed0021f23108e80e8d0b20fb13a7e0c051af4dfbb25a69993c6466d794d938",
  timed:
    "ff0a41044d0022286e09080280000000000000b8004b188b150a9d80a7fa4ec388888888ce810ae45100b47be502c87ee2140c1cf5b76b5f56fff4993c64666bcaec1c0802810000000400c0004b188b150a1d82dbf4a5c3e0f311111111ed0021f23108e80e8d0b20fb13a7e0c051af4dfbb25a69993c6466d794d938",
  layer:
    "ff0a41c0044071230808100050014b2824c6b714144c800233c61822809cc6181b116344440c46abd9827c00506e7571070080cc65111b09516f7bf2d21b374203500381ae7ba113b7d1260000485c7db1919017b827028d71233c105511e880ad02",
  namedLayer:
    "ff0a41c004a22037b7301437020808100050014b2824c6b714144c800233c61822809cc6181b116344440c46abd9827c00506e7571070080cc65111b09516f7bf2d21b374203500381ae7ba113b7d1260000485c7db1919017b827028d71233c105511e880ad02",
  namedFrame: "ff0a414050dc080802a32037b73000b8004b188b150a9d80a7fa4ec388888888ce810ae45100b47be502c87ee2140c1cf5b76b5f56fff4993c64666bcaec1c",
  profile:
    "ff0a4140086f0d0352681e80b7d7a1df2638e6904ef3b892367d6df3a566d96813b3b6c506a7cc2947d9f9cda2838220255c9975635e9912abbd51b25aadb6463980aca3ad33027cc5b96b965ce5854a6e0430e0ffc2d28aaf192c759dd865db59c943a140d1da5456fa36535d7ebbef2f193faa0bd9d6f12d70f415365736f514952e2bb076b62cd054b6b4943587de7b657caa92dec6582ac0a9dffcf993dff2444f02f11bc99f3f7da0fcf9e3770447bbd0e063eddb10144787a31128c903ef5b80de12826216c8960136c3723c3a5353133acf046fcde04aa3b072731455b6e5c30190282b48b9834c4c08d30dd4683e2e720802010000014b189bed4e6114148c10516c823ccd698c311631c658c41851b5ea004c811200f83679b8e9b89fba4baa94fa672e6e2f5c44f24ca408b017fa98085e1fc1d100",
};
const jxlOf = (kind: keyof typeof jxls) => Buffer.from(jxls[kind], "hex");
const jxlStart = () => cat(box("JXL ", text("\r\n\x87\n")), box("ftyp", text("jxl "), u32(0), text("jxl ")));

test("a JPEG XL keeps its picture alone", async () => {
  for (const kind of ["plain", "lossy", "colours", "moves", "layer"] as const) {
    const plain = jxlOf(kind);
    const picture = box("jxlc", plain);
    const dirty = cat(jxlStart(), box("Exif", u32(0), text(SECRET)), box("xml ", text(SECRET)), picture, box("brob", text(`Exif${SECRET}`)));
    expect(await clean(dirty, "a.jxl", "image/jxl"), kind).toEqual(cat(jxlStart(), picture));
    expect(await clean(plain, "b.jxl", "image/jxl"), kind).toEqual(plain);
    // What stands behind the picture goes.
    expect(await clean(cat(plain, text(SECRET)), "b.jxl", "image/jxl"), kind).toEqual(plain);
  }
  // With room for times of day, and none in it.
  const untold = jxlOf("timed");
  [untold[12], untold[69]] = [0, untold[69] & 0x7f];
  expect(await clean(untold, "b.jxl", "image/jxl")).toEqual(untold);
});

test("a JPEG XL whose picture has words in it, or isn't understood, counts as one that can't be cleaned", async () => {
  const cases: [string, Buffer][] = [
    ["a named layer", jxlOf("namedLayer")],
    ["a named frame", jxlOf("namedFrame")],
    ["a colour profile", jxlOf("profile")],
    ["a time of day", jxlOf("timed")],
    ["one cut off", jxlOf("moves").subarray(0, -1)],
    ["one cut off in its head", jxlOf("moves").subarray(0, 5)],
  ];
  for (const [what, dirty] of cases) {
    await expect(clean(dirty, "a.jxl", "image/jxl"), what).rejects.toBeInstanceOf(Uncleanable);
    await expect(clean(cat(jxlStart(), box("jxlc", dirty)), "a.jxl", "image/jxl"), what).rejects.toBeInstanceOf(Uncleanable);
    // In pieces, the first of which ends within the head.
    const pieces = [box("jxlp", u32(0), dirty.subarray(0, 3)), box("jxlp", u32(0x80000001), dirty.subarray(3))];
    await expect(clean(cat(jxlStart(), ...pieces), "a.jxl", "image/jxl"), what).rejects.toBeInstanceOf(Uncleanable);
  }
  // Words behind the picture, within its box.
  await expect(clean(cat(jxlStart(), box("jxlc", jxlOf("plain"), text(SECRET))), "a.jxl", "image/jxl")).rejects.toBeInstanceOf(Uncleanable);
});

// -- Colour profiles ------------------------------------------------------------------

const s15 = (n: number) => u32(Math.round(n * 65536) >>> 0);
const xyz = (...n: number[]) => cat(text("XYZ "), u32(0), ...n.map(s15));
const words = (said: string) => cat(text("desc"), u32(0), u32(said.length + 1), text(`${said}\0`), Buffer.alloc(78));
/// A monitor's profile: its red is what others show as green, so that any use
/// of it is seen; and its name, serial number, owner and settings.
function monitor(tags: [string, Buffer][] = [], version = 2, between = "XYZ ") {
  const all: [string, Buffer][] = [
    ["desc", words(`Monitor ${SECRET}`)],
    ["cprt", text(`text\0\0\0\0${SECRET}\0`)],
    ["dmnd", words(SECRET)],
    ["dmdd", words(`serial ${SECRET}`)],
    ["mmod", text(`mmod\0\0\0\0${SECRET}`)],
    ["vcgt", text(`vcgt\0\0\0\0${SECRET}`)],
    ["prVt", text(SECRET)],
    ["rXYZ", cat(xyz(0.3851, 0.7169, 0.0971), text(SECRET))],
    ["gXYZ", xyz(0.436, 0.2225, 0.0139)],
    ["bXYZ", xyz(0.1431, 0.0606, 0.7141)],
    ["wtpt", xyz(0.9642, 1, 0.8249)],
    ...["rTRC", "gTRC", "bTRC"].map((t): [string, Buffer] => [t, cat(text("curv"), u32(0), u32(1), u16(0x0180), text(`..${SECRET}`))]),
    ...tags,
  ];
  return profileOf(all, version, between);
}
function profileOf(all: [string, Buffer][], version = 2, between = "XYZ ") {
  let at = 132 + 12 * all.length;
  const list = all.map(([tag, body]) => {
    const entry = cat(text(tag), u32(at), u32(body.length));
    at += body.length;
    return entry;
  });
  const head = cat(u32(at), text("GPS!"), Buffer.from([version, 0x20, 0x47, 0x50]), text(`mntrRGB ${between}`), Buffer.from([7, 234, 0, 12, 0, 25, 0, 10, 0, 12, 0, 1]), text("acspGPS!"), text("GPS!".repeat(5)), u32(0), s15(0.9642), s15(1), s15(0.8249), text("GPS!".repeat(12)));
  expect(head.length).toBe(128);
  return cat(head, u32(all.length), ...list, ...all.map(([, body]) => body));
}
/// A profile's parts, by name.
const tagsOf = (icc: Buffer) => Array.from({ length: icc.readUInt32BE(128) }, (_, i) => icc.toString("latin1", 132 + 12 * i, 136 + 12 * i));

/// A picture of soft colours, as `type`, without the profile the browser
/// writes into some.
async function soft(page: Page, type: string) {
  const b = Buffer.from(
    await page.evaluate(async (type) => {
      const canvas = new OffscreenCanvas(40, 24);
      const c = canvas.getContext("2d")!;
      const across = c.createLinearGradient(0, 0, 40, 24);
      ["#a03050", "#40b070", "#3050c0", "#c0c0a0"].forEach((colour, i) => across.addColorStop(i / 3, colour));
      c.fillStyle = across;
      c.fillRect(0, 0, 40, 24);
      return [...new Uint8Array(await (await canvas.convertToBlob({ type, quality: 0.9 })).arrayBuffer())];
    }, type),
  );
  const at = b.indexOf(type === "image/jpeg" ? "ICC_PROFILE\0" : "iCCP");
  if (at < 0) return b;
  const [from, end] = type === "image/jpeg" ? [at - 4, at - 2 + b.readUInt16BE(at - 2)] : [at - 4, at + 8 + b.readUInt32BE(at - 4)];
  return cat(b.subarray(0, from), b.subarray(end));
}

const riff = (body: Buffer) => cat(text("RIFF"), le32(body.length + 4), text("WEBP"), body);
const chunkOf = (kind: string, body: Buffer) => cat(text(kind), le32(body.length), body, Buffer.alloc(body.length & 1));
/// `icc` as it is written anew where there is room for all of it.
const onlyNumbers = async (icc: Buffer) => COLOURED["image/webp"].get(await clean(COLOURED["image/webp"].put(riff(chunkOf("VP8 ", text("picture."))), icc), "a photo", "image/webp"))!;
/// `plain` with `icc`, and what it has of one.
const COLOURED: Record<string, { put: (plain: Buffer, icc: Buffer) => Buffer; get: (of: Buffer) => Buffer | null }> = {
  "image/jpeg": {
    // In two pieces, the second first.
    put: (plain, icc) => {
      const piece = (n: number, body: Buffer) => segment(0xe2, cat(text("ICC_PROFILE\0"), Buffer.from([n, 2]), body));
      return cat(plain.subarray(0, 2), piece(2, icc.subarray(300)), piece(1, icc.subarray(0, 300)), plain.subarray(2));
    },
    get: (of) => {
      const at = of.indexOf("ICC_PROFILE\0");
      return at < 0 ? null : of.subarray(at + 14, at - 2 + of.readUInt16BE(at - 2));
    },
  },
  "image/png": {
    put: (plain, icc) => cat(plain.subarray(0, 33), pngPart("iCCP", cat(text(`${SECRET}\0\0`), deflateSync(icc))), plain.subarray(33)),
    get: (of) => {
      const at = of.indexOf("iCCP");
      return at < 0 ? null : inflateSync(of.subarray(of.indexOf(0, at + 4) + 2, at + 4 + of.readUInt32BE(at - 4)));
    },
  },
  "image/webp": {
    put: (plain, icc) => {
      let at = 12;
      while (!["VP8 ", "VP8L"].includes(plain.toString("latin1", at, at + 4))) at += 8 + ((plain.readUInt32LE(at + 4) + 1) & ~1);
      const picture = plain.subarray(at, at + 8 + ((plain.readUInt32LE(at + 4) + 1) & ~1));
      return riff(cat(chunkOf("VP8X", Buffer.from([0x20, 0, 0, 0, 39, 0, 0, 23, 0, 0])), chunkOf("ICCP", icc), picture));
    },
    get: (of) => {
      const at = of.indexOf("ICCP");
      expect((of[20] & 0x20) !== 0).toBe(at > 0);
      return at < 0 ? null : of.subarray(at + 8, at + 8 + of.readUInt32LE(at + 4));
    },
  },
  "image/gif": {
    // In pieces of 200, and a second one that is nobody's.
    put: (plain, icc) => {
      const pieces = (b: Buffer) => cat(Buffer.from([0x21, 0xff, 11]), text("ICCRGBG1012"), ...Array.from({ length: Math.ceil(b.length / 200) }, (_, i) => b.subarray(i * 200, i * 200 + 200)).flatMap((p) => [Buffer.from([p.length]), p]), Buffer.from([0]));
      return cat(plain.subarray(0, 19), pieces(icc), pieces(text(SECRET)), plain.subarray(19));
    },
    get: (of) => {
      const parts: Buffer[] = [];
      const start = of.indexOf("ICCRGBG1012");
      if (start < 0) return null;
      for (let at = start + 11; of[at] !== 0; at += of[at] + 1) parts.push(of.subarray(at + 1, at + 1 + of[at]));
      return cat(...parts);
    },
  },
};
/// Not every browser uses the profile of these; then its bytes tell alone.
const plainOf = (page: Page, type: string) => (type === "image/gif" ? Buffer.from("R0lGODlhAQABAIAAAP8AAP///yH/C05FVFNDQVBFMi4wAwEAAAAh+QQAAAAAACwAAAAAAQABAAACAkQBADs=", "base64") : soft(page, type));
const uses = (type: string) => type !== "image/gif";

test("a colour profile keeps the numbers its picture is drawn by, and nobody's monitor, name or day", async ({ page }) => {
  test.skip(!CHROMIUM, "without a screen Firefox draws no picture by its colour profile, and WebKit built for Linux few");
  for (const [type, { put, get }] of Object.entries(COLOURED)) {
    const plain = await plainOf(page, type);
    for (const version of [2, 4]) {
      const dirty = put(plain, monitor([], version));
      if (uses(type)) expect(await seen(page, dirty, type), "it is used").not.toBe(await seen(page, plain, type));
      const left = await clean(dirty, "a photo", type);
      expect(await seen(page, left, type), `${type} ${version}`).toBe(await seen(page, dirty, type));
      const icc = Buffer.from(get(left)!);
      expect(icc.includes("GPS")).toBe(false);
      expect(left.includes("GPS")).toBe(false);
      expect(icc.readUInt32BE(0)).toBe(icc.length);
      expect(tagsOf(icc).sort()).toEqual(["desc", "cprt", "rXYZ", "gXYZ", "bXYZ", "wtpt", "rTRC", "gTRC", "bTRC"].sort());
      // Its maker, model, day and sum are empty.
      for (const [from, to] of [[4, 8], [10, 12], [24, 36], [40, 64], [80, 128]]) expect(icc.subarray(from, to).every((n) => n === 0)).toBe(true);
      expect(await clean(left, "a photo", type)).toEqual(left);
    }
    // Curves by a formula, and by a table of many.
    const para = cat(text("para"), u32(0), u16(3), u16(0x4750), ...[2.4, 0.9479, 0.0521, 0.0774, 0.0405].map(s15));
    const table = cat(text("curv"), u32(0), u32(1024), ...Array.from({ length: 1024 }, (_, i) => u16(Math.round(65535 * (i / 1023) ** 1.8))));
    for (const curve of [para, table]) {
      const icc = monitor();
      const with3 = monitor(["rTRC", "gTRC", "bTRC"].map((t): [string, Buffer] => [t.toLowerCase(), curve]));
      // The first three are renamed, the last three take their place.
      for (const t of ["rTRC", "gTRC", "bTRC"]) with3.write("none", with3.indexOf(t), "latin1");
      for (const t of ["rTRC", "gTRC", "bTRC"]) with3.write(t, with3.indexOf(t.toLowerCase()), "latin1");
      const dirty = put(plain, with3);
      if (uses(type)) expect(await seen(page, dirty, type)).not.toBe(await seen(page, put(plain, icc), type));
      const left = await clean(dirty, "a photo", type);
      expect(await seen(page, left, type)).toBe(await seen(page, dirty, type));
      expect(left.includes("GPS")).toBe(false);
    }
    // Tables of colours, older and newer, with words between their parts.
    const corners = Array.from({ length: 8 }, (_, i) => [i & 4 ? 0xb000 : 0x3000, i & 2 ? 0xa000 : 0x5000, i & 1 ? 0xa800 : 0x6000].map(u16)).flat();
    const line = cat(text("curv"), text("GPS!"), u32(0));
    const old = cat(text("mft2GPS!"), Buffer.from([3, 3, 2, 71]), ...[1, 0, 0, 0, 1, 0, 0, 0, 1].map(s15), u16(2), u16(2), ...[0, 1, 2].flatMap(() => [u16(0), u16(65535)]), ...corners, ...[0, 1, 2].flatMap(() => [u16(0), u16(65535)]), text(SECRET));
    const gap = text(SECRET.padEnd(Math.ceil(SECRET.length / 4) * 4));
    const parts = [cat(line, line, line), cat(...[0.5, 0, 0, 0, 1, 0, 0, 0, 1, 0.2, 0, 0].map(s15)), cat(line, line, line), cat(Buffer.from([2, 2, 2]), text("GPS!GPS!GPS!G"), Buffer.from([2]), text("GPS"), ...corners), cat(line, line, line)];
    let at = 32;
    const places = parts.map((p) => {
      const from = at + gap.length;
      at = from + p.length;
      return from;
    });
    const fresh = cat(text("mAB GPS!"), Buffer.from([3, 3, 71, 80]), ...places.map(u32), ...parts.flatMap((p) => [gap, p]), gap);
    for (const [version, table] of [[2, old], [4, fresh]] as const) {
      const dirty = put(plain, monitor([["A2B0", table], ["B2A0", old]], version, "Lab "));
      const shown = await seen(page, dirty, type);
      if (uses(type)) expect(shown, "it is used").not.toBe(await seen(page, plain, type));
      const left = await clean(dirty, "a photo", type);
      expect(await seen(page, left, type), `${type} table ${version}`).toBe(shown);
      expect(tagsOf(Buffer.from(get(left)!))).toContain("A2B0");
      expect(get(left)!.includes("GPS")).toBe(false);
      expect(left.includes("GPS")).toBe(false);
    }
  }
});

test("the colour profile of an AVIF or HEIC is written anew where it stands", async ({ page }) => {
  const type = "image/avif";
  const room = (b: Buffer) => b.subarray(b.indexOf("colrprof") + 8, b.indexOf("ipma") - 4);
  const plain = await seen(page, await avif(page), type);
  for (const version of [2, 4]) {
    const dirty = await avif(page, "avif", monitor([], version));
    // As above, only Chromium draws by it here.
    if (CHROMIUM) expect(await seen(page, dirty, type), "it is used").not.toBe(plain);
    const left = await cleans(page, dirty, type);
    expect([left.length, left.includes("GPS"), left.indexOf("ipma")]).toEqual([dirty.length, false, dirty.indexOf("ipma")]);
    const icc = room(left);
    expect(icc.readUInt32BE(0)).toBe(icc.length);
    const anew = await onlyNumbers(monitor([], version));
    expect(icc.subarray(4, anew.length).equals(anew.subarray(4))).toBe(true);
    expect(icc.subarray(anew.length).every((n) => n === 0)).toBe(true);
    // One made as small as can be, without the two parts that say what it is: its numbers have room.
    const body = (i: number) => {
      const [from, length] = [anew.readUInt32BE(136 + 12 * i), anew.readUInt32BE(140 + 12 * i)];
      return anew.subarray(from, from + Math.ceil(length / 4) * 4);
    };
    const bare = profileOf(tagsOf(anew).map((tag, i): [string, Buffer] => [tag, body(i)]).slice(2), version);
    const small = await clean(await avif(page, "avif", bare), "a photo", type);
    expect(tagsOf(room(small))).toEqual(tagsOf(anew).slice(2));
    expect(await seen(page, small, type)).toBe(await seen(page, dirty, type));
  }
  // One table for more than one way to show it is written once, as it stood: twice, it wouldn't fit.
  const table = cat(text("mft1\0\0\0\0"), Buffer.from([3, 3, 9, 0]), ...[1, 0, 0, 0, 1, 0, 0, 0, 1].map(s15), Buffer.from(Array.from({ length: 768 + 9 ** 3 * 3 + 768 }, (_, i) => (i * 7) & 0x7f | 0x80)));
  const ways = ["A2B0", "A2B1", "A2B2"];
  const linked = monitor(ways.map((way, i): [string, Buffer] => [way, i ? Buffer.alloc(0) : table]), 2, "Lab ");
  const first = 132 + 12 * tagsOf(linked).indexOf("A2B0");
  for (const i of [1, 2]) linked.copy(linked, first + 12 * i + 4, first + 4, first + 12);
  const shared = room(await clean(await avif(page, "avif", linked), "a photo", type));
  expect([ways.every((way) => tagsOf(shared).includes(way)), shared.includes(table), shared.includes("GPS")]).toEqual([true, true, false]);
  // So are curves that one table uses in more than one of its steps.
  const curve = cat(text("para"), u32(0), u16(0), u16(0), s15(1.8));
  const matrix = cat(...[0.5, 0, 0, 0, 1, 0, 0, 0, 1, 0.2, 0, 0].map(s15));
  const steps = cat(text("mAB "), u32(0), Buffer.from([3, 3, 0, 0]), ...[32, 80, 32, 0, 0].map(u32), curve, curve, curve, matrix);
  const tight = await avif(page, "avif", profileOf([["A2B0", steps]], 4, "Lab "));
  const kept = await clean(tight, "a photo", type);
  expect(kept.includes("colrprof"), "the profile is kept").toBe(true);
  expect([tagsOf(room(kept)), room(kept).includes(steps)]).toEqual([["A2B0"], true]);
  expect(await seen(page, kept, type)).toBe(await seen(page, tight, type));
  // One that can't be read becomes room that no reader has to know.
  for (const icc of [text(SECRET.repeat(30)), monitor().subarray(0, 700)]) {
    const left = await clean(await avif(page, "avif", icc), "a photo", type);
    expect([left.includes("GPS"), left.includes("colr"), left.includes(Buffer.from([4, 1, 0x82, 3, 5]))]).toEqual([false, false, true]);
    expect(await seen(page, left, type)).toBe(plain);
  }
  // In each frame's head, where it moves, with whose coder made it; and bytes that are no part.
  const entry = box("av01", Buffer.concat([Buffer.alloc(12), text("ANNA"), Buffer.alloc(26), Buffer.from([12]), text("Made by Anna")], 78), box("colr", text("prof"), monitor()), box("colr", text("nclx"), Buffer.from([0, 1, 0, 13, 0, 6, 0x80]), text(SECRET)), Buffer.alloc(4));
  const handler = () => full("hdlr", 0, u32(0), text("pict"), Buffer.alloc(12), text("Anna's phone\0"));
  const moving = cat(await avif(page), box("moov", box("trak", box("mdia", handler(), box("minf", handler(), box("stbl", full("stsd", 0, u32(1), entry, Buffer.alloc(4, "GPS "))), Buffer.alloc(4))))));
  const left = await clean(moving, "a photo", type);
  expect([left.length, left.includes("GPS") || /anna/i.test(left.toString("latin1")), left.includes("colrprof"), left.includes(cat(text("colrnclx"), Buffer.from([0, 1, 0, 13, 0, 6, 0x80])))]).toEqual([moving.length, false, true, true]);
  expect((await clean(await avif(page, "heic", monitor()), "IMG_1.HEIC", "image/heic")).includes("GPS")).toBe(false);
});

test("a colour profile that can't be read goes, and damage at any byte lets no word through", async ({ page }) => {
  for (const [type, { put, get }] of Object.entries(COLOURED)) {
    const plain = await plainOf(page, type);
    const good = monitor();
    for (const icc of [text(SECRET.repeat(30)), good.subarray(0, 700), cat(good.subarray(0, 128), u32(0xffffffff), good.subarray(132)), cat(good.subarray(0, 36), text("GPS!"), good.subarray(40)), cat(good.subarray(0, 16), text("GPS!"), good.subarray(20))]) {
      const left = await clean(put(plain, icc), "a photo", type);
      expect(get(left)).toBe(null);
      expect(left.includes("GPS")).toBe(false);
      await seen(page, left, type);
    }
    for (let at = 0; at < 132 + 12 * 14; at++)
      for (const by of [1, 0x80, 0xff]) {
        const icc = Buffer.from(good);
        icc[at] ^= by;
        const left = await clean(put(plain, icc), "a photo", type);
        expect((get(left) ?? left).includes("GPS"), `${type} ${at} ${by}`).toBe(false);
      }
  }
  // Packed to fill the memory.
  const bomb = cat(text("a\0\0"), deflateSync(Buffer.alloc(300 << 20)));
  const plain = await drawn(page, "image/png");
  const began = Date.now();
  expect(await clean(cat(plain.subarray(0, 33), pngPart("iCCP", bomb), plain.subarray(33)), "a photo", "image/png")).toEqual(plain);
  expect(Date.now() - began).toBeLessThan(2_000);
});
