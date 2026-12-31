import { expect, test } from "@playwright/test";
import { isStrict, STRICT_CHOICES, strictOf } from "../src/shared/strict";
import { watchConsole } from "./console";

watchConsole();

test("a stricter choice stands from when it was last made, and none stands by itself", () => {
  expect(Object.values(strictOf(undefined))).toEqual(STRICT_CHOICES.map(() => false));
  const list = [
    { choice: "anyKeyChange", addedAt: 5 },
    { choice: "hidePush", addedAt: 5, removedAt: 5 },
    { choice: "vanishing", addedAt: 9, removedAt: 5 },
    // Of a later app.
    { choice: "unheardOf", addedAt: 1 },
  ];
  expect(STRICT_CHOICES.filter((c) => isStrict(list, c))).toEqual(["anyKeyChange", "vanishing"]);
  expect(STRICT_CHOICES.filter((c) => strictOf(list)[c])).toEqual(["anyKeyChange", "vanishing"]);
  expect(Object.keys(strictOf(list))).not.toContain("unheardOf");
});
