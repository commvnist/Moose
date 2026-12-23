// What the Android app is told of this device's call, so that it keeps
// running for it, and the way back: leaving it from the notification.

import { test, expect } from "@playwright/test";
import type { CallState } from "../src/callState";
import { keepOnPhone } from "../src/phoneCall";
import { watchConsole } from "./console";

watchConsole();

const page = globalThis as unknown as { mooseCall?: unknown; addEventListener?: unknown };

test("the phone hears of a call once for each change, and can leave it", () => {
  const told: string[] = [];
  let changed = () => {};
  let leaves = () => {};
  let left = 0;
  let status: CallState["status"] | null = null;
  page.mooseCall = { state: (how: string) => told.push(how) };
  page.addEventListener = (name: string, listener: () => void) => {
    if (name === "moosecallleave") leaves = listener;
  };
  try {
    keepOnPhone({
      subscribe: (listener) => {
        changed = listener;
        return () => {};
      },
      snapshot: () => ({ call: status && ({ status } as CallState), ended: null, error: null }),
      leave: async () => void left++,
    });
  } finally {
    delete page.mooseCall;
    delete page.addEventListener;
  }
  for (const next of [null, "connecting", "connecting", "connected", "reconnecting", "connected", null, null] as const) {
    status = next;
    changed();
  }
  expect(told).toEqual(["connecting", "connected", "none"]);
  leaves();
  expect(left).toBe(1);
});
