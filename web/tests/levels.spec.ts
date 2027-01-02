import { expect, test } from "@playwright/test";
import { channelPlace, FOR_GOOD, levelIn, nextEnd, threadPlace, wakeChoice, type PlaceEntry } from "../src/shared/levels";
import { WakeAsks } from "../src/shared/wakeAsks";
import { watchConsole } from "./console";

watchConsole();

test("the nearest choice decides what notifies, and any mute over it silences it until it ends", () => {
  const entry = (place: string, more: Partial<PlaceEntry>): PlaceEntry => ({ place, addedAt: 1, ...more });
  const level = (list: PlaceEntry[], now = 1000) =>
    levelIn((p) => list.find((e) => e.place === p), "a.example", 7, "mentions", now);
  const loud = entry(channelPlace("a.example", 7), { level: "all" });
  const none = entry("a.example", { level: "none" });
  expect(level([])).toBe("mentions");
  expect(level([none])).toBe("none");
  expect(level([none, loud])).toBe("all");
  expect(level([{ ...none, until: FOR_GOOD }, loud])).toBe("none");
  const hour = [{ ...loud, until: 2000 }];
  expect([level(hour), level(hour, 2000)]).toEqual(["none", "all"]);
  expect([nextEnd(hour, 1000), nextEnd(hour, 2000), nextEnd([{ ...loud, until: FOR_GOOD }], 0)]).toEqual([2000, null, null]);
});

test("the newest 200 chosen threads are kept", () => {
  const chosen: PlaceEntry[] = Array.from({ length: 250 }, (_, i) => ({
    place: threadPlace("a.example", 7, i + 1),
    level: i === 249 ? "none" : "all",
    addedAt: i + 1,
  }));
  const elsewhere: PlaceEntry = { place: threadPlace("b.example", 7, 900), level: "all", addedAt: 900 };
  const { threads } = wakeChoice([...chosen, elsewhere], "a.example", "mentions", 1000);
  expect(threads.map((t) => t.thread)).toEqual(Array.from({ length: 200 }, (_, i) => 250 - i));
  expect(threads.slice(0, 2).map((t) => t.follow)).toEqual([false, true]);
  const muted: PlaceEntry = { place: "a.example", until: FOR_GOOD, addedAt: 901 };
  expect(wakeChoice([...chosen, muted], "a.example", "mentions", 1000)).toEqual({ level: "none", until: null, channels: [], threads: [] });
});

test("a channel muted for good is heard nothing of, and one muted for a while quietly", () => {
  const list: PlaceEntry[] = [
    { place: channelPlace("a.example", 7), level: "all", until: 2000, addedAt: 1 },
    { place: channelPlace("a.example", 8), level: "all", until: FOR_GOOD, addedAt: 2 },
    { place: channelPlace("a.example", 9), level: "all", addedAt: 3, removedAt: 4 },
  ];
  const chosen = (now: number) => wakeChoice(list, "a.example", "mentions", now).channels;
  const silent = { channel: 8, level: "none", until: null };
  expect(chosen(1000)).toEqual([silent, { channel: 7, level: "all", until: 2000 }]);
  expect(chosen(2000)).toEqual([silent, { channel: 7, level: "all", until: null }]);
});

test("ten changes in a second ask once", () => {
  let now = 0;
  let timers: { at: number; run: () => void }[] = [];
  const asks = new WakeAsks<object>(
    () => now,
    (run, ms) => timers.push({ at: now + ms, run }),
  );
  const pass = (to: number) => {
    now = to;
    const due = timers.filter((t) => t.at <= now);
    timers = timers.filter((t) => t.at > now);
    for (const t of due) t.run();
  };
  const server = {};
  let asked = 0;
  const ask = () => void (asked += 1);
  for (let i = 0; i < 10; i++) {
    asks.soon(server, ask);
    pass(now + 90);
  }
  pass(1000);
  expect([asked, timers.length]).toEqual([1, 0]);
  // The next change waits out the 10 seconds.
  asks.soon(server, ask);
  pass(10_999);
  expect(asked).toBe(1);
  pass(11_000);
  expect(asked).toBe(2);
});
