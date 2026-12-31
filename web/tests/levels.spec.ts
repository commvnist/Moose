import { expect, test } from "@playwright/test";
import { channelPlace, FOR_GOOD, levelIn, nextEnd, type PlaceEntry } from "../src/shared/levels";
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
