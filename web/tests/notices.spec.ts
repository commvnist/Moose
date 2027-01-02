import { expect, test } from "@playwright/test";
import { readdirSync, readFileSync } from "node:fs";
import { canWait, NoticeQueue, ORDER, type Level, type NoticeItem } from "../src/notices";
import { watchConsole } from "./console";

watchConsole();

type PutOff = Record<string, { until: number; times: number }>;

/// A queue whose clock the test sets, with what the device kept of it.
function queue(kept: PutOff = {}) {
  let value = kept;
  let now = 1000;
  const listeners = new Set<() => void>();
  const again = () => listeners.forEach((l) => l());
  const store = {
    get: () => value,
    replace: (next: PutOff) => ((value = next), again()),
    subscribe: (l: () => void) => (listeners.add(l), () => void listeners.delete(l)),
  };
  const notices = new NoticeQueue(store, () => now);
  notices.subscribe(() => {});
  // Time passing is seen at the next change, or by the queue's own timer.
  return { notices, kept: () => value, at: (time: number) => ((now = time), again()) };
}
const item = (id: string, level: Level, more: Partial<NoticeItem> = {}): NoticeItem => ({ id, level, name: id, text: id, actions: [], ...more });
const ids = (list: NoticeItem[]) => list.map((i) => i.id);

test("one notice shows, the most serious first, whatever order they came in", () => {
  const { notices } = queue();
  expect(notices.shown()).toBeNull();
  for (const it of [item("a", "tip"), item("b", "ask"), item("recovery-key", "ask"), item("new-sign-in:7", "ask"), item("c", "act"), item("storage", "act")]) notices.put(it);
  expect(notices.shown()?.id).toBe("storage");
  expect(ids(notices.standing())).toEqual(["storage", "c", "new-sign-in:7", "recovery-key", "b", "a"]);
  notices.take("storage");
  notices.take("c");
  expect(notices.shown()?.id).toBe("new-sign-in:7");
  // Said anew, it keeps its place.
  notices.put(item("d", "ask"));
  notices.put(item("b", "ask", { text: "changed" }));
  expect(ids(notices.standing())).toEqual(["new-sign-in:7", "recovery-key", "b", "d", "a"]);
});

test("only what loses nothing by it waits for something else", () => {
  expect(ORDER.filter((id) => canWait(item(id, "ask")))).toEqual(["battery", "recovery-key-ask", "low-room", "server-trouble", "server-needs-owner", "forgets-unvisited", "notifications"]);
  expect(canWait(item("new-sign-in:7", "ask"))).toBe(false);
  expect(canWait(item("not-named", "tip"))).toBe(false);
});

test("one put off still stands on the page, and comes back once its time is up", () => {
  const { notices, at, kept } = queue();
  const key = item("recovery-key", "ask", { later: (times) => 100 * 2 ** times });
  notices.put(key);
  notices.put(item("other", "tip"));
  notices.hide("recovery-key");
  expect(notices.shown()?.id).toBe("other");
  expect(ids(notices.standing())).toEqual(["recovery-key", "other"]);
  at(1099);
  expect(notices.shown()?.id).toBe("other");
  at(1100);
  expect(notices.shown()?.id).toBe("recovery-key");
  notices.hide("recovery-key");
  expect(kept()["recovery-key"]).toEqual({ until: 1300, times: 2 });
  notices.forget("recovery-key");
  expect(kept()).toEqual({});
  expect(notices.shown()?.id).toBe("recovery-key");
});

test("a tip that was read is gone for good, on the page too, and after the app opened again", () => {
  const first = queue();
  first.notices.put(item("tip", "tip"));
  first.notices.hide("tip");
  expect([first.notices.shown(), first.notices.standing()]).toEqual([null, []]);
  const { notices, at } = queue(first.kept());
  at(1e15);
  notices.put(item("tip", "tip"));
  expect([notices.shown(), notices.standing()]).toEqual([null, []]);
});

test("a notice ends by itself at its time, and tells whoever shows it", async () => {
  let now = 0;
  const notices = new NoticeQueue({ get: () => ({}), replace: () => {}, subscribe: () => () => {} }, () => now);
  notices.put(item("a", "act", { until: 20 }));
  expect(notices.shown()?.id).toBe("a");
  const told = new Promise<void>((resolve) => notices.subscribe(resolve));
  now = 20;
  await told;
  expect([notices.shown(), notices.standing()]).toEqual([null, []]);
});

test("every notice has its place in the order", () => {
  const src = new URL("../src/", import.meta.url);
  const unplaced: string[] = [];
  let seen = 0;
  for (const file of (readdirSync(src, { recursive: true }) as string[]).filter((f) => f.endsWith(".tsx"))) {
    // A notice's id stands right before its level.
    for (const [, ids] of readFileSync(new URL(file, src), "utf8").matchAll(/\bid: ([^\n]*),\n(?:\s*\/\/[^\n]*\n)*\s*level: "/g)) {
      for (const [, id] of ids.matchAll(/["`]([a-z-]+)/g)) {
        seen++;
        if (!ORDER.includes(id)) unplaced.push(`${file}: ${id}`);
      }
    }
  }
  expect(unplaced).toEqual([]);
  expect(seen).toBeGreaterThan(20);
});
