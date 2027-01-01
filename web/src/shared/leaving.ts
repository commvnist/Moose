// That an account leaves this device, removed or signed out, and what is kept of
// it isn't deleted yet: a deletion can fail, or the app end before it is done.
// The next start goes on with it before it opens anything. The rule for it is in
// worker.ts, at "An account leaves".

import type { KeyStoreAnswer, SystemCall } from "./keyStore";
import { LEAVING } from "./storageNames";
import type { Leaves } from "./store";

/// In the browser's caches, not beside what is to go: that is what may refuse.
const CACHE = "leaving";
const WHAT = "/what";
/// How long a place may take over the note, before it goes on without.
const NOTE_MS = 3_000;
/// How long it may take to find one, twice as long each time, up to the most:
/// one missed would open an account that left.
const READ_MOST_MS = 12_000;
const READ_AGAIN_MS = 500;

/// Which account leaves. `step`: "leaving" while its home is asked, "left" once
/// that is decided. `at`: a number above that of any note before and of any word
/// that it stays (`Store.stays`): the time, unless the clock went back.
/// `copyStays`: not what the app copied of it as it was damaged, which may be
/// the last there is.
export interface Leaving extends Leaves {
  step: "leaving" | "left";
  at: number;
  copyStays?: true;
}

/// The highest number seen here.
let highest = 0;
export const nextNumber = (stayed = 0): number => (highest = Math.max(Date.now(), stayed + 1, highest + 1));

/// Whether `there` stays where `note` was to take its place: what was decided
/// isn't asked about again, and nothing late undoes what came after it.
const wins = (there: Leaving, note: Leaving) =>
  there.signIn === note.signIn && (there.at > note.at || (there.step === "left" && note.step === "leaving"));

/// Throws where `says` is no note.
const noteIn = (says: string): Leaving => {
  const note = JSON.parse(says) as Leaving;
  if (typeof note?.signIn !== "string") throw new Error("A note that names no account.");
  return { ...note, step: note.step === "leaving" ? "leaving" : "left", at: Number(note.at) || 0 };
};
const wasIn = (says: string | null | undefined): Leaving | null => {
  try {
    return says ? noteIn(says) : null;
  } catch {
    return null;
  }
};
/// Whether that goes with what is noted of `signIn` up to `upTo`; one that says
/// nothing of use goes too.
const goes = (says: string, { signIn, upTo }: Over) => {
  const there = wasIn(says);
  return !there || (there.signIn === signIn && there.at <= (upTo ?? Infinity));
};
interface Over {
  signIn?: string;
  upTo?: number;
}

// -- In the page, for its worker ----------------------------------------------

/// Beside the caches: each may hang, be cleared or be full by itself.
/// Answers the calls below: a worker has no `localStorage`.
export function leavingHere(call: string): KeyStoreAnswer {
  const [, word, says] = /^leaving(\w+) ?(.*)$/s.exec(call) ?? [];
  let there: string | null;
  try {
    there = localStorage.getItem(LEAVING);
  } catch (error) {
    // Where the browser allows no storage none was ever noted.
    return { error: error instanceof DOMException && error.name === "SecurityError" ? "none" : "later" };
  }
  try {
    if (word === "Read") return { note: there ?? undefined };
    if (word === "Note") {
      const was = wasIn(there);
      if (was && wins(was, noteIn(says))) return { error: "refused" };
      localStorage.setItem(LEAVING, says);
    } else if (there !== null && goes(there, JSON.parse(says) as Over)) localStorage.removeItem(LEAVING);
    return {};
  } catch {
    return { error: "later" };
  }
}

/// Clears what the page keeps in `localStorage`, but not that note: what it
/// says may still be to do. It is never gone in between, so an app that ends
/// here has it too.
export function clearPage() {
  for (const key of Object.keys(localStorage)) if (key !== LEAVING) localStorage.removeItem(key);
}

// -- In the worker ------------------------------------------------------------

let ask: (call: SystemCall) => Promise<KeyStoreAnswer> = () => Promise.resolve({ error: "none" });
export const leavingBy = (page: typeof ask) => void (ask = page);

