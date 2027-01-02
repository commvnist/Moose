// Dialogs and settings on the built app, with a stand-in for its worker
// that shows one made-up community.

import { test, expect, type Page } from "@playwright/test";
import type { NewAccess, Channel, LockState, Member, Screen } from "../src/shared/protocol";
import { watchConsole } from "./console";
import { comes, holdClock } from "./quick";
import { readsClipboard, SAFARI, WEBKIT } from "./engine";
import { baseScreen } from "./fake/screen";
import { inDesktopApp } from "./desktopApp";

watchConsole();

const me = "01".repeat(32);

const channel = (id: number, name: string): Channel => ({
  id,
  name,
  topic: "",
  kind: "text",
  forum: false,
  category: null,
  position: id,
  canView: true,
  canSend: true,
  canMentionEveryone: true,
  canAttach: true,
  canManageMessages: true,
  canConnect: true,
  canSpeak: true,
  canVideo: true,
  canShareScreen: true,
  slowmode: 0,
  slowmodeExempt: true,
  slowWait: 0,
  voice: [],
  callStarted: null,
  overwrites: [],
  synced: true,
  viewers: null,
});

const member: Member = {
  id: me,
  identity: me,
  memberKey: false,
  name: "Ada",
  address: "ada@here.example",
  nickname: "",
  owner: true,
  roles: [],
  timeoutUntil: 0,
  online: true,
  joinedAt: 0,
  unverified: false,
  bot: null,
};

// As the worker sends it; only what these screens read.
const screen: Screen = {
  ...baseScreen(),
  host: "here.example",
  servers: [{ host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, home: true, member: true, out: null, confirmed: true, heard: true }],
  view: {
    me,
    member: true,
    removed: false,
    reading: false, hubClears: true, serverAhead: 0, newestSent: 0,
    community: {
      name: "Book club", root: "", namesKey: null, channels: [channel(1, "general"), channel(2, "design")], categories: [], members: [member], roles: [],
      bans: [], invited: [], replicasOnHomes: true, replicaServers: [], verification: "none", automod: [], verifyWait: 0, moderates: true,
      revealingInvites: 0, messageTimer: 0, mayChangeTimer: false, offeredTo: null, permissions: 1,
    },
  },
  ready: [1, 2],
  home: {
    friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: false, devices: [],
    address: "ada@here.example", displayName: "Ada", moved: null, notice: null,
    passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, renewalDue: null, newCode: false,
  },
};

const lock = { pin: null, idle: 0, remote: false } as unknown as LockState;

/// `answers`: what the worker answers to requests besides its first ones.
async function open(page: Page, changed: Partial<Screen> = {}, answers: Record<string, unknown> = {}, heading = "Book club") {
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: true }, lockState: ${JSON.stringify(lock)}, ...${JSON.stringify(answers)} };
        self.asked = [];
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request.op);
          (self.whole ??= []).push(request);
          const reply = (reply) => postMessage({ id, reply });
          if (request.op === "moveCommunity") return void (self.answerMove = reply);
          reply({ ok: true, value: answers[request.op] ?? null });
          if (request.op === "init") postMessage({ type: "screen", change: { set: ${JSON.stringify({ ...screen, ...changed })} } });
        };`,
    }),
  );
  await page.goto("/");
  await expect(page.getByRole("heading", { name: heading })).toBeVisible();
}

test("what a friend is written to by stays in its place once it shows, while the server forgets their request", async ({ page }) => {
  const cora = { identity: "cora", hex: "cc", name: "Cora", address: "cora@here.example" };
  const home = { ...screen.home!, requests: [{ ...cora, id: 1 }] as never };
  await open(page, { home, atHome: true }, {}, "Your friends");
  // The answer to the request waits for the server.
  await page.workers()[0].evaluate(() => {
    const own = self.onmessage!;
    self.onmessage = (e) => (e.data.request.op === "answerRequest" ? void ((self as any).answered = (reply: unknown) => postMessage({ id: e.data.id, reply })) : own.call(self as never, e));
  });
  const show = (home: unknown) => page.workers()[0].evaluate((home) => postMessage({ type: "screen", change: { set: { home } } }), home);
  const answer = (reply: unknown) => page.workers()[0].evaluate((reply) => (self as any).answered(reply), reply);
  const asks = page.getByRole("region", { name: "Friend requests" });
  // One that can't be accepted stands there again.
  await asks.getByRole("button", { name: "Accept" }).click();
  await expect.poll(() => page.workers()[0].evaluate(() => "answered" in self)).toBe(true);
  await answer({ ok: false, message: "Try again." });
  await expect(page.getByText("Try again.")).toBeVisible();
  await expect(asks.getByText("Cora", { exact: true })).toBeVisible();

  await asks.getByRole("button", { name: "Accept" }).click();
  await expect(asks.getByRole("button", { name: "Accept" })).toBeDisabled();
  const friends = [{ ...cora, conversation: "home.example/7", waiting: false }];
  await show({ ...home, friends });
  const write = page.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" });
  const at = (await write.boundingBox())!.y;
  await show({ ...home, friends, requests: [] });
  await answer({ ok: true, value: null });
  await expect(asks).toHaveCount(0);
  expect((await write.boundingBox())!.y).toBe(at);
});

test("every emoji can be chosen once they load, however often they didn't before", async ({ page }) => {
  const code = /\/assets\/emojiData-[\w-]+\.js(\?\d+)?$/;
  await page.route(code, (route) => route.abort());
  await open(page);
  const button = page.getByRole("button", { name: "Add emoji" });
  const picker = page.locator(".emoji-picker");
  for (let i = 0; i < 2; i++) {
    await button.click();
    await expect(picker).toContainText("The other emoji couldn't be loaded.");
    await page.keyboard.press("Escape");
    await expect(picker).toHaveCount(0);
  }
  await page.unroute(code);
  await button.click();
  await expect(picker).toContainText("Faces and hearts");
  await expect(picker).not.toContainText("couldn't be loaded");
});

/// The home of someone with four friend requests, and four sent. The server
/// takes a while over each answer, and the row goes. Answers how many were given.
async function withRequests(page: Page) {
  const person = (n: number, name: string) => ({ id: n, identity: `${n}`, hex: `0${n}`, name, address: `${name}@here.example`, waiting: false });
  const people = [person(1, "Ann"), person(2, "Bea"), person(3, "Cem"), person(4, "Dov")];
  const home = { ...screen.home!, requests: people as never, asked: people.map((p) => ({ ...p, identity: `a${p.id}` })) as never };
  await open(page, { home, atHome: true }, {}, "Your friends");
  await page.workers()[0].evaluate((home) => {
    const at = self as any;
    const own = self.onmessage!;
    at.home = home;
    at.said = [];
    self.onmessage = (e) => {
      const { op, identity } = e.data.request;
      if (op !== "answerRequest" && op !== "cancelRequest") return own.call(self as never, e);
      at.said.push(op);
      setTimeout(() => {
        const list = op === "cancelRequest" ? "asked" : "requests";
        at.home = { ...at.home, [list]: at.home[list].filter((p: any) => (list === "asked" ? p.identity : p.hex) !== identity) };
        postMessage({ type: "screen", change: { set: { home: at.home } } });
        postMessage({ id: e.data.id, reply: { ok: true, value: null } });
      }, 120);
    };
  }, home);
  return () => page.workers()[0].evaluate(() => (self as any).said.length as number);
}

test("a press long after another counts though the page hung in between", async ({ page }) => {
  const said = await withRequests(page);
  const button = page.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Decline" }).first();
  await button.scrollIntoViewIfNeeded();
  const { x, y, width, height } = (await button.boundingBox())!;
  const press = () => page.mouse.click(x + width / 2, y + height / 2);
  const rows = page.getByRole("region", { name: "Friend requests" }).getByRole("listitem");
  await press();
  await expect(rows).toHaveCount(3);
  // The next row was seen, and then no timer of the page's comes for a while.
  await page.waitForTimeout(100);
  await page.evaluate(() => void setTimeout(() => { for (const began = performance.now(); performance.now() - began < 2_500; ); }));
  await page.waitForTimeout(1_500);
  await press();
  await expect.poll(said).toBe(2);
});

/// Has the page hang for `ms` once `there` says that something came, before it is drawn.
const hangsAs = (page: Page, there: string, ms: number) =>
  page.evaluate(([there, ms]) => {
    const came = new Function(`return ${there}`) as () => boolean;
    new MutationObserver((_, seen) => {
      if (!came()) return;
      seen.disconnect();
      for (const began = performance.now(); performance.now() - began < ms; );
    }).observe(document.body, { childList: true, subtree: true, characterData: true });
  }, [there, ms] as const);

test("a press made while the page hung, before the next row could be seen, answers nothing", async ({ page }) => {
  const said = await withRequests(page);
  const button = page.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Decline" }).first();
  await button.scrollIntoViewIfNeeded();
  const { x, y, width, height } = (await button.boundingBox())!;
  const press = () => page.mouse.click(x + width / 2, y + height / 2);
  for (const [hang, after] of [[1_500, 1_000], [3_500, 2_600]] as const) {
    const before = await said();
    const rows = await page.locator('[aria-label="Friend requests"] li').count();
    await hangsAs(page, `document.querySelectorAll('[aria-label="Friend requests"] li').length < ${rows}`, hang);
    await press();
    await page.waitForTimeout(after);
    await press();
    await page.waitForTimeout(200);
    expect(await said(), `hung for ${hang} ms`).toBe(before + 1);
    await page.waitForTimeout(600);
  }
  await press();
  await expect.poll(said).toBe(3);
});

test("a second press where a row was answered doesn't answer the next one, by mouse or by key", async ({ page }) => {
  await page.clock.install();
  const said = await withRequests(page);
  const pass = await holdClock(page);
  for (const [region, name] of [["Sent requests", /^Cancel/], ["Friend requests", "Decline"]] as const) {
    const rows = page.getByRole("region", { name: region }).getByRole("listitem");
    const button = rows.getByRole("button", { name }).first();
    let done = await said();
    let left = await rows.count();
    /// The row that was answered is gone, and `ms` more have passed.
    const later = async (ms: number) => {
      await expect(rows).toHaveCount(--left);
      await pass(ms);
    };
    await button.scrollIntoViewIfNeeded();
    const { x, y, width, height } = (await button.boundingBox())!;
    const press = () => page.mouse.click(x + width / 2, y + height / 2);
    await press();
    await later(400);
    await press();
    await page.waitForTimeout(300);
    expect(await said(), "mouse").toBe(++done);
    // Later it is meant.
    await pass(300);
    await button.focus();
    await page.keyboard.down("Enter");
    await later(400);
    await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");
    await page.keyboard.press("Enter");
    await page.waitForTimeout(300);
    expect(await said(), "key").toBe(++done);
    expect(await page.evaluate(() => document.activeElement!.matches("li, ul"))).toBe(true);
    await pass(300);
    await press();
    await expect.poll(said).toBe(++done);
    await later(200);
    // A screen reader's own press names its button, with no place or another: it counts at once.
    await button.evaluate((b) => b.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 })));
    await expect.poll(said).toBe(++done);
    await expect(button).toHaveCount(0);
  }
});

test("what an invite can be made with isn't offered where the link just being made moves it", async ({ page }) => {
  await open(page, {}, { invites: [], createInvite: "https://here.example/invite#code" });
  // The link waits for the server.
  await page.workers()[0].evaluate(() => {
    const own = self.onmessage!;
    self.onmessage = (e) => (e.data.request.op === "createInvite" ? void ((self as any).made = () => own.call(self as never, e)) : own.call(self as never, e));
  });
  await page.getByRole("button", { name: "Invite people" }).click();
  const dialog = page.getByRole("dialog", { name: "Invite people" });
  await expect(dialog.getByText("Making a link…")).toBeVisible();
  await expect.poll(() => page.workers()[0].evaluate(() => "made" in self)).toBe(true);
  const options = dialog.getByRole("button", { name: "Options" });
  const before = await options.boundingBox({ timeout: 500 }).catch(() => null);
  await page.workers()[0].evaluate(() => (self as any).made());
  await expect(dialog.getByLabel("Community invite link")).toHaveValue("https://here.example/invite#code");
  const after = (await options.boundingBox())!;
  if (before) expect(before.y).toBe(after.y);
  await options.click();
  await expect(dialog.getByRole("button", { name: "Create link" })).toBeVisible();
});

/// A worker that signs in from another device, each step once `answers` it.
const linking = (page: Page) =>
  page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: false } };
        self.held = {};
        self.asked = [];
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request.op);
          if (["linkStart", "linkCode", "linkFinish"].includes(request.op)) return void (self.held[request.op] = (value) => postMessage({ id, reply: { ok: true, value } }));
          postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });
        };`,
    }),
  );

