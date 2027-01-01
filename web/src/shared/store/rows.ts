// The rows of the kept messages, as the history and its search index both
// read them (store.ts).

import type { ChatMessage, FileInfo } from "../protocol";
import { type Sealed, openEither } from "./seal";

/// A message as this device received it: what it showed, and what opens
/// its files.
export type KeptMessage = Omit<ChatMessage, "attachments"> & {
  /// paddedSize: what the file was padded to before sealing, absent or 0
  /// for a file sent unpadded.
  attachments: (FileInfo & { readSecret: string; key: string; paddedSize?: number })[];
  /// The text the message's newest edit gives it (one from its own sender
  /// naming its ref, as web/src/shared/rich.ts applies edits), and that edit's id:
  /// what search finds it by.
  shown?: { text: string; title?: string; tags?: number[]; by: number };
  /// After which failover it came (`Anew`), so that its number is the new
  /// server's.
  era?: number;
};

/// Where kept messages belong: a community's host, or a conversation's
/// key (`{host}/{space}`), and the root of the log they were read under,
/// so a server reset to another community never shows the old one's.
export interface Place {
  where: string;
  root: string;
}

/// A kept message as stored: sealed, under its place, channel and id
/// (`k`), with the server's time for dropping the oldest first (`t`) and
/// its size (`n`).
export interface Row extends Sealed {
  k: Key;
  t: number;
  n: number;
  /// When it is due, for one that disappears.
  due?: number;
  /// Only the place of one that disappeared.
  left?: true;
}

/// A kept message's key: its place's `where` and `root`, its channel, its id.
export type Key = [string, string, number, number];

export const MESSAGES = "messages";
export const META = "meta";
/// The bytes all rows take, in `META`.
export const BYTES = "bytes";
/// The device lock's generation the rows are sealed for, in `META`.
export const GENERATION = "generation";

/// Opens `rows` with `key`, or `older` where there is one still, leaving out
/// and reporting any that don't open (altered, or moved from another key).
export async function openRows(key: CryptoKey, rows: Row[], older: CryptoKey | null): Promise<KeptMessage[]> {
  return (await openKeyed(key, rows, older)).map((r) => r.message);
}

/// As `openRows`, each message with its key.
export async function openKeyed(key: CryptoKey, rows: Row[], older: CryptoKey | null): Promise<{ k: Key; message: KeptMessage }[]> {
  const opened = await Promise.all(
    rows.map((row) =>
      openEither<KeptMessage>(key, older, row, row.k).then(
        (message) => ({ k: row.k, message }),
        () => null,
      ),
    ),
  );
  const messages = opened.filter((m) => m !== null);
  if (messages.length < rows.length) {
    console.warn(`moose: ${rows.length - messages.length} kept messages didn't open and aren't shown`);
  }
  return messages;
}
