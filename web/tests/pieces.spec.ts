// A large file goes up in pieces (worker/pieces.ts): here against a server
// that does as ours does (crates/server/src/media/pieces.rs), and breaks
// where a test says.

import { test, expect } from "@playwright/test";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { attachment_chunk, attachment_padme, attachment_sealed_len, initSync } from "../src/wasm/moose_wasm.js";
import { cutToSize, openFile } from "../src/files";
import { FileChanged, PIECE_MOST, pieceBytes, sendInPieces } from "../src/worker/pieces";
import { watchConsole } from "./console";

watchConsole();

initSync({ module: readFileSync(new URL("../src/wasm/moose_wasm_bg.wasm", import.meta.url)) });

const KEY = Buffer.alloc(32, 7).toString("base64url");

/// Bytes that differ from piece to piece.
function bytesOf(size: number) {
  const bytes = Buffer.alloc(size);
  for (let at = 0; at + 4 <= size; at += 4096) bytes.writeUInt32LE(at + 1, at);
  if (size > 0) bytes[size - 1] = 9;
  return bytes;
}

/// A file that notes what is read of it, and whose bytes can change.
function fileOf(bytes: Buffer) {
  const read: [number, number][] = [];
  const file = {
    size: bytes.length,
    slice: (from: number, to: number) => {
      read.push([from, to]);
      return new Blob([new Uint8Array(bytes.subarray(from, to))]);
    },
  } as unknown as Blob;
  return { file, read };
}

/// What happens to a request: it is lost before the server has it, or its
/// answer is lost after.
type Fault = "lost" | "unanswered" | undefined;

interface Asked {
  range: string;
  bytes: number;
}

/// Runs `upload` against a server that holds one upload: `fault` says what
/// happens to the nth request.
async function withServer<T>(fault: (nth: number, asked: Asked) => Fault, upload: (server: { asked: Asked[]; held: () => Buffer }) => Promise<T>): Promise<T> {
  const asked: Asked[] = [];
  const stored: Buffer[] = [];
  let received = 0;
  const answer = (range: string, body: Uint8Array | null): [number, string] => {
    const [at, size] = range.replace("bytes ", "").split("/");
    const total = Number(size);
    if (at === "*") return received === total ? [204, ""] : [202, JSON.stringify({ at: received })];
    const [from, to] = at.split("-").map(Number);
    if (from !== received) return [409, JSON.stringify({ at: received })];
    expect(body?.length).toBe(to - from + 1);
    stored.push(Buffer.from(body!));
    received = to + 1;
    return received === total ? [204, ""] : [202, JSON.stringify({ at: received })];
  };
  const real = (globalThis as any).XMLHttpRequest;
  (globalThis as any).XMLHttpRequest = class {
    upload = {};
    headers: Record<string, string> = {};
    status = 0;
    responseText = "";
    onload!: () => void;
    onerror!: () => void;
    onabort!: () => void;
    onloadend?: () => void;
    open() {}
    setRequestHeader(name: string, value: string) {
      this.headers[name] = value;
    }
    send(body: Uint8Array | null) {
      // As a browser takes it: its own copy, at once.
      const copy = body ? Buffer.from(body) : null;
      const range = this.headers["content-range"];
      const request = { range, bytes: copy?.length ?? 0 };
      asked.push(request);
      const how = fault(asked.length, request);
      queueMicrotask(() => {
        if (how === "lost") this.onerror();
        else {
          const [status, text] = answer(range, copy);
          if (how === "unanswered") this.onerror();
          else {
            Object.assign(this, { status, responseText: text });
            this.onload();
          }
        }
        this.onloadend?.();
      });
    }
    abort() {
      this.onabort();
      this.onloadend?.();
    }
  };
  try {
    return await upload({ asked, held: () => Buffer.concat(stored) });
  } finally {
    (globalThis as any).XMLHttpRequest = real;
  }
}

const send = (file: Blob, padded = attachment_padme(file.size)) =>
  sendInPieces({ url: "https://own.example/v1/media/00", token: "token", file, padded, key: KEY, progress: () => {}, signal: new AbortController().signal, wait: async () => {} });

const opened = async (held: Buffer, size: number) => Buffer.from(await cutToSize(openFile(new Uint8Array(held), KEY, ""), size, "").arrayBuffer());

const piecesOf = (asked: Asked[]) => asked.filter((a) => !a.range.startsWith("bytes *"));

