// Files sent with messages: cleaning, sealing, uploading with progress,
// fetching and opening, and the secrets and uploads this device holds. It
// owns the upload map, the waiting upload answers, the cleaning queue and
// each shown message's file secrets. It reads state.ts and calls upwards
// through the hub, and never depends on the page.

import { FileHash, attachment_fetch_len, attachment_keys, attachment_sealed_len } from "../wasm/moose_wasm.js";
import { PutLost, UNOPENABLE, cutToSize, openFile, padFile, paddedSize, putSealed, sealFile } from "../files";
import { Downloads, askFor, fetchFailure, type Passes, type Source } from "./downloads";
import { FileChanged, PIECE_MOST, sendInPieces } from "./pieces";
import { FileSecrets, fetchSealed, type FileSecret } from "../fileRead";
import { Cleanings, type CleanAnswer } from "../shared/cleaning";
import { cameraKind, isSong, lookInto, MOST as MOST_CLEANED, plainName, Uncleanable } from "../shared/hidden";
import { roomFor } from "../pictures";
import { legible } from "../legible";
import { hexOf } from "../shared/bytes";
import { originOf } from "../shared/links";
import { reach } from "../shared/ways";
import { numberOf } from "../shared/rich";
import { FILES_GONE, SOUND_TYPES, VIDEO_TYPES, shownInline, type FileInfo, type FilesRequest, type UploadChip } from "../shared/protocol/files";
import type { ChatMessage, Push, View } from "../shared/protocol";
import type { Place, StoredFile } from "../shared/store";
import type { KeyStoreAnswer, KeyStoreCall } from "../shared/keyStore";
import { Problem } from "../problem";
import type { ArrivedFile } from "./conn";
import { hub } from "./hub";
import { strict } from "./people";
import { conns, history, hostOf, placeKnown, placeOf, reaches, sessionOf, spaceOf, store } from "./state";

/// Where the list of a version's files is kept among a message's secrets.
export const LIST = -1;

/// What the files service asks of the worker around it: what rests on the
/// messages that wait, which the worker alone keeps, and on what it alone
/// builds, as the system's answers and the disk's room.
export interface FilesHost {
  sidesOf(where: string, channel: number, place: Place): Place[];
  queued(key: string): boolean;
  notGoing(key: string, error: unknown): void;
  outgoingFiles(key: string): Upload[] | undefined;
  freeBytes(): Promise<number | "none" | "later">;
  askSystem(call: KeyStoreCall): Promise<KeyStoreAnswer>;
}

/// Where a conversation's or community's files live now: its host, and the
/// space there when it is a conversation hosted elsewhere.
function mediaAt(where: string): { host: string; space: string | null } {
  const moved = where.includes("/") ? null : conns.get(where)?.community;
  return {
    host: where.includes("/") ? hostOf(where) : (moved?.host ?? where),
    space: where.includes("/") ? spaceOf(where) : moved && moved.space !== "0" ? moved.space : null,
  };
}

/// A file in a composer: `where` is the server's host or the
/// conversation's key.
export interface Upload {
  id: string;
  where: string;
  channel: number;
  /// The thread it was added in.
  root?: number;
  name: string;
  type: string;
  size: number;
  /// The release set it is a file of, in a library, and whether it is the
  /// one that lists the set's files.
  set?: string;
  list?: boolean;
  /// The SHA-256 of the file as sent, once it is up; of a set's files, and of
  /// those that went in pieces.
  sha256?: string;
  /// Whether anything was sealed under its key: another try takes another key.
  used?: boolean;
  /// What is sent (`chosen` until its hidden data is taken out) and what was
  /// chosen; null for one of an earlier run, which only its server has.
  bytes: { file: File; chosen: File } | null;
  /// Whether the person wants its hidden data taken out.
  clean: boolean;
  hidden?: UploadChip["hidden"];
  asIs?: boolean;
  song?: boolean;
  /// The message it goes with, by its key, once that was sent: it is no longer
  /// in the composer.
  message?: string;
  /// Those chosen, or cleaned, at once with it.
  batch: string;
  /// How many were before it.
  nth: number;
  /// Whether it was looked into for hidden data yet.
  known: boolean;
  /// A picture's or video's width and height.
  pixels?: { width: number; height: number };
  key: string;
  secret: string;
  readHash: string;
  /// What attaches or removes it, where it was uploaded without saying whose.
  attachSecret?: string;
  /// Its blob id, once the server made room for it.
  blob: string | null;
  sent: number;
  total: number;
  /// When all of it was there (Unix ms).
  uploadedAt?: number;
  /// Ends the cleaning or the PUT under way.
  put: (() => void) | null;
  /// Whether it was uploaded once more by itself, as its server had lost it.
  again?: true;
  /// Whether it waits for the connection, on which it is asked for again.
  waits?: boolean;
  /// How often it was lost on its way while the connection seemed to stay.
  lost?: number;
}