async function answers(page: Page, op: string, value: unknown) {
  const worker = page.workers()[0];
  await expect.poll(() => worker.evaluate((op) => op in (self as any).held, op)).toBe(true);
  await worker.evaluate(([op, value]) => {
    const { held } = self as any;
    const answer = held[op as string];
    delete held[op as string];
    answer(value);
  }, [op, value] as const);
}

test("a press made before the question about the account could be seen, or begun before its buttons work, answers nothing", async ({ page }) => {
  await linking(page);
  await page.goto("/");
  await page.getByRole("button", { name: "Use a signed-in device" }).click();
  const no = page.getByRole("button", { name: "That isn't my account" });
  const answered = () => page.workers()[0].evaluate(() => ((self as any).asked as string[]).filter((op) => op === "linkDecline" || op === "linkUse").length);
  const code = async () => {
    await answers(page, "linkStart", { link: "https://here.example/link#abc", qr: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 37 37"/>' });
    await answers(page, "linkCode", { code: "123456" });
    await expect(page.getByText("123456")).toBeVisible();
    // Longer than the question's buttons wait.
    await page.waitForTimeout(700);
  };
  const asks = () => answers(page, "linkFinish", { address: "ada@here.example" });
  await code();
  await asks();
  const { x, y, width, height } = (await no.boundingBox())!;
  await no.click();
  await expect.poll(answered).toBe(1);

  await code();
  await hangsAs(page, `document.body.textContent.includes("Sign in to it here?")`, 1_500);
  await asks();
  await page.waitForTimeout(700);
  await page.mouse.click(x + width / 2, y + height / 2);
  await page.waitForTimeout(100);
  expect(await answered(), "while it hung").toBe(1);
  await no.click();
  await expect.poll(answered).toBe(2);

  await code();
  await page.mouse.move(x + width / 2, y + height / 2);
  await asks();
  await expect(no).toBeVisible();
  await page.mouse.down();
  await expect(no).toBeEnabled();
  await page.mouse.up();
  await page.waitForTimeout(100);
  expect(await answered(), "held down").toBe(2);
  await no.click();
  await expect.poll(answered).toBe(3);
});

test("Back stays where it is as a link to sign in with is made, and nothing else comes to stand there", async ({ page }) => {
  await linking(page);
  await page.clock.install();
  await page.goto("/");
  await page.getByRole("button", { name: "Use a signed-in device" }).click();
  await expect(page.getByText("Making a link…")).toBeVisible();
  const back = page.getByRole("button", { name: "Back", exact: true });
  const before = (await back.boundingBox())!;
  const answer = async (op: string, value: unknown) => {
    await expect.poll(() => page.workers()[0].evaluate((op) => op in (self as any).held, op)).toBe(true);
    await page.workers()[0].evaluate(([op, value]) => (self as any).held[op as string](value), [op, value] as const);
  };
  /// The button or field at the middle of where Back was.
  const there = (at: typeof before) =>
    page.evaluate(([x, y]) => document.elementFromPoint(x, y)?.closest("button, a, input")?.textContent ?? null, [at.x + at.width / 2, at.y + at.height / 2] as const);
  await answer("linkStart", { link: "https://here.example/link#abc", qr: '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 37 37"/>' });
  await expect(page.getByLabel("Link to open on your signed-in device")).toHaveValue("https://here.example/link#abc");
  await expect(page.getByText("Waiting for your other device…")).toBeVisible();
  const shown = (await back.boundingBox())!;
  expect(shown).toEqual(before);
  await answer("linkCode", { code: "123456" });
  await expect(page.getByText("123456")).toBeVisible();
  expect([null, "Back"]).toContain(await there(shown));
  // Where the question about the account comes under a press meant for it, that answers nothing.
  const coded = (await back.boundingBox())!;
  const pass = await holdClock(page);
  await answer("linkFinish", { address: "ada@here.example" });
  const no = page.getByRole("button", { name: "That isn't my account" });
  await expect(no).toBeVisible();
  await pass(400);
  await no.evaluate((b) => (b as HTMLButtonElement).click());
  await page.mouse.click(coded.x + coded.width / 2, coded.y + coded.height / 2);
  await page.getByRole("button", { name: "Sign in", exact: true }).evaluate((b) => (b as HTMLButtonElement).click());
  const asked = () => page.workers()[0].evaluate(() => (self as any).asked as string[]);
  expect((await asked()).filter((op) => op === "linkDecline" || op === "linkUse")).toEqual([]);
  await comes(pass, () => no.isEnabled());
  await no.click();
  await expect.poll(asked).toContain("linkDecline");
});

test("in a tab copied without its history, going back still closes a dialog", async ({ page }) => {
  await page.addInitScript(() => history.replaceState({ layers: 40 }, ""));
  await open(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect.poll(() => page.evaluate(() => (history.state as { layers: number }).layers)).toBe(1);
  await page.evaluate(() => history.back());
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible();
});

test("beside a long name, how much is unread in a conversation shows whole", async ({ page }) => {
  const tab = { key: "a", name: "The one about the long and winding road", kind: "group" as const, replaced: false, unread: true, count: 250, mentions: 0, muted: false, heard: false, call: null, other: null };
  const conversations = [tab, { ...tab, key: "b", muted: true }, { ...tab, key: "c", replaced: true }];
  await open(page, { atHome: true, view: null, home: { ...screen.home!, conversations } }, {}, "Home");
  const marks = page.getByRole("navigation", { name: "Conversations" }).locator(".count, .muted-mark, .fine");
  await expect(marks).toHaveCount(5);
  expect(await marks.evaluateAll((all) => all.filter((e) => e.scrollWidth > e.clientWidth).map((e) => e.textContent))).toEqual([]);
});

test("a dialog is ready to type in, stays when the window narrows, and gives focus back", async ({ page }) => {
  await open(page);
  const dialog = page.locator("dialog[open]");
  for (const name of ["Create channel", "Create category", "Add a server", "Search messages"]) {
    await page.setViewportSize({ width: 1280, height: 800 });
    const opener = page.getByRole("button", { name, exact: true });
    await opener.click();
    await page.keyboard.type("ink");
    await expect(page.locator("dialog[open] input:focus"), `${name}: what is typed lands in it`).toHaveValue("ink");
    // The pane it was opened from is hidden at this width.
    await page.setViewportSize({ width: 500, height: 800 });
    await expect(dialog, `${name}: still there in a narrow window`).toBeVisible();
    await page.setViewportSize({ width: 1280, height: 800 });
    // A search field with words in it takes the first Escape to clear them.
    await dialog.locator("input:focus").fill("");
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(opener, `${name}: focus is back where it was`).toBeFocused();
  }
});

test("settings keep their size at every section, and ask before losing what was typed", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Settings" });
  const list = dialog.getByRole("navigation", { name: "Settings" });
  await page.waitForTimeout(400); // its opening animation
  const box = await dialog.boundingBox();
  await dialog.getByLabel("About you").fill("On a train");
  const sections = await list.getByRole("button").all();
  expect(sections.length).toBeGreaterThan(5);
  for (const section of sections) {
    await section.click();
    expect(await dialog.boundingBox()).toEqual(box);
  }
  await page.keyboard.press("Escape");
  const question = page.getByRole("alertdialog", { name: "Close without saving?" });
  await expect(question.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.keyboard.press("Enter");
  await list.getByRole("button", { name: "Profile" }).click();
  await expect(dialog.getByLabel("About you")).toHaveValue("On a train");
});

test("the app can load itself again as a dialog closes", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Add a server", exact: true }).click();
  // The dialog's entry in the history is there to be taken out.
  await expect.poll(() => page.evaluate(() => history.state?.layers)).toBe(1);
  const loaded = page.waitForEvent("load", { timeout: 10_000 });
  await page.evaluate(() => {
    document.querySelector<HTMLElement>("dialog[open] button.close")!.click();
    location.reload();
  });
  await loaded;
});

test("of the notices about saved lists, the chat has one over it at a time, a warning first", async ({ page }) => {
  const home = { ...screen.home!, listsFrom: 1_700_000_000_000 };
  await open(page, { home, warning: "Your server gave this device an older copy.", warningEnds: true });
  await expect(page.getByRole("region", { name: "Warning" })).toBeVisible();
  await expect(page.getByRole("region", { name: "Your saved lists" })).toHaveCount(0);
  await open(page, { home });
  await expect(page.getByRole("region", { name: "Your saved lists" })).toBeVisible();
});

test("after a move, a device that was locked is offered its lock again", async ({ page }) => {
  await open(page, { home: { ...screen.home!, lockLeft: true } });
  const notice = page.getByRole("region", { name: "This device isn't locked" });
  await expect(notice).toContainText("didn't come along");
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 800 });
    await notice.screenshot({ path: `test-results/lock-left-${width}.png` });
  }
  await page.setViewportSize({ width: 1280, height: 800 });
  await notice.getByRole("button", { name: "Lock this device…" }).click();
  await expect(page.getByRole("dialog", { name: "Settings" }).getByRole("button", { name: "Privacy and security" })).toHaveAttribute("aria-current", /.+/);
});

test("what a browser that deletes unvisited data says of it comes after what can be done with, before tips, and first a day later where nobody saw it", async ({ browser }) => {
  const context = await browser.newContext({ userAgent: SAFARI });
  const page = await context.newPage();
  await page.addInitScript(() => Object.defineProperty(Notification, "permission", { get: () => "default" }));
  const shown = page.locator(".banner");
  const next = async (name: string, answer: string) => {
    await expect(shown).toHaveAttribute("aria-label", name);
    await shown.getByRole("button", { name: answer }).click();
  };
  // A key to save, a name to sign in with and a lock to set, and a tip.
  const asks: Partial<Screen> = {
    ...{ recoveryState: "plain", wrote: true },
    ...{ renamed: { from: "ada", address: "ada1234@here.example", moved: false }, notify: { on: false } },
    home: { ...screen.home!, lockLeft: true },
  } as never;
  const here = "This device's data";
  await open(page, asks);
  await expect(shown).toHaveAttribute("aria-label", "The name you sign in with");
  // Left as it is that day, and so never seen.
  await page.clock.setSystemTime(Date.now() + 2 * 86_400_000);
  await open(page, asks);
  await expect(shown).toHaveAttribute("aria-label", here);
  await expect(shown).toContainText("after 7 days without a visit");
  await expect.poll(() => page.evaluate(() => localStorage.getItem("moose.forgetsTold"))).toContain('"seen":true');
  // Seen once, it waits for the others.
  await open(page, asks);
  await expect(shown).toHaveAttribute("aria-label", "The name you sign in with");
  await open(page, { ...asks, renamed: null });
  await next("Recovery key", "Later");
  await expect(shown).toHaveAttribute("aria-label", "This device isn't locked");
  await open(page, { ...asks, renamed: null, home: screen.home });
  await next(here, "Later");
  await expect(shown).toHaveAttribute("aria-label", "Notifications");
  // Back before 7 days are over.
  await page.clock.setSystemTime(Date.now() + 8 * 86_400_000 - 3_600_000);
  await open(page, { ...asks, renamed: null, recoveryState: "held", home: screen.home });
  await expect(shown).toHaveAttribute("aria-label", here);
  await context.close();
});

