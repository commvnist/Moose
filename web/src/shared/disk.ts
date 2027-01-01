// A full disk, and what Chromium makes of one. Its databases of one origin
// share a log. A write that finds no room leaves half a record at its end.
// The next opening overlooks that and writes on behind it, and the opening
// after that one takes the log for damaged and deletes every database: often
// only at the next start, long after there is room again.
//
// So after such a failure nothing here is opened until there is room for
// what mends it: writing as much as makes the browser begin a new log and
// delete the old one. Chromium also deletes on a full disk what it never
// promised to keep (keep.ts); that no page prevents.
//
// That this is still to do is kept as a mark taken away, not as one made, as
// a full disk has room for no mark. The service worker reads it too (sw.js).

const chromium = typeof navigator !== "undefined" && /Chrom(e|ium)\//.test(navigator.userAgent);

/// Holds the mark, and no word of anybody's.
const CACHE = "disk";
const WELL = "/well";
/// What is written and deleted to learn whether there is room, where nobody
/// says how much there is.
const TRY = "disk-room";
/// Clearly more than the mending takes, about 15 MB: one that finds no room
/// after all opens the broken log once more for nothing.
const TRY_BYTES = 40_000_000;
/// It is written in parts, each as much as all before, up to a most, so that a
/// full disk is filled no further than by the first that doesn't fit: other
/// programs need it too.
const TRY_FIRST = 500_000;
const TRY_MOST = 8_000_000;
/// Written once more after that, as what was deleted may still take its room.
const TRY_AGAIN_BYTES = 20_000_000;
/// How much more is asked for after a mending that found no room, each time,
/// and at most.
const MORE = 40_000_000;
const MOST_MORE = 120_000_000;
/// How much is to be free for the mending, where that is known: as much, for
/// the same reason. The app then opens, though it stores nothing yet.
const MENDS = 40_000_000;
/// How much is to be free before anything is stored again, where that is
/// known: as much as the person is asked for (worker.ts, `whyNotStored`).
const NEEDED = 100_000_000;
const RINSE = "moose-rinse";
/// Below 64 KB: a value of that or more goes into a file of its own, and the
/// log hardly grows.
const PART = 60_000;
/// How many parts each write has. The browser begins a new log once it holds
/// 4 MB, and waits before the next after that until the old one's contents are
/// put away: so none of the old one is needed once the last write is done.
const RINSE_PARTS = [80, 80, 1];
/// How long the answer that there is no room holds, for all who ask at once.
const STILL_FULL_MS = 1_500;
/// How long the browser may take to let go of what was deleted.
const LET_GO_MS = 300;
/// How long it may take to find the mark, before the app opens without; and in
/// a browser until the page has said what it is.
const MARK_MS = 3_000;
/// How long the browser may take over the mending.
const RINSE_MS = 10_000;
/// How often and how long a page looks whether the worker has mended it.
const PAGE_LOOKS_MS = 500;
const PAGE_WAIT_MS = 10_000;

const FULL_WORDS = /NO_SPACE|full disk|disk full/i;
/// Whether `error` is what the browser says of a write or an opening that
/// found the disk full.
export const saysFull = (error: unknown) => error instanceof DOMException && FULL_WORDS.test(error.message);

const NO_ROOM = "The disk is full.";
const noRoom = () => new DOMException(NO_ROOM, "QuotaExceededError");
/// Whether `error` says that of the disk, not of what the browser allows: no
/// message need go for it.
export const isDiskFull = (error: unknown) => saysFull(error) || (error instanceof DOMException && error.message === NO_ROOM);

/// Set from such a failure until its traces are gone.
let torn = false;
export const isTorn = () => torn;
let marks: Cache | null = null;
let fullAt = -Infinity;
/// The bytes free on the disk; null where no answer came, undefined where
/// none ever will, as on the website.
let freeHere: () => Promise<number | null | undefined> = () => Promise.resolve(undefined);
export const setFree = (free: typeof freeHere) => {
  freeHere = free;
  known = null;
};

/// Below this nothing is written, until there is `NEEDED` again. A write that
/// finds the disk full may already cost everything: Chromium can write once
/// more behind it before it closes the databases, and then the next opening
/// deletes them, mended or not.
const LEAST = 50_000_000;
/// With more than this free, it is asked for only now and then.
const PLENTY = 2_000_000_000;
const NOW_AND_THEN_MS = 2_000;
const LONG_AGO_MS = 10_000;
/// How long an answer may take before a write goes on without.
const FREE_MS = 1_000;

