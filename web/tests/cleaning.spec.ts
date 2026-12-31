// Which files are cleaned at once, and for how long (src/cleaning.ts), with
// workers that answer when the test says so.

import { test, expect } from "@playwright/test";
import { Cleanings, secondsFor, type CleanCall } from "../src/shared/cleaning";
import { MOST, Uncleanable } from "../src/shared/hidden";
import { watchConsole } from "./console";

watchConsole();

/// Files of so many bytes given to be cleaned, by name.
function given(sizes: Record<string, number>) {
  const running = new Map<string, string>();
  const cleanings = new Cleanings(({ id, ask }: CleanCall) => (ask ? running.set(ask.name, id) : [...running].forEach(([name, of]) => of === id && running.delete(name))));
  const ends = Object.fromEntries(
    Object.entries(sizes).map(([name, size]) => {
      const { done, stop } = cleanings.clean({ file: { size } as File, name, songs: false });
      return [name, { how: done.then(() => "cleaned", (e: Error) => (e instanceof Uncleanable ? "can't be" : e.message)), stop }];
    }),
  );
  return { ends, now: () => [...running.keys()], answer: (name: string, answer: Parameters<Cleanings["answered"]>[1]) => cleanings.answered(running.get(name)!, answer) };
}

test("files cleaned at once hold hardly more memory than the largest alone, and are three at most", async () => {
  const large = given({ film: MOST, photo: 5, more: MOST - 5, last: 50_000_000 });
  expect(large.now()).toEqual(["film", "photo"]);
  large.answer("film", { file: new File([], "x") });
  expect(await large.ends.film.how).toBe("cleaned");
  expect(large.now()).toEqual(["photo", "more"]);
  // One that waits can be given up, and one that was is no longer in the way.
  large.ends.last.stop();
  large.ends.more.stop();
  expect(large.now()).toEqual(["photo"]);
  large.answer("photo", { failed: "gone from the disk" });
  expect(await large.ends.photo.how).toBe("gone from the disk");
  // A small one isn't held up behind a large one that waits.
  const behind = given({ film: MOST, second: 40_000_000, photo: 3_000_000 });
  expect(behind.now()).toEqual(["film", "photo"]);
  for (const name of ["film", "second", "photo"]) behind.ends[name].stop();
  const small = given({ a: 1, b: 1, c: 1, d: 1 });
  expect(small.now()).toEqual(["a", "b", "c"]);
  small.answer("b", { uncleanable: true });
  expect(await small.ends.b.how).toBe("can't be");
  expect(small.now()).toEqual(["a", "c", "d"]);
  for (const name of small.now()) small.ends[name].stop();
  const over = given({ over: MOST + 1 });
  expect([await over.ends.over.how, over.now()]).toEqual(["can't be", []]);
});

test("a larger file may take longer", () => {
  expect(secondsFor(1000)).toBe(31);
  expect(secondsFor(MOST)).toBeGreaterThan(500);
});