test("what copies of a community bring about is said before they are kept, and nothing is asked for until then", async ({ page }) => {
  const copies = { hub: "here.example", network: ["other.example"], named: [], revealing: 0, moveTo: [] };
  await open(page, { copies });
  const asked = () => page.workers()[0].evaluate(() => (self as any).asked.filter((op: string) => op === "setCommunityCopies").length);
  await page.getByRole("button", { name: "Community settings" }).click();
  const its = page.getByRole("region", { name: "Copies on other servers" });
  await expect(its).toContainText("If here.example can't be reached for 15 minutes, the community moves to one of them.");
  for (const width of [390, 1280]) {
    await page.setViewportSize({ width, height: 800 });
    // On a phone the sections come first.
    if (width === 390) await page.locator("dialog[open] nav").getByText("Overview", { exact: true }).click();
    await its.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `test-results/copies-${width}.png` });
  }
  expect(await asked()).toBe(0);
  await its.getByRole("button", { name: "Keep copies on here.example's network" }).click();
  await expect.poll(asked).toBe(1);
});

test("the settings say how each copy of a community is, and another server can still be added", async ({ page }) => {
  const copies = { hub: "here.example", network: ["third.example"], named: ["one.example", "two.example"], revealing: 0, moveTo: ["one.example"] };
  await open(page, { copies }, { copyStates: { "one.example": "ready", "two.example": "none" } });
  await page.getByRole("button", { name: "Community settings" }).click();
  const its = page.getByRole("region", { name: "Copies on other servers" });
  await expect(its).toContainText("one.example has its copy.");
  await expect(its).toContainText("two.example has no copy yet.");
  await expect(its.getByRole("button", { name: "Stop keeping copies" })).toBeVisible();
  await expect(its.getByRole("button", { name: "Keep copies on here.example's network" })).toBeVisible();
  for (const width of [390, 1280]) {
    await page.setViewportSize({ width, height: 800 });
    // On a phone the sections come first.
    if (width === 390) await page.locator("dialog[open] nav").getByText("Overview", { exact: true }).click();
    await its.scrollIntoViewIfNeeded();
    await page.screenshot({ path: `test-results/copies-kept-${width}.png` });
  }
});

test("a community that moved says that bots stay behind", async ({ page }) => {
  await open(page, { moved: true }, { linkTo: { link: "https://here.example/" } });
  await page.getByRole("button", { name: "Community settings" }).click();
  await page.locator("dialog[open] nav").getByText("Bots", { exact: true }).click();
  await expect(page.getByText("This community has moved. Its bots stayed behind and don't work any more.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Add bot…" })).toHaveCount(0);
});

test("a move that fails is told to whoever asked, with its settings closed or open", async ({ page }) => {
  const copies = { hub: "here.example", network: [], named: ["there.example"], revealing: 0, moveTo: ["there.example"] };
  await open(page, { copies });
  const answer = (message: string) =>
    page.workers()[0].evaluate((m) => (self as any).answerMove({ ok: false, message: m }), message);
  const settings = () => page.getByRole("button", { name: "Community settings" }).click();
  await settings();
  await page.getByRole("button", { name: "Move this community to there.example" }).click();
  await expect(page.getByText("Moving Book club to there.example…")).toBeVisible();
  await page.keyboard.press("Escape");
  await answer("This community didn't move. Why.");
  const said = page.getByText("Book club: This community didn't move. Why.");
  await expect(said).toBeVisible();
  const foot = (box: { y: number; height: number } | null) => box!.y + box!.height;
  const clear = async () => (await page.locator(".composer").boundingBox())!.y - foot(await said.boundingBox());
  await expect.poll(clear, "it stands clear above the composer").toBeGreaterThan(0);
  await settings();
  await expect(page.getByRole("alert")).toHaveText("This community didn't move. Why.");
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByText("Moving Book club to there.example…")).toBeVisible();
});

test("the account goes to another server only once the person agrees to what its operator gets", async ({ page, context }) => {
  const there = { ...screen.servers[0], host: "there.example", name: "Chess club", home: false };
  await context.route("http://there.example/**", (route) =>
    route.fulfill({ contentType: "text/html", body: `<script>opener.postMessage({ type: "moose-move-ready" }, "*")</script>` }),
  );
  await open(page, { servers: [...screen.servers, there] }, { mayMove: true, canTellHome: true, moveAllow: true, linkTo: { link: "http://there.example/move", needsDoor: false } });
  const handedOver = () => page.workers()[0].evaluate(() => (self as any).asked.filter((op: string) => op === "moveHandover").length);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Account" }).click();
  await page.getByRole("button", { name: "Move home…" }).click();
  const choose = page.getByRole("dialog", { name: "Move home" }).getByRole("button", { name: "Make this my home" }).last();
  const question = page.getByRole("dialog", { name: "Make there.example your home?" });
  await choose.click();
  await expect(question).toContainText("The people who run it could then act as you");
  await question.getByRole("button", { name: "Cancel" }).click();
  await expect(question).toHaveCount(0);
  expect([context.pages().length, await handedOver()]).toEqual([1, 0]);
  await choose.click();
  await expect(question.getByRole("button", { name: "Hand over my account" })).toHaveCount(0);
  await question.getByLabel("Your password").fill("correct horse battery");
  await question.getByRole("button", { name: "Next" }).click();
  await question.getByRole("button", { name: "Hand over my account" }).click();
  await expect.poll(handedOver).toBe(1);
  expect(context.pages().map((p) => new URL(p.url()).origin)).toContain("http://there.example");
});

test("a page that offers an account to move here is named, and nothing is taken before the person agrees", async ({ page, context, baseURL }) => {
  await context.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: false }, moveTake: { address: "ada@old.example", from: "http://old.example" } };
        self.asked = [];
        onmessage = ({ data: { id, request } }) => {
          self.asked.push([request.op, request.from]);
          if (request.op === "passwordRegister") return (() => {
            const [name, message, code] = [
              [null, "No room here."],
              ["ada1111", "No answer. Try again in a moment.", "MAYBE_MADE"],
              ["ada2222", "No answer.", "MAYBE_MADE"],
              [null, "You already have an account here. Sign in to it instead."],
              [null, "You already have an account here. Sign in to it instead."],
            ][self.asked.filter(([op]) => op === "passwordRegister").length - 1];
            self.answersNow = () => answers;
            if (name) postMessage({ type: "making" });
            if (name) answers.moveTries = [{ id: name, name, by: "password", at: Date.now() }, ...(answers.moveTries ?? [])];
            postMessage({ id, reply: { ok: false, message, code } });
          })();
          // As the worker, which keeps that the server said so.
          if (request.op === "moveTries" && request.has && !answers.moveTries.length) answers.moveTries = [{ id: "x", name: request.has, by: "unknown", at: Date.now() }];
          postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });
        };`,
    }),
  );
  // The Android app's window (MoveWindow.java) is told while the account is being made.
  await context.addInitScript(() => {
    const said: string[] = [];
    Object.assign(globalThis, { appHeard: said, mooseMoving: { postMessage: (word: string) => void (word === "used" || said.push(word)) } });
  });
  await context.route("http://old.example/**", (route) =>
    route.fulfill({
      contentType: "text/html",
      body: `<button onclick="const to = window.open('${baseURL}/move'); onmessage = () => to.postMessage({ type: 'moose-move' }, '*', [new MessageChannel().port2])">go</button>`,
    }),
  );
  await page.goto("http://old.example/");
  const [here] = await Promise.all([context.waitForEvent("page"), page.getByRole("button", { name: "go" }).click()]);
  const taken = () => here.workers()[0].evaluate(() => (self as any).asked.filter(([op]: string[]) => op === "moveTake"));
  await expect(here.getByText("http://old.example")).toBeVisible();
  expect(await taken()).toEqual([]);
  await here.getByRole("button", { name: "Move it here" }).click();
  await expect(here.getByText("ada@old.example moves here")).toBeVisible();
  expect(await taken()).toEqual([["moveTake", "http://old.example"]]);
  const appHeard = () => here.evaluate(() => (globalThis as unknown as { appHeard: string[] }).appHeard);
  await here.getByLabel("Choose a password").fill("correct horse battery staple");
  // The app hears from the start that nothing is unclear.
  await expect.poll(appHeard).toEqual(["failed"]);
  await here.getByRole("button", { name: "Move here" }).click();
  await expect(here.getByRole("alert")).toContainText("No room here.");
  expect(await appHeard()).toEqual(["failed", "failed"]);
  await expect(here.getByRole("alert")).not.toContainText("all the same");
  await here.getByRole("button", { name: "Move here" }).click();
  await expect(here.getByRole("alert")).toContainText("No answer. Try again in a moment. Your account may have been made here all the same. If you then hear");
  expect(await appHeard()).toEqual(["failed", "failed", "making", "unsure"]);
  // The name was taken: the one asked for shows, and is the one said.
  await expect(here.getByLabel("You'll sign in as")).toHaveValue("ada1111");
  await expect(here.getByRole("alert")).toContainText("as ada1111, with the password you chose when no answer came.");
  // Another password, and no answer again: either try may have made it.
  await here.getByLabel("Choose a password").fill("another horse battery staple");
  await here.getByRole("button", { name: "Move here" }).click();
  await expect(here.getByRole("alert")).toContainText("as ada2222, with the password you chose when no answer came. If that isn't accepted, sign in as ada1111, with the password you chose when no answer came.");
  await here.getByLabel("Choose a password").fill("a third horse battery staple");
  await here.getByRole("button", { name: "Move here" }).click();
  await expect(here.getByRole("alert")).toContainText("Your account was made here, though no answer came.");
  await expect(here.getByRole("alert")).toContainText("as ada2222, with the password you chose when no answer came.");
  expect((await appHeard()).at(-1)).toBe("unsure");
  // Told no more of them, the page can only say how it may be called.
  await here.workers()[0].evaluate(() => ((self as any).answersNow().moveTries = []));
  await here.getByRole("button", { name: "Move here" }).click();
  await expect(here.getByRole("alert")).toContainText("You already have an account here. Now close this window and sign in at localhost. If you had an account here before, use the name and password it had. If you tried this move before, its name is ada, or ada with a number after it.");
  expect((await appHeard()).at(-1)).toBe("unsure");
});

test("a locked device locks again under the Android app's window for a move, once nothing is done in either", async ({ page, context }) => {
  const there = { ...screen.servers[0], host: "there.example", name: "Chess club", home: false };
  await context.route("http://there.example/**", (route) => route.fulfill({ contentType: "text/html", body: "" }));
  await context.addInitScript(() => {
    const mooseMove = {
      onmessage: null as ((event: { data: string }) => void) | null,
      postMessage: (said: string) => void (said.startsWith("open ") && setTimeout(() => mooseMove.onmessage?.({ data: "ready" }))),
    };
    Object.assign(globalThis, { mooseMove });
  });
  await page.clock.install();
  await open(page, { servers: [...screen.servers, there] }, { mayMove: true, canTellHome: true, moveAllow: true, linkTo: { link: "http://there.example/move", needsDoor: false }, lockState: { ...lock, asks: true, idle: 5 } });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Account" }).click();
  await page.getByRole("button", { name: "Move home…" }).click();
  await page.getByRole("dialog", { name: "Move home" }).getByRole("button", { name: "Make this my home" }).last().click();
  const opened = context.waitForEvent("page");
  const question = page.getByRole("dialog", { name: "Make there.example your home?" });
  await question.getByLabel("Your password").fill("correct horse battery");
  await question.getByRole("button", { name: "Next" }).click();
  await question.getByRole("button", { name: "Hand over my account" }).click();
  await page.clock.runFor(100);
  await opened;
  const dialog = page.getByRole("dialog", { name: "Move home" });
  await page.clock.runFor(4 * 60_000);
  await page.evaluate(() => (globalThis as any).mooseMove.onmessage({ data: "used" }));
  await page.clock.runFor(4 * 60_000);
  await expect(dialog).toBeVisible();
  const again = page.waitForEvent("load");
  await page.clock.runFor(2 * 60_000);
  await again;
});

/// Keeps tries to move here on this device, as the worker does (moveTries.ts):
/// each its name, what signs in, and how many days ago it was.
const keepTries = (page: Page, tries: [string, "password" | "unknown", number][]) =>
  page.evaluate(
    (tries) =>
      new Promise<void>((done, failed) => {
        const opening = indexedDB.open("moose-move-tries", 1);
        opening.onupgradeneeded = () => void opening.result.createObjectStore("tries", { keyPath: "id" });
        opening.onerror = () => failed(opening.error);
        opening.onsuccess = () => {
          const tx = opening.result.transaction("tries", "readwrite");
          for (const [name, by, days] of tries) tx.objectStore("tries").put({ id: crypto.randomUUID(), of: "someone", name, by, at: Date.now() - days * 86_400_000 });
          tx.oncomplete = () => (opening.result.close(), done());
        };
      }),
    tries,
  );
const triesKept = (page: Page) => page.evaluate(async () => (await indexedDB.databases()).some((d) => d.name === "moose-move-tries"));

test("the sign-in page says that a move here may have made the account, until told not to or for 30 days", async ({ page }) => {
  await page.goto("/");
  const told = page.getByText("The account you were moving here may have been made", { exact: false });
  const form = page.getByRole("heading", { name: "Already have an account here?" });
  await expect(form).toBeVisible({ timeout: 30_000 });
  await expect(told).toHaveCount(0);
  // Looking makes nothing.
  expect(await triesKept(page)).toBe(false);

  await keepTries(page, [["ada1111", "password", 3], ["ada1111", "password", 2], ["ada2222", "password", 1], ["ada", "password", 31]]);
  await page.reload();
  await expect(told).toContainText("as ada2222, with the password you chose when no answer came. If that isn't accepted, sign in as ada1111, with one of the passwords you chose when no answer came.");
  await expect(told).toContainText("say that you did");
  await expect(told).not.toContainText("as ada,");
  await page.getByRole("button", { name: "Don't show again" }).click();
  await expect(told).toHaveCount(0);
  await expect.poll(() => triesKept(page)).toBe(false);
  await page.reload();
  await expect(form).toBeVisible({ timeout: 30_000 });
  await expect(told).toHaveCount(0);

  // Where the server said so, and nothing here says how that came.
  await keepTries(page, [["ada", "unknown", 1]]);
  await page.reload();
  await expect(page.getByText("The server said that you already have an account here.", { exact: false })).toContainText(
    "If you had an account here before, use the name and password it had. If you tried this move before, its name is ada, or ada with a number after it.",
  );
});

test("a device signed out, removed or erased leaves no setting and no push subscription in its browser", async ({ page }) => {
  let ended = 0;
  await page.exposeFunction("pushEnded", () => void ended++);
  await page.addInitScript(() => {
    const subscription = { unsubscribe: () => (globalThis as any).pushEnded() };
    navigator.serviceWorker.getRegistration = async () =>
      ({ pushManager: { getSubscription: async () => subscription } }) as unknown as ServiceWorkerRegistration;
  });
  const keep = async () => {
    await page.evaluate(() => localStorage.setItem("moose.callVolumes", '{"ana":0.5}'));
    await keepTries(page, [["ada", "password", 0]]);
  };
  const gone = async (way: string) => {
    await expect.poll(() => ended, `${way}: the subscription`).toBe(1);
    // Read again where the page loads itself meanwhile.
    const kept = () => page.evaluate(() => localStorage.getItem("moose.callVolumes")).catch(() => "loading");
    await expect.poll(kept, `${way}: the settings`).toBeNull();
    await expect.poll(() => triesKept(page).catch(() => true), `${way}: the tries to move here`).toBe(false);
    ended = 0;
  };

  await open(page);
  await keep();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Account" }).click();
  await page.getByRole("button", { name: "Sign out of this device…" }).first().click();
  await page.getByRole("dialog", { name: "Sign out of this device?" }).getByRole("button", { name: "Sign out", exact: true }).click();
  await gone("signed out");

  await open(page);
  await keep();
  await page.workers()[0].evaluate(() => postMessage({ type: "removed", keysChanged: false }));
  await expect(page.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible();
  await gone("removed");

  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { locked: { pin: { digits: true } } }, hasAccount: true };
        onmessage = ({ data: { id, request } }) => postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });`,
    }),
  );
  await page.goto("/");
  await keep();
  await page.getByRole("button", { name: "Forgot your PIN?" }).click();
  await page.getByLabel("Your name here").fill("ada");
  await page.getByRole("button", { name: "Look for my account" }).click();
  await page.getByRole("button", { name: "Erase and sign in again" }).click();
  await gone("erased");
});

