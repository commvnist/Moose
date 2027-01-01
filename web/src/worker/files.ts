// Files sent with messages: cleaning, sealing, uploading with progress,
// fetching and opening, and the secrets and uploads this device holds. It
// owns the upload map, the waiting upload answers, the cleaning queue and
// each shown message's file secrets. It may depend on the pure file helpers
// and the shared protocol, never on the page.

import { attachment_fetch_len, attachment_keys, attachment_sealed_len } from "../wasm/moose_wasm.js";
import type { Session } from "../wasm/moose_wasm.js";
import { PutLost, UNOPENABLE, cutToSize, openFile, padFile, paddedSize, putSealed, sealFile } from "../files";
import { FileSecrets, FileTooLarge, Refused, WrongLength, fetchSealed, letGo, type FileSecret } from "../fileRead";
import { Cleanings, type CleanAnswer, type CleanCall } from "../shared/cleaning";
import { cameraKind, isSong, lookInto, MOST as MOST_CLEANED, plainName, Uncleanable } from "../shared/hidden";
import { roomFor } from "../pictures";
import { legible } from "../legible";
import { originOf } from "../shared/links";
import { reach } from "../shared/ways";
import { refusalOf } from "../shared/refusal";
import { numberOf } from "../shared/rich";
import { FILES_GONE, SOUND_TYPES, VIDEO_TYPES, shownInline, type FileInfo, type PendingMessage, type UploadChip } from "../shared/protocol/files";
import type { View } from "../shared/protocol";
import type { History, Place, Store, StoredFile } from "../shared/store";
import type { KeyStoreAnswer, KeyStoreCall } from "../shared/keyStore";
import { Problem } from "../problem";
import type { ArrivedFile } from "./conn";
import { conns, hostOf, spaceOf } from "./state";

/// What an upload target gives the files service.
export interface FileTarget {
  session: Session;
  host: string;
  screen: { pending: PendingMessage[]; notice: string | null; failures: number };
  flush(): void;
}

/// What the files service asks of the worker around it.
export interface FilesHost {
  sessionOf(where: string): FileTarget | null;
  reaches(where: string): boolean;
  viewOf(where: string): View | null;
  placeOf(where: string): Place | null;
  sidesOf(where: string, channel: number, place: Place): Place[];
  history(): History | null;
  stripMusic(): boolean;
  push(): void;
  tell(call: CleanCall): void;
  hexOf(identity: string): string;
  queued(key: string): boolean;
  notGoing(key: string, error: unknown): void;
  outgoingFiles(key: string): Upload[] | undefined;
  freeBytes(): Promise<number | "none" | "later">;
  askSystem(call: KeyStoreCall): Promise<KeyStoreAnswer>;
  store(): Store | null;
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
/// Less room than this, and no pictures are kept.
const PICTURES_SPARE = 1_000_000_000;

export class FilesService {
  /// The secrets of each file messages shown carry, by blob; they stay in
  /// this worker, and the page names a file by its blob alone.
  private readonly fileSecrets = new FileSecrets();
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
    this.cleanings = new Cleanings((call) => host.tell(call));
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

  dropSecret(where: string, channel: number, message: number, index: number) {
    this.fileSecrets.delete(where, channel, message, index);
  }

  moveSecret(where: string, channel: number, from: number, to: number | null, index: number) {
    const secret = this.fileSecrets.get(where, channel, from, index);
    if (secret && to !== null) this.fileSecrets.set(where, channel, to, index, secret);
    this.fileSecrets.delete(where, channel, from, index);
  }

  private sealedSize(size: number): number {
    return attachment_sealed_len(paddedSize(size));
  }

  /// Whether all of `u` is at its server, which it goes from.
  atServer(u: Upload): boolean {
    return !!u.blob && u.sent >= u.total && !u.put;
  }