/// Has the desktop app mend the databases' files themselves, which saves them
/// also where the browser would delete them at the next opening
/// (desktop/src/mend.js). Answers "full" where that lacks room, "later" where
/// something stood in the way or no answer came, and "unread" where a file
/// couldn't be read or written: then nothing may be opened. "whole": it has read them, and no write in them is broken. "keep":
/// a full disk was met since they were last opened well, so it keeps them a
/// second time as well, whatever they look like.
export type Mend = (when: "start" | "again" | "keep") => Promise<"full" | "later" | "unread" | "whole" | "done">;
let mendFiles: Mend = () => Promise.resolve("done");
let told = () => {};
/// Over once the page has said what this app can do, which it does first. An
/// installed app has it always, and is waited for however long it takes:
/// nothing may be opened before what a full disk left was looked at.
const always = import.meta.env?.VITE_MOOSE_PACKAGED === "1";
let onChecking = (_: boolean) => {};
/// `then` is told when that takes a while, and when it is over.
export const setChecking = (then: typeof onChecking) => void (onChecking = then);
const isTold = new Promise<void>((resolve) => (told = resolve));
export const setApp = (free: typeof freeHere, mend: Mend) => {
  setFree(free);
  mendFiles = mend;
  told();
};

/// Whether this is a page of an app. It opens databases too, and only its
/// worker has them mended.
const inAppsPage = typeof document !== "undefined" && (always || "mooseDesktop" in globalThis || "mooseKeys" in globalThis);
let answered = () => {};
const isAnswered = new Promise<void>((resolve) => (answered = resolve));
/// Whether the app's last answer was that nothing may be opened.
let shut = false;
/// What the app answered the worker of the mending, `error` where it failed.
/// Told by the page, which hands it on (system.ts).
export const heardOfMending = (error?: string) => {
  shut = error !== undefined && error !== "none";
  answered();
};

let short = false;
/// The last answer, and when it came; `free` null where there was none.
let known: { free: number | null; at: number } | null = null;
let looking: Promise<void> | null = null;

function look(): Promise<void> {
  looking ??= Promise.race([freeHere().catch(() => null), new Promise<null>((resolve) => setTimeout(resolve, FREE_MS, null))])
    .then((free) => void (known = { free: free ?? null, at: free === undefined ? Infinity : performance.now() }))
    .finally(() => (looking = null));
  return looking;
}

/// How much was free as last told; null where it wasn't.
export const lastFree = () => known?.free ?? null;

/// To be waited for before anything is written, where it isn't null. Throws
/// while there is too little room, where the app can tell.
export function mayWrite(): Promise<void> | null {
  const age = known ? performance.now() - known.at : Infinity;
  if (known && (known.free === null ? !short : known.free >= PLENTY) && age < LONG_AGO_MS) {
    if (known.free !== null && age > NOW_AND_THEN_MS) void look();
    return null;
  }
  return look().then(() => {
    const free = known!.free;
    // Without an answer it is as it was.
    if (free !== null) short = free < (short ? NEEDED : LEAST);
    if (short) throw noRoom();
  });
}

/// Whether nothing is stored before there is room again.
export const needsRoom = () => torn || short;
/// Whether only writing something tells if there is room.
export const asksByWriting = () => typeof known?.free !== "number";

const usable = chromium && typeof caches !== "undefined";

/// The browser closed a database by itself, or found no room to open it.
export function tore() {
  if (!chromium) return;
  torn = true;
  void marks?.delete(WELL).catch(() => undefined);
}

/// Whether the desktop app couldn't look at the files yet as something had
/// them open: often a healthy account's, so that asks for no room.
let unseen = false;

async function mark() {
  const all = marks ?? (await caches.open(CACHE));
  await all.put(WELL, new Response());
  // Not before: its lack says that a write was cut off.
  marks = all;
}

/// Whether there is room for what mends it, and a little more.
let asking: Promise<boolean> | null = null;
export function hasRoom(): Promise<boolean> {
  if (performance.now() - fullAt < STILL_FULL_MS) return Promise.resolve(false);
  asking ??= room()
    // Whoever waits for room asks again after a no, and never after a failure.
    .catch((error: unknown) => {
      console.warn("moose: whether there is room couldn't be told:", error);
      return false;
    })
    .then((is) => {
      if (!is) fullAt = performance.now();
      return is;
    })
    .finally(() => (asking = null));
  return asking;
}