/// How long a file lost on its way waits, and how often it is sent again,
/// where no new sign-in comes first.
const PUT_AGAIN_MS = 5_000;
const PUT_TRIES = 5;

/// The connection was gone before the server made room for a file.
class NotReached extends Problem {}

/// Files of a message can't be had any more.
export class FilesGone extends Problem {
  constructor(message: string) {
    super(message, FILES_GONE);
  }
}

class TooLarge extends Problem {}

/// How long a file uploaded can wait for its message: a server takes none
/// that is 23 hours old (crates/server/src/media.rs).
const UPLOADED_FOR_MS = 22 * 3600_000;

/// How long after the start what another version left here is looked through.
export const TIDY_AFTER_MS = 30_000;
/// How long a file waits for its pass, and how often it looks for it.
const PASS_WAITS_MS = 20_000;
const PASS_EVERY_MS = 100;
/// Less room than this, and no pictures are kept.
const PICTURES_SPARE = 1_000_000_000;

export class FilesService {
  /// The secrets of each file messages shown carry, by blob; they stay in
  /// this worker, and the page names a file by its blob alone.
  private readonly fileSecrets = new FileSecrets();
  private readonly downloads = new Downloads((where, channel, message, index) => this.sourceOf(where, channel, message, index));
  private readonly uploads = new Map<string, Upload>();
  /// Uploads waiting for the server's answer, by `${where}#${handle}`; `lost`
  /// where none can come any more, as the connection is gone.
  private readonly uploadWaits = new Map<string, (answer: { blob: string; token: string; attachSecret?: string } | { message: string; lost: boolean }) => void>();
  private progressTimer: ReturnType<typeof setTimeout> | null = null;
  /// Those too large of the batch last refused one of, by upload.
  private large = { batch: "", names: new Map<string, { nth: number; name: string }>() };
  private uploadsBegun = 0;
  private readonly cleanings: Cleanings;

  constructor(private readonly host: FilesHost) {
    this.cleanings = new Cleanings((call) => postMessage(call satisfies Push));
  }

  /// What the page is told of a file. The size its sender's app gave is read
  /// here, once, as the room to keep for it.
  shownFile(a: Pick<ArrivedFile, "blob" | "name" | "type" | "size" | "room" | "width" | "height">): FileInfo {
    const room = a.room ?? roomFor(a.width, a.height);
    return { blob: a.blob, name: legible(a.name), type: a.type, size: a.size, ...(room ? { room } : {}) };
  }

  setSecret(where: string, channel: number, message: number, index: number, secret: FileSecret) {
    this.fileSecrets.set(where, channel, message, index, secret);
  }

  getSecret(where: string, channel: number, message: number, index: number): FileSecret | undefined {
    return this.fileSecrets.get(where, channel, message, index);
  }

  /// What opens the files of `m`, a library's and their list too, goes with it
  /// to the number `to`, or with null is forgotten.
  moveSecrets(where: string, channel: number, m: Pick<ChatMessage, "id" | "attachments" | "library">, to: number | null) {
    const many = Math.max(m.attachments.length, m.library?.files?.length ?? 0);
    for (let index = LIST; index < many; index++) {
      const secret = this.fileSecrets.get(where, channel, m.id, index);
      if (secret && to !== null) this.fileSecrets.set(where, channel, to, index, secret);
      this.fileSecrets.delete(where, channel, m.id, index);
    }
  }

