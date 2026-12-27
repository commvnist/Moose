// Saves what the engines hold, and lets what they send go only once what
// it rests on is on disk. The order "saved, then sent" is what a crash, a
// full disk or a closed tab can't break: a frame whose save failed is never
// sent, and a text is on disk before the server has it.
//
// A whole save seals every community and conversation again, so a text
// waits only for a small record of the texts queued since the last one,
// which also says which of them the server has taken.
// What else changed, a reload learns again from the server: that is saved
// soon after, once for a burst. A log entry isn't left to that: it may name
// the servers to turn to when this one is gone. Nor is a change that deleted
// keys, which stay on disk until then.

/// What an engine asks to have saved (the engine's `Keep`).
export type Keep = "nothing" | "soon" | "queued" | "now" | "state";

/// A text queued, or done with, since its place was last saved whole: the
/// engine's bytes, base64url.
export interface QueuedText {
  place: string;
  text: string;
}

export interface Disk {
  /// Saves everything, and `texts` beside it in the same step: those the
  /// saved engines don't hold yet.
  save(texts: QueuedText[]): Promise<void>;
  /// Saves `texts` beside what `save` wrote last. False, writing nothing,
  /// when something else saved since.
  saveTexts(texts: QueuedText[]): Promise<boolean>;
}

/// How long a change that nothing waits for may stay unsaved.
const SOON_MS = 1500;
/// A whole save holds megabytes in a large community, so there such changes
/// wait longer: this many times what the last one took, up to `LATEST_MS`.
const REST = 50;
const LATEST_MS = 10_000;
/// The longest wait before a save that failed is tried again by itself.
const RETRY_MS = 60_000;

/// Ends the session `holder` runs. It goes from `holder` first: a save it
/// asked for then finds it gone, where a freed one fails every save.
export function end(holder: { session: { free(): void } | null }) {
  const session = holder.session;
  holder.session = null;
  try {
    session?.free();
  } catch (error) {
    // One that broke off inside a call can't be freed either.
    console.warn("moose: an engine couldn't be freed:", error);
  }
}

interface Changed {
  place: string;
  /// Puts the session's present state where `Disk.save` finds it, and says
  /// whether it did: not for a session that no longer runs its place, and
  /// "same" where that state was there already.
  refresh: () => boolean | "same";
}

export class Saver {
  private turn: Promise<unknown> = Promise.resolve();
  private running = 0;
  /// A whole save whose turn hasn't come: it takes in what changes until
  /// then.
  private next: Promise<void> | null = null;
  /// The sessions changed since they were last saved.
  private changed = new Map<object, Changed>();
  /// The last save failed, so what an engine rested on it may not be on
  /// disk: everything waits for a whole save until one works.
  private behind = false;
  private texts: QueuedText[] = [];
  private timer: ReturnType<typeof setTimeout> | null = null;
  /// How long `timer` was set for.
  private wait = 0;
  /// Whole saves that failed since one worked.
  private failed = 0;
  /// What the last whole save took (ms).
  private lasted = 0;
  /// Whether one runs, and whether something changed meanwhile that nothing
  /// waits for: how long that may wait goes by how long this one takes.
  private saving = false;
  private owing = false;
  /// Somebody asked for the whole save to come, so it is made even where no
  /// engine's state changed: what else is saved may have.
  private asked = false;

  constructor(
    private readonly disk: Disk,
    private readonly soonFailed: (error: unknown) => void,
    private readonly soonMs = SOON_MS,
  ) {}

