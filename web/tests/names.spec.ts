// Names this device can't read, a channel opened against the rules, and
// from which saved lists a device started: what the screens say and ask for,
// on the built app with a stand-in for its worker.

import { expect, test, type Page } from "@playwright/test";
import { CLOSED, hasUnread, namesClosed, readable } from "../src/names";
import { permissionsOf } from "./fake/permissions";
import type { Channel, LockState, Member, Role, Screen, View } from "../src/protocol";
import { risen, startedOlder, type Rises } from "../src/starts";
import { watchConsole } from "./console";
import { baseScreen } from "./fake/screen";

watchConsole();

const me = "01".repeat(32);
const sam = "02".repeat(32);

const channel = (id: number, name: string, kind: "text" | "voice" = "text"): Channel => ({
  ...{ id, name, topic: "", kind, forum: false, category: null, position: id },
  ...{ canView: true, canSend: true, canMentionEveryone: true, canAttach: true, canManageMessages: true, canConnect: true, canSpeak: true, canVideo: true, canShareScreen: true },
  ...{ slowmode: 0, slowWait: 0, voice: [], callStarted: null, overwrites: [], synced: true, viewers: null },
});
const member = (id: string, name: string): Member => ({
  ...{ id, identity: id, memberKey: false, name, address: `${name.toLowerCase()}@here.example`, nickname: "", owner: false, roles: [] },
  ...{ timeoutUntil: 0, online: true, joinedAt: 0, unverified: false, bot: null },
});
const role = (id: number, name: string): Role => ({ id, name, color: 0, permissions: 0, everyone: id === 0, hoist: false, mentionable: false }) as Role;

type Community = NonNullable<View["community"]>;
const community = (changed: Partial<Community>): Community => ({
  ...{ name: "Book club", root: "", namesKey: null, channels: [channel(1, CLOSED), channel(2, CLOSED), channel(3, CLOSED, "voice")], categories: [] },
  ...{ members: [member(me, "Ada"), member(sam, "Sam")], roles: [role(5, CLOSED), role(0, "everyone")], bans: [], invited: [], replicasOnHomes: true, replicaServers: [] },
  ...{ verification: "none", automod: [], verifyWait: 0, moderates: false, revealingInvites: 0, messageTimer: 0, mayChangeTimer: false, offeredTo: null },
  ...{ permissions: permissionsOf("manageServer", "manageChannels", "manageRoles"), webhooks: [] },
  ...changed,
});

