// What is on disk when a frame leaves, whatever the order things happen in.

import { test, expect } from "@playwright/test";
import { end, Saver, type Disk, type QueuedText } from "../src/shared/saver";
import { watchConsole } from "./console";

watchConsole();

/// A disk that writes when told to, so a test can stop between any two
/// steps, and refuses while `full`.
function slowDisk() {
  const waiting: (() => void)[] = [];
  const disk = {
    whole: 0,
    small: 0,
    /// The engines' states and the texts beside them, as a crash now
    /// would leave them.
    state: "",
    texts: [] as QueuedText[],
    full: false,
    /// Another tab saved since this one did.
    otherTab: false,
    waits: () => waiting.length > 0,
    async step() {
      for (let i = 0; i < 100 && waiting.length === 0; i++) await Promise.resolve();
      const write = waiting.shift();
      if (!write) throw new Error("Nothing is being written.");
      write();
      for (let i = 0; i < 20; i++) await Promise.resolve();
    },
  };
  let engine = "";
  const turn = () => new Promise<void>((resolve) => waiting.push(resolve));
  const full = () => {
    if (disk.full) throw new Error("The disk is full.");
  };
  const io: Disk = {
    async save(texts) {
      const state = engine;
      await turn();
      full();
      disk.whole++;
      [disk.state, disk.texts, disk.otherTab] = [state, texts, false];
    },
    async saveTexts(texts) {
      const now = [...texts];
      await turn();
      full();
      if (disk.otherTab) return false;
      disk.small++;
      disk.texts = now;
      return true;
    },
  };
  return { disk, io, refresh: (state: () => string) => () => ((engine = state()), true) };
}

function set(soonMs = 1_000_000) {
  const { disk, io, refresh } = slowDisk();
  const log: string[] = [];
  const saver = new Saver(io, () => log.push("soon failed"), soonMs);
  let state = "joined";
  const took = (keep: "nothing" | "soon" | "queued" | "now" | "state", name: string, texts: string[] = []) =>
    saver.took(
      saver,
      "a",
      refresh(() => state),
      keep,
      texts,
      () => log.push(name),
      () => log.push(`${name} not sent`),
    );
  return { disk, saver, log, took, become: (s: string) => (state = s) };
}

test("a text leaves after one small write, which a crash then finds", async () => {
  const { disk, log, took } = set();
  took("queued", "text", ["hello"]);
  expect(log).toEqual([]);
  await disk.step();
  expect(log).toEqual(["text"]);
  expect(disk.texts).toEqual([{ place: "a", text: "hello" }]);
  expect([disk.small, disk.whole]).toEqual([1, 0]);
});

test("a commit leaves after the whole state, and nothing after it overtakes", async () => {
  const { disk, log, took, become } = set();
  become("committing");
  took("state", "commit");
  took("soon", "question");
  took("queued", "text", ["hello"]);
  await disk.step();
  expect(log).toEqual(["commit", "question"]);
  expect(disk.state).toBe("committing");
  await disk.step();
  expect(log).toEqual(["commit", "question", "text"]);
});

test("a question waits for nothing", () => {
  const { log, took } = set();
  took("soon", "question");
  expect(log).toEqual(["question"]);
});

test("a text queued while the whole state is written stays on disk", async () => {
  const { disk, saver, log, took, become } = set();
  took("queued", "first", ["one"]);
  await disk.step();
  become("with one");
  const whole = saver.save();
  await Promise.resolve();
  took("queued", "second", ["two"]);
  await disk.step();
  await whole;
  // The state saved holds the first.
  expect([disk.state, disk.texts]).toEqual(["with one", []]);
  expect(log).toEqual(["first"]);
  await disk.step();
  expect(disk.texts).toEqual([{ place: "a", text: "two" }]);
  expect(log).toEqual(["first", "second"]);
});

