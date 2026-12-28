// What is said where a channel's encryption breaks.

import { expect, test } from "@playwright/test";
import { brokenWords } from "../src/breaking";
import { watchConsole } from "./console";

watchConsole();

test("how often the encryption broke is said, and what it mostly is", () => {
  const said = brokenWords(4);
  expect(said).toContain("4 times today");
  expect(said).toContain("Mostly it's an app that needs an update");
});
