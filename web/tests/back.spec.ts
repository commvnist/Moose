// The page's history against the places shown and the layers over them:
// Back closes the top layer, then returns to the place before.

import { test, expect } from "@playwright/test";
import { watchConsole } from "./console";

watchConsole();

/// A browser's history, as far as back.ts uses it: going is heard later.
function fakeHistory() {
  const entries: unknown[] = [null];
  let at = 0;
  let heard = () => {};
  const settle = () => new Promise((done) => setTimeout(done, 50));
  Object.assign(globalThis, {
    history: {
      get state() {
        return entries[at];
      },
      pushState: (state: unknown) => {
        entries.splice(++at, Infinity, state);
      },
      replaceState: (state: unknown) => {
        entries[at] = state;
      },
      go: (by: number) => {
        at = Math.max(0, at + by);
        setTimeout(heard, 0);
      },
    },
    addEventListener: (_: string, f: () => void) => (heard = f),
  });
  return { go: async (by: number) => (history.go(by), settle()), settle, length: () => entries.length, at: () => at };
}

test("a place opened from a dialog is one step, and back reaches the one before", async () => {
  const browser = fakeHistory();
  const { layer, onStep, showStep } = await import("../src/ui/back");
  let shown = "a";
  onStep((step) => ((shown = step), true));
  showStep("a");
  await browser.settle();

  let open = true;
  let close = layer(() => {
    open = false;
    close();
  });
  await browser.settle();
  expect(browser.at()).toBe(1);

  // The quick switcher picks a place and closes.
  close();
  showStep((shown = "b"));
  await browser.settle();
  expect([browser.at(), browser.length()]).toEqual([1, 2]);

  open = true;
  close = layer(() => {
    open = false;
    close();
  });
  await browser.settle();
  await browser.go(-1);
  expect([open, shown]).toEqual([false, "b"]);
  await browser.go(-1);
  expect(shown).toBe("a");
  await browser.go(1);
  expect(shown).toBe("b");
});