async function open(page: Page, changed: Partial<Community>, more: Partial<Screen> = {}) {
  const screen: Screen = {
    ...baseScreen(),
    host: "here.example",
    servers: [{ host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, home: true, member: true, out: null, confirmed: true, heard: true }],
    view: { me, member: true, removed: false, reading: false, hubClears: true, serverAhead: 0, newestSent: 0, community: community(changed) },
    ready: [1, 2],
    ...more,
  };
  const lock = { pin: null, passkey: null, idle: 0, remote: false } as unknown as LockState;
  await page.unroute(/\/assets\/worker-[\w-]+\.js$/);
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: true }, lockState: ${JSON.stringify(lock)}, act: true };
        self.asked = [];
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request);
          postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });
          if (request.op === "init") postMessage({ type: "screen", change: { set: ${JSON.stringify(screen)} } });
        };`,
    }),
  );
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible();
}

const asked = (page: Page, op: string) =>
  page.workers()[0].evaluate((op) => (self as unknown as { asked: { op: string }[] }).asked.filter((r) => r.op === op), op);

/// The page as it is, in the light theme and the dark one, and as wide as a
/// phone, on its list where `list`.
async function look(page: Page, name: string, list = false) {
  const dir = process.env.E2E_SHOTS;
  for (const [width, height] of [[1280, 720], [360, 740]] as const) {
    await page.setViewportSize({ width, height });
    const back = page.getByRole("button", { name: "Channels", exact: true });
    if (width === 360 && list && (await back.isVisible())) await back.click();
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.waitForTimeout(300);
      if (dir) await page.screenshot({ path: `${dir}/${name}${width === 360 ? "-phone-360" : ""}${colorScheme === "dark" ? "-dark" : ""}.png` });
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `${name} at ${width}`).toBe(true);
  }
  await page.setViewportSize({ width: 1280, height: 720 });
}

const GIVE = "Give new names…";

test("everything is named anew beside others only from the dialog that says so", async ({ page }) => {
  await open(page, { mayNameAnew: true });
  await expect(page.getByText("or you can name everything anew.")).toBeVisible();
  await look(page, "92-names-anew", true);
  await page.getByRole("button", { name: GIVE }).click();
  const dialog = page.getByRole("dialog", { name: "Give new names" });
  const save = dialog.getByRole("button", { name: "Save names" });
  await expect(save).toBeDisabled();
  await expect(dialog.getByText("their next message brings back those you leave out")).toBeVisible();
  await dialog.getByLabel("Text channel 2").fill("Book Talk");
  await dialog.getByLabel("Voice channel").fill("Reading Room");
  await dialog.getByLabel("Role").fill("Readers");
  await look(page, "93-names-anew-dialog");
  await save.click();
  await expect(dialog).toHaveCount(0);
  expect((await asked(page, "act")).map((r) => (r as unknown as { action: unknown }).action)).toEqual([
    { kind: "editChannel", channel: 2, name: "book-talk", anew: true },
    { kind: "editChannel", channel: 3, name: "Reading Room", anew: true },
    { kind: "editRole", role: 5, name: "Readers", anew: true },
  ]);
});

test("where nobody else can bring the names back, or some are there, new ones are ordinary changes", async ({ page }) => {
  for (const changed of [{ namesLost: true, mayNameAnew: true }, { namesLost: true, namesKey: "a2V5" }, { namesKey: "a2V5" }]) {
    await open(page, changed);
    await page.getByRole("button", { name: GIVE }).click();
    await page.getByLabel("Text channel 1").fill("lobby");
    await page.getByRole("button", { name: "Save names" }).click();
    await expect.poll(() => asked(page, "act")).toEqual([expect.objectContaining({ action: { kind: "editChannel", channel: 1, name: "lobby" } })]);
  }
});

test("an ordinary edit of a channel whose name can't be read neither writes a name nor asks for new ones", async ({ page }) => {
  await open(page, { mayNameAnew: true });
  await page.locator(".channel-row", { has: page.getByRole("button", { name: CLOSED }) }).first().locator("button.edit").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Channel name")).toHaveValue("");
  await dialog.getByLabel("Topic").fill("What we read");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect.poll(() => asked(page, "act")).toEqual([expect.objectContaining({ action: { kind: "editChannel", channel: 1, topic: "What we read" } })]);
});

test("who may not name the channels isn't told that they can", async ({ page }) => {
  for (const permissions of [permissionsOf("manageServer"), 0]) {
    await open(page, { mayNameAnew: permissions !== 0, permissions });
    await expect(page.getByText("A message from another member brings them back.")).toBeVisible();
    await expect(page.getByRole("button", { name: GIVE })).toHaveCount(0);
  }
});

test("each name that can't be read says so, also beside those that can", () => {
  const view = { community: community({ namesKey: "a2V5", channels: [{ ...channel(1, "…"), topic: "⋯" }, channel(2, "plans")], roles: [], members: [{ ...member(me, "Ada"), nickname: "…" }] }) } as unknown as View;
  const waits = readable(structuredClone(view));
  expect(waits.community!.channels.map((c) => [c.name, c.topic])).toEqual([["Loading…", ""], ["plans", ""]]);
  expect(waits.community!.members[0].nickname).toBe("");
  expect([hasUnread(waits), namesClosed(waits), namesClosed(readable(view, true))]).toEqual([true, false, true]);
});

test("a channel opened against the rules says who did it, and sends only once asked to", async ({ page }) => {
  const opened = { ...channel(1, "plans"), opened: { by: sam, entry: 42 } };
  const pending = [{ key: "k", channel: 1, text: "for us alone", at: 1_700_000_000, files: [], failed: false }];
  await open(page, { channels: [opened, channel(2, "general")], roles: [role(0, "everyone")] }, { pending });
  const notice = page.getByText("Sam opened #plans to people who couldn't see it, without the right to.");
  await expect(notice).toBeVisible();
  await expect(page.getByRole("img", { name: "Waiting: read the notice below" })).toBeVisible();
  await look(page, "95-channel-opened");
  await page.getByRole("button", { name: "Who can see it…" }).click();
  await expect(page.getByRole("dialog", { name: "#plans" }).getByRole("heading", { name: "Permissions", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  expect(await asked(page, "sendAnyway")).toEqual([]);
  await page.getByRole("button", { name: "Send anyway" }).click();
  await expect.poll(() => asked(page, "sendAnyway")).toEqual([{ op: "sendAnyway", channel: 1, entry: 42 }]);
  await page.getByRole("button", { name: "general", exact: true }).click();
  await expect(notice).toHaveCount(0);

  await open(page, { channels: [opened], permissions: 0 });
  await expect(page.getByText("Ask whoever runs this community")).toBeVisible();
  await expect(page.getByRole("button", { name: "Who can see it…" })).toHaveCount(0);
});

test("a device started from older lists only where newer ones had been seen well before it was added", () => {
  const minute = 60_000;
  const now = 1_700_000_000_000;
  let rises: Rises | undefined;
  for (const [n, ago] of [[3, 300], [3, 200], [5, 100], [8, 2]]) rises = risen(rises, n, now - ago * minute);
  expect(rises).toEqual([[3, now - 300 * minute], [5, now - 100 * minute], [8, now - 2 * minute]]);
  const added = (ago: number) => [{ device: "phone", issuedAt: (now - ago * minute) / 1000 }];
  const older = (n: number, ago: number) => startedOlder({ phone: n }, added(ago), rises, now).length > 0;
  expect([older(4, 50), older(5, 50), older(3, 150), older(2, 150)]).toEqual([true, false, false, true]);
  // The newest rise is too near to tell by, also by a clock that is ahead.
  expect([older(5, 0), older(5, -600), older(4, -600)]).toEqual([false, false, true]);
  // One that says nothing, and nothing seen by then.
  expect([startedOlder({}, added(50), rises, now), startedOlder({ phone: 0 }, added(400), rises, now), startedOlder({ phone: 0 }, added(50), undefined, now)]).toEqual([[], [], []]);
  for (let n = 9; n < 200; n++) rises = risen(rises, n, now + n);
  expect(rises!.length).toBe(40);
});