  /// What the community or conversation at `where` shows.
  private viewOf(where: string): View | null {
    return placeKnown(where)?.screen.view ?? null;
  }

  /// Where its messages are kept.
  private placeOf(where: string): Place | null {
    const k = placeKnown(where);
    return k ? placeOf(where, k) : null;
  }

  private sealedSize(size: number): number {
    return attachment_sealed_len(paddedSize(size));
  }

  /// Whether all of `u` is at its server, which it goes from.
  atServer(u: Upload): boolean {
    return !!u.blob && u.sent >= u.total && !u.put;
  }

  tooOld(u: Upload): boolean {
    // A release set lasts days, and the server says when it is gone.
    return !u.set && this.atServer(u) && Date.now() - (u.uploadedAt ?? Date.now()) >= UPLOADED_FOR_MS;
  }

  /// An upload as the page is told of it, before a message carries it.
  unplaced(u: Upload): Omit<FileInfo, "blob"> {
    const { blob: _, ...file } = this.shownFile({ ...u, blob: "", ...(u.pixels ?? {}) });
    return file;
  }

  uploadsFor(where: string): UploadChip[] {
    return [...this.uploads.values()]
      .filter((u) => u.where === where && !u.message)
      .map((u) => ({
        id: u.id,
        channel: u.channel,
        ...(u.root !== undefined ? { root: u.root } : {}),
        ...this.unplaced(u),
        sent: u.sent,
        total: u.total,
        ...(u.hidden ? { hidden: u.hidden } : {}),
        ...(u.asIs ? { asIs: true } : {}),
        ...(u.song ? { song: true } : {}),
        clean: u.clean,
        ...(!u.bytes && u.clean && u.hidden === "goes" ? { cleaned: true } : {}),
        ready: this.atServer(u),
      }));
  }

  /// Asks again for the files that waited in a composer of `where`, signed in
  /// there again.
  uploadWaiting(where: string) {
    for (const u of this.uploads.values()) if (u.where === where && u.waits) void this.upload(u);
  }

  uploadAnswered(
    where: string,
    event: { type: "uploadReady"; handle: number; blob: string; token: string; attachSecret?: string } | { type: "uploadRefused"; handle: number; message: string },
  ) {
    const key = `${where}#${event.handle}`;
    const answer = this.uploadWaits.get(key);
    this.uploadWaits.delete(key);
    answer?.(event.type === "uploadReady" ? { blob: event.blob, token: event.token, attachSecret: event.attachSecret } : { message: event.message, lost: !reaches(where) });
  }

  /// The names of the files that wait in the same field or message as `u`.
  private besides(u: Upload): string[] {
    return [...this.uploads.values()]
      .filter((o) => o !== u && o.message === u.message && o.where === u.where && o.channel === u.channel && o.root === u.root)
      .map((o) => o.name);
  }

  private newUpload(where: string, channel: number, root: number | undefined, file: File, pixels?: Upload["pixels"], clean = false, batch: string = crypto.randomUUID()): Upload {
    const keys = JSON.parse(attachment_keys()) as { key: string; secret: string; readHash: string };
    return {
      id: crypto.randomUUID(),
      where,
      channel,
      ...(root !== undefined ? { root } : {}),
      name: file.name || "file",
      type: file.type,
      size: file.size,
      bytes: { file, chosen: file },
      clean,
      batch,
      nth: this.uploadsBegun++,
      known: false,
      ...(pixels ? { pixels } : {}),
      ...keys,
      blob: null,
      sent: 0,
      total: this.sealedSize(file.size),
      put: null,
    };
  }

  /// Why `u` isn't taken, which names those refused with it too, as they were
  /// chosen: the cleaning of a later one may end first.
  private refused(u: Upload): TooLarge {
    if (this.large.batch !== u.batch) this.large = { batch: u.batch, names: new Map() };
    this.large.names.set(u.id, { nth: u.nth, name: u.bytes?.chosen.name || u.name || "A file" });
    const names = [...this.large.names.values()].sort((a, b) => a.nth - b.nth).map((one) => one.name);
    const last = names.pop();
    const all = names.length ? `${names.join(", ")} and ${last} are` : `${last} is`;
    return new TooLarge(`${all} too large. Files can be up to ${Math.floor(this.mostFor(u)! / 1_000_000)} MB here.`);
  }

