// Storage health: what the app says and does while this device can't store
// what it received and sent, how it tries again, how much room the disk has,
// and the words written here that no save holds yet. The store, history and
// the saver themselves stay behind their own modules; this service owns the
// retry, warning and room state around them. It may depend on the pure disk
// rules and the shared protocol, never on the page.

import {
  asksByWriting,
  hasRoom,
  isDiskFull,
  isInUse,
  isTorn,
  isUnread,
  lastFree,
  needsRoom,
  opensNothing,
  saysFull,
  setChecking,
  setStuck,
} from "../shared/disk";
import type { Draft, Push } from "../shared/protocol";
import { NoRoom, StorageClosed, isFull, storageFailed, wasAborted, type History, type KeptUnsent } from "../shared/store";
import { freeUp, type KeyStoreAnswer, type KeyStoreCall } from "../shared/keyStore";
import { Problem } from "../problem";

/// This member's edits not taken yet (each with the tab whose engine sends
/// it) or not at all (with `why`), by `editKey`, each with its message's ref,
/// the id it goes under and, as `sent`, the ref it has once sent: kept with
/// the drafts so that their words are there after a restart, a closed tab or
/// a key change too.
export interface KeptEdit {
  text: string;
  ref: string;
  sent?: string;
  sendId?: string;
  why?: string;
  tab?: string;
}

/// A connection as the storage service checks it after storing works again.
export interface StorageConn {
  socket: WebSocket | null;
  retryTimer: ReturnType<typeof setTimeout> | null;
  closed: boolean;
  halted: boolean;
  screen: { notice: string | null };
  spaces: Map<string, { screen: { notice: string | null } }>;
}

/// What the storage service asks of the worker around it.
export interface StorageHost {
  history(): History | null;
  push(): void;
  persist(): Promise<void>;
  askSystem(call: KeyStoreCall): Promise<KeyStoreAnswer>;
  save(): Promise<void>;
  keepHistory(): boolean;
  opened(): boolean;
  lookAgain(): void;
  dropForKeys(): void;
  connections(): StorageConn[];
  reconnect(c: StorageConn): void;
  giveUp(key: string, kept: KeptUnsent | KeptEdit): void;
  post(message: Push): void;
  reportError(error: unknown): void;
}

// -- The room on the disk -------------------------------------------------------

// Sealing everything here again under a new key writes about all of it once
// more before the old goes, and a browser whose disk fills up meanwhile may
// lose its databases whole.

/// How many times over what is there is written, and what stays free beside.
const WRITTEN_AGAIN = 1.25;
const SPARE_BYTES = 200_000_000;
/// Less free than this, and the disk counts as full.
export const FULL_BYTES = 50_000_000;

export const ROOM_UNKNOWN = "The app couldn't tell how much room this device has left, so nothing was changed. Quit the app and open it again.";
const COPY_FIRST = "Copy what you haven't sent before you close the app.";
const SLOWLY = `This device takes very long to store anything. Nothing new is sent until it has. ${COPY_FIRST}`;
export const FULL = "This device is full.";
export const NOT_STORED = "Your message wasn't sent, because this device can't store it. Your words are still here.";
export const EDIT_NOT_STORED = "Your edit wasn't sent, because this device can't store it. Copy your words, or save it again later.";
export const LET_GO = "Close the app everywhere, or restart this device";

/// The waits before storing is tried again, each twice the last. One that
/// works and soon fails again goes on from where they were.
const STORE_AGAIN_MS = [1_000, 15_000] as const;
/// The longest of them where it is room that lacks.
const FULL_AGAIN_MS = 5_000;
const STORES_WELL_MS = 60_000;
/// How often it is asked whether a full disk has room again. Where only
/// writing something tells, that is ever more rarely, by how long it has been
/// full: other programs may miss the room meanwhile.
const ROOM_AGAIN_MS = 2_000;
const ROOM_BY_WRITING_MS = [
  { until: 30_000, every: 2_000 },
  { until: 2 * 60_000, every: 5_000 },
  { until: 10 * 60_000, every: 10_000 },
  { until: Infinity, every: 30_000 },
];
/// How long a write may take before the person is told, and whether that is
/// what they are told.
const SLOWLY_MS = 30_000;