test("a device that was shut out says what is left of a copy of what was damaged, and claims nothing it doesn't know", async ({ page }) => {
  for (const keysChanged of [false, true]) {
    for (const copy of [false, true]) {
      await open(page);
      await page.workers()[0].evaluate((said) => postMessage({ type: "removed", ...said }), { keysChanged, copy });
      await expect(page.getByText("sign in", { exact: false }).first()).toBeVisible();
      await expect(page.getByText("A copy Moose made of what was stored here may still be on this device. To be sure, quit Moose and delete the folder “Mended” where it keeps its data.")).toHaveCount(copy ? 1 : 0);
      await expect(page.getByText(/Nothing of your account is kept on it now|and any copy Moose kept/)).toHaveCount(copy ? 0 : 1);
    }
  }
});

test("a device that was shut out says that what is stored here isn't deleted yet, until it is", async ({ page }) => {
  for (const [keysChanged, copy] of [[false, false], [true, false], [false, true], [true, true]]) {
    await open(page);
    const says = (said: object) => page.workers()[0].evaluate((said) => postMessage(said), said);
    await says({ type: "leaving", says: "It couldn't be deleted yet.", stay: true });
    await says({ type: "removed", copy, keysChanged });
    await expect(page.getByRole("status").getByText("It couldn't be deleted yet.")).toBeVisible();
    await expect(page.getByText(/is to be deleted/)).toBeVisible();
    await expect(page.getByText(/Nothing of your account is kept on it now|stored here is deleted/)).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeDisabled();
    // To quit the app for the copy is said once the page need not stay for the rest.
    await expect(page.getByText("quit Moose", { exact: false })).toHaveCount(0);
    await says({ type: "leaving", says: null });
    await expect(page.getByText("quit Moose", { exact: false })).toHaveCount(copy ? 1 : 0);
    await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeEnabled();
    await expect(page.getByText(/Nothing of your account is kept on it now|stored here is deleted/)).toBeVisible();
    await expect(page.getByRole("status").getByText("What was stored on this device is deleted now.")).toBeVisible();
  }
});

test("signing out that couldn't delete what is stored here says so, and ends by itself once that is done", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Account" }).click();
  const loads: string[] = [];
  page.on("load", () => loads.push(page.url()));
  await page.workers()[0].evaluate(() => {
    const own = self.onmessage!;
    self.onmessage = (e) => {
      if (e.data.request.op !== "signOutHere") return own.call(self as never, e);
      postMessage({ type: "leaving", says: "It couldn't be deleted yet.", stay: true });
      postMessage({ id: e.data.id, reply: { ok: false, message: "It couldn't be deleted yet.", code: "UNDELETED" } });
    };
  });
  await page.getByRole("button", { name: "Sign out of this device…" }).first().click();
  await page.getByRole("dialog", { name: "Sign out of this device?" }).getByRole("button", { name: "Sign out", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "You're signed out" }).getByRole("status")).toHaveText("It couldn't be deleted yet.");
  // Closed, the app would no longer go on with it.
  await page.keyboard.press("Escape");
  await page.waitForTimeout(500);
  expect(loads).toEqual([]);
  await expect(page.getByRole("dialog", { name: "You're signed out" })).toBeVisible();
  await expect(page.getByRole("dialog", { name: "You're signed out" }).getByRole("button")).toHaveCount(0);
  await page.workers()[0].evaluate(() => postMessage({ type: "leaving", says: null }));
  await expect.poll(() => loads.length).toBe(1);
});

