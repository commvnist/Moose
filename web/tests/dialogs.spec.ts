// Dialogs and settings on the built app, with a stand-in for its worker
// that shows one made-up community.

import { test, expect, type Page } from "@playwright/test";
import type { Channel, LockState, Member, Screen } from "../src/protocol";
import { watchConsole } from "./console";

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
const screen = {
  host: "here.example",
  servers: [{ host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, home: true, member: true, out: null, confirmed: true }],
  connection: "online",
  view: {
    me,
    member: true,
    removed: false,
    reading: false,
    community: {
      name: "Book club", root: "", channels: [channel(1, "general"), channel(2, "design")], categories: [], members: [member], roles: [],
      bans: [], invited: [], replicasOnHomes: true, replicaServers: [], verification: "none", automod: [], verifyWait: 0, moderates: true,
      revealingInvites: 0, permissions: 1, webhooks: [],
    },
  },
  messages: {}, former: {}, badges: {}, loaded: {}, pins: {}, pending: [], uploads: [], ready: [1, 2], earlier: [], spans: {}, reports: [],
  inviteLink: null, callCheck: false, recovery: null, recoveryUntil: 0, vaultLocked: "unknown", renamed: null, stuckIn: [], warning: null, notice: null, halted: null, banner: null, failures: 0,
  blocked: { keys: [], people: [] }, places: {},
  atHome: false, contacts: { verified: [], changed: [] }, notify: null, copies: null,
  home: {
    friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: false, devices: [],
    address: "ada@here.example", displayName: "Ada", moved: null, notice: null,
    heardMove: null, heardKeys: false, signedOut: [],
  },
} as unknown as Screen;

const lock = { pin: null, passkey: null, idle: 0, remote: false } as unknown as LockState;

async function open(page: Page, changed: Partial<Screen> = {}) {
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: true }, lockState: ${JSON.stringify(lock)} };
        onmessage = ({ data: { id, request } }) => {
          const reply = (reply) => postMessage({ id, reply });
          if (request.op === "moveCommunity") return void (self.answerMove = reply);
          reply({ ok: true, value: answers[request.op] ?? null });
          if (request.op === "init") postMessage({ type: "screen", change: { set: ${JSON.stringify({ ...screen, ...changed })} } });
        };`,
    }),
  );
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible();
}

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
  await dialog.getByLabel("Status").fill("On a train");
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
  await expect(dialog.getByLabel("Status")).toHaveValue("On a train");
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
