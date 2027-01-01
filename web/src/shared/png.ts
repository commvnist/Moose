// Bytes of a PNG chunk: its length, kind, body and check sum.

import { type Bytes, bytesOf, viewOf } from "./bytes";

/// A PNG chunk of `kind` holding `body`, with its own check sum.
export function pngPart(kind: string, body: Uint8Array): Bytes {
  const part = new Uint8Array(12 + body.length);
  part.set(bytesOf(kind), 4);
  part.set(body, 8);
  viewOf(part).setUint32(0, body.length);
  let crc = ~0;
  for (const byte of part.subarray(4, 8 + body.length)) {
    crc ^= byte;
    for (let i = 0; i < 8; i++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  viewOf(part).setUint32(8 + body.length, ~crc >>> 0);
  return part;
}