/// How much more is to be free than at first.
let more = 0;

/// Whether the disk takes `bytes`; what was written is deleted again.
async function takes(bytes: number): Promise<boolean> {
  // With no byte free even that fails, and as if what the browser allows were
  // used up: here that is the disk.
  const tried = await caches.open(TRY).catch(() => null);
  if (!tried) return false;
  // Each by itself, and waited for: the browser gives back the room of a cache
  // that is still open only much later.
  const clear = async () => {
    for (const each of await tried.keys()) await tried.delete(each);
  };
  try {
    // From an app that ended meanwhile.
    await clear();
    for (let put = 0, n = 0; put < bytes; n++) {
      const size = Math.min(Math.max(put, TRY_FIRST), TRY_MOST, bytes - put);
      // Not written twice from the same bytes: a disk that compresses would
      // have room for those.
      const parts = Array.from({ length: Math.ceil(size / PART) }, () => crypto.getRandomValues(new Uint8Array(PART)));
      await tried.put(`/${n}`, new Response(new Blob(parts)));
      put += size;
    }
    return true;
  } catch (error) {
    // So it says where what it allows is used up, not the disk, of which it
    // knows no word here: no space freed would change that, and the app makes
    // room by itself.
    return error instanceof DOMException && error.name === "QuotaExceededError";
  } finally {
    await clear().catch(() => undefined);
    await caches.delete(TRY).catch(() => undefined);
    await new Promise((resolve) => setTimeout(resolve, LET_GO_MS));
  }
}

async function room(): Promise<boolean> {
  const free = await freeHere();
  if (typeof free === "number") return free >= (torn ? MENDS : NEEDED) + more;
  if (!usable) return true;
  return (await takes(TRY_BYTES + more)) && (await takes(TRY_AGAIN_BYTES));
}

/// Has the browser begin a new log and delete the one there was. Throws where
/// any of it failed: then the old one may still be there, or the new one end
/// as that did.
async function rinse() {
  const answer = <T>(asked: IDBRequest<T>) =>
    new Promise<T>((resolve, reject) => {
      asked.onsuccess = () => resolve(asked.result);
      asked.onerror = () => reject(asked.error);
    });
  const opening = indexedDB.open(RINSE, 1);
  opening.onupgradeneeded = () => {
    if (!opening.result.objectStoreNames.contains(RINSE)) opening.result.createObjectStore(RINSE);
  };
  const db = await answer(opening);
  try {
    for (const parts of RINSE_PARTS) {
      await new Promise<void>((resolve, reject) => {
        const closed = () => reject(noRoom());
        db.onclose = closed;
        let tx: IDBTransaction;
        try {
          tx = db.transaction(RINSE, "readwrite");
        } catch {
          return closed();
        }
        for (let i = 0; i < parts; i++) tx.objectStore(RINSE).put(crypto.getRandomValues(new Uint8Array(PART)), i);
        tx.oncomplete = () => resolve();
        tx.onabort = () => reject(saysFull(tx.error) ? noRoom() : (tx.error ?? noRoom()));
      });
    }
  } finally {
    db.close();
  }
  await answer(indexedDB.deleteDatabase(RINSE));
}

/// `rinse`, asking for more room before it is tried again after it failed.
const rinsed = () =>
  rinse().catch((error: unknown) => {
    more = Math.min(more + MORE, MOST_MORE);
    throw error;
  });

/// Whether no database opens in this worker any more, though there is room:
/// Chromium may leave one so after a full disk, without an answer to any
/// opening. Another worker, also of the same page, isn't.
let stuck = false;
export const opensNothing = () => stuck;
let onStuck = () => {};
/// `then` is told of it each time it shows once more.
export const setStuck = (then: () => void) => void (onStuck = then);

let mending: Promise<void> | null = null;
/// How often the app is asked to mend them before whoever waits is told, and
/// how long after each. It waits for a while itself.
const ASKED = 3;
const ASK_AGAIN_MS = 1_000;
const IN_USE = "What is stored here is still in use.";
/// Whether nothing was opened as a broken write couldn't be mended yet.
export const isInUse = (error: unknown) => error instanceof DOMException && error.message === IN_USE;
const UNREAD = "What is stored here couldn't be read.";
/// Whether nothing was opened as the app couldn't read the files, or write to them.
export const isUnread = (error: unknown) => error instanceof DOMException && error.message === UNREAD;