  /// The largest file the server takes where `u` goes.
  private mostFor(u: Upload): number | undefined {
    const view = this.viewOf(u.where);
    return u.set ? view?.maxLibraryFile : view?.maxFile;
  }

  private tooLarge(u: Upload): boolean {
    const most = this.mostFor(u);
    return !!most && u.total > attachment_sealed_len(paddedSize(most));
  }

  private async mayShrink(file: File): Promise<boolean> {
    const found = file.size > MOST_CLEANED ? null : await lookInto(file);
    return found !== null && typeof found !== "string";
  }

  /// Starts sealing and uploading `file`, without its hidden data where `clean`;
  /// answers its id at once, `id` where the page gave it one.
  async attach(id: string | undefined, where: string, channel: number, root: number | undefined, file: File, pixels: Upload["pixels"], clean: boolean, batch?: string): Promise<string> {
    if (!sessionOf(where)) throw new Problem("Not connected yet.");
    const u = { ...this.newUpload(where, channel, root, file, pixels, clean, batch), ...(id ? { id } : {}) };
    // Said at once, before minutes go into reading all of it: not of one that
    // may be small enough once its hidden data is out.
    if (this.tooLarge(u) && (!clean || !(await this.mayShrink(file)))) throw this.refused(u);
    this.uploads.set(u.id, u);
    hub.push();
    void this.upload(u);
    return u.id;
  }

  /// Uploads the file `id` in a composer again, now with or without its hidden
  /// data, where that changes what is sent.
  cleanUpload(id: string, clean: boolean, batch?: string) {
    const was = this.uploads.get(id);
    if (!was || was.clean === clean || was.asIs) return;
    // Of one that only its server has, nothing can be taken out or put back.
    if (!was.bytes) {
      if (!was.hidden) was.clean = clean;
      return hub.push();
    }
    const { chosen } = was.bytes;
    // Nothing can be taken out of it: the same file goes.
    if (was.known && was.hidden !== "goes" && was.hidden !== "stuck") {
      was.clean = clean;
      if (was.hidden === "stays-camera") {
        was.name = clean ? plainName(chosen, cameraKind(chosen), this.besides(was)) : chosen.name;
      }
      return hub.push();
    }
    // Its place in the message stays.
    const u = {
      ...this.newUpload(was.where, was.channel, was.root, chosen, was.pixels, clean, batch),
      id,
      ...(was.message ? { message: was.message } : {}),
      ...(was.hidden ? { hidden: "goes" as const } : {}),
    };
    this.uploads.set(id, u);
    this.abandon(was);
    hub.push();
    void this.upload(u);
  }

  /// Sends the file `id` in a composer as it is, whatever goes for the others.
  uploadAsIs(id: string) {
    this.cleanUpload(id, false);
    const u = this.uploads.get(id);
    if (u) u.asIs = true;
    hub.push();
  }

  cleanAnswer(id: string, answer: CleanAnswer) {
    this.cleanings.answered(id, answer);
  }

  /// Looks for hidden data in `u`, and takes it out where that is wanted.
  /// Answers false where it can't be, so that nothing is sent.
  private async prepare(u: Upload, gone: () => boolean): Promise<boolean> {
    const { chosen } = u.bytes!;
    const found = await lookInto(chosen);
    if (gone()) return true;
    u.known = true;
    if (found === null) return true;
    if (typeof found === "string") {
      u.hidden = found === "author" ? "stays-author" : "stays-camera";
      // Its name goes at least: it often is the time.
      if (found === "camera" && u.clean) u.name = plainName(chosen, cameraKind(chosen), this.besides(u));
      return true;
    }
    u.hidden = "goes";
    if (!u.clean) return true;
    u.name = plainName(chosen, found, this.besides(u));
    hub.push();
    let file: File;
    try {
      const cleaning = this.cleanings.clean({ file: chosen, name: u.name, songs: !strict("stripMusic") });
      u.put = cleaning.stop;
      file = await cleaning.done.finally(() => (u.put = null));
      if (await isSong(file)) {
        u.song = true;
        u.name = chosen.name;
      }
    } catch (e) {
      if (!(e instanceof Uncleanable)) throw e;
      u.hidden = "stuck";
      u.name = chosen.name;
      return false;
    }
    Object.assign(u, { bytes: { file, chosen }, size: file.size, total: this.sealedSize(file.size) });
    return true;
  }