for (const { op, init, asks, noted, known } of [
  // After the last the next start says where the app's copy is.
  { op: "eraseDevice", init: { ok: true, value: { locked: { pin: { digits: true } } } }, asks: ["Forgot your PIN?", "Look for my account", "Erase and sign in again"], noted: null, known: true },
  // A server set up anew doesn't have it: nobody is shut out by that.
  { op: "eraseDevice", init: { ok: true, value: { locked: { pin: { digits: true } } } }, asks: ["Forgot your PIN?", "Look for my account", "Erase it all the same…", "Erase it for good"], noted: null, known: false },
  // Nor by one that is gone and can't be asked.
  { op: "eraseDevice", init: { ok: true, value: { locked: { pin: { digits: true } } } }, asks: ["Forgot your PIN?", "Look for my account", "Erase it all the same…", "Keep it", "Erase it all the same…", "Erase it for good"], noted: null, known: null },
  { op: "eraseDamaged", init: { ok: false, message: "It is damaged.", code: "UNREAD" }, asks: ["Sign in again instead…", "Delete it and sign in again"], noted: "damaged", known: true },
])
  test(`where ${op}${known ? "" : known === null ? " while the server can't be asked" : " of an account the server doesn't have"} can't delete what is stored here yet the page says so, stays, and goes on by itself`, async ({ page }) => {
    await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
      route.fulfill({
        contentType: "text/javascript",
        body: `const init = ${JSON.stringify(init)};
          onmessage = ({ data: { id, request } }) => {
            if (request.op === "init") return postMessage({ id, reply: init });
            if (request.op === "hasAccount" && ${known} === null) return postMessage({ id, reply: { ok: false, message: "It can't be reached." } });
            if (request.op !== "${op}") return postMessage({ id, reply: { ok: true, value: request.op === "hasAccount" && ${known} ? "ada" : null } });
            postMessage({ type: "leaving", says: "It couldn't be deleted yet.", stay: true });
            postMessage({ id, reply: { ok: false, message: "It couldn't be deleted yet.", code: "UNDELETED" } });
          };`,
      }),
    );
    await page.addInitScript(() => void (sessionStorage.getItem("noted") ?? (sessionStorage.setItem("noted", "1"), localStorage.setItem("moose.hadAccount", "1"))));
    await page.goto("/");
    for (const name of asks) {
      if (name === "Look for my account") await page.getByLabel("Your name here").fill("ada");
      if (name === "Erase it for good") await expect(page.getByText("it is gone for good")).toBeVisible();
      if (name === "Erase it for good" && known === null) await expect(page.getByText("Whether your server has your account couldn't be checked.")).toBeVisible();
      // There, and empty, before anything is said in it.
      await expect(page.locator("p[role=status]")).toHaveText("");
      await page.getByRole("button", { name }).click();
      if (name === "Keep it") await expect(page.getByRole("button", { name: "Erase it all the same…" })).toBeFocused();
    }
    await expect(page.locator("p[role=status]")).toHaveText("It couldn't be deleted yet.");
    await expect(page.getByRole("alert").filter({ hasNotText: "Your server has no account named ada." })).toHaveCount(0);
    if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/${op}-${known}-waits.png` });
    expect(await page.evaluate(() => localStorage.getItem("moose.hadAccount"))).toBe(noted);
    await Promise.all([page.waitForEvent("load"), page.workers()[0].evaluate(() => postMessage({ type: "leaving", says: null }))]);
  });

test("a settings page's fields count as saved but while something in them is changed", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Profile" }).click();
  const about = page.getByLabel("About you");
  const kept = () => about.evaluate((field) => !!field.closest("[data-kept]"));
  expect(await kept()).toBe(true);
  await about.fill("Reads a lot");
  await expect.poll(kept).toBe(false);
  await page.getByRole("button", { name: "Undo changes" }).click();
  await expect.poll(kept).toBe(true);
});

// Made in this year and deleted in the next, whenever this runs: a date is said
// with its year only where that is another one.
const YEAR = new Date().getFullYear();
const COPY = { kept: "/home/ada/Mended", made: Date.UTC(YEAR, 11, 20, 12), until: Date.UTC(YEAR + 1, 0, 19, 12) };
const DELETED = `It is deleted after Jan 19, ${YEAR + 1}.`;
/// `open` in the desktop app, which keeps a copy of what was damaged. `asked`:
/// what it and the worker were asked, in order. `says`: what it answers of the
/// copy, one after the other, the last from then on.
async function openWithCopy(page: Page, answers: Record<string, unknown> = {}, says: object[] = [COPY]) {
  await inDesktopApp(page, () => {
    let is = true;
    return {
      mend: async (when) => {
        const { asked, says } = globalThis as any;
        if (when === "drop") asked.push("drop"), (is = false);
        return { mended: 0, ...(when === "kept" && is && (says.length > 1 ? says.shift() : says[0])) };
      },
    };
  });
  await page.addInitScript((says) => {
    const g = globalThis as any;
    Object.assign(g, { asked: [], says });
    const { Worker } = globalThis;
    globalThis.Worker = class extends Worker {
      postMessage(message: any, ...more: any[]) {
        if (["lockSet", "systemSet", "lockCheck"].includes(message?.request?.op)) g.asked.push(message.request.op);
        (super.postMessage as any)(message, ...more);
      }
    };
  }, says);
  await open(page, {}, answers);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Privacy and security" }).click();
  return () => page.evaluate(() => (globalThis as any).asked as string[]);
}
const COPY_OPEN = "What you set here doesn't protect that copy: it opens as this device did then.";
const kept = (more: Partial<LockState>) => ({ ...lock, pin: false, digits: false, asks: false, account: false, idle: null, remote: false, remoteOffered: true, ...more });

test("a lock set where there is a copy of what was damaged says that it doesn't protect that, and has it deleted once the lock is stored, if so chosen", async ({ page }) => {
  const asked = await openWithCopy(page, { lockState: kept({}) });
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings.getByText(`a lock set or changed since doesn't protect it. ${DELETED}`, { exact: false })).toBeVisible();
  await expect(settings.getByText("can't be opened without it", { exact: false })).toHaveCount(0);
  const set = async (goes: boolean) => {
    await settings.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await expect(settings.getByText(COPY_OPEN, { exact: false })).toBeVisible();
    const box = settings.getByRole("checkbox", { name: "Delete that copy too" });
    await expect(box).not.toBeChecked();
    if (goes) await box.check();
    await settings.getByLabel("PIN or password").fill("482913");
    await settings.getByLabel("Again").fill("482913");
    if (goes && process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/lock-copy.png` });
    await settings.getByRole("button", { name: "Lock", exact: true }).click();
  };
  // Not chosen, and chosen where the lock isn't stored: it stays.
  await set(false);
  await expect.poll(asked).toEqual(["lockSet"]);
  await expect(settings.getByRole("button", { name: "Lock with a PIN or password…" })).toBeVisible();
  await page.workers()[0].evaluate(() => {
    const own = self.onmessage!;
    (self as any).fails = true;
    self.onmessage = (e) => (e.data.request.op === "lockSet" && (self as any).fails ? postMessage({ id: e.data.id, reply: { ok: false, message: "Not stored." } }) : own.call(self as never, e));
  });
  await set(true);
  await expect(settings.getByRole("alert")).toHaveText("Not stored.");
  expect(await asked()).toEqual(["lockSet", "lockSet"]);
  await page.workers()[0].evaluate(() => void ((self as any).fails = false));
  await settings.getByRole("button", { name: "Lock", exact: true }).click();
  await expect.poll(asked).toEqual(["lockSet", "lockSet", "lockSet", "drop"]);
  await expect(page.getByText("The copy is deleted.")).toBeVisible();
  await expect(settings.getByText("made a copy of what was stored here", { exact: false })).toHaveCount(0);
  await expect(settings.getByText("can't be opened without it", { exact: false })).toBeVisible();
});

test("each other change of how a device opens says the same of such a copy, and turning one off doesn't", async ({ page }) => {
  const system = { kind: "windows", state: "used" };
  const settings = page.getByRole("dialog", { name: "Settings" });
  for (const [answers, button, says] of [
    [{ lockState: kept({ pin: true, digits: true, asks: true }) }, "Change PIN or password…", true],
    [{ lockState: kept({ pin: true, digits: true, asks: true }) }, "Turn on remote wipe…", true],
    [{ lockState: kept({ pin: true, digits: true, asks: true, remote: true }) }, "Turn off remote wipe…", false],
    [{ lockState: kept({ pin: true, digits: true, asks: true }) }, "Turn off the lock…", false],
    [{ lockState: kept({ pin: true, digits: true, asks: true }), systemState: system }, "Turn on remote wipe…", true],
  ] as const) {
    await openWithCopy(page, answers);
    await settings.getByRole("button", { name: button }).click();
    await expect(settings.getByText(COPY_OPEN, { exact: false })).toHaveCount(says ? 1 : 0);
    await expect(settings.getByRole("checkbox", { name: "Delete that copy too" })).toHaveCount(says ? 1 : 0);
  }
});

test("such a copy can be deleted from the settings at any time, after a question", async ({ page }) => {
  const asked = await openWithCopy(page, { lockState: kept({}) });
  const settings = page.getByRole("dialog", { name: "Settings" });
  const button = settings.getByRole("button", { name: "Delete the copy of what was stored here…" });
  await button.click();
  await page.getByRole("button", { name: "Keep it", exact: true }).click();
  expect(await asked()).toEqual([]);
  await button.click();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByText("The copy is deleted.")).toBeVisible();
  await expect(button).toHaveCount(0);
  expect(await asked()).toEqual(["drop"]);
});

test("such a copy is said to be of a full disk or of a damage, and to be there still where it couldn't be deleted", async ({ page }) => {
  const settings = page.getByRole("dialog", { name: "Settings" });
  const { kept: at } = COPY;
  for (const [says, texts, not] of [
    [COPY, ["after a damage, on Dec 20.", DELETED], ["still there"]],
    [{ ...COPY, healthy: true }, ["after this device was full, on Dec 20.", DELETED], ["a damage", "still there"]],
    [{ kept: at, going: true }, ["A copy Moose made of what was stored here was to be deleted and is still there. Moose tries again each time it starts."], ["a damage", "It is deleted"]],
    [{ ...COPY, going: true }, ["after a damage, on Dec 20.", "Another was to be deleted and is still there."], []],
  ] as const) {
    await openWithCopy(page, { lockState: kept({}) }, [says]);
    for (const text of texts) await expect(settings.getByText(text, { exact: false })).toBeVisible();
    for (const text of not) await expect(settings.getByText(text, { exact: false })).toHaveCount(0);
    await expect(settings.getByText("can't be opened without it", { exact: false })).toHaveCount(0);
    await settings.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await expect(settings.getByRole("checkbox", { name: "Delete that copy too" })).toBeVisible();
  }
});

test("while the app can't tell whether there is such a copy, a lock isn't said to protect everything, and it is asked again", async ({ page }) => {
  const settings = page.getByRole("dialog", { name: "Settings" });
  const claim = settings.getByText("can't be opened without it", { exact: false });
  const LATER = { error: "later" };
  await openWithCopy(page, { lockState: kept({}) }, [LATER, LATER, {}]);
  await expect(settings.getByRole("button", { name: "Lock with a PIN or password…" })).toBeVisible();
  await expect(claim).toHaveCount(0);
  await expect(claim).toBeVisible({ timeout: 15_000 });
  await openWithCopy(page, { lockState: kept({}) }, [LATER, LATER, COPY]);
  await expect(settings.getByText("after a damage, on Dec 20.", { exact: false })).toBeVisible({ timeout: 15_000 });
  await expect(claim).toHaveCount(0);
});

for (const [where, init, button] of [
  ["set again after many wrong tries", { pin: { digits: true } }, "Set the lock again"],
  ["set anew after the account's password opened the device", { pin: { digits: true }, account: true }, "Set"],
] as const) test(`a lock ${where} says what it doesn't protect too, and has the copy deleted once it is stored, if so chosen`, async ({ page }) => {
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: ${JSON.stringify({ locked: init })}, unlock: { account: false, wrongTries: 3, totalTries: 5000 }, unlockByAccount: { account: false, wrongTries: 0, totalTries: 0, ask: true } };
        onmessage = ({ data: { id, request } }) => {
          postMessage({ type: "asked", op: request.op });
          postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });
        };`,
    }),
  );
  await inDesktopApp(page, () => ({
    mend: async (when) => {
      const { asked, copy } = globalThis as any;
      if (when === "drop") asked.push("drop");
      return { mended: 0, ...(when === "kept" && copy) };
    },
  }));
  await page.addInitScript((copy) => {
    const g = globalThis as any;
    Object.assign(g, { asked: [], copy });
    const { Worker } = globalThis;
    globalThis.Worker = class extends Worker {
      constructor(...args: ConstructorParameters<typeof Worker>) {
        super(...args);
        this.addEventListener("message", ({ data }) => data.type === "asked" && ["lockSet", "systemSet"].includes(data.op) && g.asked.push(data.op));
      }
    };
  }, COPY);
  await page.goto("/");
  if ("account" in init) {
    await page.getByRole("button", { name: "Use your account password instead" }).click();
    await page.getByLabel("Your name here").fill("ada");
    await page.getByLabel("Account password").fill("correct horse battery");
    await expect(page.getByRole("button", { name: "Open", exact: true })).toBeDisabled();
    await page.getByLabel("Account code", { exact: true }).fill("0000-0000-0000-0000");
    await page.getByRole("button", { name: "Open", exact: true }).click();
    await page.getByLabel("New PIN or password").fill("482913");
    await page.getByLabel("Again").fill("482913");
  } else {
    await page.getByLabel("Your PIN").fill("482913");
    await page.getByRole("button", { name: "Unlock", exact: true }).click();
  }
  await expect(page.getByText(COPY_OPEN, { exact: false })).toBeVisible();
  await page.getByRole("checkbox", { name: "Delete that copy too" }).check();
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/copy-${button === "Set" ? "new-pin" : "set-again"}.png` });
  await page.getByRole("button", { name: button, exact: true }).click();
  await expect.poll(() => page.evaluate(() => (globalThis as any).asked)).toEqual([expect.stringMatching(/^(lockSet|systemSet)$/), "drop"]);
});