  tooOld(u: Upload): boolean {
    return this.atServer(u) && Date.now() - (u.uploadedAt ?? Date.now()) >= UPLOADED_FOR_MS;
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
    answer?.(event.type === "uploadReady" ? { blob: event.blob, token: event.token, attachSecret: event.attachSecret } : { message: event.message, lost: !this.host.reaches(where) });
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
    return new TooLarge(`${all} too large. Files can be up to ${Math.floor(this.host.viewOf(u.where)!.maxFile! / 1_000_000)} MB here.`);
  }

  private tooLarge(u: Upload): boolean {
    const most = this.host.viewOf(u.where)?.maxFile;
    return !!most && u.total > attachment_sealed_len(paddedSize(most));
  }

  private async mayShrink(file: File): Promise<boolean> {
    const found = file.size > MOST_CLEANED ? null : await lookInto(file);
    return found !== null && typeof found !== "string";
  }

  /// Starts sealing and uploading `file`, without its hidden data where `clean`;
  /// answers its id at once, `id` where the page gave it one.
  async attach(id: string | undefined, where: string, channel: number, root: number | undefined, file: File, pixels: Upload["pixels"], clean: boolean, batch?: string): Promise<string> {
    if (!this.host.sessionOf(where)) throw new Problem("Not connected yet.");
    const u = { ...this.newUpload(where, channel, root, file, pixels, clean, batch), ...(id ? { id } : {}) };
    // Said at once, before minutes go into reading all of it: not of one that
    // may be small enough once its hidden data is out.
    if (this.tooLarge(u) && (!clean || !(await this.mayShrink(file)))) throw this.refused(u);
    this.uploads.set(u.id, u);
    this.host.push();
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
      return this.host.push();
    }
    const { chosen } = was.bytes;
    // Nothing can be taken out of it: the same file goes.
    if (was.known && was.hidden !== "goes" && was.hidden !== "stuck") {
      was.clean = clean;
      if (was.hidden === "stays-camera") {
        was.name = clean ? plainName(chosen, cameraKind(chosen), this.besides(was)) : chosen.name;
      }
      return this.host.push();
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
    this.host.push();
    void this.upload(u);
  }

