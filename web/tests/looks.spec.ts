// What has to stay readable and within reach, whatever the window, the text
// size and the name: on the built app, with a stand-in for its worker.

import { expect, test, type Page } from "@playwright/test";
import type { Channel, ConversationTab, ConversationScreen, LockState, Member, Screen, View } from "../src/protocol";
import { watchConsole } from "./console";
import { baseScreen } from "./fake/screen";
import { permissionsOf } from "./fake/permissions";

watchConsole();

const LONG = "Bartholomew Featherstonehaugh-Cholmondeley";
const who = (n: number) => String(n).padStart(2, "0").repeat(32);
const member = (n: number, name: string, more: Partial<Member> = {}): Member => ({
  ...{ id: who(n), identity: who(n), memberKey: false, name, address: `member${n}@a-rather-long-server-name.example`, nickname: "", owner: n === 1, roles: [] },
  ...{ timeoutUntil: 0, online: true, joinedAt: 0, unverified: false, bot: null },
  ...more,
});
const channel = (id: number, name: string, topic = ""): Channel => ({
  ...{ id, name, topic, kind: "text", forum: false, category: null, position: id },
  ...{ canView: true, canSend: true, canMentionEveryone: true, canAttach: true, canManageMessages: true, canConnect: true, canSpeak: true, canVideo: true, canShareScreen: true },
  ...{ slowmode: 0, slowWait: 0, voice: [], callStarted: null, overwrites: [], synced: true, viewers: null },
});
const view = (name: string, channels: Channel[], members: Member[]): View => ({
  ...{ me: who(1), member: true, removed: false, reading: false, hubClears: true, serverAhead: 0, newestSent: 0 },
  community: {
    ...{ name, root: "", namesKey: null, channels, categories: [], members, roles: [], bans: [], invited: [], replicasOnHomes: true, replicaServers: [] },
    ...{ verification: "none", automod: [], verifyWait: 0, moderates: true, revealingInvites: 0, messageTimer: 0, mayChangeTimer: false, offeredTo: null },
    ...{ permissions: permissionsOf("manageServer"), webhooks: [] },
  },
});
const ada = member(1, "Ada");
const tab = (n: number, name: string): ConversationTab =>
  ({ key: `c${n}`, name, kind: "direct", replaced: false, unread: false, count: 0, mentions: 0, muted: false, heard: true, call: null, other: { online: true } }) as unknown as ConversationTab;
const talk = (n: number, name: string) =>
  ({
    ...{ key: `c${n}`, name, kind: "direct", blocked: null, connection: "online", view: view(name, [channel(1, "chat")], [ada, member(n, name)]) },
    ...{ messages: { 1: [] }, pending: [], uploads: [], ready: [1], waiting: [], awaits: {}, lacking: [], earlier: [], spans: {}, notice: null, gone: false, replaced: false },
    ...{ joining: null, invited: [], people: {}, host: "here.example", moveTo: [], homes: [], keptAtHome: true, network: [], reading: null, keyChange: null, readFrom: null },
  }) as unknown as ConversationScreen;

