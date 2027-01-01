import { expect, test } from "@playwright/test";
import { channelPlace, FOR_GOOD, levelIn, nextEnd, threadPlace, wakePlaces, type PlaceEntry } from "../src/shared/levels";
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

test("the newest 200 followed threads are kept", () => {
  const written = Array.from({ length: 250 }, (_, i) => threadPlace("a.example", 7, i + 1));
  const chosen: PlaceEntry[] = [
    { place: threadPlace("a.example", 7, 1), level: "all", addedAt: 5 },
    { place: threadPlace("a.example", 7, 2), level: "none", addedAt: 6 },
  ];
  const elsewhere = threadPlace("b.example", 7, 900);
  const library = new Set([7]);
  const { threads } = wakePlaces(chosen, [...written, elsewhere], library, "a.example", 1000);
  // Those chosen for, and then the 198 written in last.
  expect(threads.map((t) => t.thread)).toEqual([1, 2, ...Array.from({ length: 198 }, (_, i) => i + 53)]);
  expect(threads.slice(0, 2).map((t) => t.follow)).toEqual([true, false]);
  const muted: PlaceEntry = { place: "a.example", until: FOR_GOOD, addedAt: 7 };
  expect(wakePlaces([...chosen, muted], written, library, "a.example", 1000)).toEqual({ channels: [], threads: [] });
});

test("a server isn't told of threads somebody only wrote in", () => {
  const written = [threadPlace("a.example", 7, 1), threadPlace("a.example", 8, 2)];
  const chosen: PlaceEntry[] = [{ place: threadPlace("a.example", 7, 3), level: "all", addedAt: 5 }];
  // 8 is a library, whose server knows who publishes there.
  expect(wakePlaces(chosen, written, new Set([8]), "a.example", 1000).threads).toEqual([
    { channel: 7, thread: 3, follow: true },
    { channel: 8, thread: 2, follow: true },
  ]);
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
  const ask = () => {
    asked += 1;
    asks.asked(server);
  };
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
