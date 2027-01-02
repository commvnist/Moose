// A large file on its way to the disk: fetched, opened and checked a little at
// a time, as the page asks for it, so that none of it piles up here.

import { UNOPENABLE } from "../files";
import { FileTooLarge, Refused, WrongLength, letGo, sealedChunks, type FileSecret } from "../fileRead";
import { Problem } from "../problem";
import { refusalOf } from "../shared/refusal";
import { FileHash, attachment_chunk, attachment_fetch_len, attachment_open_chunk } from "../wasm/moose_wasm.js";

/// A file at its server, and the secrets its message gave.
export interface Source {
  url: string;
  file: FileSecret;
  /// What its server wants beside them: a pass, where it is its own
  /// community's.
  passes?: Passes;
}

/// The passes that a server's community's files are read with. They name
/// nobody, and end with a ban.
export interface Passes {
  /// The one to show now.
  get(): Promise<string>;
  /// The server took this one no longer.
  over(pass: string): void;
}

/// Passes tried for one answer: who may read here can change, and a pass be
/// used up, between one and the next.
const MOST_PASSES = 3;

/// Asks for the file `from` a byte on.
export async function askFor({ url, file, passes }: Source, from: number, signal?: AbortSignal): Promise<Response> {
  for (let tries = 1; ; tries++) {
    const pass = await passes?.get();
    const response = await fetch(url, {
      headers: {
        authorization: `Bearer ${file.readSecret}`,
        ...(pass ? { "moose-pass": pass } : {}),
        ...(from > 0 ? { range: `bytes=${from}-` } : {}),
      },
      cache: "no-store",
      signal,
    });
    if (response.status !== 401 || !pass || tries === MOST_PASSES) return response;
    letGo(response);
    passes!.over(pass);
  }
}

/// Chunks given to the page at once: under 1 MB.
const AT_ONCE = 15;

/// Why a file's bytes didn't come, in words; `began`: whether its server
/// answered at all.
export async function fetchFailure(e: unknown, began: boolean): Promise<Problem> {
  if (e instanceof Refused) {
    if (e.response.status !== 404) return new Problem(await refusalOf(e.response, "The server"));
    letGo(e.response);
    return new Problem("This file is no longer available.");
  }
  if (e instanceof WrongLength) return new Problem(UNOPENABLE);
  if (e instanceof Problem) return e;
  if (e instanceof FileTooLarge) return new Problem("This file is too large for the memory this device has free. Close other apps and try again, or open it on a computer.");
  return new Problem(began ? "The download was cut off. Try again." : "Can't reach the server. Check your connection and try again.");
}

type Next = { bytes: ArrayBuffer } | { sha256: string };

interface Download {
  next(): Promise<Next>;
  end(): void;
}

export class Downloads {
  private readonly open = new Map<string, Download>();

  constructor(
    private readonly find: (where: string, channel: number, message: number, index: number) => Source,
    private readonly wait: (ms: number) => Promise<unknown> = (ms) => new Promise((done) => setTimeout(done, ms)),
  ) {}

  /// Makes ready to give a file; nothing is fetched until it is asked for.
  start(where: string, channel: number, message: number, index: number): { id: string; size: number; type: string } {
    const asked = this.find(where, channel, message, index);
    const f = asked.file;
    let expected: number;
    try {
      expected = attachment_fetch_len(f.size, f.paddedSize ?? 0);
    } catch {
      throw new Problem(UNOPENABLE);
    }
    const [, sealedChunk] = attachment_chunk();
    const chunks = Math.max(1, Math.ceil(expected / sealedChunk));
    const stop = new AbortController();
    let began = false;
    const source = sealedChunks(
      async (from) => {
        const response = await askFor(asked, from, stop.signal);
        began = true;
        return response;
      },
      expected,
      sealedChunk,
      async (ms) => {
        await this.wait(ms);
        stop.signal.throwIfAborted();
      },
    );
    const hash = new FileHash();
    let at = 0;
    let given = 0;
    const id = crypto.randomUUID();
    const next = async (): Promise<Next> => {
      const held = new Uint8Array(Math.min(AT_ONCE * sealedChunk, f.size - given));
      let filled = 0;
      let count = 0;
      // The chunks after the file's end hold its padding, and are checked too.
      while (count < AT_ONCE || given + filled === f.size) {
        let step: IteratorResult<Uint8Array<ArrayBuffer>, void>;
        try {
          step = await source.next();
        } catch (e) {
          throw await fetchFailure(e, began);
        }
        if (step.done) break;
        let plain: Uint8Array;
        try {
          plain = attachment_open_chunk(f.key, at, at === chunks - 1, step.value);
        } catch {
          throw new Problem(UNOPENABLE);
        }
        at++;
        count++;
        const kept = plain.subarray(0, f.size - given - filled);
        held.set(kept, filled);
        filled += kept.length;
      }
      if (filled > 0) {
        given += filled;
        const bytes = held.subarray(0, filled);
        hash.update(bytes);
        return { bytes: bytes.slice().buffer };
      }
      if (at !== chunks || given !== f.size) throw new Problem(UNOPENABLE);
      this.open.delete(id);
      return { sha256: hash.finish() };
    };
    this.open.set(id, {
      next,
      end: () => {
        stop.abort();
        void source.return().catch(() => undefined);
      },
    });
    return { id, size: f.size, type: f.type };
  }

  /// The next of the file's bytes, or, once all were given, its SHA-256.
  async next(id: string): Promise<Next> {
    const download = this.open.get(id);
    if (!download) throw new Problem("The download has ended. Try again.");
    try {
      return await download.next();
    } catch (e) {
      this.close(id);
      throw e;
    }
  }

  close(id: string) {
    this.open.get(id)?.end();
    this.open.delete(id);
  }
}
