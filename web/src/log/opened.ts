// The files of messages on the page: fetching and opening them, keeping
// those opened, and saving one to the device.

import { NotPainted, shownUrl, type Painted } from "../paint";
import { filesBridge } from "../platform/androidBridges";
import { SOUND_TYPES, VIDEO_TYPES } from "../shared/protocol";
import { client } from "../session";
import { phoneSink, type FileAt } from "./save";

export type FileRef = FileAt;

/// Files opened, newest last: their addresses (paint.ts), kept so a message shown
/// again doesn't fetch its picture again. Past `OPENED_MAX` or `OPENED_BYTES`,
/// the oldest no picture shows and that has opened are let go.
interface Opened {
  painted: Promise<Painted>;
  /// Once it has opened, to show it with the row.
  now: Painted | null;
  /// A picture that isn't painted: known, so that it isn't fetched again.
  refused: boolean;
  users: number;
  /// Its bytes once opened, or null.
  size: number | null;
}
const opened = new Map<string, Opened>();
/// Shown by a player, which is asked for: all else is a picture.
const PLAYED = [...SOUND_TYPES, ...VIDEO_TYPES];
const OPENED_MAX = 40;
const OPENED_BYTES = 64_000_000;

const nameOf = (at: FileRef) => `${at.where}|${at.channel}|${at.message}|${at.index}`;

/// A picture already opened.
export function openedNow(at: FileRef): Painted | null {
  return opened.get(nameOf(at))?.now ?? null;
}

export function fetchFile(at: FileRef): Promise<Blob> {
  return client.request<Blob>({ op: "openFile", where: at.where, channel: at.channel, message: at.message, index: at.index });
}

/// Takes a picture to show, a sound or a video; `release` once it is no longer
/// shown. `painted` rejects with `NotPainted` for a picture that never will be.
export function takeOpened(at: FileRef): { painted: Promise<Painted>; release(): void } {
  const key = nameOf(at);
  let entry = opened.get(key);
  if (entry) {
    opened.delete(key);
  } else {
    const made = fetchFile(at).then((b) => {
      fresh.size = b.size;
      return PLAYED.includes(b.type) ? { url: URL.createObjectURL(b), points: 0 } : shownUrl(b, () => fresh.users > 0);
    });
    const fresh: Opened = { painted: made, now: null, refused: false, users: 0, size: null };
    made.then(
      (painted) => {
        fresh.now = painted;
        letGo();
      },
      (e: unknown) => {
        fresh.refused = e instanceof NotPainted;
        // A failure is tried again next time.
        if (!fresh.refused && opened.get(key) === fresh) opened.delete(key);
        letGo();
      },
    );
    entry = fresh;
  }
  opened.set(key, entry);
  entry.users += 1;
  letGo();
  const taken = entry;
  return {
    painted: taken.painted,
    release: () => {
      taken.users -= 1;
      letGo();
    },
  };
}

function revoke({ url, small }: Painted) {
  URL.revokeObjectURL(url);
  if (small) URL.revokeObjectURL(small.url);
}

function letGo() {
  let bytes = 0;
  for (const e of opened.values()) bytes += e.size ?? 0;
  for (const [old, e] of opened) {
    if (opened.size <= OPENED_MAX && bytes <= OPENED_BYTES) break;
    if (e.users > 0 || !(e.now || e.refused)) continue;
    opened.delete(old);
    bytes -= e.size ?? 0;
    if (e.now) revoke(e.now);
  }
}

/// The files of a message that was deleted or disappeared aren't kept.
client.onNotice((n) => {
  if (n.type !== "unnotify") return;
  for (const [key, e] of opened) {
    if (!key.startsWith(`${n.place}|`) || key.split("|").at(-2) !== `${n.message}`) continue;
    opened.delete(key);
    void e.painted.then(revoke).catch(() => {});
  }
});

export function sizeText(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  if (bytes < 1_000_000) return `${(bytes / 1000).toFixed(1)} KB`;
  if (bytes < 1_000_000_000) return `${(bytes / 1_000_000).toFixed(1)} MB`;
  return `${(bytes / 1_000_000_000).toFixed(1)} GB`;
}

const SAVE_PIECE = 1_000_000;

export async function saveFile(blob: Blob, name: string): Promise<void> {
  const bridge = filesBridge();
  if (bridge) {
    const sink = phoneSink(bridge, name, blob.type || "application/octet-stream");
    try {
      for (let at = 0; at < blob.size; at += SAVE_PIECE) await sink.write(new Uint8Array(await blob.slice(at, at + SAVE_PIECE).arrayBuffer()));
      await sink.finish();
    } catch (e) {
      await sink.abort();
      throw e;
    }
    return;
  }
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  // The browser has taken the file by then; long enough for a slow one.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}
