// What is typed to show that the recovery key was saved.

import { test, expect } from "@playwright/test";
import { endsAlike } from "../src/savedKey";
import { watchConsole } from "./console";

watchConsole();

test("a recovery key's ending is taken as it is printed, or more of it, and never less", () => {
  const key = "7KQ4-M0XT-91ZD-01R";
  for (const typed of ["01R", "-01R", "01r", " -01r ", "o1r", "OIR", "olr", "D01R", "D-01R", "91ZD-01R", "91zd 01r", key]) expect(endsAlike(typed, key), typed).toBe(true);
  for (const typed of ["", "-", "1R", "R", "01", "02R", "X01R", "91ZD", "7KQ4", `A${key}`]) expect(endsAlike(typed, key), typed).toBe(false);
});
