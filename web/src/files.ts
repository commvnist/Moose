// Files sent with messages, on the worker's side: sealing a file chunk by
// chunk, uploading the sealed bytes with progress, and opening a fetched
// file. The sealing itself is the shared core's (attachment_* in wasm).

import { MOST_REFUSED, QUIET_MS, refusalIn } from "./shared/refusal";
import { attachment_chunk, attachment_open_chunk, attachment_padme, attachment_seal_chunk } from "./wasm/moose_wasm.js";

export const UNOPENABLE = "This file couldn't be opened.";

/// The chunks of a file as they are made. Every eight megabytes go into a blob
/// of their own, which a browser may keep on the disk, so that a large file
/// isn't in memory twice. Made of one piece each: of many small ones a browser
/// takes about half as long again.
class Parts {
  private blobs: Blob[] = [];
  private room: Uint8Array<ArrayBuffer>;
  private full = 0;

  /// `size`: how much is to come in all, at least.
  constructor(size: number) {
    this.room = new Uint8Array(Math.min(size, 8 << 20));
  }

  push(chunk: Uint8Array) {
    for (let from = 0; from < chunk.length; ) {
      const some = chunk.subarray(from, from + this.room.length - this.full);
      this.room.set(some, this.full);
      this.full += some.length;
      from += some.length;
      if (this.full === this.room.length) this.close();
    }
  }

  private close() {
    this.blobs.push(new Blob([this.room.subarray(0, this.full)]));
    this.full = 0;
  }

  blob(type = ""): Blob {
    if (this.full > 0) this.close();
    return new Blob(this.blobs, { type });
  }
}

/// `file` sealed under `key` (base64url), as the parts of a blob.
export async function sealFile(file: Blob, key: string): Promise<Blob> {
  const [chunk] = attachment_chunk();
  const count = Math.max(1, Math.ceil(file.size / chunk));
  // Read about a megabyte at a time, sealing each chunk of it.
  const perRead = 16;
  // A small file grows by the seal; the room must not be made for less.
  const parts = new Parts(Math.max(file.size, chunk));
  for (let first = 0; first < count; first += perRead) {
    const bytes = new Uint8Array(await file.slice(first * chunk, (first + perRead) * chunk).arrayBuffer());
    for (let i = first; i < Math.min(count, first + perRead); i++) {
      const at = (i - first) * chunk;
      const sealed = attachment_seal_chunk(key, i, i === count - 1, bytes.subarray(at, at + chunk));
      parts.push(sealed);
    }
  }
  return parts.blob();
}

/// What `file` is padded to before sealing, so that its size tells the server
/// little of which file it is. The receiver cuts it back (`cutToSize`).
export const paddedSize = (size: number) => attachment_padme(size);

/// `file` with zero bytes after it, `padded` long; as it is for 0.
export function padFile(file: Blob, padded: number): Blob {
  return padded > file.size ? new Blob([file, new Uint8Array(padded - file.size)]) : file;
}

/// Opens a fetched sealed file, as a blob of `type`; throws UNOPENABLE
/// when any chunk doesn't open at its place or the file is cut short.
export function openFile(sealed: Uint8Array, key: string, type: string): Blob {
  const [, sealedChunk] = attachment_chunk();
  if (sealed.length === 0) throw new Error(UNOPENABLE);
  const count = Math.ceil(sealed.length / sealedChunk);
  const parts = new Parts(sealed.length);
  for (let i = 0; i < count; i++) {
    try {
      const piece = sealed.subarray(i * sealedChunk, (i + 1) * sealedChunk);
      parts.push(attachment_open_chunk(key, i, i === count - 1, piece));
    } catch {
      throw new Error(UNOPENABLE);
    }
  }
  return parts.blob(type);
}

/// An opened file cut back to its `size`: a padded file's zero bytes past
/// it are dropped.
export function cutToSize(opened: Blob, size: number, type: string): Blob {
  return opened.size === size ? opened : opened.slice(0, size, type);
}

/// What an upload's answer means to the person sending.
export function uploadFailure(status: number, body: string): string {
  return refusalIn(body, "The server", status, "Attach the file again in a moment.");
}

/// The connection was lost on the way: nothing says the file can't be sent.
export class PutLost extends Error {}

export interface Put {
  done: Promise<void>;
  abort(): void;
}

/// What an upload's request was answered.
export interface PutAnswer {
  status: number;
  body: string;
}

/// PUTs `body` to `url` with `token` and `headers`, telling `progress` the
/// bytes sent; answers whatever the server does, and fails with PutLost where
/// no answer came. XMLHttpRequest, since fetch reports no upload progress.
export function putRequest(url: string, token: string, body: Blob | Uint8Array<ArrayBuffer> | null, headers: Record<string, string>, progress: (sent: number) => void): { done: Promise<PutAnswer>; abort(): void } {
  const xhr = new XMLHttpRequest();
  const done = new Promise<PutAnswer>((resolve, reject) => {
    const lost = () => reject(new PutLost("Can't reach the server. Check your connection and attach the file again."));
    // Over a connection that died without a word it would never end.
    const quiet = () => {
      lost();
      xhr.abort();
    };
    let timer = setTimeout(quiet, QUIET_MS);
    xhr.open("PUT", url);
    xhr.setRequestHeader("authorization", `Bearer ${token}`);
    for (const [name, value] of Object.entries(headers)) xhr.setRequestHeader(name, value);
    xhr.upload.onprogress = (e) => {
      clearTimeout(timer);
      timer = setTimeout(quiet, QUIET_MS);
      progress(e.loaded);
    };
    // Its answer is short; one without end would fill the memory.
    xhr.onprogress = (e) => {
      if (e.loaded > MOST_REFUSED) quiet();
    };
    xhr.onloadend = () => clearTimeout(timer);
    xhr.onload = () => resolve({ status: xhr.status, body: xhr.responseText });
    xhr.onerror = lost;
    xhr.onabort = () => reject(new Error("removed"));
  });
  xhr.send(body);
  return { done, abort: () => xhr.abort() };
}

/// What an answer that isn't the one hoped for comes to.
export function refusedPut({ status, body }: PutAnswer): Error {
  const why = uploadFailure(status, body);
  // The server's proxy, while the server itself starts again.
  return status >= 502 && status <= 504 ? new PutLost(why) : new Error(why);
}

/// PUTs `body`, the whole of a file, to `url` with `token`.
export function putSealed(url: string, token: string, body: Blob, progress: (sent: number) => void): Put {
  const put = putRequest(url, token, body, {}, progress);
  const done = put.done.then((answer) => {
    if (answer.status !== 204) throw refusedPut(answer);
  });
  return { done, abort: put.abort };
}