  /// Seals and uploads `u`; `gone` tells that it is no longer wanted.
  private async putUpload(u: Upload, gone = () => false): Promise<void> {
    const target = sessionOf(u.where);
    // What is asked for now would get nowhere, and never be answered.
    if (!target || !reaches(u.where)) throw new NotReached("Not connected yet.");
    // What an earlier try sealed isn't known any more, so the file may have
    // changed since: nothing of it goes under that key again.
    if (u.used) Object.assign(u, JSON.parse(attachment_keys()), { used: false });
    const handle = target.session.create_upload(u.channel, u.total, u.readHash, u.set, !!u.list, Date.now());
    const answered = new Promise<{ blob: string; token: string; attachSecret?: string } | { message: string; lost: boolean }>((resolve) =>
      this.uploadWaits.set(`${u.where}#${handle}`, resolve),
    );
    target.flush();
    // Sealed only once the server takes it, so a file over the limit is
    // refused before that work.
    const answer = await answered;
    if ("message" in answer) throw answer.lost ? new NotReached(answer.message) : new Error(answer.message);
    Object.assign(u, { blob: answer.blob, attachSecret: answer.attachSecret });
    // Removed while the server made room for it.
    if (gone()) return this.removeBlob(u);
    let file: Blob = u.bytes!.file;
    const padded = paddedSize(u.size);
    u.used = true;
    const progress = (sent: number) => {
      u.sent = Math.min(sent, u.total);
      this.progressTimer ??= setTimeout(() => {
        this.progressTimer = null;
        hub.push();
      }, 200);
    };
    const url = () => reach(`${originOf(target.host)}/v1/media/${hexOf(answer.blob)}`);
    if (u.total > PIECE_MOST) {
      const stop = new AbortController();
      u.put = () => stop.abort();
      const at = await url();
      u.sha256 = (await sendInPieces({ url: at, token: answer.token, file, padded, key: u.key, progress, signal: stop.signal })).sha256;
    } else {
      if (u.set) {
        // Read once, so that what is named is what is sealed.
        const bytes = new Uint8Array(await file.arrayBuffer());
        const hash = new FileHash();
        hash.update(bytes);
        u.sha256 = hash.finish();
        file = new Blob([bytes]);
      }
      const sealed = await sealFile(padFile(file, padded), u.key);
      if (gone()) return this.removeBlob(u);
      const put = putSealed(await url(), answer.token, sealed, progress);
      u.put = put.abort;
      await put.done;
    }
    u.put = null;
    u.sent = u.total;
    u.uploadedAt = Date.now();
  }

  async upload(u: Upload) {
    // Removed, or uploaded again in another form.
    const gone = () => this.uploads.get(u.id) !== u;
    try {
      // First, as the server makes room for the size that is sent. One that
      // waited went through it before.
      if ((u.waits || (await this.prepare(u, gone))) && !gone()) {
        u.waits = false;
        if (this.tooLarge(u)) throw this.refused(u);
        await this.putUpload(u, gone);
      }
      hub.push();
    } catch (e) {
      // All of it may have been sent: it is there once the server says so.
      Object.assign(u, { put: null, sent: 0 });
      if (gone()) return;
      // It stays in the message, and is asked for once signed in again: a phone
      // loses the connection while a second file is looked for.
      if (e instanceof NotReached) {
        u.waits = true;
        return hub.push();
      }
      // So does one lost on its way. The server may answer here all the while,
      // when no sign-in would send it again.
      if (e instanceof PutLost && (u.lost = (u.lost ?? 0) + (reaches(u.where) ? 1 : 0)) < PUT_TRIES) {
        this.removeBlob(u);
        Object.assign(u, { blob: null, sent: 0, waits: true });
        setTimeout(() => !gone() && u.waits && reaches(u.where) && void this.upload(u), PUT_AGAIN_MS);
        return hub.push();
      }
      // A failed upload says why and leaves the composer. A message that waited
      // for it doesn't go without it.
      const why =
        e instanceof TooLarge
          ? e.message
          : e instanceof FileChanged
            ? `${u.name} changed while it was uploading. Add it again.`
            : `${u.name}: ${e instanceof Error ? e.message : String(e)}`;
      if (u.message && this.host.queued(u.message)) this.host.notGoing(u.message, new Problem(why));
      else {
        this.dropUpload(u);
        const target = sessionOf(u.where);
        if (target) target.screen.notice = why;
      }
      hub.push();
    }
  }