export class StorageService {
  /// What the person is told while nothing can be stored on this device; null
  /// while it can. Until then no server is connected to: what this device
  /// takes or sends rests on what it stored.
  private storageWarning: string | null = null;
  /// What was written here and sent, whose words no write holds yet: messages
  /// by key and edits by `editKey`, each as it is to be kept.
  private readonly unstored = new Map<string, KeptUnsent | KeptEdit>();
  private storeAgain: ReturnType<typeof setTimeout> | null = null;
  private lacksRoom = false;
  private storeWait: number = STORE_AGAIN_MS[0];
  private storedAt = 0;
  private fullSince = 0;
  private slowly = false;
  /// What the last write failed with, where the browser said that it found no
  /// room. That the app itself saw too little ends once it sees more.
  private foundNoRoom: unknown = null;
  /// Whether the app mends what a full disk broke before anything opens it. In a
  /// browser a start could cost what is stored, so there the person decides.
  private mends = false;
  /// Whether the app found no room to mend what is damaged, and how many bytes it
  /// needs to keep that a second time first, where it does.
  private mendsFull = false;
  private copyTakes = 0;

  constructor(private readonly host: StorageHost) {
    setChecking((is) => host.post({ type: "checking", is }));
    setStuck(() => {
      if (this.storageWarning) {
        this.storageWarning = this.whyNotStored(null, null);
        host.push();
      }
      if (this.mends) host.post({ type: "anew" });
    });
    // Whatever ran into the storage failing, though nothing waits for it. It may
    // be the first to: a save tried now tells the person, unless storing works.
    addEventListener("unhandledrejection", (event) => {
      if (!storageFailed(event.reason) && !wasAborted(event.reason)) return;
      event.preventDefault();
      if (this.storageWarning) return;
      console.warn("moose: this device's storage failed, and nothing waited for it:", event.reason);
      host.persist().then(
        // Something else was aborted, as a request is: an error like any other.
        () => wasAborted(event.reason) && host.reportError(event.reason),
        () => undefined,
      );
    });
  }

  /// What the person hears while storage fails, null while it works.
  get warning(): string | null {
    return this.storageWarning;
  }

  get mending(): boolean {
    return this.mends;
  }

  get mendFull(): boolean {
    return this.mendsFull;
  }

  setMends(mends: boolean, full: boolean, takes: number) {
    this.mends = mends;
    this.mendsFull = full;
    this.copyTakes = takes;
  }

  rememberUnstored(key: string, kept: KeptUnsent | KeptEdit) {
    this.unstored.set(key, kept);
  }

  deleteUnstored(key: string) {
    this.unstored.delete(key);
  }

  clearUnstored() {
    this.unstored.clear();
  }

  /// What to ask for where the disk has `free` bytes left; null where that isn't
  /// known.
  roomWanted(free: number | null): string {
    return free !== null && free < 2 * FULL_BYTES + this.copyTakes ? freeUp(2 * FULL_BYTES + this.copyTakes - free) : "Free up some space";
  }

  /// Runs `write`, which keeps what engines and the person rest on, once more
  /// where the browser's storage broke off, and has the app wait while it fails.
  /// One broken off twice is storage failing, though the browser doesn't say so.
  /// One that doesn't end is let go on, as a slow disk may still do it, but the
  /// person hears of it.
  async storing(write: () => Promise<boolean>): Promise<boolean> {
    const late = setTimeout(() => {
      if (this.storageWarning) return;
      this.slowly = true;
      this.storageWarning = SLOWLY;
      console.error("moose: a write to this device's storage hasn't ended yet");
      this.host.push();
    }, SLOWLY_MS);
    try {
      const wrote = await write().catch((error: unknown) => {
        if (isFull(error) || !(storageFailed(error) || wasAborted(error))) throw error;
        return write().catch((again: unknown) => {
          if (wasAborted(again)) this.notStored(again);
          throw again;
        });
      });
      if (this.slowly) this.stored();
      return wrote;
    } catch (error) {
      if (storageFailed(error)) this.notStored(error);
      else if (this.slowly) this.stored();
      throw error;
    } finally {
      clearTimeout(late);
    }
  }

