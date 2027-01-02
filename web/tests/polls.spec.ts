// Polls as the page counts and shows them: made in a dialog, voted on under
// the question, and what of the votes counts. The page as it is, on a made-up
// worker (tests/fake/client.ts), with no server.

import { fileURLToPath } from "node:url";
import { expect, test, type Page } from "@playwright/test";
import react from "@vitejs/plugin-react";
import { createServer, type ViteDevServer } from "vite";
import { countVotes } from "../src/shared/polls";
import type { ChatMessage, ConversationScreen, Request } from "../src/shared/protocol";
import type { Fake } from "./fake/client";
import { shippedPolicy } from "./fake/policy";
import { watchConsole } from "./console";

watchConsole();

const path = (p: string) => fileURLToPath(new URL(p, import.meta.url));
let server: ViteDevServer;
let origin: string;

test.beforeAll(async () => {
  server = await createServer({
    root: path(".."),
    configFile: false,
    logLevel: "error",
    cacheDir: path("../node_modules/.vite-polls"),
    server: { host: "127.0.0.1", port: 0, hmr: false, headers: { "content-security-policy": shippedPolicy() } },
    plugins: [
      {
        name: "stand-in",
        enforce: "pre",
        resolveId: (id) => (/^\.\.?\/client$/.test(id) ? path("./fake/client.ts") : undefined),
      },
      react(),
    ],
  });
  await server.listen();
  origin = server.resolvedUrls!.local[0];
});

test.afterAll(() => server.close());

async function open(page: Page) {
  await page.goto(`${origin}?n=20&kind=plain`);
  await expect(page.getByRole("log", { name: "Messages in general" }).locator(".message").last()).toBeVisible({ timeout: 30_000 });
}
async function asked<O extends Request["op"]>(page: Page, op: O) {
  const all = await page.evaluate(async () => {
    const src = "/src/session.ts";
    const { client } = (await import(src)) as { client: { requests: Request[] } };
    return JSON.parse(JSON.stringify(client.requests)) as Request[];
  });
  return all.filter((r): r is Extract<Request, { op: O }> => r.op === op);
}

const poll = (page: Page) => page.getByRole("group", { name: "Poll" });
const option = (page: Page, name: string) => poll(page).getByRole("button", { name: new RegExp(`^${name}\\b`) });
const counts = async (page: Page, north: number, south: number) => {
  await expect(option(page, "north").locator(".tally")).toHaveText(new RegExp(`^${north} votes?$`));
  await expect(option(page, "south").locator(".tally")).toHaveText(new RegExp(`^${south} votes?$`));
};

type Made = { several?: boolean; ends?: number };

/// A poll of another member's, north or south; answers its number. `ends`:
/// how many seconds from now it ends.
const arrives = (page: Page, made: Made = {}) =>
  page.evaluate(({ several, ends }) => {
    const { fake } = window as unknown as { fake: Fake };
    const endsAt = ends === undefined ? null : Math.floor(Date.now() / 1000) + ends;
    return fake.arrive({ text: "Where to?", poll: { options: ["north", "south"], several: !!several, endsAt } });
  }, made);

/// Another member's vote on poll `id`, taken by the server `ago` seconds ago.
const voted = (page: Page, id: number, choices: number[], ago = 0) =>
  page.evaluate(
    ([id, choices, ago]) => {
      const { fake } = window as unknown as { fake: Fake };
      const serverTime = Math.floor(Date.now() / 1000) - ago;
      fake.arrive({ vote: { target: id, choices }, targetRef: `ref${id}`, serverTime });
    },
    [id, choices, ago] as const,
  );

async function makes(page: Page, question: string) {
  await page.getByRole("button", { name: "Add a poll" }).click();
  const dialog = page.getByRole("dialog", { name: "New poll" });
  await expect(dialog.getByRole("button", { name: "Send poll" })).toBeDisabled();
  await dialog.getByLabel("Question").fill(question);
  await dialog.getByLabel("Option 1").fill("north");
  await dialog.getByLabel("Option 2").fill("south");
  await dialog.getByRole("button", { name: "Send poll" }).click();
  await expect(dialog).toHaveCount(0);
}

test("a changed vote counts once", async ({ page }) => {
  await open(page);
  const id = await arrives(page);
  await expect(poll(page).getByText("Everyone here can see who voted for what.")).toBeVisible();
  await option(page, "north").click();
  await counts(page, 1, 0);
  await expect(option(page, "north")).toHaveAttribute("aria-pressed", "true");
  await option(page, "south").click();
  await counts(page, 0, 1);

  // How much of its line each option's bar fills.
  const filled = () => page.locator(".poll-bar").evaluateAll((bars) => bars.map((b) => Math.round((100 * b.firstElementChild!.clientWidth) / b.clientWidth)));
  await expect.poll(filled).toEqual([0, 100]);

  await voted(page, id, [0]);
  await counts(page, 1, 1);
  await expect.poll(filled).toEqual([50, 50]);
  await voted(page, id, [1]);
  await counts(page, 0, 2);
  await expect.poll(async () => (await asked(page, "vote")).map((r) => r.choices)).toEqual([[0], [1]]);
});

test("a vote taken back counts nothing", async ({ page }) => {
  await open(page);
  await arrives(page);
  await option(page, "north").click();
  await counts(page, 1, 0);
  await option(page, "north").click();
  await counts(page, 0, 0);
  await expect(option(page, "north")).toHaveAttribute("aria-pressed", "false");
  await expect.poll(async () => (await asked(page, "vote")).map((r) => r.choices)).toEqual([[0], []]);
});