async function mendAgain() {
  for (let n = 1; ; n++) {
    const said = await mendFiles(torn ? "keep" : "again");
    if (said === "full") throw noRoom();
    if (said !== "later" && said !== "unread") return;
    if (n === ASKED) throw new DOMException(said === "later" ? IN_USE : UNREAD, "InvalidStateError");
    await new Promise((resolve) => setTimeout(resolve, ASK_AGAIN_MS));
  }
}

/// Resolves once the databases may be opened again; throws as a full disk
/// does while there is no room to mend what one did. One that doesn't answer
/// is left to the opening after this, which says so.
export function mended(): Promise<void> {
  if (!torn && !unseen) return Promise.resolve();
  mending ??= (async () => {
    if (torn && !(await hasRoom())) throw noRoom();
    await mendAgain();
    unseen = false;
    if (!torn) {
      // Pages wait for the mark.
      if (usable) await mark().catch(() => (marks = null));
      return;
    }
    const late = new Promise<true>((resolve) => setTimeout(resolve, RINSE_MS, true));
    if (await Promise.race([rinsed(), late])) {
      stuck = true;
      return onStuck();
    }
    [torn, stuck] = [false, false];
    // What the browser says of that it says of the full disk (`takes`).
    if (usable) {
      await mark().catch(() => {
        throw noRoom();
      });
    }
  })().finally(() => (mending = null));
  return mending;
}

/// What the run before left: "torn" where a full disk broke its last write
/// off, "new" where no app before this one kept the mark.
async function left(): Promise<"well" | "torn" | "new" | "unsure"> {
  if (!usable) return "unsure";
  const known = async () => {
    if (!(await caches.has(CACHE))) return "new";
    marks = await caches.open(CACHE);
    return (await marks.match(WELL)) ? "well" : "torn";
  };
  const late = new Promise<"unsure">((resolve) => setTimeout(resolve, MARK_MS, "unsure"));
  return Promise.race([known(), late]).catch(() => "unsure" as const);
}

let atStart: ReturnType<typeof left> | null = null;
const started = () =>
  (atStart ??= (async () => {
    const timer = setTimeout(() => always && onChecking(true), MARK_MS);
    await (always ? isTold : Promise.race([isTold, new Promise((resolve) => setTimeout(resolve, MARK_MS))]));
    const is = await left();
    const files = await mendFiles(is === "torn" ? "keep" : "start");
    clearTimeout(timer);
    if (always) onChecking(false);
    // Looked at before anything has them open, and nothing broken left: they
    // open as ever, also with next to no room.
    if (is === "torn" && files === "whole") await mark().catch(() => (marks = null));
    else if (is === "torn") torn = true;
    // For the page too, which only knows the mark.
    if (files === "full") tore();
    else if (files === "later" || files === "unread") {
      unseen = true;
      await marks?.delete(WELL).catch(() => undefined);
    }
    return is;
  })());

/// To be waited for before any database of this origin is opened, whichever:
/// they share the log. Throws while the disk is too full for it. The worker
/// mends; a page waits for that, in an app until the app has answered, however
/// long it takes: this is all that keeps the page from being first.
export async function mayOpen(): Promise<void> {
  if (typeof document === "undefined") {
    await started();
    // A page or another tab may have hit the full disk, which only they heard.
    if (!torn && !unseen && marks && !(await marks.match(WELL).catch(() => true))) torn = true;
    return mended();
  }
  if (inAppsPage) await isAnswered;
  for (let waited = 0; shut || (await left()) === "torn"; waited += PAGE_LOOKS_MS) {
    if (waited >= PAGE_WAIT_MS) throw noRoom();
    await new Promise((resolve) => setTimeout(resolve, PAGE_LOOKS_MS));
  }
}

/// To be waited for before a database is deleted: that needs no room, but opens
/// the log as well.
export async function mayDelete(): Promise<void> {
  if (typeof document === "undefined") await started();
  else if (inAppsPage) await isAnswered;
}

/// `mayOpen` and `mayWrite`, for a database opened only to be written to.
export async function mayStore(): Promise<void> {
  await mayOpen();
  await mayWrite();
}

/// Before the account's database is opened at a start. Answers what is to be
/// done once it is, where nobody knows what the run before left.
export async function beforeOpening(): Promise<((fresh: boolean) => Promise<void>) | null> {
  await mayOpen();
  if ((await started()) !== "new") return null;
  return async (fresh) => {
    if (torn || (!fresh && !(await hasRoom()))) return;
    if (!fresh) await rinsed();
    if (!torn) await mark();
  };
}