async function open(page: Page, more: Partial<Screen>, talking: ReturnType<typeof talk> | null = null) {
  const friends = [member(2, "Maren Holt"), member(3, LONG), member(4, "أميرة حداد")];
  const screen: Screen = {
    ...baseScreen(),
    host: "here.example",
    servers: [{ host: "here.example", name: "Book club", connection: "online", unread: true, mentions: 0, home: true, member: true, out: null, confirmed: true, heard: true }],
    view: view("Book club", [channel(1, "general", "What we read this month, and where we meet to talk about it")], [ada, ...friends, member(5, "Weather bot", { bot: { commands: [], grants: [], reads: [1] } })]),
    ready: [1],
    contacts: { verified: [who(2), who(3)], changed: [] },
    home: {
      friends: friends.map((f, i) => ({ identity: f.identity, hex: f.id, address: f.address, name: f.name, conversation: `c${i + 2}`, waiting: false })),
      ...{ requests: [], asked: [], conversations: friends.map((f, i) => tab(i + 2, f.name)), conversation: talking, dmsAtHome: false, devices: [] },
      ...{ address: "ada@here.example", displayName: "Ada", moved: null, notice: null, passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false },
      ...{ listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [] },
    } as unknown as Screen["home"],
    ...more,
  };
  const lock = { pin: null, passkey: null, idle: 0, remote: false } as unknown as LockState;
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: true }, lockState: ${JSON.stringify(lock)}, invites: [] };
        onmessage = ({ data: { id, request } }) => {
          postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });
          if (request.op === "init") postMessage({ type: "screen", change: { set: ${JSON.stringify(screen)} } });
        };`,
    }),
  );
  await expect(() => page.goto("/")).toPass();
  await expect(page.locator(".app")).toBeVisible();
}

const textSize = (page: Page, size: string) => page.evaluate((size) => void (document.documentElement.dataset.text = size), size);
/// How wide what is shown of `selector` is, and how wide it would be whole.
const room = (page: Page, selector: string) =>
  page.locator(selector).evaluate((e) => {
    const all = document.createRange();
    all.selectNodeContents(e);
    return { shown: e.getBoundingClientRect().width, whole: all.getBoundingClientRect().width };
  });
/// The buttons of the bar over a conversation, all within the window.
async function withinReach(page: Page) {
  const width = page.viewportSize()!.width;
  for (const button of await page.locator(".channel-header button:visible").all()) {
    const box = (await button.boundingBox())!;
    expect(box.x, await button.getAttribute("aria-label") ?? "").toBeGreaterThanOrEqual(0);
    expect(box.x + box.width, await button.getAttribute("aria-label") ?? "").toBeLessThanOrEqual(width);
  }
}

test.describe("under a finger", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 360, height: 740 } });

  test("a phone shows whom a conversation is with, beside every button and at every text size", async ({ page }) => {
    await open(page, { atHome: true }, talk(2, "Maren Holt"));
    const name = await room(page, ".channel-header .channel-name");
    expect(name.shown).toBeGreaterThanOrEqual(name.whole - 1);
    await withinReach(page);
    await textSize(page, "largest");
    const large = await room(page, ".channel-header .channel-name");
    expect(large.shown).toBeGreaterThanOrEqual(large.whole - 1);
    await withinReach(page);
  });

  test("a hint too long for the message field ends with dots", async ({ page }) => {
    await open(page, { atHome: true }, talk(3, LONG));
    const hint = await page.locator(".composer textarea").evaluate((e) => {
      const { overflowX, textOverflow, whiteSpace } = getComputedStyle(e, "::placeholder");
      return { overflowX, textOverflow, whiteSpace };
    });
    expect(hint).toEqual({ overflowX: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" });
  });

  test("a friend's name has the row's width, over the buttons where they don't fit beside it", async ({ page }) => {
    await open(page, { atHome: true });
    for (const width of [360, 768]) {
      await page.setViewportSize({ width, height: 900 });
      if (width === 360) await page.locator(".channel", { hasText: "Friends" }).click();
      for (const name of ["Maren Holt", LONG]) {
        const box = (await page.locator(".people .who strong", { hasText: name }).boundingBox())!;
        expect(box.height, `${name} at ${width}`).toBeLessThan(name === LONG ? 50 : 26);
      }
    }
  });

  test("the field for a friend's address keeps its width beside large text", async ({ page }) => {
    await open(page, { atHome: true });
    await page.locator(".channel", { hasText: "Friends" }).click();
    await textSize(page, "largest");
    expect((await page.locator(".add-friend input").boundingBox())!.width).toBeGreaterThan(200);
  });
});

test("a channel's name is whole before its topic, bots or words take room", async ({ page }) => {
  await page.setViewportSize({ width: 768, height: 800 });
  await open(page, {});
  const name = await room(page, ".channel-header .channel-name");
  expect(name.shown).toBeGreaterThanOrEqual(name.whole - 1);
  await expect(page.locator(".channel-bots")).toBeVisible();
  await textSize(page, "largest");
  const large = await room(page, ".channel-header .channel-name");
  expect(large.shown).toBeGreaterThanOrEqual(large.whole - 1);
  await withinReach(page);
});