  notStored(what: unknown) {
    // One that only says that it was broken off, behind one that found no room,
    // has the same cause, unless the disk has room by now. Of what the browser
    // allows itself, room on the disk says nothing.
    const before = this.foundNoRoom;
    const isBehind = before !== null && wasAborted(what);
    const hasRoomNow = (free: number | null) => isBehind && saysFull(before) && free !== null && free >= FULL_BYTES;
    const error = isBehind && !hasRoomNow(lastFree()) ? before : what;
    this.foundNoRoom = (isFull(error) && !isDiskFull(error)) || saysFull(error) ? error : null;
    if (!this.storageWarning || this.slowly) {
      this.slowly = false;
      if (Date.now() - this.storedAt > STORES_WELL_MS) {
        this.storeWait = STORE_AGAIN_MS[0];
        this.fullSince = Date.now();
      }
      this.storageWarning = this.whyNotStored(error, null);
      console.error("moose: this device's storage fails; nothing is sent until it works:", what);
    }
    this.lacksRoom = isFull(error) || saysFull(error);
    this.giveUpUnstored();
    this.host.push();
    void this.freeBytes().then((free) => {
      if (!this.storageWarning) return;
      const has = typeof free === "string" ? null : free;
      this.storageWarning = this.whyNotStored(hasRoomNow(has) ? what : error, has);
      this.host.push();
    });
    // What the browser deleted doesn't come back.
    if (!(error instanceof StorageClosed && error.gone)) this.tryStoringSoon();
  }

  /// Only what this saves ends the wait, however soon another write works: a
  /// device that stores one thing and not the next would connect and break off
  /// over and over.
  private tryStoringSoon() {
    if (this.storeAgain) return;
    const full = needsRoom();
    const often = () => (asksByWriting() ? ROOM_BY_WRITING_MS.find(({ until }) => Date.now() - this.fullSince < until)!.every : ROOM_AGAIN_MS);
    const wait = full ? often() : this.storeWait;
    this.storeAgain = setTimeout(async () => {
      if (needsRoom() && !(await hasRoom())) {
        this.storeAgain = null;
        return this.tryStoringSoon();
      }
      this.storeAgain = null;
      this.host.save().then(() => this.stored(), () => this.tryStoringSoon());
    }, wait);
    if (!full) this.storeWait = Math.min(this.storeWait * 2, this.lacksRoom ? FULL_AGAIN_MS : STORE_AGAIN_MS[1]);
  }

  /// `free`: the bytes the disk has left, null where that isn't known.
  whyNotStored(error: unknown, free: number | null): string {
    if (error instanceof StorageClosed && error.gone) {
      return `What the app stored on this device was deleted, so nothing is sent or received. ${COPY_FIRST}`;
    }
    if (opensNothing()) {
      return this.mends
        ? `There is room on this device again, but the app can store something only once it starts anew. It does that by itself, though not during a call or while you fill something in. ${COPY_FIRST}`
        : `The app can't store anything until it is opened anew, so nothing is sent or received. ${COPY_FIRST} Then open it again.`;
    }
    if (isInUse(error)) {
      return `What the app stored here is damaged, and something still uses it, so nothing is sent or received. ${COPY_FIRST} ${LET_GO}, then open it again.`;
    }
    if (isUnread(error)) {
      return `What the app stored here is damaged, and its files couldn't be read or written, so nothing is sent or received. ${COPY_FIRST} Restart this device, then open the app again.`;
    }
    if (isFull(error) || saysFull(error) || (free !== null && free < FULL_BYTES)) {
      const room = this.roomWanted(free);
      // Whether it does is over by the time this is known (disk.ts).
      const risk = isTorn() && free === null ? "Your browser may have to delete what is stored here. " : "";
      return `${FULL} ${room} on it: until then nothing is sent or received. ${risk}${COPY_FIRST}`;
    }
    return `The app can't store anything on this device right now, so nothing is sent or received. It keeps trying. ${COPY_FIRST}`;
  }

