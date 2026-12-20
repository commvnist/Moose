// What is on disk when a frame leaves, whatever the order things happen in.

import { test, expect } from "@playwright/test";
import { Saver, type Disk, type QueuedText } from "../src/saver";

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
  const took = (keep: "nothing" | "soon" | "queued" | "state", name: string, texts: string[] = []) =>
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
