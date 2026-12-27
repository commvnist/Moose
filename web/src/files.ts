// Files sent with messages, on the worker's side: sealing a file chunk by
// chunk, uploading the sealed bytes with progress, and opening a fetched
// file. The sealing itself is the shared core's (attachment_* in wasm).

import { QUIET_MS, refusalIn } from "./refusal";
import { attachment_chunk, attachment_open_chunk, attachment_padme, attachment_seal_chunk } from "./wasm/moose_wasm.js";

export const UNOPENABLE = "This file couldn't be opened.";

/// The chunks of a file as they are made. Every eight megabytes go into a blob
/// of their own, which a browser may keep on the disk, so that a large file
/// isn't in memory twice.
class Parts {
  private blobs: Blob[] = [];
  private chunks: Uint8Array<ArrayBuffer>[] = [];

  push(chunk: Uint8Array<ArrayBuffer>) {
    this.chunks.push(chunk);
    if (this.chunks.length === 128) this.blobs.push(new Blob(this.chunks.splice(0)));
  }

  blob(type = ""): Blob {
    return new Blob([...this.blobs, ...this.chunks], { type });
  }
}

/// `file` sealed under `key` (base64url), as the parts of a blob.
export async function sealFile(file: Blob, key: string): Promise<Blob> {
  const [chunk] = attachment_chunk();
  const count = Math.max(1, Math.ceil(file.size / chunk));
  // Read about a megabyte at a time, sealing each chunk of it.
  const perRead = 16;
  const parts = new Parts();
  for (let first = 0; first < count; first += perRead) {
    const bytes = new Uint8Array(await file.slice(first * chunk, (first + perRead) * chunk).arrayBuffer());
    for (let i = first; i < Math.min(count, first + perRead); i++) {
      const at = (i - first) * chunk;
      const sealed = attachment_seal_chunk(key, i, i === count - 1, bytes.subarray(at, at + chunk));
      parts.push(sealed as Uint8Array<ArrayBuffer>);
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
  const parts = new Parts();
  for (let i = 0; i < count; i++) {
    try {
      const piece = sealed.subarray(i * sealedChunk, (i + 1) * sealedChunk);
      parts.push(attachment_open_chunk(key, i, i === count - 1, piece) as Uint8Array<ArrayBuffer>);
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

/// PUTs `body` to `url` with `token`, telling `progress` the bytes sent.
/// XMLHttpRequest, since fetch reports no upload progress.
export function putSealed(url: string, token: string, body: Blob, progress: (sent: number) => void): Put {
  const xhr = new XMLHttpRequest();
  const done = new Promise<void>((resolve, reject) => {
    const lost = () => reject(new PutLost("Can't reach the server. Check your connection and attach the file again."));
    // Over a connection that died without a word it would never end.
    const quiet = () => {
      lost();
      xhr.abort();
    };
    let timer = setTimeout(quiet, QUIET_MS);
    xhr.open("PUT", url);
    xhr.setRequestHeader("authorization", `Bearer ${token}`);
    xhr.upload.onprogress = (e) => {
      clearTimeout(timer);
      timer = setTimeout(quiet, QUIET_MS);
      progress(e.loaded);
    };
    xhr.onloadend = () => clearTimeout(timer);
    xhr.onload = () => {
      if (xhr.status === 204) return resolve();
      const why = uploadFailure(xhr.status, xhr.responseText);
      // The server's proxy, while the server itself starts again.
      reject(xhr.status >= 502 && xhr.status <= 504 ? new PutLost(why) : new Error(why));
    };
    xhr.onerror = lost;
    xhr.onabort = () => reject(new Error("removed"));
  });
  xhr.send(body);
  return { done, abort: () => xhr.abort() };
}