test("two choices in a poll of one count nothing", async ({ page }) => {
  await open(page);
  const id = await arrives(page);
  await voted(page, id, [0]);
  await counts(page, 1, 0);
  // It takes the place of the one before all the same.
  await voted(page, id, [0, 1]);
  await counts(page, 0, 0);
});

test("a vote after the end doesn't count", async ({ page }) => {
  await open(page);
  const id = await arrives(page, { ends: -10 });
  await voted(page, id, [0], 20);
  await counts(page, 1, 0);
  await voted(page, id, [1]);
  // Once what came after it shows, so has what it counts for.
  await page.evaluate(() => (window as unknown as { fake: Fake }).fake.arrive({ text: "after the late one" }));
  await expect(page.getByRole("article").filter({ hasText: "after the late one" })).toBeVisible();
  await counts(page, 1, 0);
  await expect(poll(page)).toContainText("Poll ended.");
  await expect(option(page, "north")).toBeDisabled();
});

test("a vote for a poll in another channel doesn't count", () => {
  const message = (id: number, more: Partial<ChatMessage>): ChatMessage => ({ id, channel: 1, sender: "a", sentAt: 0, serverTime: 0, text: "", attachments: [], ...more });
  const asks = message(1, { ref: "r", poll: { options: ["north", "south"], several: false, endsAt: null } });
  const vote = (id: number, channel: number, sender: string) => message(id, { channel, sender, vote: { target: 1, choices: [0] }, targetRef: "r" });
  expect(countVotes(asks, [vote(2, 2, "b"), vote(3, 1, "c")], "b", 0)).toEqual({ voters: [["c"], []], mine: [], ended: false });
});

test("a poll works in a channel, a thread and a conversation", async ({ page }) => {
  await open(page);
  await makes(page, "In the channel?");
  await option(page, "north").click();
  await counts(page, 1, 0);
  expect((await asked(page, "send"))[0]).toMatchObject({ channel: 1, text: "In the channel?", poll: { options: ["north", "south"], several: false, endsAt: null } });

  await page.locator('[data-message="20"]').hover();
  await page.getByRole("button", { name: "Reply in thread" }).click();
  await expect(page.getByRole("textbox", { name: "Reply in thread" })).toBeVisible();
  await makes(page, "In the thread?");
  const inThread = page.getByRole("article").filter({ hasText: "In the thread?" });
  await inThread.getByRole("button", { name: /^south\b/ }).click();
  await expect(inThread.getByRole("button", { name: /^south\b/ }).locator(".tally")).toHaveText("1 vote");
  await expect.poll(async () => (await asked(page, "vote")).at(-1)!.thread?.id).toBe(20);

  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const conversation: ConversationScreen = {
      ...{ key: "here/1", name: "Ana", kind: "direct", blocked: null, connection: "online", view: fake.screen.view },
      ...{ messages: fake.screen.messages, pending: [], uploads: [], ready: [1], waiting: [], awaits: {}, lacking: [], earlier: [], spans: {}, notice: null },
      ...{ gone: false, replaced: false, joining: null, invited: [], people: {}, host: "here", moveTo: [], homes: [], keptAtHome: false },
      ...{ network: [], reading: null, keyChange: null, readFrom: null },
    };
    fake.set({
      atHome: true,
      home: {
        ...{ friends: [], requests: [], asked: [], conversations: [], conversation, dmsAtHome: true, devices: [] },
        ...{ address: "alex@example.com", displayName: "Alex Reyes", moved: null, notice: null, passwordChanged: null, newSignIns: null },
        ...{ heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, renewalDue: null, newCode: false },
      },
    });
  });
  await expect(page.getByRole("log", { name: /Ana/ })).toBeVisible();
  const before = (await asked(page, "send")).length;
  await makes(page, "Between the two of us?");
  await expect.poll(async () => (await asked(page, "send")).length).toBe(before + 1);
  expect((await asked(page, "send")).at(-1)).toMatchObject({ conversation: "here/1", text: "Between the two of us?", poll: { options: ["north", "south"] } });
});

test("by keyboard and at 360 px", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 700 });
  await open(page);
  await page.getByRole("button", { name: "Add a poll" }).focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog", { name: "New poll" });
  await dialog.getByLabel("Question").fill("Which of these very long ways should all of us take there?");
  await dialog.getByLabel("Option 1").fill("north".repeat(20));
  await dialog.getByLabel("Option 2").fill("south");
  await dialog.getByRole("button", { name: "Add option" }).press("Enter");
  await dialog.getByRole("button", { name: "Remove option 3" }).press("Enter");
  await expect(dialog.getByLabel("Option 3")).toHaveCount(0);
  await dialog.getByLabel("Option 2").press("Enter");
  await expect(dialog).toHaveCount(0);

  const row = page.getByRole("article").filter({ hasText: "Which of these" });
  await expect(row.getByRole("group", { name: "Poll" })).toBeVisible();
  await expect(row.getByRole("button", { name: /^south\b/ })).toBeEnabled();
  await row.focus();
  await page.keyboard.press("Enter");
  const first = row.getByRole("button", { name: /^northnorth/ });
  // Past the sender's name, where the row shows one.
  await expect(first).toBeEnabled();
  for (let i = 0; i < 3 && !(await first.evaluate((e) => e === document.activeElement)); i++) await page.keyboard.press("ArrowRight");
  await expect(first).toBeFocused();
  await page.keyboard.press("Space");
  await expect(first).toHaveAttribute("aria-pressed", "true");
  const second = row.getByRole("button", { name: /^south\b/ });
  await page.keyboard.press("ArrowRight");
  await expect(second).toBeFocused();
  for (const what of [first, second]) {
    const box = (await what.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(360);
  }
});
