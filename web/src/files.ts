// Files sent with messages, on the worker's side: sealing a file chunk by
// chunk, uploading the sealed bytes with progress, and opening a fetched
// file. The sealing itself is the shared core's (attachment_* in wasm).

import { refusalIn } from "./refusal";
import { attachment_chunk, attachment_open_chunk, attachment_padme, attachment_seal_chunk } from "./wasm/moose_wasm.js";

export const UNOPENABLE = "This file couldn't be opened.";

/// `file` sealed under `key` (base64url), as the parts of a blob.
export async function sealFile(file: Blob, key: string): Promise<Blob> {
  const [chunk] = attachment_chunk();
  const count = Math.max(1, Math.ceil(file.size / chunk));
  // Read about a megabyte at a time, sealing each chunk of it.
  const perRead = 16;
  const parts: Uint8Array<ArrayBuffer>[] = [];
  for (let first = 0; first < count; first += perRead) {
    const bytes = new Uint8Array(await file.slice(first * chunk, (first + perRead) * chunk).arrayBuffer());
    for (let i = first; i < Math.min(count, first + perRead); i++) {
      const at = (i - first) * chunk;
      const sealed = attachment_seal_chunk(key, i, i === count - 1, bytes.subarray(at, at + chunk));
      parts.push(sealed as Uint8Array<ArrayBuffer>);
    }
  }
  return new Blob(parts);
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
  const parts: Uint8Array<ArrayBuffer>[] = [];
  for (let i = 0; i < count; i++) {
    try {
      const piece = sealed.subarray(i * sealedChunk, (i + 1) * sealedChunk);
      parts.push(attachment_open_chunk(key, i, i === count - 1, piece) as Uint8Array<ArrayBuffer>);
    } catch {
      throw new Error(UNOPENABLE);
    }
  }
  return new Blob(parts, { type });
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
    xhr.open("PUT", url);
    xhr.setRequestHeader("authorization", `Bearer ${token}`);
    xhr.upload.onprogress = (e) => progress(e.loaded);
    xhr.onload = () =>
      xhr.status === 204 ? resolve() : reject(new Error(uploadFailure(xhr.status, xhr.responseText)));
    xhr.onerror = () => reject(new PutLost("Can't reach the server. Check your connection and attach the file again."));
    xhr.onabort = () => reject(new Error("removed"));
  });
  xhr.send(body);
  return { done, abort: () => xhr.abort() };
}