  /// Storing works: where it didn't, the app goes on as before.
  stored() {
    if (!this.storageWarning) return;
    // One that only took long may not have been the one with new keys.
    if (!this.slowly) this.host.dropForKeys();
    this.storageWarning = null;
    this.foundNoRoom = null;
    this.slowly = false;
    this.storedAt = Date.now();
    this.host.history()?.tryNow();
    if (this.host.opened()) this.host.lookAgain();
    // Where the kept messages didn't open, the app's copy may still have them.
    if (this.host.history() || !this.host.keepHistory()) void this.host.askSystem("mendOver");
    // What wasn't sent says so itself.
    for (const c of this.host.connections()) {
      for (const { screen } of [c, ...c.spaces.values()]) {
        if (screen.notice === NOT_STORED || screen.notice === EDIT_NOT_STORED) screen.notice = null;
      }
    }
    for (const c of this.host.connections()) if (!c.socket && !c.retryTimer && !c.closed && !c.halted) this.host.reconnect(c);
    this.host.push();
  }

  /// Takes back from the engines what was written here and couldn't be stored:
  /// it would be gone without a word if the app ended now. The person has its
  /// words, and sends it again.
  private giveUpUnstored() {
    for (const [key, kept] of [...this.unstored]) {
      this.unstored.delete(key);
      this.host.giveUp(key, kept);
    }
  }

  /// Whether `kept`, written now under `key`, has the words that `unstored`
  /// waits for, as on their way.
  holdsUnstored(key: string, kept: KeptUnsent | Draft): boolean {
    const waits = this.unstored.get(key);
    if (!waits) return false;
    if ("pending" in kept) return "pending" in waits && !kept.pending.failed && kept.request.sendId === waits.request.sendId;
    return !("pending" in waits) && !(kept as KeptEdit).why && (kept as KeptEdit).sendId === waits.sendId;
  }

  /// The bytes this user may still write, "none" where the app has no way to
  /// tell (the website), "later" where it gave none.
  async freeBytes(): Promise<number | "none" | "later"> {
    const { bytes, error } = await this.host.askSystem("freeSpace");
    if (error === "none") return "none";
    return typeof bytes === "number" && bytes >= 0 ? bytes : "later";
  }

  /// Whether there is room to seal everything again: how many bytes are
  /// `short`, 0 where none are. `took` as in `Store.room`.
  async roomToSeal(took?: number): Promise<{ used: number; short: number } | "none" | "later"> {
    const free = await this.freeBytes();
    if (typeof free === "string") return free;
    const { usage, quota, usageDetails } = (await navigator.storage.estimate()) as StorageEstimate & { usageDetails?: { indexedDB?: number } };
    const used = usageDetails?.indexedDB ?? usage;
    if (used === undefined) return "later";
    // What was written since it began takes its room already. Half the spare is
    // let go then: a little written by others mustn't keep the device shut.
    const needed =
      took === undefined ? used * WRITTEN_AGAIN + SPARE_BYTES : Math.max(0, took * WRITTEN_AGAIN - Math.max(0, used - took)) + SPARE_BYTES / 2;
    const room = Math.min(free, quota === undefined ? Infinity : quota - (usage ?? 0));
    return { used, short: Math.max(0, Math.ceil(needed - room)) };
  }

  /// The bytes to free before what began can go on; null where that isn't known.
  async shortToFinish(took: number | undefined): Promise<number | null> {
    const room = took === undefined ? "none" : await this.roomToSeal(took);
    return typeof room === "string" ? null : room.short;
  }

  /// `Store.room` for this app.
  async needRoom(took?: number): Promise<number | null> {
    let room = await this.roomToSeal(took);
    if (took === undefined && typeof room !== "string" && room.short > 0 && (await this.host.history()?.makeRoom().catch(() => false))) room = await this.roomToSeal(took);
    // What began isn't held up by a missing answer, which may never come.
    if (room === "none" || (room === "later" && took !== undefined)) return null;
    if (room === "later") throw new Problem(ROOM_UNKNOWN);
    if (room.short === 0) return room.used;
    if (took === undefined) throw new Problem(`${freeUp(room.short)} on this device first. Nothing was changed.`);
    throw new NoRoom(`${freeUp(room.short)} on this device, then quit the app and open it again.`);
  }
}