  /// Uploads `file` as it is into the release set `set`, as a file of it or,
  /// with `list`, as the one that lists its files. Answers the upload once all
  /// of it is there. It shows in no composer; `watch` hears of it, for what is
  /// sent and to stop it, which `stopped` then says.
  async putInSet(where: string, channel: number, set: string, file: File, list: boolean, watch: (u: Upload) => void, stopped: () => boolean): Promise<Upload> {
    const u: Upload = { ...this.newUpload(where, channel, undefined, file), set, list, message: "" };
    watch(u);
    if (this.tooLarge(u)) throw this.refused(u);
    for (let tries = 1; ; tries++) {
      try {
        await this.putUpload(u, stopped);
        if (stopped()) throw new Problem("It was given up.");
        return u;
      } catch (e) {
        Object.assign(u, { put: null, sent: 0 });
        // Lost on its way, or asked for faster than the server answers.
        const again = e instanceof PutLost ? PUT_AGAIN_MS : e instanceof Error && e.message.startsWith("Slow down") ? 1_000 : 0;
        if (stopped() || !again || tries >= PUT_TRIES) {
          this.removeBlob(u);
          if (e instanceof FileChanged) throw new Problem(`${u.name} changed while it was uploading. Add it again.`);
          throw e instanceof Problem ? e : new Problem(`${u.name}: ${e instanceof Error ? e.message : String(e)}`);
        }
        this.removeBlob(u);
        u.blob = null;
        await new Promise((resolve) => setTimeout(resolve, again));
      }
    }
  }

  /// Has `u` go on without this tab's doing: nothing here waits for it, and its
  /// room at the server stays.
  letGoOf(u: Upload) {
    void this.uploads.delete(u.id);
  }

  /// Takes an upload out of the composer, giving up its room at the server.
  dropUpload(u: Upload) {
    this.uploads.delete(u.id);
    this.abandon(u);
  }

  private abandon(u: Upload) {
    if (u.put) {
      u.put();
      u.put = null;
    }
    if (u.blob) this.removeBlob(u);
  }

  removeBlob(u: Upload) {
    const target = sessionOf(u.where);
    if (!target || !u.blob) return;
    target.session.remove_upload(u.blob, u.attachSecret, Date.now());
    target.flush();
  }

  get(id: string): Upload | undefined {
    return this.uploads.get(id);
  }

  /// Remembers `u` for its message or composer, by its id.
  track(u: Upload) {
    this.uploads.set(u.id, u);
  }

  /// Forgets `u` here without giving up its room at the server.
  untrack(u: Upload) {
    this.uploads.delete(u.id);
  }

  /// Every upload this device holds, in the order it was added.
  allUploads(): Upload[] {
    return [...this.uploads.values()];
  }

  /// The uploads that go with message `key`.
  filesOf(key: string): Upload[] {
    const its = this.host.outgoingFiles(key) ?? [];
    return [...its, ...[...this.uploads.values()].filter((u) => u.message === key && !its.some((o) => o.id === u.id))];
  }

  /// Gives up every upload of message `key` still in the composer.
  dropFor(key: string) {
    this.filesOf(key).forEach((u) => this.dropUpload(u));
  }