  /// Saves what `session`, the engine at `place`, asked for, then calls `send`, in the
  /// order of the calls; `failed` in its place when the save fails. At once
  /// where nothing needs saving first and no earlier call waits.
  took(
    session: object,
    place: string,
    refresh: Changed["refresh"],
    keep: Keep,
    texts: string[],
    send: () => void,
    failed: (error: unknown) => void,
  ) {
    if (keep !== "nothing") this.changed.set(session, { place, refresh });
    for (const text of texts) this.texts.push({ place, text });
    if (keep === "state" || this.behind) {
      this.save().then(send, failed);
      return;
    }
    if (keep === "now") this.soon(0);
    else if (keep !== "nothing" && this.saving) this.owing = true;
    else if (keep !== "nothing") this.soon(this.rest());
    // What asks for a whole save from here on goes after this, so it can't
    // join one that comes before.
    if (texts.length > 0 || this.running > 0) this.next = null;
    if (texts.length > 0) {
      this.run(async () => {
        if (!(await this.disk.saveTexts([...this.texts]))) await this.whole();
      }).then(send, failed);
    } else if (this.running === 0) send();
    else this.run(async () => undefined).then(send, failed);
  }

  private rest = () => Math.max(this.soonMs, Math.min(REST * this.lasted, LATEST_MS));

  /// Saves everything.
  save(): Promise<void> {
    this.asked = true;
    return this.due();
  }

  private due(): Promise<void> {
    this.next ??= this.run(() => this.whole());
    return this.next;
  }

  /// Runs `job` in the order of the saves. Nothing rests on it, so nothing
  /// is held back when it fails.
  also(job: () => Promise<void>): Promise<void> {
    const done = this.turn.then(job);
    this.turn = done.catch(() => undefined);
    return done;
  }

  /// Resolves once every save asked for has ended, kept or failed.
  async settled(): Promise<void> {
    await this.turn;
  }

  /// Takes in the texts found beside what was saved last.
  found(texts: QueuedText[]) {
    this.texts.push(...texts);
  }

  /// The texts of `place` that its saved state may not hold.
  queuedAt(place: string): string[] {
    return this.texts.filter((t) => t.place === place).map((t) => t.text);
  }

  /// Forgets everything not yet saved: the account is gone.
  forget() {
    this.changed.clear();
    this.texts = [];
    this.owing = false;
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }

  /// Saves everything in `ms`, or sooner if that is due already. 0 takes
  /// in what else has arrived by then.
  private soon(ms: number) {
    if (this.timer) {
      if (ms >= this.wait) return;
      clearTimeout(this.timer);
    }
    this.wait = ms;
    this.timer = setTimeout(() => {
      this.timer = null;
      this.due().catch(this.soonFailed);
    }, ms);
  }

  private async whole() {
    this.saving = true;
    this.owing = false;
    try {
      await this.saveWhole();
      if (this.owing) this.soon(this.rest());
    } finally {
      this.saving = false;
    }
  }

  private async saveWhole() {
    this.next = null;
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    const changed = this.changed;
    this.changed = new Map();
    const held = new Set<QueuedText>();
    const began = performance.now();
    // After one that failed, what is there already isn't on the disk.
    const needed = this.asked || this.behind || this.failed > 0 || this.texts.length > 0;
    let moved = false;
    this.asked = false;
    try {
      for (const [session, { place, refresh }] of changed) {
        let there: boolean | "same";
        try {
          there = refresh();
        } catch (error) {
          // One that can't be read fails this save, not every later one.
          changed.delete(session);
          throw error;
        }
        if (there === true) moved = true;
        if (there) for (const t of this.texts) if (t.place === place) held.add(t);
      }
      // A question asked, and its answer, often change nothing that is kept.
      if (!needed && !moved) return;
      await this.disk.save(this.texts.filter((t) => !held.has(t)));
    } catch (error) {
      for (const [session, c] of changed) if (!this.changed.has(session)) this.changed.set(session, c);
      // Not left to the next change: keys a commit deleted are still there.
      this.soon(Math.min(this.soonMs * 2 ** this.failed++, RETRY_MS));
      throw error;
    }
    this.failed = 0;
    this.lasted = performance.now() - began;
    this.texts = this.texts.filter((t) => !held.has(t));
    this.behind = false;
  }

  private run(job: () => Promise<void>): Promise<void> {
    this.running++;
    const done = this.turn
      .then(job)
      .catch((error: unknown) => {
        this.behind = true;
        throw error;
      })
      .finally(() => {
        this.running--;
      });
    this.turn = done.catch(() => undefined);
    return done;
  }
}
