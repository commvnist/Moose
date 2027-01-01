// Saves a large file to the device a little at a time, as it is fetched, so
// that none of it is held whole: into the file the person picks where the
// browser can, into a private copy that is then downloaded where it can't, and
// through the app on a phone.

import { filesBridge, type SaveBridge } from "../platform/androidBridges";
import { client } from "../session";
import { b64, b64OfHex } from "../shared/bytes";
import { copiesFolder } from "../shared/copies";
import { say } from "../ui/Notice";

/// Where a file is: its message's place, and its place in the message.
export interface FileAt {
  where: string;
  channel: number;
  message: number;
  index: number;
}

export const NO_ROOM = "This browser has no room for a file this large. Use the desktop app, or Chrome or Edge.";
const DISK_FULL = "There isn't room for this file on the disk.";
const NOT_PUBLISHED = "This file isn't the one that was published, so it wasn't saved.";

/// Throws where `file`, held in memory, hasn't the SHA-256 `expect` (hex).
export async function isPublished(file: Blob, expect: string) {
  const hash = await crypto.subtle.digest("SHA-256", await file.arrayBuffer());
  if (b64(new Uint8Array(hash)) !== b64OfHex(expect.toLowerCase())) throw new Error(NOT_PUBLISHED);
}
/// How long a private copy stays after it was written: long enough for the
/// browser to have copied it to the downloads.
const KEPT_MS = 60 * 60 * 1000;

/// This browser keeps no private files, as in some private windows.
export class NoCopies extends Error {}

/// Where a download is written. Nothing of it may pass for the file until
/// `finish`.
interface Sink {
  write(bytes: Uint8Array<ArrayBuffer>): Promise<void>;
  finish(): Promise<void>;
  abort(): Promise<void>;
}

interface Picked {
  createWritable(): Promise<{ write(bytes: Uint8Array<ArrayBuffer>): Promise<void>; close(): Promise<void>; abort(): Promise<void> }>;
  getFile(): Promise<{ size: number }>;
  remove?(): Promise<void>;
}
type Picker = (options: { suggestedName?: string }) => Promise<Picked>;

const full = (e: unknown, why: string) => (e instanceof Error || e instanceof DOMException) && e.name === "QuotaExceededError" ? new Error(why) : e;

async function diskSink(picked: Picked): Promise<Sink> {
  const out = await picked.createWritable();
  return {
    write: (bytes) => out.write(bytes).catch((e) => Promise.reject(full(e, DISK_FULL))),
    finish: () => out.close().catch((e) => Promise.reject(full(e, DISK_FULL))),
    abort: () => out.abort(),
  };
}

/// A bridge answer, or what it says went wrong as an error.
function bridged(answer: string): string {
  if (answer.startsWith("!")) throw new Error(answer.slice(1));
  return answer;
}

/// A file the Android app writes into Downloads, in pieces of at most 1 MB.
export function phoneSink(bridge: SaveBridge, name: string, type: string) {
  const handle = bridged(bridge.open(name, type));
  return {
    async write(bytes: Uint8Array) {
      let text = "";
      for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
      bridged(bridge.write(handle, btoa(text)));
    },
    async finish() {
      say(`Saved to ${bridged(bridge.finish(handle))}`);
    },
    async abort() {
      bridge.abort(handle);
    },
  };
}

/// Removes the private copies written over an hour ago: those a download was
/// done with long since, and those a closed tab left.
export async function sweepCopies(): Promise<void> {
  try {
    const dir = await copiesFolder(false);
    for await (const name of (dir as unknown as { keys(): AsyncIterable<string> }).keys()) {
      try {
        const file = await (await dir.getFileHandle(name)).getFile();
        if (Date.now() - file.lastModified > KEPT_MS) await dir.removeEntry(name);
      } catch {
        // Being written by another tab.
      }
    }
  } catch {
    // None was ever made here.
  }
}