interface Place {
  read(): Promise<string | null>;
  /// False where one there wins.
  write(note: Leaving): Promise<boolean>;
  drop(of: Over): Promise<unknown>;
}

/// Nothing is there where the browser allows none.
const unlessBarred = async <T, U>(job: () => Promise<T>, none: U): Promise<T | U> => {
  if (typeof caches === "undefined") return none;
  try {
    return await job();
  } catch (error) {
    if (error instanceof DOMException && error.name === "SecurityError") return none;
    throw error;
  }
};
const cached = async (): Promise<string | null> => {
  if (!(await caches.has(CACHE))) return null;
  const noted = await (await caches.open(CACHE)).match(WHAT);
  return noted ? noted.text() : null;
};
const inCaches: Place = {
  read: () => unlessBarred(cached, null),
  write: (note) =>
    unlessBarred(async () => {
      const was = wasIn(await cached().catch(() => null));
      if (was && wins(was, note)) return false;
      await (await caches.open(CACHE)).put(WHAT, new Response(JSON.stringify(note)));
      return true;
    }, false),
  drop: (of) =>
    unlessBarred(async () => {
      const says = await cached();
      if (says === null || goes(says, of)) await caches.delete(CACHE);
    }, null),
};
const inPage: Place = {
  async read() {
    const { note, error } = await ask("leavingRead");
    if (error && error !== "none") throw new Error(`The page can't tell: ${error}.`);
    return note ?? null;
  },
  write: async (note) => !(await ask(`leavingNote ${JSON.stringify(note)}`)).error,
  async drop(of) {
    const { error } = await ask(`leavingOver ${JSON.stringify(of)}`);
    if (error && error !== "none") throw new Error(`The page couldn't: ${error}.`);
  },
};
const PLACES = [inCaches, inPage] as const;

const inTime = <T>(job: Promise<T>, ms: number) =>
  Promise.race([job, new Promise<never>((_, reject) => setTimeout(() => reject(new Error("It takes too long.")), ms))]);
const unheard = (error: unknown) => {
  console.warn("moose: the note of what is to be deleted:", error);
  return false;
};

/// In each place one after the other: a note that takes too long is still gone
/// once it was taken back after it.
const turns = new Map<Place, Promise<unknown>>();
const inTurn = (at: Place, job: () => Promise<unknown>): Promise<boolean> => {
  const did = (turns.get(at) ?? Promise.resolve()).then(job);
  turns.set(at, did.catch(() => undefined));
  return inTime(did.then((is) => is !== false), NOTE_MS).catch(unheard);
};

/// Notes `of` in each place; false where none took it.
export const noteLeaving = async (of: Leaving): Promise<boolean> =>
  (await Promise.all(PLACES.map((at) => inTurn(at, () => at.write(of))))).includes(true);

/// Takes back what is noted of the account `of` names, up to `upTo`; false
/// where some of it may still be there.
export const leavingOver = async ({ signIn }: Leaves, upTo?: number): Promise<boolean> =>
  (await Promise.all(PLACES.map((at) => inTurn(at, () => at.drop({ signIn, upTo }))))).every(Boolean);

/// What is noted, each once. `unsure`: one of the places didn't say. `once`:
/// they aren't asked again.
export async function leavingNoted(once = false): Promise<{ notes: Leaving[]; unsure: boolean }> {
  const said = await Promise.all(
    PLACES.map(async (at) => {
      for (let ms = NOTE_MS; ; ms *= 2) {
        try {
          const says = await inTime(at.read(), ms);
          return says === null ? null : noteIn(says);
        } catch (error) {
          unheard(error);
          if (once || ms >= READ_MOST_MS) return "unsure";
        }
        await new Promise((resolve) => setTimeout(resolve, READ_AGAIN_MS));
      }
    }),
  );
  const notes = new Map<string, Leaving>();
  for (const note of said) if (note && note !== "unsure") notes.set(`${note.signIn} ${note.at} ${note.step}`, note);
  for (const { at } of notes.values()) highest = Math.max(highest, at);
  return { notes: [...notes.values()], unsure: said.includes("unsure") };
}