  /// Gives up the composer's own files of a thread that is gone.
  dropComposerFiles(where: string, channel: number, root: number | undefined) {
    for (const u of [...this.uploads.values()]) if (!u.message && u.where === where && u.channel === channel && u.root === root) this.dropUpload(u);
  }

  /// A file that its server has and this device no longer.
  fromServer(where: string, channel: number, root: number | undefined, message: string, file: StoredFile): Upload {
    const total = this.sealedSize(file.size);
    return {
      ...file,
      where,
      channel,
      ...(root !== undefined ? { root } : {}),
      message,
      bytes: null,
      batch: "",
      nth: this.uploadsBegun++,
      known: true,
      readHash: "",
      sent: total,
      total,
      put: null,
    };
  }

  /// Uploads anew those of `files` that waited too long. Throws where one isn't
  /// on this device any more.
  renewUploads(files: Upload[]) {
    if (files.some((u) => this.tooOld(u) && !u.bytes)) throw new FilesGone("A message wasn't sent: it waited so long that its files have to be chosen again.");
    for (const u of files) {
      if (!this.tooOld(u)) continue;
      this.removeBlob(u);
      Object.assign(u, { blob: null, sent: 0, waits: true });
      void this.upload(u);
    }
  }

  /// `files` of a message that isn't on its way any more: those not at the server
  /// yet are given up, to begin anew with the next try.
  settledFiles(files: Upload[]): Upload[] {
    return files.map((u) => {
      if (this.atServer(u)) {
        this.letGoOf(u);
        return u;
      }
      this.dropUpload(u);
      return u.bytes ? this.anew(u) : u;
    });
  }

  /// `u` from what was chosen: its hidden data may not have been taken out yet.
  private anew(u: Upload): Upload {
    return {
      ...this.newUpload(u.where, u.channel, u.root, u.bytes!.chosen, u.pixels, u.clean),
      ...(u.message ? { message: u.message } : {}),
      ...(u.asIs ? { asIs: true } : {}),
    };
  }

  /// The same for one that its server has perhaps, but not all beside it: its
  /// room there is given up.
  instead(u: Upload): Upload {
    this.dropUpload(u);
    return this.anew(u);
  }

  /// What was asked of a file shown: it whole, or a little of it at a time.
  asked(request: Extract<FilesRequest, { op: "openFile" | "openDownload" | "nextOfDownload" | "closeDownload" }>) {
    switch (request.op) {
      case "openFile":
        return this.fetchFile(request.where, request.channel, request.message, request.index);
      case "openDownload":
        return this.downloads.start(request.where, request.channel, request.message, request.index);
      case "nextOfDownload":
        return this.downloads.next(request.id);
      case "closeDownload":
        this.downloads.close(request.id);
        return null;
    }
  }

  /// Where file `index` of message `message` shown at `where` is, and what its
  /// message said of it.
  private sourceOf(where: string, channel: number, message: number, index: number): Source {
    const f = this.fileSecrets.get(where, channel, message, index);
    // A community that moved has its files at the server it is at now.
    const { host, space } = mediaAt(where);
    // Its server may keep another conversation's file of the same id too.
    const named = space === null ? "" : `?space=${space}`;
    if (!f) throw new Problem(UNOPENABLE);
    const own = space === null && !where.includes("/");
    return { file: f, url: `${originOf(host)}/v1/media/${hexOf(f.blob)}${named}`, ...(own ? { passes: this.passesOf(where) } : {}) };
  }

  /// The passes of the community at `where`, which its session gets.
  private passesOf(where: string): Passes {
    return {
      get: async () => {
        for (let waited = 0; waited < PASS_WAITS_MS; waited += PASS_EVERY_MS) {
          const at = sessionOf(where);
          const pass = at?.session.read_pass(Date.now());
          if (pass === "clock") throw new Problem("This device's clock is wrong, so files can't be opened. Set it to update automatically, then try again.");
          if (pass === "") throw new Problem("This server lets you open no more files for now. Try again in a few minutes.");
          if (pass) return pass;
          at?.flush();
          await new Promise((done) => setTimeout(done, PASS_EVERY_MS));
        }
        throw new Problem("Can't reach the server. Check your connection and try again.");
      },
      over: (pass) => sessionOf(where)?.session.read_pass_over(pass),
    };
  }