/// A copy in the browser's private files, downloaded once it is whole. It
/// stays after that: removed right after the click, the download is lost.
async function privateSink(name: string, size: number): Promise<Sink> {
  await sweepCopies();
  const copy = crypto.randomUUID();
  let dir: FileSystemDirectoryHandle;
  try {
    dir = await copiesFolder(true);
  } catch {
    throw new NoCopies(NO_ROOM);
  }
  const { quota, usage } = await navigator.storage.estimate();
  if (quota !== undefined && quota - (usage ?? 0) < size) throw new Error(NO_ROOM);
  const worker = new Worker(new URL("../save.worker.ts", import.meta.url), { type: "module" });
  const tell = (message: object, transfer: Transferable[] = []) =>
    new Promise<void>((done, failed) => {
      worker.onmessage = ({ data }: MessageEvent<{ failed?: { name: string; message: string } }>) =>
        data.failed ? failed(full(new DOMException(data.failed.message, data.failed.name), NO_ROOM)) : done();
      worker.onerror = () => failed(new Error("This file couldn't be saved."));
      worker.postMessage(message, transfer);
    });
  const end = () => worker.terminate();
  const remove = async () => {
    await tell({ close: true }).catch(() => undefined);
    end();
    await dir.removeEntry(copy).catch(() => undefined);
  };
  try {
    await tell({ open: copy });
  } catch (e) {
    await remove();
    throw e;
  }
  return {
    write: (bytes) => tell({ write: bytes.buffer }, [bytes.buffer]),
    async finish() {
      await tell({ close: true });
      end();
      const url = URL.createObjectURL(await (await dir.getFileHandle(copy)).getFile());
      const link = document.createElement("a");
      link.href = url;
      link.download = name;
      document.body.append(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
      // Where the app stays open, no start comes to remove it.
      setTimeout(() => void sweepCopies(), KEPT_MS + 60_000);
    },
    abort: remove,
  };
}

/// The file the person picks, asked for in the click that wants it; null where
/// there is nothing to ask. Closing the picker throws an AbortError.
async function pick(name: string): Promise<Picked | null> {
  const picker = (window as unknown as { showSaveFilePicker?: Picker }).showSaveFilePicker;
  if (filesBridge() || !picker) return null;
  try {
    return await picker({ suggestedName: name });
  } catch (e) {
    // A name the system won't take as a suggestion.
    if (e instanceof TypeError) return picker({});
    throw e;
  }
}

/// Saves the file at `at` under `name`. It counts as saved only once all of it
/// was opened and, given `expect`, its SHA-256 is that; otherwise nothing that
/// looks like it is left. Must be called in the click that asks for it.
export async function saveLarge(
  at: FileAt,
  name: string,
  { expect, progress, signal }: { expect?: string; progress(done: number, size: number): void; signal: AbortSignal },
): Promise<void> {
  const picked = await pick(name);
  let sink: Sink | null = null;
  let id: string | null = null;
  const close = () => {
    if (id) void client.request({ op: "closeDownload", id }).catch(() => {});
    id = null;
  };
  signal.addEventListener("abort", close);
  try {
    signal.throwIfAborted();
    const opened = await client.request<{ id: string; size: number; type: string }>({ op: "openDownload", where: at.where, channel: at.channel, message: at.message, index: at.index });
    id = opened.id;
    signal.throwIfAborted();
    say(`Downloading ${name}`);
    const bridge = filesBridge();
    sink = picked ? await diskSink(picked) : bridge ? phoneSink(bridge, name, opened.type || "application/octet-stream") : await privateSink(name, opened.size);
    for (let done = 0; ; ) {
      signal.throwIfAborted();
      const next: { bytes: ArrayBuffer } | { sha256: string } = await client.request({ op: "nextOfDownload", id: opened.id });
      signal.throwIfAborted();
      if ("sha256" in next) {
        if (done !== opened.size) throw new Error("The download was cut off. Try again.");
        if (expect && next.sha256 !== expect.toLowerCase()) throw new Error(NOT_PUBLISHED);
        await sink.finish();
        if (!bridge) say(picked ? `Saved ${name}` : `${name} is in your downloads`);
        return;
      }
      const length = next.bytes.byteLength;
      await sink.write(new Uint8Array(next.bytes));
      progress((done += length), opened.size);
    }
  } catch (e) {
    await sink?.abort().catch(() => {});
    // The empty file the picker made; one that was there before is not empty.
    if (picked && (await picked.getFile().catch(() => null))?.size === 0) await picked.remove?.().catch(() => {});
    // A Cancel fails whatever was under way.
    signal.throwIfAborted();
    throw e;
  } finally {
    signal.removeEventListener("abort", close);
    close();
  }
}