test("on a full disk nothing is sent, and what was kept stays", async () => {
  const { disk, log, took, become } = set();
  took("queued", "first", ["one"]);
  await disk.step();
  disk.full = true;
  took("queued", "second", ["two"]);
  await disk.step();
  become("committing");
  took("state", "commit");
  await disk.step();
  expect(log).toEqual(["first", "second not sent", "commit not sent"]);
  expect(disk.texts).toEqual([{ place: "a", text: "one" }]);
  // Connected again, the engine sends what it still holds: not before a
  // save has worked, though it asks for none.
  took("nothing", "second again");
  await disk.step();
  expect(log.slice(3)).toEqual(["second again not sent"]);
  disk.full = false;
  took("nothing", "second again");
  await disk.step();
  expect(log.slice(4)).toEqual(["second again"]);
  expect([disk.state, disk.texts]).toEqual(["committing", []]);
});

test("a session that keeps nothing doesn't hide another's change at its place", async () => {
  const { disk, io, refresh } = slowDisk();
  const saver = new Saver(io, () => undefined, 1_000_000);
  const ignore = () => undefined;
  saver.took({}, "a", refresh(() => "changed"), "soon", [], ignore, ignore);
  saver.took({}, "a", () => false, "soon", [], ignore, ignore);
  const whole = saver.save();
  await disk.step();
  await whole;
  expect(disk.state).toBe("changed");
});

test("after another tab saved, a text takes the whole state with it", async () => {
  const { disk, log, took, become } = set();
  disk.otherTab = true;
  become("with hello");
  took("queued", "text", ["hello"]);
  await disk.step();
  expect(log).toEqual([]);
  await disk.step();
  expect(log).toEqual(["text"]);
  expect([disk.state, disk.texts]).toEqual(["with hello", []]);
});

test("twenty messages in a burst take twenty small writes and one whole", async () => {
  const { disk, log, took } = set(0);
  for (let i = 0; i < 20; i++) {
    took("queued", `text ${i}`, [`${i}`]);
    took("soon", `answer ${i}`);
  }
  for (let i = 0; i < 20; i++) await disk.step();
  expect(log).toHaveLength(40);
  await new Promise((resolve) => setTimeout(resolve, 5));
  await disk.step();
  expect([disk.small, disk.whole]).toEqual([20, 1]);
  expect(disk.texts).toEqual([]);
});

test("a session that ended after asking for a save fails none", async () => {
  const { disk, io, refresh } = slowDisk();
  const saver = new Saver(io, () => undefined, 1_000_000);
  const engine = {
    freed: false,
    snapshot() {
      if (this.freed) throw new Error("null pointer passed to rust");
      return "with a freed session";
    },
    free() {
      this.freed = true;
    },
  };
  // As a conversation's session, which the app replaces on a key change.
  const conversation: { session: typeof engine | null } = { session: engine };
  const keep = () => conversation.session === engine && refresh(() => engine.snapshot())();
  saver.took(engine, "a", keep, "soon", [], () => undefined, () => undefined);
  end(conversation);
  expect(engine.freed).toBe(true);
  const whole = saver.save();
  await disk.step();
  await whole;
  expect([disk.whole, disk.state]).toEqual([1, ""]);
});

test("a state that can't be read keeps no other change from the next save", async () => {
  const { disk, io, refresh } = slowDisk();
  const saver = new Saver(io, () => undefined, 1_000_000);
  const ignore = () => undefined;
  let broken = true;
  const fails = () => {
    if (broken) throw new Error("unreadable");
    return false;
  };
  saver.took({}, "b", fails, "soon", [], ignore, ignore);
  saver.took({}, "a", refresh(() => "changed"), "soon", [], ignore, ignore);
  await expect(saver.save()).rejects.toThrow("unreadable");
  broken = false;
  const whole = saver.save();
  await disk.step();
  await whole;
  expect(disk.state).toBe("changed");
});

test("an engine that can't be read any more keeps no other from being saved", async () => {
  const { disk, io, refresh } = slowDisk();
  const saver = new Saver(io, () => undefined, 1_000_000);
  const log: string[] = [];
  const broken = () => {
    throw new Error("recursive use of an object");
  };
  saver.took({}, "broken", broken, "soon", [], () => undefined, () => undefined);
  await expect(saver.save()).rejects.toThrow("recursive use");
  for (const name of ["one", "two"]) {
    saver.took(saver, "a", refresh(() => name), "state", [], () => log.push(name), () => log.push(`${name} not sent`));
    await disk.step();
  }
  expect([log, disk.state]).toEqual([["one", "two"], "two"]);
});

