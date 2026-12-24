// What a photo loses before it is sent (src/hidden.ts): made here in each
// kind, with hidden data put in, cleaned, and drawn again by a browser.

import { test, expect, type Page } from "@playwright/test";
import { lookInto, Uncleanable, withoutHidden } from "../src/hidden";
import { watchConsole } from "./console";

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

test("a JPEG keeps its picture, its colours and which way up it is, and nothing else", async ({ page }) => {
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
    expect(left.includes(icc)).toBe(true);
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
async function avif(page: Page, brand = "avif") {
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
      full("hdlr", 0, u32(0), text("pict"), Buffer.alloc(13)),
      full("pitm", 0, u16(1)),
      full("iloc", 0, Buffer.from([0x44, 0]), u16(4), ...places),
      full("iinf", 0, u16(4), info(1, "av01"), info(2, "Exif"), info(3, "mime", "application/rdf+xml\0"), info(4, "iptc")),
      box("xml ", text(SECRET)),
      box(
        "iprp",
        box("ipco", full("ispe", 0, u32(64), u32(64)), box("av1C", Buffer.from([0x81, 0, 0x0c, 0])), full("pixi", 0, Buffer.from([3, 8, 8, 8])), full("udes", 0, text(`en\0${SECRET}\0\0\0`))),
        full("ipma", 0, u32(1), u16(1), Buffer.from([3, 1, 0x82, 3])),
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
  const page = (picture: string, kind = 0): [number, number, number, Buffer][] => [
    [254, 4, 1, le32(kind)],
    [256, 3, 1, short(4)],
    [257, 3, 1, short(2)],
    [262, 3, 1, short(1)],
    [270, 2, SECRET.length, text(SECRET)],
    [273, 4, 1, text(picture)],
    [279, 4, 1, le32(picture.length)],
    [34853, 4, 1, le32(8)],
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
  // A JPEG in it as old programs wrote it can't be told apart from its notes.
  const old: [number, number, number, Buffer] = [259, 3, 1, short(6)];
  await expect(clean(tiffOf([...page("PAGE-ONE").slice(0, 3), old, ...page("PAGE-ONE").slice(3)]), "old.tif", "image/tiff")).rejects.toBeInstanceOf(Uncleanable);
});

test("a JPEG XL keeps its picture alone", async () => {
  const head = cat(box("JXL ", text("\r\n\x87\n")), box("ftyp", text("jxl "), u32(0), text("jxl ")));
  const picture = box("jxlc", text("\xff\x0apicture"));
  const dirty = cat(head, box("Exif", u32(0), text(SECRET)), box("xml ", text(SECRET)), picture, box("brob", text(`Exif${SECRET}`)));
  expect(await clean(dirty, "a.jxl", "image/jxl")).toEqual(cat(head, picture));
  expect(await clean(text("\xff\x0apicture"), "b.jxl", "image/jxl")).toEqual(text("\xff\x0apicture"));
});
