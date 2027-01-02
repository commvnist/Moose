// Names this device can't read, a channel opened against the rules, and
// from which saved lists a device started: what the screens say and ask for,
// on the built app with a stand-in for its worker.

import { expect, test, type Page } from "@playwright/test";
import { CLOSED, hasUnread, namesClosed, readable } from "../src/shared/names";
import { permissionsOf } from "./fake/permissions";
import type { Channel, LockState, Member, Role, Screen, View } from "../src/shared/protocol";
import { judgeStarts, risen, type Rises } from "../src/shared/starts";
import { watchConsole } from "./console";
import { baseScreen } from "./fake/screen";

watchConsole();

const me = "01".repeat(32);
const sam = "02".repeat(32);
const eve = "03".repeat(32);

const channel = (id: number, name: string, kind: "text" | "voice" = "text"): Channel => ({
  ...{ id, name, topic: "", kind, forum: false, category: null, position: id },
  ...{ canView: true, canSend: true, canMentionEveryone: true, canAttach: true, canManageMessages: true, canConnect: true, canSpeak: true, canVideo: true, canShareScreen: true },
  ...{ slowmode: 0, slowmodeExempt: true, slowWait: 0, voice: [], callStarted: null, overwrites: [], synced: true, viewers: null },
});
const member = (id: string, name: string): Member => ({
  ...{ id, name, named: true, owner: false, roles: [] },
  ...{ timeoutUntil: 0, online: true, joinedAt: 0, unverified: false, bot: null },
});
const role = (id: number, name: string): Role => ({ id, name, color: 0, permissions: 0, everyone: id === 0, hoist: false, mentionable: false }) as Role;

type Community = NonNullable<View["community"]>;
const community = (changed: Partial<Community>): Community => ({
  ...{ name: "Book club", root: "", namesKey: null, channels: [channel(1, CLOSED), channel(2, CLOSED), channel(3, CLOSED, "voice")], categories: [] },
  ...{ members: [member(me, "Ada"), member(sam, "Sam")], roles: [role(5, CLOSED), role(0, "everyone")], bans: [], invited: [] },
  ...{ verification: "none", automod: [], verifyWait: 0, moderates: false, messageTimer: 0, mayChangeTimer: false, offeredTo: null, deputy: null },
  ...{ permissions: permissionsOf("manageServer", "manageChannels", "manageRoles") },
  ...changed,
});

