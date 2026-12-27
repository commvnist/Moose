// Dialogs and settings on the built app, with a stand-in for its worker
// that shows one made-up community.

import { test, expect, type Page } from "@playwright/test";
import type { Channel, LockState, Member, Screen } from "../src/protocol";
import { watchConsole } from "./console";
import { readsClipboard, WEBKIT } from "./engine";
import { baseScreen } from "./fake/screen";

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
      revealingInvites: 0, messageTimer: 0, mayChangeTimer: false, offeredTo: null, permissions: 1, webhooks: [],
    },
  },
  ready: [1, 2],
  home: {
    friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: false, devices: [],
    address: "ada@here.example", displayName: "Ada", moved: null, notice: null,
    passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [],
  },
};

const lock = { pin: null, passkey: null, idle: 0, remote: false } as unknown as LockState;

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

test("a second press where a row was answered doesn't answer the next one, by mouse or by key", async ({ page }) => {
  const person = (n: number, name: string) => ({ id: n, identity: `${n}`, hex: `0${n}`, name, address: `${name}@here.example`, waiting: false });
  const people = [person(1, "Ann"), person(2, "Bea"), person(3, "Cem"), person(4, "Dov")];
  const home = { ...screen.home!, requests: people as never, asked: people.map((p) => ({ ...p, identity: `a${p.id}` })) as never };
  await open(page, { home, atHome: true }, {}, "Your friends");
  // The server takes a while over each answer, and the row goes.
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
  const said = () => page.workers()[0].evaluate(() => (self as any).said.length as number);
  const buttons = [
    page.getByRole("region", { name: "Sent requests" }).getByRole("button").first(),
    page.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Decline" }).first(),
  ];
  for (const button of buttons) {
    let done = await said();
    await button.scrollIntoViewIfNeeded();
    const { x, y, width, height } = (await button.boundingBox())!;
    const press = () => page.mouse.click(x + width / 2, y + height / 2);
    await press();
    await page.waitForTimeout(350);
    await press();
    await page.waitForTimeout(300);
    expect(await said(), "mouse").toBe(++done);
    // Later it is meant.
    await page.waitForTimeout(400);
    await button.focus();
    await page.keyboard.down("Enter");
    await page.waitForTimeout(350);
    await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");
    await page.keyboard.press("Enter");
    await page.waitForTimeout(300);
    expect(await said(), "key").toBe(++done);
    expect(await page.evaluate(() => document.activeElement!.matches("li, ul"))).toBe(true);
    await press();
    await expect.poll(said).toBe(++done);
    await page.waitForTimeout(200);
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

test("a community that moved says that webhooks and bots stay behind", async ({ page }) => {
  await open(page, { moved: true }, { linkTo: { link: "https://here.example/" } });
  await page.getByRole("button", { name: "Community settings" }).click();
  for (const [name, add] of [["Webhooks", "New webhook…"], ["Bots", "Add bot…"]]) {
    await page.locator("dialog[open] nav").getByText(name, { exact: true }).click();
    await expect(page.getByText(`This community has moved. Its ${name.toLowerCase()} stayed behind and don't work any more.`)).toBeVisible();
    await expect(page.getByRole("button", { name: add })).toHaveCount(0);
  }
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
const keepTries = (page: Page, tries: [string, "password" | "passkey" | "unknown", number][]) =>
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

  await keepTries(page, [["ada1111", "password", 3], ["ada1111", "password", 2], ["ada2222", "passkey", 1], ["ada", "password", 31]]);
  await page.reload();
  await expect(told).toContainText("as ada2222, with the passkey you made when no answer came. If that isn't accepted, sign in as ada1111, with one of the passwords you chose when no answer came.");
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

test("people without a name yet are told apart in every list, and are someone new in a sentence", async ({ page }) => {
  const newcomer = (n: string, unnamed: string): Member => ({
    ...member,
    ...{ id: n.repeat(32), identity: n.repeat(32), memberKey: true, name: "someone new", unnamed, address: `m_${unnamed}@here.example`, owner: false, unverified: true },
  });
  const [one, two] = [newcomer("02", "3pom62"), newcomer("03", "k2x9qa")];
  const all = [member, one, two];
  const view = screen.view!;
  const closed: Channel = { ...channel(1, "general"), viewers: all.map((m) => m.id), overwrites: [] };
  const seen = { view: { ...view, community: { ...view.community!, channels: [closed], members: all, verification: "approval" as const } } };
  await open(page, seen, { invites: [], recentOf: { hour: 0, day: 0, week: 0 } });
  const list = page.getByRole("complementary", { name: "Members" });
  await expect(list.getByRole("button", { name: "New here, no name yet 3pom62" })).toBeVisible();
  await expect(list.getByRole("button", { name: "New here, no name yet k2x9qa" })).toBeVisible();
  // Beneath the name, which leaves no room beside it.
  const cut = (el: Element) => el.scrollWidth > el.clientWidth;
  for (const mark of ["3pom62", "k2x9qa"]) expect(await list.getByText(mark).evaluate(cut)).toBe(false);
  expect(await list.locator(".member-name").nth(1).evaluate(cut)).toBe(false);
  await pictured(page, "unnamed-list");
  await page.getByRole("button", { name: /waiting|new member/i }).first().click();
  const waiting = page.getByRole("dialog", { name: "New members" });
  await expect(waiting.getByRole("button", { name: "Approve New here, no name yet (3pom62)" })).toBeVisible();
  await expect(waiting.getByText("New here, no name yet k2x9qa")).toBeVisible();
  await pictured(page, "unnamed-waiting");
  await page.setViewportSize({ width: 390, height: 844 });
  await pictured(page, "unnamed-waiting-phone");
  await page.setViewportSize({ width: 1280, height: 800 });
  await waiting.getByRole("button", { name: "Open profile of New here, no name yet (k2x9qa)" }).click();
  await expect(page.getByRole("dialog", { name: "New here, no name yet (k2x9qa)" })).toBeVisible();
  await pictured(page, "unnamed-card");
  await page.getByRole("button", { name: "Remove…" }).click();
  await expect(page.getByRole("dialog", { name: "Remove or ban someone new (k2x9qa)" })).toBeVisible();
  await pictured(page, "unnamed-remove");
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

test("removing a device that was here first also removes what it signed in, only where that is ticked", async ({ page }) => {
  const device = (n: string, label: string, current: boolean) => ({ device: n.repeat(32), label, issuedAt: 0, current });
  const devices = [device("aa", "Phone", true), device("bb", "Old laptop", false), device("cc", "Tablet", false)] as unknown as NonNullable<Screen["home"]>["devices"];
  const signIns = [{ id: 3, device: "cc".repeat(32), claims: null, current: false, created: 0, used: 0, linkedBy: "bb".repeat(32) }];
  await open(page, { home: { ...screen.home!, devices } }, { signIns, removalErases: false });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("dialog", { name: "Settings" }).getByRole("button", { name: "Privacy and security", exact: true }).click();
  const removed = () =>
    page.workers()[0].evaluate(() => (self as unknown as { whole: { op: string; device: string }[] }).whole.filter((r) => r.op === "removeDevice").map((r) => r.device.slice(0, 2)));
  for (const tick of [false, true]) {
    await page.getByRole("button", { name: /^Remove.*Old laptop/ }).click();
    const dialog = page.getByRole("dialog", { name: "Remove Old laptop from your account?" });
    const also = dialog.getByLabel("Also remove what it signed in: Tablet");
    await expect(also).not.toBeChecked();
    if (tick) await also.check();
    await dialog.getByRole("button", { name: "Yes, remove it" }).click();
    await dialog.getByRole("button", { name: "Remove", exact: true }).click();
    await expect(dialog).toHaveCount(0);
    expect(await removed()).toEqual(tick ? ["bb", "cc", "bb"] : ["bb"]);
  }
});

test("a sign-in that was over before the person said it wasn't theirs isn't said to be signed out now", async ({ page }) => {
  for (const [left, title] of [[true, "It's signed out. Do you have your recovery key?"], [false, "That sign-in is over already. Do you have your recovery key?"]] as const) {
    await open(page, { home: { ...screen.home!, newSignIns: { ids: [1], at: Math.floor(Date.now() / 1000), device: null } } }, { notMine: left });
    await page.getByRole("region", { name: "New sign-in" }).getByRole("button", { name: "No", exact: true }).click();
    await expect(page.getByRole("dialog", { name: title })).toBeVisible();
    await page.unroute(/\/assets\/worker-[\w-]+\.js$/);
  }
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
