// Has files cleaned (hidden.ts) in workers of their own. The account's
// worker says which and for how long at most (`Cleanings`); the page starts
// and ends their workers (`cleaners`), as in the Android app a worker's own
// requests could be answered by the server instead of the app (given.ts).

import { MOST, Uncleanable } from "./hidden";

export interface CleanAsk {
  file: File;
  name: string;
  songs: boolean;
}
export type CleanAnswer = { file: File } | { uncleanable: true } | { failed: string };
/// What the account's worker tells the page; without `ask`, that the file is
/// no longer waited for.
export interface CleanCall {
  type: "clean";
  id: string;
  ask?: CleanAsk;
}

/// Files cleaned at once: more only take the processor from each other, and
/// one that never ends mustn't hold up the rest.
const AT_ONCE = 3;
/// A photo's size, at most: one is cleaned beside a film that takes all the
/// room there is.
const SMALL = 32 << 20;
const TICK_MS = 1_000;

/// How many seconds a file of `size` bytes may take. With a fifth of one
/// processor of 2022, the slowest kind measured, a WAV of half a gigabyte,
/// took a tenth of this.
export const secondsFor = (size: number) => 30 + Math.ceil(size / 1_000_000);

interface Job extends CleanAsk {
  id: string;
  resolve: (file: File) => void;
  reject: (why: Error) => void;
  timer?: ReturnType<typeof setInterval>;
}

export class Cleanings {
  private waiting: Job[] = [];
  private running = new Map<string, Job>();

  constructor(private readonly tell: (call: CleanCall) => void) {}

  /// `file` without its hidden data, called `name`. Fails with `Uncleanable`
  /// also where it takes too long. `stop`, once called, gives it up.
  clean(ask: CleanAsk): { done: Promise<File>; stop: () => void } {
    const id = crypto.randomUUID();
    const done = new Promise<File>((resolve, reject) => {
      if (ask.file.size > MOST) return reject(new Uncleanable());
      this.waiting.push({ ...ask, id, resolve, reject });
      this.next();
    });
    return { done, stop: () => this.end(id, new Error("no longer wanted")) };
  }

  answered(id: string, answer: CleanAnswer) {
    const job = this.running.get(id);
    if (!job) return;
    if ("file" in answer) job.resolve(answer.file);
    this.end(id, "failed" in answer ? new Error(answer.failed) : new Uncleanable());
  }

  /// All of a file is held in memory while it is cleaned: those at once
  /// together take no more than the largest alone, and two small ones.
  private next() {
    for (const job of [...this.waiting]) {
      const held = [...this.running.values()].reduce((sum, { file }) => sum + file.size, 0);
      if (this.running.size >= AT_ONCE) return;
      if (held > 0 && job.file.size > SMALL && held + job.file.size > MOST) continue;
      this.waiting = this.waiting.filter((one) => one !== job);
      const { id, file, name, songs } = job;
      this.running.set(id, job);
      // Counted, not read off the clock: a computer that slept meanwhile, or
      // a phone that held the app still, cleaned nothing in that time.
      let left = secondsFor(file.size);
      job.timer = setInterval(() => --left <= 0 && this.end(id, new Uncleanable()), TICK_MS);
      this.tell({ type: "clean", id, ask: { file, name, songs } });
    }
  }

  private end(id: string, why: Error) {
    const job = this.running.get(id) ?? this.waiting.find((one) => one.id === id);
    if (!job) return;
    clearInterval(job.timer);
    job.reject(why);
    this.waiting = this.waiting.filter((one) => one !== job);
    if (this.running.delete(id)) this.tell({ type: "clean", id });
    this.next();
  }
}

/// How long a cleaner whose script didn't load waits for its next try.
const LOAD_AGAIN_MS = [500, 2_500];

/// The page's part: does as each call says, and has `answer` tell how a file
/// went. `unloaded` is said where the cleaner's script doesn't load.
export function cleaners(answer: (id: string, answer: CleanAnswer) => void, unloaded: string): (call: CleanCall) => void {
  const at = new Map<string, Worker>();
  const start = (id: string, ask: CleanAsk, tries = 0) => {
    const worker = new Worker(new URL("../hidden.worker.ts", import.meta.url), { type: "module" });
    at.set(id, worker);
    worker.onmessage = ({ data }: MessageEvent<CleanAnswer>) => answer(id, data);
    worker.onerror = (event) => {
      event.preventDefault();
      const wait = LOAD_AGAIN_MS[tries];
      if (wait === undefined) return answer(id, { failed: unloaded });
      setTimeout(() => at.get(id) === worker && start(id, ask, tries + 1), wait);
    };
    worker.postMessage(ask);
  };
  return ({ id, ask }) => {
    if (ask) return start(id, ask);
    at.get(id)?.terminate();
    at.delete(id);
  };
}
