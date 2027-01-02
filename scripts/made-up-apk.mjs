// A small Android app for the tests of what compares them.
import { crc32 } from "node:zlib";

/// An Android app with one file in it, `text`, and a signing block of `pairs`:
/// each a number that says what it is, and its bytes. None: unsigned.
export function apk(text, pairs) {
  const [name, data] = [Buffer.from("a.txt"), Buffer.from(text)];
  // Version, flags, method, time, day, then sum and sizes, and the name's length.
  const about = Buffer.alloc(26);
  about.writeUInt16LE(10, 0);
  about.writeUInt16LE(0x21, 8);
  about.writeUInt32LE(crc32(data), 10);
  about.writeUInt32LE(data.length, 14);
  about.writeUInt32LE(data.length, 18);
  about.writeUInt16LE(name.length, 22);
  const file = Buffer.concat([Buffer.from("PK\x03\x04"), about, name, data]);
  const entry = Buffer.concat([Buffer.from("PK\x01\x02"), Buffer.from([10, 0]), about, Buffer.alloc(14), name]);
  let block = Buffer.alloc(0);
  if (pairs) {
    const inside = pairs.map(([id, bytes]) => {
      const head = Buffer.alloc(12);
      head.writeBigUInt64LE(BigInt(bytes.length + 4));
      head.writeUInt32LE(id, 8);
      return Buffer.concat([head, bytes]);
    });
    const size = Buffer.alloc(8);
    size.writeBigUInt64LE(BigInt(Buffer.concat(inside).length + 24));
    block = Buffer.concat([size, ...inside, size, Buffer.from("APK Sig Block 42")]);
  }
  const end = Buffer.alloc(22);
  end.write("PK\x05\x06", "latin1");
  end.writeUInt16LE(1, 8);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(entry.length, 12);
  end.writeUInt32LE(file.length + block.length, 16);
  return Buffer.concat([file, block, entry, end]);
}
