// How large a picture is once painted, read from its file before any of it
// is: a few bytes can stand for a picture that takes gigabytes. A browser
// makes room for what the same fields say, so what lies here lies to it as
// well: where a file says it more than once, the largest counts.

import { says, viewOf } from "./shared/bytes";

export interface PictureSize {
  type: "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/avif" | "image/bmp";
  width: number;
  height: number;
  /// Pictures it shows one after another.
  frames: number;
  /// Times a decoder goes over all of it: a progressive JPEG's scans.
  passes: number;
}

/// The size of the picture in `bytes`, or null where it is none this knows.
/// By what is in the file alone, as browsers go: they don't heed its name or
/// what it is said to be.
export function pictureSize(bytes: Uint8Array): PictureSize | null {
  const file = viewOf(bytes);
  const size: PictureSize = { type: "image/png", width: 0, height: 0, frames: 0, passes: 1 };
  const least = (width: number, height: number) => {
    size.width = Math.max(size.width, width);
    size.height = Math.max(size.height, height);
  };
  try {
    if (says(bytes, 0, "\x89PNG\r\n\x1a\n")) png(file, bytes, least, size);
    else if (file.getUint16(0) === 0xffd8) jpeg(file, bytes, least, size);
    else if (says(bytes, 0, "GIF87a") || says(bytes, 0, "GIF89a")) gif(file, least, size);
    else if (says(bytes, 0, "RIFF") && says(bytes, 8, "WEBP")) webp(file, bytes, least, size);
    else if (says(bytes, 4, "ftyp")) avif(file, bytes, least, size);
    else if (says(bytes, 0, "BM")) {
      size.type = "image/bmp";
      least(Math.abs(file.getInt32(18, true)), Math.abs(file.getInt32(22, true)));
    } else return null;
  } catch (e) {
    // Cut short: what was read counts, as a browser shows what is there.
    if (!(e instanceof RangeError)) throw e;
  }
  size.frames ||= 1;
  return size.width > 0 && size.height > 0 ? size : null;
}

type Least = (width: number, height: number) => void;

function png(file: DataView, bytes: Uint8Array, least: Least, size: PictureSize) {
  for (let at = 8; at + 8 <= file.byteLength; at += 12 + file.getUint32(at)) {
    // Its size comes first, or it is no picture.
    if (says(bytes, at + 4, "IHDR")) least(file.getUint32(at + 8), file.getUint32(at + 12));
    else if (at === 8) return;
    else if (says(bytes, at + 4, "fcTL")) {
      size.frames++;
      least(file.getUint32(at + 12), file.getUint32(at + 16));
    }
  }
}

function jpeg(file: DataView, bytes: Uint8Array, least: Least, size: PictureSize) {
  size.type = "image/jpeg";
  size.passes = 0;
  for (let at = 2; ; ) {
    // Anything may stand before a marker, and any number of 0xFF.
    at = bytes.indexOf(0xff, at);
    if (at < 0) return;
    while (bytes[at] === 0xff) at++;
    const marker = file.getUint8(at++);
    if (marker === 0xd9) return;
    if (marker <= 0x01 || (marker >= 0xd0 && marker <= 0xd8)) continue;
    if (marker === 0xda) size.passes++;
    // All that begin a picture, but for the three of their row that don't.
    if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) least(file.getUint16(at + 5), file.getUint16(at + 3));
    at += Math.max(2, file.getUint16(at));
  }
}

function gif(file: DataView, least: Least, size: PictureSize) {
  size.type = "image/gif";
  least(file.getUint16(6, true), file.getUint16(8, true));
  const colours = (flags: number) => (flags & 0x80 ? 3 * 2 ** ((flags & 7) + 1) : 0);
  let at = 13 + colours(file.getUint8(10));
  const blocks = () => {
    for (let length = file.getUint8(at++); length > 0; length = file.getUint8(at++)) at += length;
  };
  for (;;) {
    const kind = file.getUint8(at++);
    if (kind === 0x21) {
      at++;
      blocks();
    } else if (kind === 0x2c) {
      size.frames++;
      // One may stand out over the edge, and takes its room.
      least(file.getUint16(at, true) + file.getUint16(at + 4, true), file.getUint16(at + 2, true) + file.getUint16(at + 6, true));
      at += 10 + colours(file.getUint8(at + 8));
      blocks();
    } else return;
  }
}

function webp(file: DataView, bytes: Uint8Array, least: Least, size: PictureSize) {
  size.type = "image/webp";
  const three = (at: number) => 1 + (file.getUint16(at, true) | (file.getUint8(at + 2) << 16));
  const walk = (from: number, end: number, inFrame = false) => {
    for (let at = from; at + 8 <= end; ) {
      const length = file.getUint32(at + 4, true);
      const in_ = at + 8;
      if (says(bytes, at, "VP8X")) least(three(in_ + 4), three(in_ + 7));
      else if (says(bytes, at, "VP8L")) {
        const sides = file.getUint32(in_ + 1, true);
        least(1 + (sides & 0x3fff), 1 + ((sides >>> 14) & 0x3fff));
      } else if (says(bytes, at, "VP8 ")) least(file.getUint16(in_ + 6, true) & 0x3fff, file.getUint16(in_ + 8, true) & 0x3fff);
      else if (!inFrame && says(bytes, at, "ANMF")) {
        size.frames++;
        least(three(in_ + 6), three(in_ + 9));
        walk(in_ + 16, Math.min(in_ + length, end), true);
      }
      at = in_ + length + (length % 2);
    }
  };
  // What a browser shows begins with its picture, or with what it consists of.
  if (["VP8 ", "VP8L", "VP8X"].some((kind) => says(bytes, 12, kind))) walk(12, file.byteLength);
}

/// Only for pictures people choose themselves: others' are shown in the four
/// types above alone. HEIC, which Safari opens, says its size the same way.
function avif(file: DataView, bytes: Uint8Array, least: Least, size: PictureSize) {
  size.type = "image/avif";
  for (let at = 0; at + 8 <= file.byteLength; ) {
    const length = file.getUint32(at);
    const end = length === 0 ? file.byteLength : length === 1 ? at + Number(file.getBigUint64(at + 8)) : at + length;
    if (end <= at) return;
    if (says(bytes, at + 4, "meta")) for (let i = at + 8; i + 16 <= Math.min(end, file.byteLength); i++) if (says(bytes, i, "ispe")) least(file.getUint32(i + 8), file.getUint32(i + 12));
    at = end;
  }
}