async function open(page: Page, changed: Partial<Community>, more: Partial<Screen> = {}) {
  const screen: Screen = {
    ...baseScreen(),
    host: "here.example",
    server: { host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, member: true, out: null, confirmed: true, heard: true },
    view: { me, member: true, removed: false, hubClears: true, serverAhead: 0, newestSent: 0, community: community(changed) },
    ready: [1, 2],
    ...more,
  };
  const lock = { pin: null, idle: 0, remote: false } as unknown as LockState;
  await page.unroute(/\/assets\/worker-[\w-]+\.js$/);
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: true }, lockState: ${JSON.stringify(lock)}, act: true, nameAnew: true, invites: [], recentOf: { hour: 0, day: 0, week: 0 } };
        self.asked = [];
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request);
          postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });
          if (request.op === "init") postMessage({ type: "screen", change: { set: ${JSON.stringify(screen)} } });
        };`,
    }),
  );
  // Leaving the phone's width steps the history back, which calls off a
  // page opened that moment.
  await expect(() => page.goto("/")).toPass();
  await expect(page.getByRole("heading", { name: more.atHome ? "Home" : "Book club" })).toBeVisible();
}

const asked = (page: Page, op: string) =>
  page.workers()[0].evaluate((op) => (self as unknown as { asked: { op: string }[] }).asked.filter((r) => r.op === op), op);

/// The page as it is, in the light theme and the dark one, and as wide as a
/// phone, on its list where `list`.
async function look(page: Page, name: string, list = false) {
  const dir = process.env.E2E_SHOTS;
  for (const [width, height] of [[1280, 720], [390, 844], [360, 740]] as const) {
    await page.setViewportSize({ width, height });
    const back = page.getByRole("button", { name: "Channels", exact: true });
    if (width < 1280 && list && (await back.isVisible())) await back.click();
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      // The mark of what waits fades in after a second.
      await page.waitForTimeout(1_300);
      if (dir) await page.screenshot({ path: `${dir}/${name}${width < 1280 ? `-phone-${width}` : ""}${colorScheme === "dark" ? "-dark" : ""}.png` });
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `${name} at ${width}`).toBe(true);
  }
  await page.setViewportSize({ width: 1280, height: 720 });
}

const GIVE = "Give new names…";

test("everything is named anew beside others only from the dialog that says so", async ({ page }) => {
  await open(page, { mayNameAnew: true });
  await expect(page.getByText("If nobody has them any more, name everything anew.")).toBeVisible();
  await look(page, "92-names-anew", true);
  await page.getByRole("button", { name: GIVE }).click();
  const dialog = page.getByRole("dialog", { name: "Give new names" });
  const save = dialog.getByRole("button", { name: "Save names" });
  await expect(save).toBeDisabled();
  await expect(dialog.getByText("A new name replaces the old one for everyone, also for those who can still read it.")).toBeVisible();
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

for (const [when, changed] of [
  ["nobody else can bring the names back", { namesLost: true, mayNameAnew: true }],
  ["nobody can bring back those left", { namesLost: true, namesKey: "a2V5" }],
  ["some names are there", { namesKey: "a2V5" }],
] as const) {
  test(`where ${when}, new ones are ordinary changes`, async ({ page }) => {
    await open(page, changed);
    await page.getByRole("button", { name: GIVE }).click();
    const replaces = page.getByText("A new name replaces the old one for everyone", { exact: false });
    await expect(replaces).toHaveCount("namesLost" in changed ? 0 : 1);
    await page.getByLabel("Text channel 1").fill("lobby");
    await page.getByRole("button", { name: "Save names" }).click();
    await expect.poll(() => asked(page, "act")).toEqual([expect.objectContaining({ action: { kind: "editChannel", channel: 1, name: "lobby" } })]);
  });
}

test("an ordinary edit of a channel whose name can't be read neither writes a name nor asks for new ones", async ({ page }) => {
  await open(page, { mayNameAnew: true });
  await page.locator(".channel-row", { has: page.getByRole("button", { name: CLOSED }) }).first().locator("button.edit").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel("Channel name")).toHaveValue("");
  await dialog.getByLabel("Topic").fill("What we read");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect.poll(() => asked(page, "act")).toEqual([expect.objectContaining({ action: { kind: "editChannel", channel: 1, topic: "What we read" } })]);
});

test("an ordinary edit of a category or role whose name can't be read opens with none and writes none", async ({ page }) => {
  await open(page, { channels: [channel(1, "plans")], categories: [{ id: 7, name: CLOSED, canRead: true, position: 0, overwrites: [] }, { id: 8, name: "Books", canRead: true, position: 1, overwrites: [] }] });
  await page.getByRole("button", { name: `Edit category ${CLOSED}` }).click();
  const dialog = page.getByRole("dialog", { name: `Edit ${CLOSED}` });
  await expect(dialog.getByLabel("Category name")).toHaveValue("");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  await dialog.getByLabel("Category name").fill("Novels");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect.poll(() => asked(page, "act")).toEqual([expect.objectContaining({ action: { kind: "editCategory", category: 7, name: "Novels" } })]);

  await page.getByRole("button", { name: "Community settings" }).click();
  await page.getByRole("button", { name: "Roles", exact: true }).click();
  await expect(page.getByLabel("Role name")).toHaveValue("");
  await page.getByLabel("Role colour").fill("#112233");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect.poll(async () => (await asked(page, "act")).at(-1)).toEqual(expect.objectContaining({ action: { kind: "editRole", role: 5, color: 0x112233 } }));
});

test("who manages roles alone is offered new names for those alone", async ({ page }) => {
  await open(page, { mayNameAnew: true, permissions: permissionsOf("manageServer", "manageRoles") });
  await expect(page.getByText("If nobody has them any more, name the roles anew.")).toBeVisible();
  await page.getByRole("button", { name: GIVE }).click();
  await expect(page.getByRole("dialog", { name: "Give new names" }).getByRole("textbox")).toHaveCount(1);
  await expect(page.getByLabel("Role", { exact: true })).toBeVisible();
});

test("who may not name the channels isn't told that they can", async ({ page }) => {
  for (const permissions of [permissionsOf("manageServer"), 0]) {
    await open(page, { mayNameAnew: permissions !== 0, permissions });
    await expect(page.getByText("The names here come with the next message someone else writes.")).toBeVisible();
    await expect(page.getByRole("button", { name: GIVE })).toHaveCount(0);
  }
});

test("a member who manages nothing starts the names anew once nobody came for long, and everyone sees who did", async ({ page }) => {
  const START = "Start names anew…";
  await open(page, { permissions: 0, nameAnewAt: Date.now() + 2 * 86_400_000 });
  await expect(page.getByText(/If nobody comes who has them, you can start new ones on /)).toBeVisible();
  await expect(page.getByRole("button", { name: START })).toHaveCount(0);
  await look(page, "121-names-wait", true);
  await open(page, { permissions: 0, nameAnewAt: Date.now() + 9_000 });
  await expect(page.getByRole("button", { name: START })).toHaveCount(0);
  await page.getByRole("button", { name: START }).click({ timeout: 15_000 });
  expect(await asked(page, "nameAnew")).toEqual([]);
  await look(page, "122-names-start");
  await page.getByRole("alertdialog", { name: "Start the names anew?" }).getByRole("button", { name: "Start anew" }).click();
  await expect.poll(() => asked(page, "nameAnew")).toHaveLength(1);
  await expect(page.getByText("Whoever manages this community can give new names now.")).toBeVisible();

  const now = Date.now() / 1000;
  await open(page, { permissions: 0, namedAnew: { by: sam, at: now - 86_400 } });
  await expect(page.getByText(/^Sam started the names here anew on /)).toBeVisible();
  await look(page, "123-names-started", true);
  await open(page, { namedAnew: { by: sam, at: now - 8 * 86_400 } });
  await expect(page.getByText(/started the names here anew/)).toHaveCount(0);
});

test("anyone in a group starts its name anew once nobody came for long", async ({ page }) => {
  const key = "c0".repeat(32);
  const group = (nameAnewAt: number | null): Partial<Screen> => {
    const view: View = { me, member: true, removed: false, hubClears: true, serverAhead: 0, newestSent: 0, community: community({ name: "", nameAnewAt, channels: [channel(1, "")], roles: [role(0, "everyone")] }) };
    const listed = { key, name: "New group with Sam", kind: "group" as const, replaced: false };
    return {
      atHome: true,
      home: {
        ...{ friends: [], requests: [], asked: [], devices: [], address: "ada@here.example", hex: "01".repeat(32), name: "Ada", notice: null, passwordChanged: null, newSignIns: null },
        ...{ listsChangedAt: null, listsFrom: null, lacking: null, renewalDue: false, newCode: false },
        conversations: [{ ...listed, unread: false, count: 0, mentions: 0, call: null, muted: false, heard: true, other: null }],
        conversation: {
          ...{ ...listed, connection: "online", view, messages: {}, pending: [], uploads: [], ready: [1], waiting: [], awaits: {}, lacking: [], earlier: [], spans: {}, notice: null, gone: false },
          ...{ joining: null, invited: [], people: {}, host: "here.example", blocked: null },
        },
      },
    };
  };
  const details = page.getByRole("dialog", { name: "Group details" });
  const show = async (at: number | null) => {
    await open(page, {}, group(at));
    await page.getByRole("button", { name: "Group details" }).click();
  };
  await show(Date.now() + 2 * 86_400_000);
  await expect(details.getByText(/If nobody whose app can comes, you can start it anew on /)).toBeVisible();
  await expect(details.getByLabel("Group name")).toHaveCount(0);
  await look(page, "124-group-name-start");
  await show(Date.now() - 1);
  await look(page, "125-group-name-due");
  await details.getByRole("button", { name: "Start name anew…" }).click();
  await page.getByRole("alertdialog", { name: "Start the group's name anew?" }).getByRole("button", { name: "Start anew" }).click();
  await expect.poll(() => asked(page, "nameAnew")).toEqual([expect.objectContaining({ key })]);
  await show(null);
  await expect(details.getByLabel("Group name")).toBeVisible();
});

test("each name that can't be read says so, also beside those that can", () => {
  const view = { community: community({ namesKey: "a2V5", channels: [{ ...channel(1, "…"), topic: "⋯" }, channel(2, "plans")], roles: [], members: [member(me, "Ada"), { ...member(sam, "…"), named: false }] }) } as unknown as View;
  const waits = readable(structuredClone(view));
  expect(waits.community!.channels.map((c) => [c.name, c.topic])).toEqual([["Loading…", ""], ["plans", ""]]);
  expect(waits.community!.members.map((m) => m.name)).toEqual(["Ada", "Someone 02020202"]);
  expect([hasUnread(waits), namesClosed(waits), namesClosed(readable(view, true))]).toEqual([true, false, true]);
});

test("a channel one can't see has no name, and none is waited for", () => {
  const categories = [{ id: 7, name: "…", canRead: false, position: 0, overwrites: [] }];
  const view = { community: community({ namesKey: "a2V5", channels: [{ ...channel(1, "…"), canView: false }, channel(2, "plans")], categories, roles: [] }) } as unknown as View;
  const shown = readable(view, true);
  expect(shown.community!.channels.map((c) => c.name)).toEqual(["Hidden channel", "plans"]);
  expect(shown.community!.categories.map((c) => c.name)).toEqual(["Hidden category"]);
  expect([hasUnread(shown), namesClosed(shown)]).toEqual([false, false]);
});

test("a channel opened against the rules says who did it, and sends only once asked to", async ({ page }) => {
  const opened = { ...channel(1, "plans"), opened: { by: sam, entry: 42, seen: [eve], count: 1, everyone: false } };
  const members = [member(me, "Ada"), member(sam, "Sam"), member(eve, "Eve")];
  const pending = [{ key: "k", channel: 1, text: "for us alone", at: 1_700_000_000, files: [], failed: false }];
  await open(page, { channels: [opened, channel(2, "general")], roles: [role(0, "everyone")], members }, { pending });
  const notice = page.getByText("Sam let people into #plans, a channel Sam can't see.");
  await expect(notice).toBeVisible();
  await expect(page.getByRole("img", { name: "Waiting: read the notice below" })).toBeVisible();
  await expect(page.getByText("Eve can see it now.")).toBeVisible();
  await look(page, "95-channel-opened");
  await page.getByRole("button", { name: "Who can see it…" }).click();
  await expect(page.getByRole("dialog", { name: "#plans" }).getByRole("heading", { name: "Permissions", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  expect(await asked(page, "sendAnyway")).toEqual([]);
  await page.getByRole("button", { name: "Send anyway" }).click();
  await expect.poll(() => asked(page, "sendAnyway")).toEqual([{ op: "sendAnyway", channel: 1, entry: 42 }]);
  await page.getByRole("button", { name: "general", exact: true }).click();
  await expect(notice).toHaveCount(0);

  const wide = { ...opened, opened: { ...opened.opened, seen: [sam, eve], count: 5, everyone: true } };
  await open(page, { channels: [wide], members, permissions: 0 });
  await expect(page.getByText("Sam, Eve and 3 more can see it now. Everyone who joins will see it too.")).toBeVisible();
  await expect(page.getByText("Ask whoever runs this community")).toBeVisible();
  await expect(page.getByRole("button", { name: "Who can see it…" })).toHaveCount(0);

  // The reader isn't told of themselves, and nobody is taken out where nobody is in.
  const words = async (set: Partial<NonNullable<Channel["opened"]>>, permissions?: number) => {
    await open(page, { channels: [{ ...opened, opened: { ...opened.opened, ...set } }], members, ...(permissions === undefined ? {} : { permissions }) });
    return page.locator(".notice.answered > span");
  };
  await expect(await words({ seen: [me, eve], count: 2 })).toContainText("Eve can see it now. Take out everyone who shouldn't see it, or send anyway.");
  await expect(await words({ seen: [me], count: 1 })).toHaveText("Sam let people into #plans, a channel Sam can't see. What you write here waits, so they don't get to read it. Check who can see it, or send anyway.");
  await expect(await words({ seen: [], count: 0, everyone: true })).toContainText("Everyone who joins will see it. Check who can see it, or send anyway.");
  await expect(await words({ by: me })).toContainText("You let people into #plans, a channel you can't see.");
  await expect(await words({ seen: [sam], count: 1 })).toContainText("a channel Sam couldn't see.");

  // Joined against the rules: removing them is all that helps.
  const remover = permissionsOf("kickMembers");
  const waits = "What you write here waits, so they don't get to read it.";
  await expect(await words({ joined: "banned" }, remover)).toHaveText(`Eve joined by an invite of Sam, who is banned. ${waits} Remove Eve, or send anyway.`);
  await expect(await words({ joined: "banned", seen: [eve, sam], count: 3 }, remover)).toContainText("joined against the rules, the first of them by an invite of");
  await expect(await words({ joined: "timedOut" }, remover)).toHaveText(`Eve joined by an invite that Sam made while timed out. ${waits} Remove Eve, or send anyway.`);
  await expect(await words({ joined: "timedOut", by: me }, remover)).toContainText("Eve joined by an invite that you made while timed out.");
  await expect(await words({ joined: "themselves", by: eve, seen: [eve, sam], count: 3 }, remover)).toHaveText(`Eve was timed out, left and joined again before that ended. 2 more joined against the rules. ${waits} Remove Eve, Sam and 1 more, or send anyway.`);
  await expect(await words({ joined: "themselves", by: eve }, permissionsOf("manageRoles"))).toHaveText(`Eve was timed out, left and joined again before that ended. ${waits} Ask whoever runs this community to remove Eve, or send anyway.`);
  await expect(page.locator(".notice.answered button")).toHaveText(["Send anyway"]);
  await words({ joined: "themselves", by: eve }, remover);
  await expect(page.getByRole("button", { name: "Who can see it…" })).toHaveCount(0);
  await look(page, "131-joined-timed-out");
  await page.getByRole("button", { name: "Remove Eve…" }).click();
  await expect(page.getByRole("dialog", { name: "Remove Eve" })).toBeVisible();
  await page.keyboard.press("Escape");

  // Also once they left.
  await open(page, { channels: [wide], members: [members[0]], permissions: 0 }, { former: { [sam]: { name: "Sam" } } });
  await expect(page.getByText("Sam let people into #plans, a channel Sam couldn't see.")).toBeVisible();
});

test("a device started from older lists only where newer ones had been seen well before it was added", () => {
  const minute = 60_000;
  const now = 1_700_000_000_000;
  let rises: Rises | undefined;
  for (const [n, ago] of [[3, 300], [3, 200], [5, 100], [8, 2]]) rises = risen(rises, n, now - ago * minute);
  expect(rises).toEqual([[3, now - 300 * minute], [5, now - 100 * minute], [8, now - 2 * minute]]);
  const older = (n: number | null, ago: number, seen = rises) => judgeStarts([{ device: "phone", addedAt: (now - ago * minute) / 1000, startedFrom: n }], [], seen, now).older.length > 0;
  expect([older(4, 50), older(5, 50), older(3, 150), older(2, 150)]).toEqual([true, false, false, true]);
  // The newest rise is too near to tell by, also by a clock that is ahead.
  expect([older(5, 0), older(5, -600), older(4, -600)]).toEqual([false, false, true]);
  // One that says nothing, and nothing seen by then.
  expect([older(null, 50), older(0, 400), older(0, 50, [])]).toEqual([false, false, false]);
  for (let n = 9; n < 200; n++) rises = risen(rises, n, now + n);
  expect(rises!.length).toBe(40);
});

/// The laptop at its clock and the phone at its: the lists are at 5 for an
/// hour, the phone signs in with them, and somebody is blocked on it 5
/// minutes later. The laptop looks each time its lists are saved.
test("a device given the newest lists raises no alarm, however far the clocks are apart", () => {
  const minute = 60_000;
  const signIn = 1_700_000_000_000;
  const seen = (phoneAhead: number, laptopAhead: number, n = 5) => {
    const laptop = (after: number) => signIn + (after + laptopAhead) * minute;
    const devices = [{ device: "phone", addedAt: (signIn + phoneAhead * minute) / 1000, startedFrom: n }];
    let rises = risen(risen(undefined, 4, laptop(-120)), 5, laptop(-60));
    let judged: string[] = judgeStarts([], [], rises, laptop(-60)).judged;
    const older: string[] = [];
    for (const [after, counter] of [[0, 5], [5, 6], [30, 7], [90, 8], [24 * 60, 9]]) {
      rises = risen(rises, counter, laptop(after));
      const now = judgeStarts(devices, judged, rises, laptop(after));
      older.push(...now.older);
      judged = now.judged;
    }
    expect(judged).toEqual(["phone"]);
    return older;
  };
  expect(seen(0, 0), "right clocks").toEqual([]);
  expect(seen(20, 0), "the phone 20 minutes ahead").toEqual([]);
  expect(seen(60, 0), "the phone an hour ahead").toEqual([]);
  expect(seen(0, -60), "the laptop an hour behind").toEqual([]);
  // One given older lists is found, and once.
  expect(seen(0, 0, 3)).toEqual(["phone"]);
  expect(seen(20, 0, 4)).toEqual(["phone"]);
});
