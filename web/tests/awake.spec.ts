import { expect, test } from "@playwright/test";
import { keepAwake } from "../src/awake";

test("a call's sound goes on after a phone call took it, once the app is back, until the call is over", () => {
  const page = new EventTarget();
  Object.assign(globalThis, { document: page });
  let asked = 0;
  const context = Object.assign(new EventTarget(), {
    state: "running",
    resume: () => (asked++, taken ? Promise.reject(new Error("another app has the sound")) : (is("running"), Promise.resolve())),
  });
  let taken = false;
  const is = (state: string) => {
    context.state = state;
    context.dispatchEvent(new Event("statechange"));
  };
  keepAwake(context as unknown as AudioContext);
  taken = true;
  is("interrupted");
  expect([asked, context.state]).toEqual([1, "interrupted"]);
  taken = false;
  // Safari says nothing as the other call ends.
  page.dispatchEvent(new Event("visibilitychange"));
  expect([asked, context.state]).toEqual([2, "running"]);
  is("closed");
  page.dispatchEvent(new Event("visibilitychange"));
  expect(asked).toBe(2);
});