test("a setup link that no longer works is said at once, without the form", async ({ page }) => {
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: false }, setupLinkWorks: false };
        onmessage = ({ data: { id, request } }) => postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });`,
    }),
  );
  await page.goto("/claim#used");
  await expect(page.getByRole("heading", { name: "This setup link doesn't work" })).toBeVisible();
  await expect(page.getByLabel("Community name")).toHaveCount(0);
});

test("an error in one of the worker's jobs doesn't fail the others", async ({ page }) => {
  await open(page, { copies: { hub: "here.example", network: [], named: ["there.example"], revealing: 0, moveTo: ["there.example"] } });
  await page.getByRole("button", { name: "Community settings" }).click();
  await page.getByRole("button", { name: "Move this community to there.example" }).click();
  const logged = page.waitForEvent("console", (message) => message.text().includes("stray"));
  await page.workers()[0].evaluate(() => void setTimeout(() => { throw new Error("stray"); }));
  await page.workers()[0].evaluate(() => (self as any).answerMove({ ok: false, message: "The real answer." }));
  await expect(page.getByRole("alert")).toHaveText("The real answer.");
  await logged;
});

test("a conversation opens by a press on it though the list is sorted anew meanwhile", async ({ page }) => {
  const [bea, cho] = ["Bea", "Cho"].map((name) => ({ key: name, kind: "group", name, unread: false, mentions: 0, muted: false, other: null, blocked: null, gone: false }));
  const listed = (...conversations: unknown[]) => ({ ...screen.home!, conversations }) as Screen["home"];
  await open(page, { home: listed(bea, cho) });
  await page.workers()[0].evaluate(() => postMessage({ type: "screen", change: { set: { atHome: true } } }));
  const rows = page.getByRole("navigation", { name: "Conversations" }).getByRole("list").last().getByRole("button");
  await expect(rows).toHaveText([/Bea/, /Cho/]);
  const at = (await rows.first().boundingBox())!;
  await page.mouse.move(at.x + at.width / 2, at.y + at.height / 2);
  await page.mouse.down();
  await page.workers()[0].evaluate((home) => postMessage({ type: "screen", change: { set: { home } } }), listed({ ...cho, unread: true }, bea));
  await expect(page.locator(".channel.unread")).toHaveText(/Cho/);
  await page.mouse.up();
  await expect.poll(() => page.workers()[0].evaluate(() => (self as any).whole.filter((r: any) => r.op === "home"))).toEqual([{ op: "home", conversation: "Bea" }]);
  await expect(rows).toHaveText([/Cho/, /Bea/]);
});

test("someone whose scanned code didn't match can't be marked as verified", async ({ page }) => {
  test.skip(WEBKIT, "WebKit built for Linux has no camera");
  await page.addInitScript(() => {
    (globalThis as any).BarcodeDetector = class {
      detect = async () => [{ rawValue: "another person's" }];
    };
  });
  const bea = { identity: "bea", hex: "02".repeat(32), address: "bea@here.example", name: "Bea", conversation: null, waiting: false };
  await open(page, { home: { ...screen.home!, friends: [bea] } }, { contactCheck: { number: "1 2 3", qr: "<svg/>" }, checkContactCode: "differs" });
  await page.workers()[0].evaluate(() => postMessage({ type: "screen", change: { set: { atHome: true } } }));
  await page.getByRole("button", { name: "Verify Bea" }).click();
  const mark = page.getByRole("button", { name: "Mark as verified" });
  await expect(mark).toBeEnabled();
  await page.getByRole("button", { name: "Scan their code" }).click();
  await expect(page.getByText("This code doesn't match.")).toBeVisible();
  await expect(mark).toBeDisabled();
});

test("a browser from before popovers shows the app and its panels", async ({ page }) => {
  await page.addInitScript(() => {
    const proto = HTMLElement.prototype as unknown as Record<string, unknown>;
    for (const name of ["popover", "showPopover", "hidePopover", "togglePopover"]) delete proto[name];
    const { matches, setAttribute } = Element.prototype;
    Element.prototype.matches = function (this: Element, selector: string) {
      if (selector.includes(":popover-open")) throw new DOMException("not a valid selector", "SyntaxError");
      return matches.call(this, selector);
    } as typeof matches;
    Element.prototype.setAttribute = function (name: string, value: string) {
      if (name !== "popover") setAttribute.call(this, name, value);
    };
  });
  await open(page);
  await page.getByRole("button", { name: /^Notifications/ }).first().click();
  const panel = page.getByRole("dialog", { name: /^Notifications of/ });
  await expect(panel).toBeVisible();
  // Over what it covers, so a press in its middle lands in it.
  const onTop = () =>
    panel.evaluate((at) => {
      const { left, top, width, height } = at.getBoundingClientRect();
      return at.contains(document.elementFromPoint(left + width / 2, top + height / 2));
    });
  await expect.poll(onTop).toBe(true);
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0);
});

test("signing out says how many messages were never sent", async ({ page }) => {
  for (const [waiting, said] of [[0, null], [1, "1 message you wrote hasn't been sent, and is deleted too."], [3, "3 messages you wrote haven't been sent, and are deleted too."]] as const) {
    await page.unroute(/\/assets\/worker-[\w-]+\.js$/);
    await open(page, {}, { unsentCount: waiting });
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Account" }).click();
    await page.getByRole("button", { name: "Sign out of this device…" }).first().click();
    const dialog = page.getByRole("dialog", { name: "Sign out of this device?" });
    await expect(dialog.getByRole("button", { name: "Sign out", exact: true })).toBeVisible();
    if (said) await expect(dialog.getByText(said)).toBeVisible();
    else await expect(dialog.getByText("been sent")).toHaveCount(0);
  }
  const dir = process.env.E2E_SHOTS;
  if (!dir) return;
  await page.screenshot({ path: `${dir}/130-sign-out-unsent.png` });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({ path: `${dir}/130-sign-out-unsent-phone.png` });
});

const pictured = async (page: Page, name: string) => {
  const dir = process.env.E2E_SHOTS;
  if (!dir) return;
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${dir}/${name}.png` });
};

test("people without a name yet are told apart in every list, and are someone unnamed in a sentence", async ({ page }) => {
  const newcomer = (n: string, unnamed: string): Member => ({
    ...member,
    ...{ id: n.repeat(32), identity: n.repeat(32), memberKey: true, name: "someone unnamed", unnamed, address: `m_${unnamed}@here.example`, owner: false, unverified: true },
  });
  const [one, two] = [newcomer("02", "3pom62"), newcomer("03", "k2x9qa")];
  const all = [member, one, two];
  const view = screen.view!;
  const closed: Channel = { ...channel(1, "general"), viewers: all.map((m) => m.id), overwrites: [] };
  const seen = { view: { ...view, community: { ...view.community!, channels: [closed], members: all, verification: "approval" as const } } };
  await open(page, seen, { invites: [], recentOf: { hour: 0, day: 0, week: 0 } });
  const list = page.getByRole("complementary", { name: "Members" });
  await expect(list.getByRole("button", { name: "No name yet 3pom62" })).toBeVisible();
  await expect(list.getByRole("button", { name: "No name yet k2x9qa" })).toBeVisible();
  // Beneath the name, which leaves no room beside it.
  const cut = (el: Element) => el.scrollWidth > el.clientWidth;
  for (const mark of ["3pom62", "k2x9qa"]) expect(await list.getByText(mark).evaluate(cut)).toBe(false);
  expect(await list.locator(".member-name").nth(1).evaluate(cut)).toBe(false);
  await pictured(page, "unnamed-list");
  await page.getByRole("button", { name: /waiting|new member/i }).first().click();
  const waiting = page.getByRole("dialog", { name: "New members" });
  await expect(waiting.getByRole("button", { name: "Approve No name yet (3pom62)" })).toBeVisible();
  await expect(waiting.getByText("No name yet k2x9qa")).toBeVisible();
  await pictured(page, "unnamed-waiting");
  await page.setViewportSize({ width: 390, height: 844 });
  await pictured(page, "unnamed-waiting-phone");
  await page.setViewportSize({ width: 1280, height: 800 });
  await waiting.getByRole("button", { name: "Open profile of No name yet (k2x9qa)" }).click();
  await expect(page.getByRole("dialog", { name: "No name yet (k2x9qa)" })).toBeVisible();
  await pictured(page, "unnamed-card");
  await page.getByRole("button", { name: "Remove…" }).click();
  await expect(page.getByRole("dialog", { name: "Remove or ban someone unnamed (k2x9qa)" })).toBeVisible();
  await pictured(page, "unnamed-remove");
});

/// Pictures of what is open, in light and dark, at a desktop's width and a
/// phone's.
async function inFourForms(page: Page, name: string) {
  for (const [width, height, of] of [[1280, 720, ""], [390, 844, "-phone"]] as const) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await pictured(page, `${name}${of}${colorScheme === "dark" ? "-dark" : ""}`);
    }
  }
  await page.setViewportSize({ width: 1280, height: 720 });
}

test("a member whose keys changed, with nothing read of them since, is shown as that and not as someone unnamed", async ({ page }) => {
  const id = "02".repeat(32);
  const changed: Member = {
    ...member,
    ...{ id, identity: id, earlier: ["03".repeat(32)], memberKey: true, name: "Ada", keysChanged: "unread", unnamed: null, address: "m_3pom62@here.example", owner: false },
  };
  const named: Member = { ...changed, id: "04".repeat(32), identity: "04".repeat(32), nickname: "Bee" };
  const all = [member, changed, named];
  const view = screen.view!;
  const open1: Channel = { ...channel(1, "general"), viewers: all.map((m) => m.id), overwrites: [] };
  await open(page, { view: { ...view, community: { ...view.community!, channels: [open1], members: all } } });
  const list = page.getByRole("complementary", { name: "Members" });
  await expect(list.getByRole("button", { name: "Bee (keys changed)" })).toBeVisible();
  await expect(list.getByText("no name yet")).toHaveCount(0);
  await list.getByRole("button", { name: "Ada (keys changed)" }).click();
  const card = page.getByRole("dialog", { name: "Ada (keys changed)" });
  await expect(card.getByText("This member's keys changed. They were called Ada before")).toBeVisible();
  await expect(card.getByLabel("Nickname")).toHaveAttribute("placeholder", "Ada");
  await expect(card.getByRole("button", { name: "Verify…" })).toHaveCount(0);
  // Said once in the list, for each of them.
  const told = () => page.workers()[0].evaluate(() => (self as unknown as { whole: { op: string; member: string }[] }).whole.filter((r) => r.op === "keysShown").map((r) => r.member.slice(0, 2)));
  await expect.poll(async () => (await told()).sort()).toEqual(["02", "04"]);
  await inFourForms(page, "keys-changed-card");
  await page.keyboard.press("Escape");
  await list.getByRole("button", { name: "Bee (keys changed)" }).click();
  // By the name of before, not one they were given here.
  await expect(page.getByRole("dialog", { name: "Bee (keys changed)" }).getByText("They were called Ada before")).toBeVisible();
});

test("of someone whose keys changed as an earlier run of the app told, only their card says so", async ({ page }) => {
  const id = "02".repeat(32);
  const told: Member = { ...member, id, identity: id, memberKey: true, name: "Ada", keysChanged: "unread", keysTold: true, address: "m_3pom62@here.example", owner: false };
  const view = screen.view!;
  const open1: Channel = { ...channel(1, "general"), viewers: [member.id, id], overwrites: [] };
  await open(page, { view: { ...view, community: { ...view.community!, channels: [open1], members: [{ ...member, name: "Cy" }, told] } } });
  const list = page.getByRole("complementary", { name: "Members" });
  await list.getByRole("button", { name: "Ada" }).click();
  await expect(page.getByText("(keys changed)")).toHaveCount(0);
  await expect(page.getByRole("dialog", { name: "Ada" }).getByText("This member's keys changed.")).toBeVisible();
});