test("a save that failed is tried again by itself, after longer and longer", async () => {
  const { disk, saver, took, become } = set(1000);
  const real = globalThis.setTimeout;
  const waits: number[] = [];
  let due = () => undefined as unknown;
  globalThis.setTimeout = ((f: () => unknown, ms: number) => (waits.push(ms), (due = f), 1)) as unknown as typeof setTimeout;
  try {
    disk.full = true;
    become("without the old keys");
    took("now", "after a commit");
    for (let i = 0; i < 8; i++) {
      due();
      await disk.step();
    }
    expect(waits).toEqual([0, 1000, 2000, 4000, 8000, 16_000, 32_000, 60_000, 60_000]);
    disk.full = false;
    due();
    await disk.step();
    await saver.settled();
    expect(disk.state).toBe("without the old keys");
    expect(waits).toHaveLength(9);
  } finally {
    globalThis.setTimeout = real;
  }
});

test("a log entry doesn't overtake a text that still waits", async () => {
  const { disk, log, saver, took, become } = set();
  const before = saver.save();
  await Promise.resolve();
  took("state", "commit");
  took("queued", "text", ["bye"]);
  become("leaving");
  took("state", "leave");
  await disk.step();
  await before;
  await disk.step();
  expect(log).toEqual(["commit"]);
  // That save took along all there was by then, so none comes after the text's.
  expect(disk.state).toBe("leaving");
  await disk.step();
  await saver.settled();
  expect(log).toEqual(["commit", "text", "leave"]);
});

test("deleted keys leave the disk at once, in one write for all that came together, and nothing waits", async () => {
  const { disk, log, took, become } = set();
  took("soon", "question");
  took("now", "after one commit");
  took("now", "after another");
  expect(log).toEqual(["question", "after one commit", "after another"]);
  become("without the old keys");
  await new Promise((resolve) => setTimeout(resolve, 5));
  await disk.step();
  expect([disk.whole, disk.state]).toEqual([1, "without the old keys"]);
  await expect(disk.step()).rejects.toThrow("Nothing is being written.");
});

test("what leaves an engine's state as it was isn't written, unless the save was asked for or the last one failed", async () => {
  const { disk, io } = slowDisk();
  const saver = new Saver(io, () => undefined, 0);
  let how: boolean | "same" = true;
  const soon = () => saver.took(saver, "a", () => how, "soon", [], () => undefined, () => undefined);
  // It waits many times as long as the last save took, which is some while
  // on a busy computer.
  const later = () => expect.poll(disk.waits).toBe(true);
  soon();
  await later();
  await disk.step();
  expect(disk.whole).toBe(1);
  how = "same";
  soon();
  await new Promise((resolve) => setTimeout(resolve, 100));
  await expect(disk.step(), "nothing changed").rejects.toThrow("Nothing is being written.");
  soon();
  void saver.save();
  await disk.step();
  expect(disk.whole, "something else may have").toBe(2);
  // The change was put in place, but never reached the disk.
  how = true;
  disk.full = true;
  soon();
  await later();
  await disk.step();
  expect(disk.whole).toBe(2);
  how = "same";
  disk.full = false;
  await later();
  await disk.step();
  expect(disk.whole).toBe(3);
});

test("where a whole save takes long, what nothing waits for is saved less often", async () => {
  const { io } = slowDisk();
  let saves = 0;
  const slow: Disk = {
    ...io,
    save: async () => {
      saves++;
      await new Promise((resolve) => setTimeout(resolve, 40));
    },
  };
  const saver = new Saver(slow, () => undefined, 10);
  const ends = Date.now() + 1_500;
  while (Date.now() < ends) {
    saver.took(saver, "a", () => true, "soon", [], () => undefined, () => undefined);
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  expect(saves).toBe(1);
});
