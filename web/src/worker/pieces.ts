// A large file goes up in pieces, each sealed when its turn comes, so that no
// more than a piece of it is held at once and it goes on where it stood after
// its connection dropped. The server says how far it has come; a piece it
// didn't get is sealed again, and sent only if it is the very same bytes: a
// file's key never seals other bytes at the same place.

import { PutLost, putRequest, refusedPut, type PutAnswer } from "../files";
import { FileHash, attachment_chunk, attachment_seal_chunk, attachment_sealed_len } from "../wasm/moose_wasm.js";

/// The largest piece a server takes. A file sealed larger goes in pieces, each
/// of whole chunks, so a little under it.
export const PIECE_MOST = 16 * 1024 * 1024;
/// Tries without progress before the upload is given up.
const PUT_TRIES = 5;
/// The waits before each try of a connection that was lost.
const WAIT_MS = [500, 2_000, 5_000, 10_000, 20_000];
/// Chunks read from the file at once.
const READ = 16;

/// The file isn't what it was when it was begun: nothing more of it is sent.
export class FileChanged extends Error {}

export interface Pieces {
  url: string;
  token: string;
  file: Blob;
  /// The length the file is padded to with zeros before sealing.
  padded: number;
  key: string;
  /// The sealed bytes sent so far.
  progress(sent: number): void;
  signal: AbortSignal;
  /// Waits before a lost connection is tried again.
  wait?: (ms: number) => Promise<unknown>;
}

/// How many bytes of sealed file a piece holds, but the last.
export const pieceBytes = () => {
  const [, sealed] = attachment_chunk();
  return Math.floor(PIECE_MOST / sealed) * sealed;
};

const hexOf = (bytes: ArrayBuffer) => Array.from(new Uint8Array(bytes), (b) => b.toString(16).padStart(2, "0")).join("");

/// Sends `file`, padded and sealed under `key`, and answers the SHA-256 of the
/// file itself. Fails with FileChanged where the file can't be read as it was,
/// with PutLost where the server can't be reached.
export async function sendInPieces({ url, token, file, padded, key, progress, signal, wait = (ms) => new Promise((done) => setTimeout(done, ms)) }: Pieces): Promise<{ sha256: string }> {
  const [chunk, sealedChunk] = attachment_chunk();
  const length = Math.max(file.size, padded);
  const total = attachment_sealed_len(length);
  const chunks = Math.max(1, Math.ceil(length / chunk));
  const perPiece = Math.floor(PIECE_MOST / sealedChunk);
  const full = perPiece * sealedChunk;
  const count = Math.ceil(chunks / perPiece);
  /// Each piece's SHA-256 as it was first sealed.
  const made: string[] = [];
  const hash = new FileHash();

  /// `size` plain bytes from `from`: the file's, and zeros past its end,
  /// which are never asked of it.
  const plain = async (from: number, size: number): Promise<{ bytes: Uint8Array; read: number }> => {
    const bytes = new Uint8Array(size);
    const read = Math.max(0, Math.min(size, file.size - from));
    if (read > 0) {
      let got: ArrayBuffer;
      try {
        got = await file.slice(from, from + read).arrayBuffer();
      } catch {
        throw new FileChanged();
      }
      if (got.byteLength !== read) throw new FileChanged();
      bytes.set(new Uint8Array(got));
    }
    return { bytes, read };
  };

  const seal = async (piece: number): Promise<Uint8Array<ArrayBuffer>> => {
    const first = piece * perPiece;
    const end = Math.min(chunks, first + perPiece);
    const out = new Uint8Array(piece === count - 1 ? total - piece * full : full);
    const anew = piece === made.length;
    let at = 0;
    for (let group = first; group < end; group += READ) {
      signal.throwIfAborted();
      const until = Math.min(end, group + READ);
      const { bytes, read } = await plain(group * chunk, Math.min(length, until * chunk) - group * chunk);
      if (anew) hash.update(bytes.subarray(0, read));
      for (let i = group; i < until; i++) {
        const from = (i - group) * chunk;
        const sealed = attachment_seal_chunk(key, i, i === chunks - 1, bytes.subarray(from, from + chunk));
        out.set(sealed, at);
        at += sealed.length;
      }
    }
    const digest = hexOf(await crypto.subtle.digest("SHA-256", out));
    if (anew) made.push(digest);
    else if (made[piece] !== digest) throw new FileChanged();
    return out;
  };

  /// A request that ends as soon as the upload is no longer wanted.
  const send = async (body: Uint8Array<ArrayBuffer> | null, range: string, sent: (bytes: number) => void): Promise<PutAnswer> => {
    signal.throwIfAborted();
    const put = putRequest(url, token, body, { "content-range": `bytes ${range}/${total}` }, sent);
    signal.addEventListener("abort", put.abort, { once: true });
    try {
      return await put.done;
    } finally {
      signal.removeEventListener("abort", put.abort);
    }
  };

  /// Where the server says the upload stands: `total` once it has it all.
  const stands = (answer: PutAnswer): number => {
    if (answer.status === 204) return total;
    if (answer.status !== 202 && answer.status !== 409) throw refusedPut(answer);
    let at: unknown;
    try {
      at = (JSON.parse(answer.body) as { at?: unknown }).at;
    } catch {
      at = undefined;
    }
    // Only a piece's start, and no further than what was sealed.
    if (at !== total && !(typeof at === "number" && Number.isInteger(at / full) && at >= 0 && at / full <= made.length)) throw refusedPut(answer);
    return at as number;
  };

  let at = 0;
  let tries = 0;
  /// The connection was lost: what the server has is asked before going on.
  let lost: PutLost | null = null;
  while (at < total) {
    try {
      if (lost) {
        await wait(WAIT_MS[tries - 1]);
        at = stands(await send(null, "*", () => {}));
        lost = null;
        continue;
      }
      const body = await seal(at / full);
      const from = at;
      const answer = await send(body, `${from}-${from + body.length - 1}`, (sent) => progress(from + sent));
      at = stands(answer);
      // A piece that landed starts the count anew; one the server stands
      // elsewhere than, it doesn't.
      if (answer.status !== 409) tries = 0;
      else if (at < total && ++tries > PUT_TRIES) throw refusedPut(answer);
      progress(at);
    } catch (e) {
      if (!(e instanceof PutLost) || ++tries > PUT_TRIES) throw e;
      lost = e;
    }
  }
  // Done, as the server says, though not all of it was read.
  if (made.length !== count) throw new Error("The server gave an answer that can't be right. Attach the file again.");
  return { sha256: hash.finish() };
}