test("where somebody else may be using a member's key, their card says so and what to do, and no check of them counts", async ({ page }) => {
  const [id, ada, unsure] = ["02".repeat(32), "0a".repeat(32), "05".repeat(32)];
  const status = { state: "online", stateUntil: 0, emoji: "", text: "at the sea", textUntil: 0, ownText: true } as const;
  const more = { memberKey: true, keysChanged: "doubted", address: "ada@here.example", owner: false } as const;
  const known: Member = { ...member, ...more, id, identity: ada, name: "Ada", nickname: "Bee", status };
  const unknown: Member = { ...member, ...more, id: unsure, identity: unsure, name: "Someone", unnamed: "3pom62", address: "m_3pom62@here.example" };
  const second: Member = { ...unknown, id: "06".repeat(32), identity: "06".repeat(32), unnamed: "q7xw4a", address: "m_q7xw4a@here.example" };
  const all = [member, known, unknown, second];
  const view = screen.view!;
  const open1: Channel = { ...channel(1, "general"), viewers: all.map((m) => m.id), overwrites: [] };
  await open(page, {
    contacts: { verified: [ada], changed: [] },
    view: { ...view, community: { ...view.community!, channels: [open1], members: all } },
  });
  const list = page.getByRole("complementary", { name: "Members" });
  const row = list.getByRole("button", { name: "Bee (may be someone else)" });
  await expect(row).toBeVisible();
  await expect(row.getByLabel(/verified/i)).toHaveCount(0);
  // The whole of it can be read in the list, under the name, and nothing they say of themselves stands there.
  // Two whose names nobody knows are told apart by their keys.
  for (const of of ["Bee", "Someone 3pom62", "Someone q7xw4a"]) {
    const word = list.getByRole("button", { name: `${of} (may be someone else)` }).getByText("(may be someone else)");
    expect(await word.evaluate((e) => e.scrollWidth <= e.clientWidth && (e as HTMLElement).offsetTop > 0), of).toBe(true);
  }
  await expect(list.getByText("at the sea")).toHaveCount(0);
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme });
    await pictured(page, `doubted-list${colorScheme === "dark" ? "-dark" : ""}`);
  }
  await row.click();
  const card = page.getByRole("dialog", { name: "Bee (may be someone else)" });
  await expect(card.getByText("Somebody else may be using this member's key")).toContainText("Compare the number with them, in person or on a call.");
  await expect(card.getByText("It ends when they change their keys or, where that leaves their key here as it is, when they leave and join again with a new invite.")).toBeVisible();
  await expect(card.getByText("somebody you blocked")).toHaveCount(0);
  await expect(card.getByRole("button", { name: "Verify…" })).toBeVisible();
  await expect(card.getByText("Make sure it's really Bee you're writing to.")).toBeVisible();
  await inFourForms(page, "doubted-card");
  await page.keyboard.press("Escape");
  await list.getByRole("button", { name: "Someone 3pom62 (may be someone else)" }).click();
  const other = page.getByRole("dialog", { name: "Someone (3pom62, may be someone else)" });
  await expect(other.getByText("Somebody else may be using this member's key")).toContainText("Ask them, in person or on a call.");
  await expect(other.getByText("You can verify them once it's certain who they are.")).toBeVisible();
  await expect(other.getByRole("button", { name: "Verify…" })).toHaveCount(0);
});

test("whoever is banned is named with the word beside it, and by their key where nothing gives a name", async ({ page }) => {
  const id = (n: string) => n.repeat(32);
  const bans = [
    { id: id("a1"), name: "Ada", keysChanged: null, reason: "spam" },
    { id: id("b2"), name: "Bo", keysChanged: "unconfirmed" as const, reason: "" },
    { id: id("c3"), name: null, keysChanged: "doubted" as const, reason: "" },
    { id: id("d4"), name: null, keysChanged: null, reason: "" },
  ];
  const view = screen.view!;
  await open(page, { view: { ...view, community: { ...view.community!, bans, permissions: 2 ** 40 - 1 } } });
  await page.getByRole("button", { name: "Community settings" }).click();
  const list = page.getByRole("dialog");
  await list.getByText("Bans", { exact: true }).click();
  const called = ["Ada", "Bo (not confirmed yet)", "Someone c3c3c3c3 (may be someone else)", "Someone d4d4d4d4"];
  for (const name of called) {
    await expect(list.getByRole("button", { name: `Unban ${name}`, exact: true })).toBeVisible();
    await expect(list.getByRole("button", { name: `Clean up after ${name}`, exact: true })).toBeVisible();
  }
  for (const row of ["Ada a1a1a1a1 — spam", "Bo (not confirmed yet) b2b2b2b2", "Someone (may be someone else) c3c3c3c3", "Someone d4d4d4d4"]) {
    await expect(list.getByRole("listitem").filter({ hasText: row })).toHaveCount(1);
  }
});

test("on the first day after the update, those who haven't written since keep their names and nobody is warned of them", async ({ page }) => {
  const names = ["Ada", "Ben", "Chloe", "Dev"];
  const people: Member[] = names.map((name, i) => {
    const id = `0${i + 2}`.repeat(32);
    return { ...member, id, identity: id, memberKey: true, name, nickname: "", keysChanged: "unconfirmed", address: `m_3pom6${i}@here.example`, owner: false };
  });
  // Bound and seen to write since.
  const eli: Member = { ...member, id: "09".repeat(32), identity: "0b".repeat(32), memberKey: true, name: "Eli", address: "eli@here.example", owner: false };
  const all = [{ ...member, name: "Cy" }, ...people, eli];
  const view = screen.view!;
  const open1: Channel = { ...channel(1, "general"), viewers: all.map((m) => m.id), overwrites: [] };
  const wrote = (id: number, by: Member, text: string) => ({ id, channel: 1, sender: by.id, text, sentAt: 1_700_000_000 + id * 600, serverTime: 1_700_000_000 + id * 600, attachments: [], ref: `r${id}` });
  const messages = [wrote(1, people[0], "The kiln is free on Friday."), wrote(2, people[1], "I'll bring the glazes."), wrote(3, eli, "See you there!")] as unknown as Screen["messages"][number];
  await open(page, {
    contacts: { verified: [], changed: [] },
    view: { ...view, community: { ...view.community!, channels: [open1], members: all } },
    loaded: { 1: messages },
    messages: { 1: messages },
  });
  const list = page.getByRole("complementary", { name: "Members" });
  for (const name of names) {
    const word = list.getByRole("button", { name: `${name} (not confirmed yet)` }).getByText("(not confirmed yet)");
    const [colour, muted, warning] = await word.evaluate((e) => {
      const as = (v: string) => {
        const probe = document.body.appendChild(document.createElement("i"));
        probe.style.color = `var(${v})`;
        const is = getComputedStyle(probe).color;
        probe.remove();
        return is;
      };
      return [getComputedStyle(e).color, as("--muted"), as("--warning")];
    });
    expect([colour === muted, colour === warning], name).toEqual([true, false]);
    expect(await word.evaluate((e) => e.scrollWidth <= e.clientWidth), name).toBe(true);
  }
  await expect(list.getByRole("button", { name: "Eli", exact: true })).toBeVisible();
  await expect(page.getByText("may be someone else")).toHaveCount(0);
  await inFourForms(page, "first-day-list");
  await list.getByRole("button", { name: "Ada (not confirmed yet)" }).click();
  const card = page.getByRole("dialog", { name: "Ada (not confirmed yet)" });
  await expect(card.getByText("Nothing confirms this name yet. That comes by itself once their app has tied it to their key here and this device has read something they wrote with it.")).toBeVisible();
  await expect(card.getByText("You can verify them once their name is confirmed.")).toBeVisible();
  await expect(card.getByRole("button", { name: /Verify|friend/i })).toHaveCount(0);
  await expect(card.getByText(/somebody else|friend/i)).toHaveCount(0);
  await expect(card.locator(".notice")).toHaveCount(0);
  await expect(card.getByText("somebody you blocked")).toHaveCount(0);
  await inFourForms(page, "first-day-card");
});

test("whoever blocked somebody can block a member whose name isn't certain by their key here, and is told that nothing else finds them", async ({ page }) => {
  const view = screen.view!;
  const id = "02".repeat(32);
  const ada: Member = { ...member, id, identity: id, memberKey: true, name: "Ada", nickname: "", keysChanged: "unconfirmed", address: "m_3pom62@here.example", owner: false };
  const people = [{ identity: "0a".repeat(32), name: "Ada", address: "ada@here.example", since: 1 }];
  const words = "If you think this is somebody you blocked, block them here as well.";
  const cases = [
    { is: "unconfirmed", keys: [people[0].identity], told: true },
    { is: "doubted", keys: [people[0].identity], told: true },
    { is: "unconfirmed", keys: [people[0].identity, id], told: false },
    { is: null, keys: [people[0].identity], told: false },
  ] as const;
  for (const { is, keys, told } of cases) {
    await page.unroute(/\/assets\/worker-[\w-]+\.js$/);
    const all = [{ ...member, name: "Cy" }, { ...ada, keysChanged: is }];
    const open1: Channel = { ...channel(1, "general"), viewers: all.map((m) => m.id), overwrites: [] };
    await open(page, { blocked: { keys: [...keys], people }, view: { ...view, community: { ...view.community!, channels: [open1], members: all } } });
    await page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /^Ada/ }).click();
    const card = page.getByRole("dialog", { name: /^Ada/ });
    await expect(card.getByRole("button", { name: keys.includes(id as never) ? "Unblock" : "Block…" })).toBeVisible();
    await expect(card.getByText(words)).toHaveCount(told ? 1 : 0);
  }
});

test("while the home of somebody in doubt is asked, nothing says they may be someone else, and no check of them counts", async ({ page }) => {
  const [id, ada] = ["02".repeat(32), "0a".repeat(32)];
  const asked: Member = { ...member, id, identity: ada, memberKey: true, keysChanged: "checking", name: "Ada", address: "ada@here.example", owner: false };
  const unknown: Member = { ...asked, id: "05".repeat(32), identity: "05".repeat(32), name: "Someone", unnamed: "3pom62", address: "m_3pom62@here.example" };
  const view = screen.view!;
  const open1: Channel = { ...channel(1, "general"), viewers: [member.id, id, unknown.id], overwrites: [] };
  await open(page, { contacts: { verified: [ada], changed: [] }, view: { ...view, community: { ...view.community!, channels: [open1], members: [{ ...member, name: "Cy" }, asked, unknown] } } });
  // They may have been here for years.
  await expect(page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: "Someone 3pom62", exact: true })).toBeVisible();
  await expect(page.getByText("No name yet")).toHaveCount(0);
  const row = page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: "Ada", exact: true });
  await expect(row.getByLabel(/verified/i)).toHaveCount(0);
  await row.click();
  const card = page.getByRole("dialog", { name: "Ada", exact: true });
  await expect(card.getByText("Asking their server whether they changed their keys…")).toBeVisible();
  await expect(card.getByText("Somebody else may be using")).toHaveCount(0);
  await expect(card.getByLabel(/verified/i)).toHaveCount(0);
});

test("whose key somebody else may be using is told so, and what ends it", async ({ page }) => {
  await open(page, { keyTakenIn: ["Quilting", "Book club"] });
  const notice = page.getByRole("region", { name: "Somebody else may be using your key" });
  await expect(notice).toContainText("Somebody else may be using your key in Quilting and Book club.");
  await expect(notice).toContainText("leave and join again with a new invite");
  await expect(notice.getByRole("button")).toHaveText(["Later"]);
  await inFourForms(page, "key-taken");
  await notice.getByRole("button", { name: "Later" }).click();
  await expect(notice).toHaveCount(0);
});

test("the text of a message that wasn't sent can be copied, as it reads", async ({ page, context }) => {
  await readsClipboard(context);
  const failed = { key: "k1", channel: 1, text: `can <@${me}> read this?`, files: [], failed: true, at: 1_700_000_000 };
  await open(page, {
    loaded: { 1: [] },
    messages: { 1: [] },
    pending: [failed],
    notice: "here.example may be keeping something from you, such as that someone was removed. What you write isn't sent until that's cleared up: ask someone here another way.",
  });
  const copy = page.getByRole("button", { name: "Copy", exact: true });
  await pictured(page, "unsent-copy");
  await copy.click();
  await expect(page.getByRole("button", { name: "Copied" })).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe("can @Ada read this?");
  await page.setViewportSize({ width: 390, height: 844 });
  const top = async (name: string) => (await page.getByRole("button", { name, exact: true }).boundingBox())!.y;
  expect(await top("Try again"), "side by side").toBe(await top("Remove"));
  await pictured(page, "unsent-copy-phone");
});

