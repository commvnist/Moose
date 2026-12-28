// Fails a test whose pages throw an error nothing catches, or show or log
// "Something went wrong", unless the test is listed below as expecting it.
// Each spec calls `watchConsole()` once, at its top level.

import { test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { FIREFOX, saidIn } from "./engine";

/// What a test may see, by its title, each with why.
const EXPECTED: { test: RegExp; seen: RegExp; why: string }[] = [
  {
    test: /^a page whose release is gone is loaded again once/,
    seen: /^shown Something went wrong.*A part of the app didn't load/,
    why: "the page says so once loading it again didn't help",
  },
  {
    test: /says so where its page can't read the engine/,
    seen: /^shown Something went wrong/,
    why: "the test keeps the engine from the page, and the app says so",
  },
  {
    test: /a message that can't be shown is kept/,
    seen: /^logged moose: (an event \(\w+\)|a kept message) couldn't be shown/,
    why: "the test hands the worker a message the page can't show",
  },
  {
    test: /a message received is shown though what follows it goes wrong/,
    seen: /^logged moose: something went wrong with .*mark_entry: not in the stand-in/,
    why: "the stand-in engine has no mark_entry, which is the failure the test needs",
  },
  {
    test: /one thing that can't be shown takes nothing else with it/,
    seen: /^shown Something went wrong here|^logged moose: (a conversation|the members) couldn't be shown/,
    why: "the test hands the page what it can't show",
  },
  {
    test: /every button that says so/,
    seen: /^shown Something went wrong|^logged moose: (the app|the notices|a notice|a dialog) couldn't be shown/,
    why: "the test hands the page what it can't show",
  },
  {
    test: /Try again in a dialog that failed/,
    seen: /^shown Something went wrong here|^logged moose: a dialog couldn't be shown/,
    why: "the test hands the dialog what it can't show",
  },
  {
    test: /a member who can't be shown/,
    seen: /^logged moose: a member couldn't be shown/,
    why: "the test hands the page a member it can't show",
  },
  {
    test: /engine (that )?breaks/,
    seen: /^logged moose: something went wrong with .*(recursive use of an object detected|unreachable)|^shown Something went wrong here/,
    why: "the test breaks the engine on purpose, and the app says so",
  },
  {
    test: /a device locked with a PIN opens only with it/,
    seen: /^uncaught .*This device's lock.* changed in another tab/,
    why: "a second tab finds the lock changed under it, which the test makes happen",
  },
  {
    test: /a request the browser's storage fails is answered in a plain sentence/,
    seen: /^uncaught Error: crashed while writing/,
    why: "the test makes a storage write throw",
  },
  {
    test: /a PIN changed while its proof wasn't kept|a device locked with a PIN opens only with it|a device's lock changes or turns off|a tab that missed a PIN change/,
    seen: /^uncaught Error: crashed (while re-keying|after the lock changed)|^uncaught AbortError: Uncaught exception in event handler|^uncaught .*This device's lock.* changed in another tab/,
    why: "the test crashes a write mid-lock, as a tab closed then would, which aborts its transaction, and a second tab finds the lock changed",
  },
  {
    test: /founds the community with one passkey prompt|makes someone an administrator|who becomes an administrator/,
    seen: /^uncaught .*DeviceUnsupportedError/,
    why: "WebKit built for Linux can't encrypt a call, which LiveKit says; every other browser the app runs in can",
  },
  ...(FIREFOX
    ? [
        {
          test: /holds everything wherever its move stopped|writes and deletes nothing|a request the browser's storage fails/,
          seen: /^uncaught .*(the app ended|crashed while writing|on a closed database)/,
          why: "Firefox reports an error thrown under a lock of navigator.locks as caught by nobody, though what asked for the lock catches it",
        },
        {
          test: /another tab looks while a lock is set/,
          seen: /^uncaught InvalidStateError: .*on a closed database/,
          why: "the same: the second tab opened with the keys before, so it closes what it opened, while its search index waits for its lock",
        },
      ]
    : []),
];

/// What counts: an uncaught error on a page, and "Something went wrong"
/// shown on one or logged by the app.
const SHOWN = "moose-test: shown: ";
const WRONG = /something went wrong|couldn't be shown/i;

// Has the page say in its console when "Something went wrong" appears in
// it, so a page closed before the test ends still tells.
function watchShown() {
  const told = new Set<string>();
  const look = (text: string | null | undefined) => {
    const at = text?.indexOf("Something went wrong") ?? -1;
    if (at < 0) return;
    const line = text!.slice(at, at + 160).replace(/\s+/g, " ");
    if (told.has(line)) return;
    told.add(line);
    console.error(`moose-test: shown: ${line}`);
  };
  new MutationObserver((changes) => {
    for (const change of changes) {
      if (change.type === "characterData") look(change.target.textContent);
      for (const node of change.addedNodes) look(node.textContent);
    }
  }).observe(document, { subtree: true, childList: true, characterData: true });
}

let seen: string[] = [];
let reading: Promise<void>[] = [];

function watchPage(page: Page) {
  page.on("pageerror", (error) => seen.push(`uncaught ${error.stack || `${error.name}: ${error.message}`}`));
  page.on("console", (message) => {
    const text = message.text();
    if (text.startsWith(SHOWN)) seen.push(`shown ${text.slice(SHOWN.length)}`);
    else if (message.type() === "error" && WRONG.test(text)) reading.push(saidIn(message).then((said) => void seen.push(`logged ${said}`)));
  });
}

async function watchContext(context: BrowserContext) {
  const marked = context as BrowserContext & { __watched?: true };
  if (marked.__watched) return;
  marked.__watched = true;
  await context.addInitScript(watchShown);
  context.on("page", watchPage);
  for (const page of context.pages()) watchPage(page);
}

function watchBrowser(browser: Browser) {
  const marked = browser as Browser & { __watched?: true };
  if (marked.__watched) return;
  marked.__watched = true;
  const newContext = browser.newContext.bind(browser);
  browser.newContext = async (...options) => {
    const context = await newContext(...options);
    await watchContext(context);
    // Once a test ran out of time its contexts are gone: that closing one
    // fails must not hide the step it stood at.
    const close = context.close.bind(context);
    context.close = (options) =>
      close(options).catch((error: unknown) => {
        if (test.info().status !== "timedOut") throw error;
      });
    return context;
  };
}

export function watchConsole() {
  test.beforeEach(async ({ browser, context }) => {
    seen = [];
    reading = [];
    watchBrowser(browser);
    await watchContext(context);
  });
  test.afterEach(async ({}, info) => {
    await Promise.all(reading);
    const title = info.titlePath.slice(1).join(" › ");
    const allowed = EXPECTED.filter((e) => e.test.test(title));
    const unexpected = [...new Set(seen)].filter((line) => !allowed.some((e) => e.seen.test(line)));
    seen = [];
    if (unexpected.length > 0 && info.status === "passed") {
      throw new Error(`the app went wrong where nothing expected it:\n${unexpected.map((l) => `  ${l.slice(0, 600)}`).join("\n")}`);
    }
  });
}