  /// Fetches and opens file `index` of message `message` shown at `where`.
  /// The server's answer must be the sealed size of the size the sender
  /// gave (padded, where the message says so), so a file can't be larger
  /// than its message says (an image shown unasked is at most 20 MB), and
  /// no more than that is read. Padding is cut off after opening.
  async fetchFile(where: string, channel: number, message: number, index: number): Promise<Blob> {
    const asked = this.sourceOf(where, channel, message, index);
    const f = asked.file;
    let expected: number;
    try {
      expected = attachment_fetch_len(f.size, f.paddedSize ?? 0);
    } catch {
      throw new Problem(UNOPENABLE);
    }
    const opens = (sealed: Uint8Array) => {
      const type = shownInline(f.type, f.size) || SOUND_TYPES.includes(f.type) || VIDEO_TYPES.includes(f.type) ? f.type : "application/octet-stream";
      return cutToSize(openFile(sealed, f.key, type), f.size, type);
    };
    // Only pictures: they show by themselves, at each start.
    const place = shownInline(f.type, f.size) ? this.placeOf(where) : null;
    const keep = async (sealed: Uint8Array) => {
      if (!place || !(await this.roomForPictures())) return;
      // With the message that has this file, wherever it is kept meanwhile.
      for (const at of [place, ...this.host.sidesOf(where, channel, place)]) await history?.keepFile(at, channel, numberOf({ id: message }), index, f.blob, sealed);
    };
    const unkept = (error: unknown) => console.warn(`moose: a picture isn't kept: ${error instanceof Error ? error.name : typeof error}`);
    if (f.sent) {
      const { sent } = f;
      delete f.sent;
      try {
        // Sealed as it was for the server: a file's key seals the same bytes
        // the same way.
        const sealed = new Uint8Array(await (await sealFile(padFile(sent, f.paddedSize ?? 0), f.key)).arrayBuffer());
        if (sealed.length === expected) {
          const opened = opens(sealed);
          void keep(sealed).catch(unkept);
          return opened;
        }
      } catch {
        // Changed or gone on this device since: the server has it.
      }
    }
    if (place) {
      let kept: Uint8Array | null | undefined = null;
      for (const at of [place, ...this.host.sidesOf(where, channel, place)]) {
        kept ??= await history?.file(at, channel, numberOf({ id: message }), index, f.blob).catch(() => null);
      }
      try {
        if (kept?.length === expected) return opens(kept);
      } catch {
        // Damaged here: fetched again.
      }
    }
    let sealed: Uint8Array;
    let began = false;
    try {
      sealed = await fetchSealed(async (from) => {
        const response = await askFor(asked, from);
        began = true;
        return response;
      }, expected);
    } catch (e) {
      throw await fetchFailure(e, began);
    }
    try {
      const opened = opens(sealed);
      void keep(sealed).catch(unkept);
      return opened;
    } catch {
      throw new Problem(UNOPENABLE);
    }
  }

  /// Rids the files of a key from before the lock, on a computer with room
  /// for it. Android's browser keeps such bytes all the same, and a website
  /// can't tell how much room there is.
  async wipeTraces() {
    // The store as it is now: the one this wipes, though another may follow it.
    const kept = store;
    if (!kept || !(await kept.hasTraces())) return;
    // Up to 100 MB of an earlier start may take the room that is asked for.
    await kept.dropFiller();
    const { kind } = await this.host.askSystem("keyStore");
    const free = await this.host.freeBytes();
    if (kind === "android" || typeof free !== "number" || free < PICTURES_SPARE) return;
    await kept.wipeTraces();
  }

  /// Whether this device has room to spare for pictures, as far as it says.
  private async roomForPictures(): Promise<boolean> {
    const free = await this.host.freeBytes();
    if (typeof free === "number" && free < PICTURES_SPARE) return false;
    const { usage = 0, quota = Infinity } = (await navigator.storage?.estimate?.()) ?? {};
    return quota - usage >= PICTURES_SPARE / 2;
  }
}