  /// Sends the file `id` in a composer as it is, whatever goes for the others.
  uploadAsIs(id: string) {
    this.cleanUpload(id, false);
    const u = this.uploads.get(id);
    if (u) u.asIs = true;
    this.host.push();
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
    this.host.push();
    let file: File;
    try {
      const cleaning = this.cleanings.clean({ file: chosen, name: u.name, songs: !this.host.stripMusic() });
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
    const target = this.host.sessionOf(u.where);
    // What is asked for now would get nowhere, and never be answered.
    if (!target || !this.host.reaches(u.where)) throw new NotReached("Not connected yet.");
    const handle = target.session.create_upload(u.channel, u.total, u.readHash, Date.now());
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
    const sealed = await sealFile(padFile(u.bytes!.file, paddedSize(u.size)), u.key);
    if (gone()) return this.removeBlob(u);
    const url = await reach(`${originOf(target.host)}/v1/media/${this.host.hexOf(answer.blob)}`);
    const put = putSealed(url, answer.token, sealed, (sent) => {
      u.sent = Math.min(sent, u.total);
      this.progressTimer ??= setTimeout(() => {
        this.progressTimer = null;
        this.host.push();
      }, 200);
    });
    u.put = put.abort;
    await put.done;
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
      this.host.push();
    } catch (e) {
      // All of it may have been sent: it is there once the server says so.
      Object.assign(u, { put: null, sent: 0 });
      if (gone()) return;
      // It stays in the message, and is asked for once signed in again: a phone
      // loses the connection while a second file is looked for.
      if (e instanceof NotReached) {
        u.waits = true;
        return this.host.push();
      }
      // So does one lost on its way. The server may answer here all the while,
      // when no sign-in would send it again.
      if (e instanceof PutLost && (u.lost = (u.lost ?? 0) + (this.host.reaches(u.where) ? 1 : 0)) < PUT_TRIES) {
        this.removeBlob(u);
        Object.assign(u, { blob: null, sent: 0, waits: true });
        setTimeout(() => !gone() && u.waits && this.host.reaches(u.where) && void this.upload(u), PUT_AGAIN_MS);
        return this.host.push();
      }
      // A failed upload says why and leaves the composer. A message that waited
      // for it doesn't go without it.
      const why = e instanceof TooLarge ? e.message : `${u.name}: ${e instanceof Error ? e.message : String(e)}`;
      if (u.message && this.host.queued(u.message)) this.host.notGoing(u.message, new Problem(why));
      else {
        this.dropUpload(u);
        const target = this.host.sessionOf(u.where);
        if (target) target.screen.notice = why;
      }
      this.host.push();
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
    const target = this.host.sessionOf(u.where);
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

  /// Fetches and opens file `index` of message `message` shown at `where`.
  /// The server's answer must be the sealed size of the size the sender
  /// gave (padded, where the message says so), so a file can't be larger
  /// than its message says (an image shown unasked is at most 20 MB), and
  /// no more than that is read. Padding is cut off after opening.
  async fetchFile(where: string, channel: number, message: number, index: number): Promise<Blob> {
    const f = this.fileSecrets.get(where, channel, message, index);
    // A community that moved has its files at the server it is at now.
    const { host, space } = mediaAt(where);
    // Its server may keep another conversation's file of the same id too.
    const named = space === null ? "" : `?space=${space}`;
    if (!f) throw new Problem(UNOPENABLE);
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
    const place = shownInline(f.type, f.size) ? this.host.placeOf(where) : null;
    const keep = async (sealed: Uint8Array) => {
      if (!place || !(await this.roomForPictures())) return;
      // With the message that has this file, wherever it is kept meanwhile.
      for (const at of [place, ...this.host.sidesOf(where, channel, place)]) await this.host.history()?.keepFile(at, channel, numberOf({ id: message }), index, f.blob, sealed);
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
        kept ??= await this.host.history()?.file(at, channel, numberOf({ id: message }), index, f.blob).catch(() => null);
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
        const response = await fetch(`${originOf(host)}/v1/media/${this.host.hexOf(f.blob)}${named}`, {
          headers: { authorization: `Bearer ${f.readSecret}`, ...(from > 0 ? { range: `bytes=${from}-` } : {}) },
          cache: "no-store",
        });
        began = true;
        return response;
      }, expected);
    } catch (e) {
      if (e instanceof Refused) {
        if (e.response.status !== 404) throw new Problem(await refusalOf(e.response, "The server"));
        letGo(e.response);
        throw new Problem("This file is no longer available.");
      }
      if (e instanceof WrongLength) throw new Problem(UNOPENABLE);
      if (e instanceof FileTooLarge) throw new Problem("This file is too large for the memory this device has free. Close other apps and try again, or open it on a computer.");
      throw new Problem(began ? "The download was cut off. Try again." : "Can't reach the server. Check your connection and try again.");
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
    const store = this.host.store();
    if (!store || !(await store.hasTraces())) return;
    // Up to 100 MB of an earlier start may take the room that is asked for.
    await store.dropFiller();
    const { kind } = await this.host.askSystem("keyStore");
    const free = await this.host.freeBytes();
    if (kind === "android" || typeof free !== "number" || free < PICTURES_SPARE) return;
    await store.wipeTraces();
  }

  /// Whether this device has room to spare for pictures, as far as it says.
  private async roomForPictures(): Promise<boolean> {
    const free = await this.host.freeBytes();
    if (typeof free === "number" && free < PICTURES_SPARE) return false;
    const { usage = 0, quota = Infinity } = (await navigator.storage?.estimate?.()) ?? {};
    return quota - usage >= PICTURES_SPARE / 2;
  }
}
