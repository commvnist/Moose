// Pictures of any size, made by hand: whole ones that a browser paints, and
// others that only say how large they are.

import { crc32, deflateSync } from "node:zlib";

const ascii = (text: string) => Buffer.from(text, "latin1");
const le = (bytes: number, ...numbers: number[]) =>
  Buffer.concat(
    numbers.map((n) => {
      const b = Buffer.alloc(bytes);
      b.writeUIntLE(n, 0, bytes);
      return b;
    }),
  );
const be = (bytes: number, ...numbers: number[]) =>
  Buffer.concat(
    numbers.map((n) => {
      const b = Buffer.alloc(bytes);
      b.writeUIntBE(n, 0, bytes);
      return b;
    }),
  );

const chunk = (kind: string, data: Buffer) => {
  const body = Buffer.concat([ascii(kind), data]);
  return Buffer.concat([be(4, data.length), body, be(4, crc32(body))]);
};

/// Black, a bit for each point.
export function png(width: number, height: number, { frames = 1, whole = true } = {}): Buffer {
  const data = whole ? deflateSync(Buffer.alloc((Math.ceil(width / 8) + 1) * height)) : Buffer.alloc(0);
  const control = (n: number) => chunk("fcTL", Buffer.concat([be(4, n, width, height, 0, 0), be(2, 1, 20), be(1, 0, 0)]));
  const parts = [ascii("\x89PNG\r\n\x1a\n"), chunk("IHDR", Buffer.concat([be(4, width, height), be(1, 1, 0, 0, 0, 0)]))];
  if (frames > 1) parts.push(chunk("acTL", be(4, frames, 0)), control(0));
  parts.push(chunk("IDAT", data));
  for (let i = 1; i < frames; i++) parts.push(control(2 * i - 1), chunk("fdAT", Buffer.concat([be(4, 2 * i), data])));
  return Buffer.concat([...parts, chunk("IEND", Buffer.alloc(0))]);
}

/// In colours that nothing makes smaller: some 3 bytes a point.
export function noisy(width: number, height: number): Buffer {
  const rows = Buffer.alloc((3 * width + 1) * height);
  for (let i = 0, n = 1; i < rows.length; i++) if (i % (3 * width + 1)) rows[i] = (n = (n * 48_271) % 2_147_483_647) >> 8;
  return Buffer.concat([ascii("\x89PNG\r\n\x1a\n"), chunk("IHDR", Buffer.concat([be(4, width, height), be(1, 8, 2, 0, 0, 0)])), chunk("IDAT", deflateSync(rows)), chunk("IEND", Buffer.alloc(0))]);
}

const riff = (...chunks: [kind: string, data: Buffer][]) => {
  const body = Buffer.concat([ascii("WEBP"), ...chunks.map(([kind, data]) => Buffer.concat([ascii(kind), le(4, data.length), data, Buffer.alloc(data.length % 2)]))]);
  return Buffer.concat([ascii("RIFF"), le(4, body.length), body]);
};
/// Of one colour, in a few bytes whatever its size: every code has one letter.
const lossless = (width: number, height: number) => {
  let bits = 0n;
  let at = 0n;
  const put = (value: number, count: number) => {
    bits |= BigInt(value) << at;
    at += BigInt(count);
  };
  put(width - 1, 14);
  put(height - 1, 14);
  put(0, 1 + 3 + 3);
  for (let i = 0; i < 5; i++) put(1, 4);
  const out = Buffer.alloc(16);
  out[0] = 0x2f;
  for (let i = 1; i < 16; i++) out[i] = Number((bits >> BigInt(8 * (i - 1))) & 0xffn);
  return out;
};
const canvas = (width: number, height: number, moves = false) => Buffer.concat([le(4, moves ? 2 : 0), le(3, width - 1, height - 1)]);

export const webp = (width: number, height: number) => riff(["VP8L", lossless(width, height)]);
/// One that says another size first.
export const webpSaying = (said: [number, number], width: number, height: number) => riff(["VP8X", canvas(...said)], ["VP8L", lossless(width, height)]);
export const webpLossy = (width: number, height: number) => riff(["VP8 ", Buffer.concat([Buffer.from([0x10, 0, 0, 0x9d, 1, 0x2a]), le(2, width, height)])]);
export function webpMoving(said: [number, number], width: number, height: number, frames: number): Buffer {
  const picture = lossless(width, height);
  const frame = Buffer.concat([le(3, 0, 0, width - 1, height - 1, 20), le(1, 0), ascii("VP8L"), le(4, picture.length), picture]);
  return riff(["VP8X", canvas(...said, true)], ["ANIM", Buffer.alloc(6)], ...Array.from({ length: frames }, () => ["ANMF", frame] as [string, Buffer]));
}

/// Frames each within the one before, and a huge picture after them all.
export function webpNested(deep: number, side: number): Buffer {
  const frame = Buffer.alloc(24 * deep);
  for (let i = 0; i < deep; i++) frame.write("ANMF", 24 * i, "latin1"), frame.writeUInt32LE(24 * (deep - i) - 8, 24 * i + 4);
  return riff(["VP8X", canvas(10, 10, true)], ["ANMF", frame], ["VP8L", lossless(side, side)]);
}

/// Its frames are of one point, at `at`.
export function gif(width: number, height: number, frames = 1, at: [number, number] = [0, 0]): Buffer {
  const frame = Buffer.concat([Buffer.from([0x21, 0xf9, 4, 0, 2, 0, 0, 0, 0x2c]), le(2, ...at, 1, 1), Buffer.from([0, 2, 2, 0x44, 1, 0])]);
  return Buffer.concat([ascii("GIF89a"), le(2, width, height), Buffer.from([0x80, 0, 0, 0, 0, 0, 255, 255, 255]), ...Array.from({ length: frames }, () => frame), ascii(";")]);
}

/// Says its size and holds no picture; `passes` over it.
export function jpeg(width: number, height: number, passes = 1, kind = 0xc0): Buffer {
  const scan = Buffer.concat([Buffer.from([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]), Buffer.from([0x12, 0xff, 0, 0x34, 0xff, 0xd0, 0x56])]);
  return Buffer.concat([
    Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0, 6, 0xff, 0xc0, 0, 1, 0xff, 0xff, kind, 0, 11, 8]),
    be(2, height, width),
    Buffer.from([1, 1, 0x11, 0]),
    ...Array.from({ length: passes }, () => scan),
    Buffer.from([0xff, 0xd9]),
  ]);
}

export function avif(width: number, height: number): Buffer {
  const box = (kind: string, ...data: Buffer[]) => {
    const body = Buffer.concat([ascii(kind), ...data]);
    return Buffer.concat([be(4, body.length + 4), body]);
  };
  return Buffer.concat([box("ftyp", ascii("avif"), be(4, 0)), box("meta", be(4, 0), box("iprp", box("ipco", box("ispe", be(4, 0, 100, 100)), box("ispe", be(4, 0, width, height)))))]);
}

export const bmp = (width: number, height: number) => Buffer.concat([ascii("BM"), Buffer.alloc(12), le(4, 40, width), be(4, 0).fill(0), Buffer.alloc(8)]).fill(le(4, height), 22, 26);
