// What the page and worker say about files: their messages, uploads,
// cleaning, and what a message carries of them. The files service owns these.

import type { CleanAnswer } from "../cleaning";
import type { CustomEmoji, LinkPreview, Poll } from "../protocol";

/// Image types shown in a message, when no larger than `IMAGE_MAX`. Every
/// other file is handed out as untyped bytes, so a file its sender labels
/// as a page never runs as one of the app's own.
export const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
export const IMAGE_MAX = 20_000_000;
/// Sounds and videos a message plays, once asked to: likewise the only such
/// types a file is handed out as. A browser runs no code from any of them.
export const SOUND_TYPES = ["audio/mpeg", "audio/mp4", "audio/x-m4a", "audio/aac", "audio/ogg", "audio/wav", "audio/x-wav", "audio/webm", "audio/flac"];
export const VIDEO_TYPES = ["video/mp4", "video/webm", "video/ogg", "video/quicktime"];
/// Files one message carries at most.
export const MAX_FILES = 10;

/// Whether a file of `type` and `size` is shown in its message.
export function shownInline(type: string, size: number): boolean {
  return IMAGE_TYPES.includes(type) && size <= IMAGE_MAX;
}

export interface FileInfo {
  blob: string;
  name: string;
  type: string;
  size: number;
  /// The room to keep for a picture or video, in pixels, from the size its
  /// sender's app gave (pictures.ts `roomFor`); absent where it gave none
  /// that can be used.
  room?: { width: number; height: number };
}

export interface PendingMessage {
  /// Chosen by the page as it draws the message, and kept by the message
  /// sent (`ChatMessage.sentKey`).
  key: string;
  channel: number;
  /// The `ref` it has once sent, from when it is queued: what tells it from
  /// another with the same words.
  ref?: string;
  /// The thread root's id, for a reply.
  thread?: number;
  /// A forum post's.
  title?: string;
  /// A forum post's.
  tags?: number[];
  text: string;
  /// When it was written, in Unix seconds.
  at: number;
  /// The files sent with it.
  files: Omit<FileInfo, "blob">[];
  replyTo?: number;
  emoji?: CustomEmoji[];
  previews?: LinkPreview[];
  poll?: Poll;
  failed: boolean;
  /// What it waits for here before it goes. Empty: for those of this person's
  /// before it, where slow mode lets one go at a time.
  waits?: {
    /// Its files to be uploaded, in bytes.
    files?: { sent: number; total: number };
    /// Slow mode, until then (Unix ms).
    until?: number;
    /// The person: the hidden data of these files can't be removed.
    stuck?: { id: string; name: string }[];
  };
  /// It failed and its files can't be had any more, as where the app was
  /// closed before they were uploaded: it is written again instead of sent
  /// again.
  filesGone?: true;
  /// It failed, but may have arrived, and the server couldn't tell another
  /// try from a new message: the account's keys were changed since.
  unsure?: true;
}

/// What is back in the composer of a message taken back.
export interface TakenBack {
  files: string[];
}

/// The code of a refusal as a message's files can't be had any more.
export const FILES_GONE = "FILES_GONE";

/// A file in the composer.
export interface UploadChip {
  id: string;
  channel: number;
  /// The thread it was added in, by its first message.
  root?: number;
  name: string;
  type: string;
  size: number;
  room?: { width: number; height: number };
  /// Sealed bytes sent, of `total`.
  sent: number;
  total: number;
  ready: boolean;
  /// What it says besides what it shows (hidden.ts): "goes" is taken out
  /// where `clean`; "stuck" can't be, so it isn't uploaded; the others say
  /// what stays in it. Absent where nothing is known.
  hidden?: "goes" | "stuck" | "stays-author" | "stays-camera";
  clean: boolean;
  /// Its hidden data is out for good: only its server has it, without.
  cleaned?: boolean;
  /// The person chose that this one goes as it is.
  asIs?: boolean;
  /// A song that keeps its title, artist, album, number and cover.
  song?: boolean;
}

/// The files service's requests: cleaning a file, adding and removing
/// uploads, and opening a file a message carries.
export type FilesRequest =
  /// How cleaning a file went (`CleanCall`).
  | { op: "cleanAnswer"; id: string; answer: CleanAnswer }
  /// Seals and uploads `file` for the channel, without its hidden data unless
  /// `clean` is false; answers the upload's id at
  /// once, its progress showing in `uploads`.
  /// `batch`: those chosen at once, so that what is too large is named together.
  /// `size`: a picture's or video's, in pixels, where the page could tell.
  /// `root`: the thread it is for, by its first message.
  | { op: "attach"; id?: string; channel: number; root?: number; community?: string; conversation?: string; file: File; size?: { width: number; height: number }; clean?: boolean; batch?: string }
  /// Uploads the files `ids` in the composer again, with or without their
  /// hidden data.
  | { op: "cleanUploads"; ids: string[]; clean: boolean }
  /// Sends one file as it is, whatever is wanted for the others.
  | { op: "uploadAsIs"; id: string }
  /// Removes an upload from the composer.
  | { op: "unattach"; id: string }
  /// Fetches and opens a file a message carries: answers a Blob, typed
  /// only for the image types shown inline. `where` is the server's host,
  /// or the conversation's key.
  | { op: "openFile"; where: string; channel: number; message: number; index: number }
  /// The same file a little at a time, for the disk: answers { id, size, type },
  /// then `nextOfDownload` { bytes } until it answers { sha256 }.
  | { op: "openDownload"; where: string; channel: number; message: number; index: number }
  | { op: "nextOfDownload"; id: string }
  | { op: "closeDownload"; id: string };