test("a large file goes up in pieces and comes back the same", async () => {
  const bytes = bytesOf(40_000_000);
  await withServer(
    () => undefined,
    async ({ asked, held }) => {
      const sent: number[] = [];
      const padded = attachment_padme(bytes.length);
      const done = await sendInPieces({ url: "u", token: "t", file: fileOf(bytes).file, padded, key: KEY, progress: (n) => sent.push(n), signal: new AbortController().signal });
      expect(asked).toHaveLength(3);
      const [, sealedChunk] = attachment_chunk();
      for (const piece of asked.slice(0, -1)) {
        expect(piece.bytes).toBe(pieceBytes());
        expect(piece.bytes % sealedChunk).toBe(0);
        expect(piece.bytes).toBeLessThanOrEqual(PIECE_MOST);
      }
      expect(held().length).toBe(attachment_sealed_len(padded));
      expect((await opened(held(), bytes.length)).equals(bytes)).toBe(true);
      expect(done.sha256).toBe(createHash("sha256").update(bytes).digest("hex"));
      expect(sent.at(-1)).toBe(attachment_sealed_len(padded));
    },
  );
});

test("a connection lost half way costs one piece", async () => {
  const bytes = bytesOf(3 * 16_000_000 + 5_000_000);
  const full = pieceBytes();
  let lost = 0;
  await withServer(
    // The third piece fails twice.
    (_, { range }) => (range.startsWith(`bytes ${2 * full}-`) && lost++ < 2 ? "lost" : undefined),
    async ({ asked, held }) => {
      await send(fileOf(bytes).file);
      const starts = piecesOf(asked).map((a) => Number(a.range.split(/[ -]/)[1]));
      expect(starts).toEqual([0, full, 2 * full, 2 * full, 2 * full, 3 * full]);
      // After each loss the server is asked how far it has come.
      expect(asked.filter((a) => a.range.startsWith("bytes *"))).toHaveLength(2);
      expect((await opened(held(), bytes.length)).equals(bytes)).toBe(true);
    },
  );
});

test("a piece whose answer was lost isn't sent again, and the last one's means done", async () => {
  const bytes = bytesOf(40_000_000);
  const full = pieceBytes();
  for (const piece of [1, 2]) {
    await withServer(
      (_, { range }) => (range.startsWith(`bytes ${piece * full}-`) ? "unanswered" : undefined),
      async ({ asked, held }) => {
        await send(fileOf(bytes).file);
        expect(piecesOf(asked)).toHaveLength(3);
        expect((await opened(held(), bytes.length)).equals(bytes)).toBe(true);
      },
    );
  }
});

test("a server that keeps losing the connection is given up on after five tries without progress", async () => {
  await withServer(
    (nth) => (nth > 1 ? "lost" : undefined),
    async ({ asked }) => {
      await expect(send(fileOf(bytesOf(40_000_000)).file)).rejects.toThrow("Can't reach the server.");
      // The first piece, the second, and five more questions.
      expect(asked).toHaveLength(7);
    },
  );
});

test("a file that changed is not sent on", async () => {
  const bytes = bytesOf(40_000_000);
  const full = pieceBytes();
  let failed = 0;
  await withServer(
    (_, { range }) => {
      if (!range.startsWith(`bytes ${full}-`) || failed++) return undefined;
      // A build still writing: what the second piece holds changes.
      bytes[17_000_000] ^= 1;
      return "lost";
    },
    async ({ asked }) => {
      await expect(send(fileOf(bytes).file)).rejects.toBeInstanceOf(FileChanged);
      // The first piece and the second as it first was; nothing after it has a body.
      expect(asked.filter((a) => a.bytes > 0)).toHaveLength(2);
    },
  );
});

test("a file that can't be read any more is not sent on", async () => {
  const gone = { size: 40_000_000, slice: () => ({ arrayBuffer: () => Promise.reject(new DOMException("changed", "NotReadableError")) }) } as unknown as Blob;
  await withServer(
    () => undefined,
    async ({ asked }) => {
      await expect(send(gone)).rejects.toBeInstanceOf(FileChanged);
      expect(asked).toHaveLength(0);
    },
  );
});

test("the padding is sealed without being read from the file, and the hash is the plain file's", async () => {
  const bytes = bytesOf(100_000);
  // Padded far past its end, so that a whole piece holds nothing of it.
  const padded = 20_000_000;
  const { file, read } = fileOf(bytes);
  await withServer(
    () => undefined,
    async ({ asked, held }) => {
      const { sha256 } = await send(file, padded);
      expect(asked).toHaveLength(2);
      expect(read).toEqual([[0, bytes.length]]);
      const all = await opened(held(), padded);
      expect(all.subarray(0, bytes.length).equals(bytes)).toBe(true);
      expect(all.subarray(bytes.length).every((b) => b === 0)).toBe(true);
      expect(sha256).toBe(createHash("sha256").update(bytes).digest("hex"));
    },
  );
});