/// The account of someone with three devices, on the phone: the old laptop was
/// there before it, and signed the tablet in.
const device = (n: string, label: string, current: boolean) => ({ device: n.repeat(32), label, issuedAt: 0, current });
const threeDevices = {
  ...screen.home!,
  devices: [device("aa", "Phone", true), device("bb", "Old laptop", false), device("cc", "Tablet", false)] as unknown as NonNullable<Screen["home"]>["devices"],
};
const ofThree = {
  signIns: [{ id: 3, device: "cc".repeat(32), claims: null, current: false, created: 0, used: 0, linkedBy: "bb".repeat(32) }],
  erasable: ["cc".repeat(32)],
  ownNames: ["ben"],
  newRecoveryKey: "AAAA-BBBB-CCCC",
  notMine: { ended: true, devices: ["cc".repeat(32)] },
};
const PRIVACY = "Privacy and security";
type Asked = { op: string; ask: NewAccess };
const renewals = (page: Page) =>
  page.workers()[0].evaluate(() => (self as unknown as { whole: { op: string }[] }).whole.filter((r) => r.op === "renew") as unknown as { op: string; ask: unknown }[]) as Promise<Asked[]>;

/// Each way to renew the account: how its dialog opens, what it asks for
/// besides the password, and what it asks the worker for then.
const WAYS: Record<string, { opens: (page: Page) => Promise<void>; changed?: Partial<typeof threeDevices>; title: string; next?: true; recovery?: true; ticked?: string; action: string }> = {
  "a device is removed": {
    opens: async (page) => (await settings(page)).getByRole("button", { name: "Remove Old laptop" }).click(),
    title: "Remove a device",
    ticked: "Old laptop",
    action: "Remove",
  },
  "the password is changed": {
    opens: async (page) => (await settings(page)).getByRole("button", { name: "Change password…" }).click(),
    title: "Change password",
    next: true,
    action: "Change",
  },
  "the recovery key is replaced": {
    async opens(page) {
      await (await settings(page)).getByRole("button", { name: "Replace recovery key…" }).click();
      const saving = page.getByRole("dialog", { name: "New recovery key" });
      // Nothing is asked of the server before the person has the new key.
      await expect(saving.getByText("AAAA-BBBB-CCCC")).toBeVisible();
      await saving.getByRole("button", { name: "I've saved it" }).click();
      await saving.getByLabel("Last group of your key").fill("cccc");
      await saving.getByRole("button", { name: "Done" }).click();
      await saving.getByLabel("Your current recovery key").fill("the old key");
    },
    title: "New recovery key",
    recovery: true,
    action: "Use the new key",
  },
  "a sign-in wasn't theirs": {
    opens: (page) => page.getByRole("region", { name: "New sign-in" }).getByRole("button", { name: "No", exact: true }).click(),
    changed: { newSignIns: { ids: [1], at: 1_700_000_000, device: null } as never },
    title: "Lock them out",
    next: true,
    ticked: "Tablet",
    action: "Lock them out",
  },
  "a device signed out by itself": {
    opens: (page) => page.getByRole("region", { name: "A device signed out" }).getByRole("button", { name: "Make new keys…" }).click(),
    changed: { renewalDue: "left" },
    title: "Make new keys",
    action: "Make new keys",
  },
  "the server was put back to a backup": {
    opens: (page) => page.getByRole("region", { name: "Your server was put back" }).getByRole("button", { name: "Make new keys…" }).click(),
    changed: { renewalDue: "back" },
    title: "Make new keys",
    action: "Make new keys",
  },
};
async function settings(page: Page) {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const its = page.getByRole("dialog", { name: "Settings" });
  await its.getByRole("button", { name: PRIVACY, exact: true }).click();
  return its;
}

for (const [when, way] of Object.entries(WAYS)) {
  test(`the account's devices are shown as ${when}, and one ticked goes in the same request`, async ({ page }) => {
    await open(page, { home: { ...threeDevices, ...way.changed }, recoveryState: "held" }, ofThree);
    await way.opens(page);
    const dialog = page.getByRole("dialog", { name: way.title });
    const devices = dialog.getByRole("group", { name: "Your devices" });
    await expect(devices).toContainText("This device");
    await expect(devices).toContainText("Signed in by Old laptop");
    await expect(devices.getByRole("checkbox")).toHaveCount(2);
    for (const name of ["Old laptop", "Tablet"]) await expect(devices.getByRole("checkbox", { name })).toBeChecked({ checked: name === way.ticked });
    await devices.getByRole("checkbox", { name: "Tablet" }).check();
    await dialog.getByLabel("Your password").fill("correct horse battery");
    if (way.next) await dialog.getByLabel("New password", { exact: true }).fill("violet staple orbit seven");
    await dialog.getByRole("button", { name: way.action, exact: true }).click();
    await expect(dialog).toHaveCount(0);
    const [{ ask }, ...more] = await renewals(page);
    expect(more).toEqual([]);
    expect(ask.way).toEqual({ password: "correct horse battery" });
    expect(ask.next).toBe(way.next && "violet staple orbit seven");
    expect(ask.recovery).toEqual(way.recovery && { current: "the old key", fresh: "AAAA-BBBB-CCCC" });
    expect(ask.seen.map((d) => d.slice(0, 2))).toEqual(["aa", "bb", "cc"]);
    expect(ask.off.map((d) => d.slice(0, 2)).sort()).toEqual(way.ticked === "Old laptop" ? ["bb", "cc"] : ["cc"]);
  });
}

test("a device that was here first keeps its messages by the password, and the recovery key needs a new one", async ({ page }) => {
  await open(page, { home: threeDevices, recoveryState: "held" }, ofThree);
  await (await settings(page)).getByRole("button", { name: "Remove Old laptop" }).click();
  const dialog = page.getByRole("dialog", { name: "Remove a device" });
  await expect(dialog).toContainText("Old laptop was on your account before this device, and keeps the messages it has.");
  await dialog.getByRole("checkbox", { name: "Tablet" }).check();
  await expect(dialog).not.toContainText("Tablet was on your account");
  await expect(dialog.getByLabel("New password", { exact: true })).toHaveCount(0);
  await dialog.getByRole("button", { name: "your recovery key" }).click();
  await expect(dialog).not.toContainText("keeps the messages it has");
  await dialog.getByLabel("Recovery key").fill("the key");
  await dialog.getByLabel("New password", { exact: true }).fill("violet staple orbit seven");
  await dialog.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  const [{ ask }] = await renewals(page);
  expect(ask).toMatchObject({ way: { recovery: "the key" }, next: "violet staple orbit seven" });
});

test("devices that change while the account is renewed are looked at again, with the password typed again", async ({ page }) => {
  await open(page, { home: threeDevices, recoveryState: "held" }, ofThree);
  await (await settings(page)).getByRole("button", { name: "Remove Old laptop" }).click();
  const dialog = page.getByRole("dialog", { name: "Remove a device" });
  await dialog.getByLabel("Your password").fill("correct horse battery");
  const devices = [...threeDevices.devices, device("dd", "New one", false)];
  await page.workers()[0].evaluate((home) => postMessage({ type: "screen", change: { set: { home } } }), { ...threeDevices, devices } as never);
  await expect(dialog.getByRole("alert")).toHaveText("Your devices changed while this was open. Look at them again.");
  await expect(dialog.getByLabel("Your password")).toHaveValue("");
  await expect(dialog.getByRole("checkbox", { name: "New one" })).not.toBeChecked();
  await expect(dialog.getByRole("checkbox", { name: "Old laptop" })).toBeChecked();
  expect(await renewals(page)).toEqual([]);
});

test("a new account code is shown after a renewal until it is written down", async ({ page }) => {
  await open(page, { home: { ...threeDevices, newCode: true } }, { accountCode: "0000-1111-2222-3333" });
  await page.getByRole("region", { name: "Your new account code" }).getByRole("button", { name: "Show it…" }).click();
  const dialog = page.getByRole("dialog", { name: "Your new account code" });
  await dialog.getByRole("button", { name: "Show account code" }).click();
  await expect(dialog.getByLabel("Account code")).toHaveText("0000-1111-2222-3333");
  await dialog.getByRole("button", { name: "I wrote it down" }).click();
  await expect(dialog).toHaveCount(0);
  expect(await page.workers()[0].evaluate(() => (self as unknown as { asked: string[] }).asked)).toContain("newCodeSeen");
});

for (const [repairable, saved, said] of [
  ["torn", 3, "3 messages were saved."],
  ["torn", 1, "1 message was saved."],
  ["shut", 0, "None of the old messages could be read."],
  ["torn", null, "All messages kept on this device can be read again."],
] as const) {
  test(`damaged messages are repaired from their warning, and it says how that went (${repairable}, ${saved})`, async ({ page }) => {
    await open(page, { warning: "The messages kept on this device are damaged.", repairable }, { repairMessages: saved });
    await page.getByRole("button", { name: "Repair…" }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog).toContainText(repairable === "torn" ? "saves those that can still be read" : "none of them can be saved");
    await dialog.getByRole("button", { name: "Repair" }).click();
    await expect(dialog.getByRole("status")).toContainText(said);
    await expect(dialog.getByRole("button", { name: "Done" })).toBeVisible();
  });
}

/// A forum with `tags` beside the channel.
const withForum = (tags: Channel["tags"]): Partial<Screen> => {
  const view = screen.view!;
  const channels = [channel(1, "general"), { ...channel(2, "design"), forum: true, tags }];
  return { view: { ...view, community: { ...view.community!, channels } } };
};

test("a forum's tags are made, renamed and removed", async ({ page }) => {
  await open(page, withForum([{ id: 5, name: "bug" }]), { act: true });
  await page.getByRole("button", { name: "Edit #design" }).click();
  const tags = page.getByRole("region", { name: "Tags" });
  /// The lists the worker was asked to keep, in order.
  const saved = () => page.workers()[0].evaluate(() => (self as any).whole.flatMap((r: any) => (r.action?.kind === "editChannel" ? [r.action.tags] : []))) as Promise<{ id: number; name: string }[][]>;
  const show = (list: Channel["tags"]) => page.workers()[0].evaluate((set) => postMessage({ type: "screen", change: { set } }), withForum(list));

  await tags.getByRole("textbox", { name: "New tag" }).fill("idea");
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await saved()).length).toBe(1);
  const [, made] = (await saved())[0];
  expect((await saved())[0]).toEqual([{ id: 5, name: "bug" }, { id: made.id, name: "idea" }]);
  expect([0, 5]).not.toContain(made.id);
  await show((await saved())[0]);

  await tags.getByRole("textbox", { name: "Name of tag bug" }).fill("defect");
  await page.keyboard.press("Enter");
  await expect.poll(async () => (await saved()).at(-1)).toEqual([{ id: 5, name: "defect" }, { id: made.id, name: "idea" }]);
  await show((await saved()).at(-1));

  await tags.getByRole("button", { name: "Remove tag idea" }).click();
  await expect.poll(async () => (await saved()).at(-1)).toEqual([{ id: 5, name: "defect" }]);
});

test("a sixth tag can't be picked", async ({ page }) => {
  const names = ["one", "two", "three", "four", "five", "six"];
  await open(page, withForum(names.map((name, i) => ({ id: i + 1, name }))));
  await page.getByRole("button", { name: /^design/ }).click();
  const picker = page.getByRole("group", { name: "Tags, up to 5" });
  for (const name of names.slice(0, 5)) await picker.getByRole("checkbox", { name, exact: true }).check();
  const sixth = picker.getByRole("checkbox", { name: "six" });
  await expect(sixth).toBeDisabled();
  await picker.getByRole("checkbox", { name: "one" }).uncheck();
  await expect(sixth).toBeEnabled();
});
