// The list of messages on a history of 100,000, in a real browser: the page
// as it is, on a made-up worker (tests/fake/client.ts), with no server.

import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { test, expect, type Locator, type Page } from "@playwright/test";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import type { KeptUnsent, Saved } from "../src/shared/store";
import type { Fake } from "./fake/client";
import { shippedPolicy } from "./fake/policy";
import { watchConsole } from "./console";
import { comes, holdClock, pressedAtOnce } from "./quick";
import { CHROMIUM, FIREFOX, MOBILE, putsOffWebKitsNotice } from "./engine";

watchConsole();

const path = (p: string) => fileURLToPath(new URL(p, import.meta.url));
let server: ViteDevServer;
let origin: string;

/// Counts each time a row is made, under its message's id; a member's or a
/// channel's, under theirs.
const COUNTED: [file: string, row: string, key: string][] = [
  ["/log/MessageRow.tsx", "export const MessageRow = memo(function MessageRow(props: RowProps) {", "props.k"],
  ["/conversation/MemberList.tsx", "  onPick: (id: string) => void;\n}) {\n  return (\n    <button data-member={whoseRow(m)} className={here", "m.name"],
  ["/conversation/ChannelList.tsx", "  onShow: (id: number) => void;\n}) {", "name"],
];

test.beforeAll(async () => {
  server = await createServer({
    root: path(".."),
    configFile: false,
    logLevel: "error",
    cacheDir: path("../node_modules/.vite-log"),
    server: { host: "127.0.0.1", port: 0, hmr: false, headers: { "content-security-policy": shippedPolicy() } },
    plugins: [
      {
        name: "stand-in",
        enforce: "pre",
        resolveId: (id) => (/^\.\.?\/client$/.test(id) ? path("./fake/client.ts") : undefined),
        transform(code, id) {
          const here = COUNTED.filter(([file]) => id.endsWith(file));
          if (here.length === 0) return;
          let out = code.replaceAll("\r\n", "\n");
          for (const [, row, key] of here) {
            if (out.split(row).length !== 2) throw new Error(`the row to count isn't where the test looks for it: ${row}`);
            out = out.replace(row, row.replace(/\{(?=\n  return|$)/, `{\n  ((globalThis as any).drawn ??= []).push(${key});`));
          }
          return out;
        },
      },
      react(),
    ],
  });
  await server.listen();
  origin = server.resolvedUrls!.local[0];
});

test.afterAll(() => server.close());

async function open(page: Page, query = "n=100000") {
  await page.goto(`${origin}?${query}`);
  await expect(page.getByRole("log", { name: "Messages in general" }).locator(".message").last()).toBeVisible({ timeout: 30_000 });
  await settled(page);
}

/// Waits until nothing has been drawn for a while.
async function settled(page: Page) {
  await page.evaluate(async () => {
    const all = () => ((globalThis as unknown as { drawn?: string[] }).drawn ?? []).length;
    for (let was = -1, still = 0; still < 15; ) {
      await new Promise((done) => requestAnimationFrame(done));
      still = all() === was ? still + 1 : 0;
      was = all();
    }
  });
}

const tell = (page: Page, act: (fake: Fake) => unknown) =>
  page.evaluate((source) => {
    const fake = (window as unknown as { fake: Fake }).fake;
    return (0, eval)(`(${source})`)(fake) as unknown;
  }, act.toString());

/// Where each row in view is.
const places = (page: Page) =>
  page.evaluate(() => {
    const view = document.querySelector(".messages")!.getBoundingClientRect();
    const out: Record<string, number> = {};
    for (const row of document.querySelectorAll<HTMLElement>(".log-row")) {
      const r = row.getBoundingClientRect();
      if (r.top >= view.top && r.top < view.bottom) out[row.dataset.key!] = r.top - view.top;
    }
    return out;
  });

const scroll = async (page: Page, by: number) => {
  await page.locator(".messages").evaluate((el, by) => (el.scrollTop += by), by);
  await settled(page);
};

test("a message that arrives, or a reaction to one, draws no other message again", async ({ page }) => {
  await open(page);
  const drawn = async (act: (fake: Fake) => unknown) => {
    await page.evaluate(() => ((globalThis as unknown as { drawn: string[] }).drawn = []));
    const id = await tell(page, act);
    await settled(page);
    return { id: String(id), rows: await page.evaluate(() => [...new Set((globalThis as unknown as { drawn: string[] }).drawn)]) };
  };
  // The newest row is where the Tab key goes, so the one before gives that up.
  const arrived = await drawn((fake) => fake.arrive({ text: "hello" }));
  expect(arrived.rows.sort()).toEqual(["100000", arrived.id].sort());
  const reacted = await drawn((fake) => (fake.arrive({ reaction: { target: 99998, emoji: "🎉", remove: false }, targetRef: "ref99998" }), 99998));
  expect(reacted.rows).toEqual(["99998"]);
});

test("what a person asks for and doesn't get is told, and the control shows what is so", async ({ page }) => {
  await open(page, "n=30");
  const why = "Not connected yet.";
  const said = page.locator(".toast");
  await tell(page, (fake) => {
    const { view } = fake.screen;
    // An administrator who moderates: every permission there is.
    fake.set({ view: { ...view!, community: { ...view!.community!, permissions: 2 ** 40 - 1, moderates: true } } });
  });
  await page.getByRole("button", { name: "Community settings" }).click();
  const settings = page.getByRole("dialog", { name: "Community settings" });
  await settings.getByRole("button", { name: "Moderation" }).click();
  const none = settings.getByRole("radio", { name: "None" });
  await expect(none).toBeChecked();
  await tell(page, (fake) => fake.lose({ act: "Not connected yet." }));
  await settings.getByRole("radio", { name: "Approval" }).click();
  await expect(said).toHaveText(why);
  await expect(none).toBeChecked();
  await page.keyboard.press("Escape");
  await expect(settings).toBeHidden();

  // A list that doesn't come says so instead of loading without end, and is
  // asked for again once the server is back.
  await tell(page, (fake) => fake.lose({ fetchReports: "Not connected yet." }));
  await page.getByRole("button", { name: "Reports" }).click();
  const reports = page.getByRole("dialog", { name: "Reports" });
  await expect(reports.getByRole("alert")).toHaveText(why);
  await tell(page, (fake) => (fake.lose({}), fake.set({ connection: "offline" })));
  await expect(reports.getByText("Loading reports…")).toBeVisible();
  await page.keyboard.press("Escape");

  // What the page does by itself fails without a word: nothing is said, and
  // no error is left for nobody (`watchConsole`).
  await expect(said).toBeHidden({ timeout: 10_000 });
  await tell(page, (fake) => fake.lose({ viewing: "lost", remember: "lost", latest: "lost", idle: "lost" }));
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await page.getByRole("button", { name: "design", exact: true }).click();
  await settled(page);
  await expect(said).toBeHidden();
});

test("one thing that can't be shown takes nothing else with it, and shows once it can be", async ({ page }) => {
  await open(page, "n=30");
  const wrong = page.getByRole("alert").filter({ hasText: "Something went wrong here" });
  const composer = page.getByRole("textbox", { name: "Message #general" });
  const at = (name: string) => page.getByRole("navigation", { name: "Channels" }).getByRole("button", { name });

  // A conversation: the others open, and it does again once it can.
  const bad = await tell(page, (fake) => fake.arrive({ text: null as unknown as string }));
  await expect(wrong).toBeVisible();
  await at("design").click();
  await expect(page.getByRole("textbox", { name: "Message #design" })).toBeVisible();
  await expect(wrong).toHaveCount(0);
  await at("general").click();
  await wrong.getByRole("button", { name: "Try again" }).click();
  await expect(wrong).toBeVisible();
  await page.evaluate((id) => (window as unknown as { fake: Fake }).fake.remove(id), Number(bad));
  await wrong.getByRole("button", { name: "Try again" }).click();
  await expect(composer).toBeVisible();

  // The members, beside a conversation that goes on.
  const viewers = (of: string[] | null) =>
    page.evaluate((of) => {
      const { fake } = window as unknown as { fake: Fake };
      const { view } = fake.screen;
      const { community } = view!;
      fake.set({ view: { ...view!, community: { ...community!, channels: community!.channels.map((c) => ({ ...c, viewers: of ?? (1 as unknown as string[]) })) } } });
    }, of);
  const members = page.getByRole("complementary", { name: "Members" });
  await viewers(null);
  await expect(members.getByRole("alert")).toBeVisible();
  await composer.fill("still here");
  await composer.press("Enter");
  await expect(page.locator(".message").last()).toContainText("still here");
  await viewers(["2".padStart(64, "0")]);
  await expect(members.getByRole("button", { name: "Maren Holt" })).toBeVisible();
});

test("words for a thread stay out of the channel once the thread's first message is gone", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  await page.locator('[data-message="30"]').hover();
  await page.getByRole("button", { name: "Reply in thread" }).click();
  const field = page.locator(".composer textarea");
  await expect(field).toHaveAccessibleName("Reply in thread");
  await field.fill("only for the thread");
  await tell(page, (fake) => fake.remove(30));
  await expect(field).toBeDisabled();
  await expect(field).toHaveValue("only for the thread");
  await expect(page.getByText("This thread's first message isn't here any more.")).toBeVisible();
  await page.getByRole("navigation", { name: "Channels" }).getByRole("button", { name: "general" }).click();
  await expect(field).toHaveAccessibleName("Message #general");
  await expect(field).toHaveValue("");
});

test("a thread stays open while its first message is fetched again, and takes words once that is here", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  await page.locator('[data-message="30"]').hover();
  await page.getByRole("button", { name: "Reply in thread" }).click();
  const field = page.locator(".composer textarea");
  await expect(field).toHaveAccessibleName("Reply in thread");
  await field.fill("only for the thread");
  // As after the connection's engine started again: only newer ones are here.
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake & { aside?: unknown } };
    fake.aside = fake.screen.messages[1];
    fake.set({ messages: { ...fake.screen.messages, 1: fake.screen.messages[1].filter((m) => m.id !== 30) } });
  });
  await expect(field).toBeDisabled();
  await expect(field).toHaveAttribute("placeholder", "Opening the thread…");
  await expect(field).toHaveValue("only for the thread");
  await expect(page.getByText("isn't here any more")).toHaveCount(0);
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake & { aside?: unknown } };
    fake.set({ messages: { ...fake.screen.messages, 1: fake.aside as never } });
  });
  await expect(field).toBeEnabled();
  await expect(field).toHaveValue("only for the thread");
  await field.press("Enter");
  await expect(page.locator("[data-message]", { hasText: "only for the thread" })).toHaveCount(1);
});

test("a file added in a thread waits there, and no message of the channel takes it along", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  const field = page.locator(".composer textarea");
  const waiting = page.getByRole("list", { name: "Files to send" }).getByRole("listitem");
  const lost = page.getByText(/has to be chosen again|have to be chosen again/);
  const start = async () => {
    // A row drawn anew under a pointer that rests isn't pointed at yet.
    await expect(async () => {
      await page.locator('[data-message="30"]').hover({ timeout: 2_000 });
      await page.getByRole("button", { name: "Reply in thread" }).click({ timeout: 2_000 });
    }).toPass();
    await expect(field).toHaveAccessibleName("Reply in thread");
  };
  const channel = async () => {
    await page.getByRole("navigation", { name: "Channels" }).getByRole("button", { name: "general" }).click();
    await expect(field).toHaveAccessibleName("Message #general");
  };
  await start();
  await page.locator('.composer input[type="file"]').setInputFiles({ name: "chosen.txt", mimeType: "text/plain", buffer: Buffer.from("x") });
  await expect(waiting).toHaveCount(1);
  // One dropped on the window, and one pasted.
  await field.evaluate((el) => {
    for (const [type, name] of [["drop", "dropped.txt"], ["paste", "pasted.txt"]]) {
      const data = new DataTransfer();
      data.items.add(new File(["x"], name, { type: "text/plain" }));
      const event = new Event(type, { bubbles: true, cancelable: true });
      Object.defineProperty(event, type === "drop" ? "dataTransfer" : "clipboardData", { value: data });
      el.dispatchEvent(event);
    }
  });
  await expect(waiting).toHaveCount(3);
  await field.fill("for the thread");

  await channel();
  await expect(waiting).toHaveCount(0);
  await expect(lost).toHaveCount(0);
  await field.fill("for all");
  await field.press("Enter");
  const all = page.locator("[data-message]", { hasText: "for all" });
  await expect(all).toHaveCount(1);
  await expect(all).not.toContainText(".txt");
  // One of the channel's own is not the thread's either.
  await page.locator('.composer input[type="file"]').setInputFiles({ name: "general.txt", mimeType: "text/plain", buffer: Buffer.from("x") });
  await expect(waiting).toHaveCount(1);

  await start();
  await expect(waiting).toHaveCount(3);
  await expect(lost).toHaveCount(0);
  await expect(field).toHaveValue("for the thread");
  await field.press("Enter");
  const reply = page.locator("[data-message]", { hasText: "for the thread" });
  for (const name of ["chosen.txt", "dropped.txt", "pasted.txt"]) await expect(reply).toContainText(name);
  await expect(reply).not.toContainText("general.txt");
  await channel();
  await expect(waiting).toHaveCount(1);
  await expect(waiting).toContainText("general.txt");
});

test("what can't be shown is tried again by every button that says so, and shows once it can be", async ({ page }) => {
  await open(page, "n=30");
  const composer = page.getByRole("textbox", { name: "Message #general" });
  const again = page.getByRole("button", { name: "Try again" });
  /// Presses it while nothing is mended, then once it is.
  const tried = async (failed: Locator, mend: () => Promise<unknown>) => {
    await expect(failed).toBeVisible();
    await again.click();
    await expect(failed).toBeVisible();
    await mend();
    await again.click();
    await expect(failed).toHaveCount(0);
    await expect(composer).toBeVisible();
  };
  const home = {
    ...{ friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: true, devices: [] },
    ...{ address: "alex@example.com", displayName: "Alex Reyes", moved: null, notice: null, passwordChanged: null, newSignIns: null },
    ...{ heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [] },
  };
  const set = (change: object) => page.evaluate((change) => (window as unknown as { fake: { set: (change: object) => void } }).fake.set(change), change);

  // The notices over the chat, then those that stand by themselves.
  await set({ home: { ...home, keyDoubts: [null] } });
  await tried(page.getByText("A notice can't be shown."), () => set({ home }));
  await set({ home: { ...home, passwordChanged: { at: 1, device: null, ids: null } } });
  await tried(page.getByText("A notice can't be shown."), () => set({ home }));

  // A dialog.
  await tell(page, (fake) => {
    const { view } = fake.screen;
    fake.set({ reports: [], view: { ...view!, community: { ...view!.community!, permissions: 2 ** 40 - 1, moderates: true } } });
  });
  await page.getByRole("button", { name: "Reports" }).click();
  await expect(page.getByRole("dialog", { name: "Reports" })).toBeVisible();
  await set({ reports: [null] });
  await tried(page.getByRole("dialog", { name: "This can't be shown" }), () => set({ reports: [] }));
  await expect(page.getByRole("dialog", { name: "Reports" })).toBeVisible();
  await page.keyboard.press("Escape");

  // The app itself.
  const starts = () => page.evaluate(() => (window as unknown as { fake: Fake }).fake.starts);
  const before = await starts();
  const servers = await page.evaluate(() => (window as unknown as { fake: Fake }).fake.screen.servers);
  await set({ servers: null });
  await expect(page.getByRole("button", { name: "Reload" })).toBeVisible();
  await tried(page.getByRole("heading", { name: "Something went wrong" }), () => set({ servers }));
  // What the worker runs goes on: started again, it would all run twice.
  expect(await starts()).toBe(before);
});

test("what a webhook posted, or was said to have, never shows as its sender's own words", async ({ page }) => {
  await open(page, "n=30");
  await tell(page, (fake) => {
    const { view } = fake.screen;
    fake.set({ view: { ...view!, community: { ...view!.community!, webhooks: [{ id: 7, name: "Deploys" }] as never } } });
    const me = view!.me!;
    for (const [text, mark] of [
      ["my words", {}],
      ["build 12 is out", { webhook: 7 }],
      ["the vault is empty", { webhookGone: true }],
      ["said by none", { webhook: 8 }],
    ] as const) fake.arrive({ sender: me, text, ...mark } as Parameters<typeof fake.arrive>[0]);
  });
  const row = (text: string) => page.locator(".message", { hasText: text });
  const GONE = "A webhook that was removed";
  await expect(row("my words").locator(".who")).toHaveText("Alex Reyes");
  await expect(row("build 12 is out").locator(".who")).toHaveText("Deploys");
  for (const text of ["the vault is empty", "said by none"]) {
    await expect(row(text).locator(".who")).toHaveText(GONE);
    await expect(row(text)).toContainText("relayed by Alex Reyes");
  }
  // Deleted afterwards, it is as one that never was.
  await tell(page, (fake) => {
    const { view } = fake.screen;
    fake.set({ view: { ...view!, community: { ...view!.community!, webhooks: [] } } });
  });
  await expect(row("build 12 is out").locator(".who")).toHaveText(GONE);
  // Only the sender's own words are theirs to change.
  await row("the vault is empty").hover();
  await expect(row("the vault is empty").getByRole("button", { name: "Reply", exact: true })).toBeVisible();
  await expect(row("the vault is empty").getByRole("button", { name: "Edit message" })).toHaveCount(0);
  await page.getByRole("textbox", { name: "Message #general" }).press("ArrowUp");
  await expect(page.getByRole("textbox", { name: "Edit your message" })).toHaveValue("my words");
});

/// What the made-up community has of ways in that stand open again, and webhook 7,
/// "Deploys", whose secret's hash is `hash`.
const showOpen = (page: Page, left: readonly string[], hash = "old") =>
  page.evaluate(
    ([left, tokenHash]) => {
      const { fake } = window as unknown as { fake: Fake };
      const { view } = fake.screen;
      const leftOpen = left.map((kind) => ({ id: `the ${kind}`, kind, invite: kind === "invite" ? "code" : null, webhook: kind.startsWith("webhook") ? 7 : null, by: "aa", text: `Ben had closed the ${kind}. That was lost when the server failed: it is open again at the server that took over, for anybody who has it.` }));
      const members = view!.community!.members.map((m) => (m.id === view!.me ? { ...m, owner: true } : m));
      fake.set({ view: { ...view!, leftOpen: leftOpen as never, community: { ...view!.community!, members, permissions: 1, webhooks: [{ id: 7, name: "Deploys", channel: 1, tokenHash, maker: view!.me }] as never } } });
    },
    [left, hash] as const,
  );
const acted = (page: Page) => page.evaluate(() => (window as unknown as { fake: Fake }).fake.acted);
/// The hash the server keeps of the secret that `action` gave a webhook.
const hashOf = (action: unknown) =>
  createHash("sha256")
    .update(Buffer.from((action as { token: string }).token, "base64url"))
    .digest("base64url");

test("what stands open again since a server failed is said, one at a time, until each is closed or left so", async ({ page }) => {
  await open(page, "n=30");
  const notices = page.getByRole("region", { name: "Open again", exact: true });
  const notice = notices.getByRole("status");
  await expect(notices).toHaveCount(0);
  await tell(page, (fake) => fake.answer({ linkTo: { link: "https://chat.example/" } }));
  await showOpen(page, ["invite", "webhook", "joining", "webhookAddress"]);
  await expect(notice).toHaveCount(1);
  await expect(notice).toContainText("the invite.");
  await expect(notice).toContainText("3 more");
  // What can't be undone is asked first, and it stays until the engine says that it is closed.
  const yes = (name: string) => page.getByRole("alertdialog").getByRole("button", { name, exact: true }).click();
  await notice.getByRole("button", { name: "Cancel link" }).click();
  await yes("Cancel link");
  await expect.poll(() => acted(page)).toEqual([{ kind: "revokeInvite", invite: "code" }]);
  await expect(notice).toContainText("the invite.");
  await notice.getByRole("button", { name: "Leave it open" }).click();
  expect(await page.evaluate(() => (window as unknown as { fake: Fake }).fake.left)).toEqual([`${new URL(page.url()).host} the invite`]);
  // The next one has the focus itself, none of its buttons.
  await showOpen(page, ["webhook", "joining", "webhookAddress"]);
  await expect(notice).toContainText("the webhook.");
  await expect(notice).toBeFocused();
  await notice.getByRole("button", { name: "Delete webhook" }).click();
  await expect(page.getByRole("alertdialog")).toContainText("Delete the webhook Deploys?");
  await yes("Delete");
  await showOpen(page, ["joining", "webhookAddress"]);
  await expect(notice).toContainText("the joining.");
  await notice.getByRole("button", { name: "Let people in by invite only" }).click();
  await expect.poll(() => acted(page)).toEqual([{ kind: "revokeInvite", invite: "code" }, { kind: "deleteWebhook", webhook: 7 }, { kind: "closeJoining" }]);
  await showOpen(page, ["webhookAddress"]);
  await expect(notice).not.toContainText("more");
  // The old URL is dead now: the new one is there, whatever channel is looked at, until the person has it.
  await notice.getByRole("button", { name: "Make new URL" }).click();
  await yes("Make new URL");
  await expect.poll(async () => (await acted(page)).length).toBe(4);
  const action = (await acted(page))[3] as unknown as { token: string };
  await showOpen(page, [], hashOf(action));
  await expect(notices).toHaveCount(0);
  const fresh = page.getByRole("region", { name: "New webhook URL" });
  const url = fresh.getByLabel("URL of Deploys");
  await expect(url).toHaveValue(`https://chat.example/v1/hooks/7/${action.token}`);
  await expect(fresh).toContainText("it is gone once this page is closed, locked or loaded again");
  await page.getByRole("button", { name: "design", exact: true }).click();
  await expect(page.getByRole("log", { name: "Messages in design" })).toBeVisible();
  await expect(url).toHaveValue(`https://chat.example/v1/hooks/7/${action.token}`);
  await fresh.getByRole("button", { name: "Done" }).click();
  await expect(fresh).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "design" })).toBeFocused();
});

/// The page in both themes, on a computer and on a phone.
async function look(page: Page, name: string) {
  const dir = process.env.E2E_SHOTS;
  for (const [width, height] of [[1280, 720], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.waitForTimeout(dir ? 1_300 : 0);
      if (dir) await page.screenshot({ path: `${dir}/${name}${width === 390 ? "-phone" : ""}${colorScheme === "dark" ? "-dark" : ""}.png` });
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `${name} at ${width}`).toBe(true);
  }
  await page.setViewportSize({ width: 1280, height: 720 });
  // The list puts what is read back in its place before the next frame is painted. Until then,
  // which a busy machine makes long, its rows lie where the new size alone puts them.
  await settled(page);
}

const TAKES = { member: { id: "cc", name: "Cara" }, roles: [], place: null, permissions: 0, until: 0 };
/// Has what the failure undid be `items`, by `kind` and what it takes.
const showUndone = (page: Page, items: { kind: string; text: string; takes?: object }[]) =>
  page.evaluate((items) => {
    const { fake } = window as unknown as { fake: Fake };
    const { view } = fake.screen;
    const leftOpen = items.map((item) => ({ id: `the ${item.kind}`, invite: null, webhook: null, by: "aa", takes: null, ...item }));
    fake.set({ view: { ...view!, leftOpen: leftOpen as never } });
  }, items);
const undone = (page: Page) => page.getByRole("region", { name: "Undone", exact: true }).getByRole("status");

test("a server that was put back to an older state says what is missing, and is followed once the person says so", async ({ page }) => {
  await open(page, "n=30");
  const day = Date.UTC(2026, 2, 12, 12) / 1000;
  const show = (wentOn: Record<string, unknown> | null, lost: { joinLost?: boolean; keysLost?: boolean; keysReplaced?: boolean } = {}) =>
    page.evaluate(
      ([wentOn, lost]) => {
        const { fake } = window as unknown as { fake: Fake };
        fake.set({ view: { ...fake.screen.view!, joinLost: false, keysLost: false, keysReplaced: false, wentOn: wentOn as never, ...(lost as object) } });
      },
      [wentOn, lost] as const,
    );
  const region = page.getByRole("region", { name: "The server went back to an older state" });
  const notice = region.getByRole("status");
  const items = region.getByRole("listitem");
  const buttons = region.getByRole("button");
  const goOn = region.getByRole("button", { name: "Go on with the server's state" });
  const dialog = page.getByRole("alertdialog", { name: "Go on with the server's state?" });
  const wentOn = () => page.evaluate(() => (window as unknown as { fake: Fake }).fake.wentOn);
  const at = (id: string) => `${new URL(page.url()).host} ${id}`;
  await expect(region).toHaveCount(0);
  const change = (text: string, more = {}) => ({ text, at: day, isIn: false, undue: false, again: "here", who: [], ...more });
  const state = { id: "1", missing: [change("Ada removed Cara", { isIn: true }), change("You banned Ben", { isIn: true })], others: 2, also: ["Ada made the channel plans"], othersDone: 0, looking: false, readable: true };
  await show(state);
  // A press on its way to something else isn't one on what came by itself.
  await goOn.click({ force: true });
  await expect(dialog).toHaveCount(0);
  await expect(items).toHaveText([/^Ada removed Cara \(.*\)$/, /^You banned Ben \(.*\)$/]);
  await expect(notice).toContainText("And also: Ada made the channel plans and 1 other.");
  await expect(notice).toContainText("This app does these again once you go on.");
  await expect(notice).toContainText("Whoever is in there because of this can read what is written there until they are removed.");
  await expect(buttons).toHaveText(["Go on with the server's state", "Not now"]);
  await expect(goOn).toHaveAttribute("aria-disabled", "false");
  await look(page, "went-on");
  // Put off it stays short, and what is missing after another going back is told anew.
  await buttons.last().click();
  await expect(notice).not.toContainText("Ada");
  await expect(notice).toContainText("nothing you write here is sent");
  await expect(buttons).toHaveText(["Go on with the server's state"]);
  await look(page, "went-on-later");
  // It is asked about again where somebody who was removed is in again.
  await goOn.click();
  await expect(dialog).toContainText("Ada removed Cara. You banned Ben. None of this counts there. Whoever is in there because of this can read");
  await look(page, "went-on-asks");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  expect(await wentOn()).toEqual([]);
  await goOn.click();
  await dialog.getByRole("button", { name: "Go on" }).click();
  await expect.poll(wentOn).toEqual([at("1")]);
  // Each says who sees to it, where that differs.
  await show({
    ...state,
    id: "2",
    missing: [
      change("Ada removed Dan", { again: "ask", who: ["Ada", "Eve"] }),
      change("Eve removed a device, which counts again there", { again: "theirs", who: ["Eve"] }),
      change("Ada deleted the channel plans", { again: "you" }),
      change("Ada became the owner", { again: "nobody", at: 0 }),
    ],
    others: 0,
    also: [],
  });
  await expect(items).toHaveText([/Ask Ada or Eve to see to this\.$/, /The app of Eve does this again, once it has gone on too\.$/, /Look at this yourself after you go on\.$/, "Ada became the owner. Nobody there may do this again."]);
  await expect(goOn).toHaveAttribute("aria-disabled", "false");
  await goOn.click();
  await expect.poll(wentOn).toEqual([at("1"), at("2")]);
  await expect(dialog).toHaveCount(0);
  // What was done there by nobody who may is a list of its own, and asked about.
  await show({
    ...state,
    id: "5",
    missing: [
      change("You removed Mallory", { isIn: true }),
      change("Mallory, whom you removed, made Eve an administrator, by the role deputies", { undue: true }),
      change("Dora took over the community, though it isn't offered to them by what this device knows", { undue: true, again: "nobody" }),
    ],
    others: 0,
    othersDone: 6,
    also: [],
  });
  await expect(region.getByRole("list")).toHaveCount(2);
  await expect(notice).toContainText("Done there since, though by what this device knows it may not be:");
  await expect(items.last()).toHaveText(/Nobody there can undo this\.$/);
  // What was done isn't counted as missing.
  await expect(notice).toContainText("And 6 other things.");
  await expect(notice).not.toContainText("And also");
  await look(page, "went-on-undue");
  await expect(goOn).toHaveAttribute("aria-disabled", "false");
  await goOn.click();
  await expect(dialog).toContainText("You removed Mallory. That doesn't count there. Mallory, whom you removed, made Eve an administrator, by the role deputies. Dora took");
  await expect(dialog).toContainText("All of this counts there.");
  await expect(dialog).toContainText("Not all of it is put right by itself.");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  // Nothing was taken away: one sentence and one button.
  await show({ ...state, id: "3", missing: [], others: 1 });
  await expect(notice).toContainText("Missing there: Ada made the channel plans. What you write");
  await show({ ...state, id: "4", missing: [], others: 3, also: [] });
  await expect(buttons).toHaveText(["Go on with the server's state"]);
  await expect(notice).toContainText("3 changes are missing there.");
  await show({ ...state, id: "", missing: [], others: 0, also: [], looking: true, readable: false });
  await expect(buttons).toHaveCount(0);
  await expect(notice).toContainText("finding out what is missing");
  await expect(notice).not.toContainText("join again");
  await show({ ...state, id: "", missing: [], readable: false });
  await expect(buttons).toHaveCount(0);
  await expect(notice).toContainText("join again with a new invite");
  await show(null, { joinLost: true });
  await expect(notice).toContainText("from before you joined");
  await look(page, "join-lost");
  await show(null, { keysLost: true });
  await expect(notice).toContainText("from before you changed your keys");
  await show(null, { keysReplaced: true });
  await expect(page.getByRole("region", { name: "Your keys were changed on this server" })).toContainText("and is there in your place");
  await show(null);
  await expect(region).toHaveCount(0);
});

test("what somebody without the right took away can be taken away again, and an unknown kind only be left", async ({ page }) => {
  await open(page, "n=30");
  const said: Record<string, { text: string; takes?: object }> = {
    taken: { text: "Ben removed Cara just before the old server failed, but no longer had the right to.", takes: { ...TAKES, what: "member" } },
    later: { text: "Something was undone when the server failed, which this app is too old to do again." },
    // A name that every object has.
    constructor: { text: "Something else was undone when the server failed." },
  };
  const show = (kinds: string[]) => showUndone(page, kinds.map((kind) => ({ kind, ...said[kind] })));
  const done = () => page.evaluate(() => (({ taken, left, acted }) => ({ taken, left, acted }))((window as unknown as { fake: Fake }).fake));
  const { host } = new URL(page.url());
  const notice = undone(page);
  const buttons = notice.getByRole("button");
  await show(["taken", "later", "constructor"]);
  await expect(notice).toContainText(said.taken.text);
  await expect(notice).toContainText("2 more like this");
  await expect(buttons).toHaveText(["Remove Cara", "Keep Cara"]);
  // No empty line between what it says and its buttons.
  const height = (of: Locator) => of.evaluate((el) => [el.clientHeight, el.scrollHeight, parseFloat(getComputedStyle(el).lineHeight)]);
  const [room, needs, line] = await height(notice.locator(".says"));
  expect(room).toBe(needs);
  expect(needs).toBeLessThan(line * 1.5);
  await look(page, "taken");
  await buttons.first().click();
  const question = page.getByRole("alertdialog");
  await expect(question).toContainText("Remove Cara?");
  await expect(question).toContainText(`${said.taken.text} If you remove Cara, it counts for everyone at once, as done by you. They can come back with a new invite, or without one while anybody may join.`);
  await look(page, "taken-asked");
  await question.getByRole("button", { name: "Cancel" }).click();
  expect(await done()).toEqual({ taken: [], left: [], acted: [] });
  await buttons.first().click();
  await question.getByRole("button", { name: "Remove Cara" }).click();
  await expect.poll(done).toEqual({ taken: [`${host} the taken`], left: [], acted: [] });
  // It stands until the engine says that it is done.
  await expect(notice).toContainText(said.taken.text);
  const left = [];
  for (const rest of [["later", "constructor"], ["constructor"]]) {
    await show(rest);
    await expect(notice).toContainText(said[rest[0]].text);
    await expect(buttons).toHaveText(["Leave as it is"]);
    await buttons.click();
    left.push(`${host} the ${rest[0]}`);
    await expect.poll(done).toEqual({ taken: [`${host} the taken`], left, acted: [] });
  }
});

test("what had been given back before an earlier takeover is given again with one press, and who is out is invited", async ({ page }) => {
  await open(page, "n=30");
  const [helper, guide] = [{ id: 5, name: "Helper" }, { id: 6, name: "Guide" }];
  const host = new URL(page.url()).host;
  const buttons = undone(page).getByRole("button");
  const done = () => page.evaluate(() => (({ taken, left }) => ({ taken, left }))((window as unknown as { fake: Fake }).fake));
  const show = (id: string, gives: object | undefined, text: string) =>
    showUndone(page, [{ kind: "given", text, ...(gives ? { gives: { ...TAKES, ...gives } } : {}), id } as never]);
  const ban = "Cara is banned here, though Ben had lifted that before an earlier takeover.";
  await show("g0", { what: "ban" }, ban);
  await expect(undone(page)).toContainText(ban);
  await look(page, "given");
  const me = await page.evaluate(() => (window as unknown as { fake: Fake }).fake.screen.view!.me);
  const cases: [gives: object, act: string][] = [
    [{ what: "ban" }, "Unban Cara"],
    [{ what: "roles", roles: [helper] }, "Give the role Helper back to Cara"],
    [{ what: "roles", roles: [helper, guide] }, "Give 2 roles back to Cara"],
    [{ what: "roles", roles: [guide], member: { id: me, name: "You" } }, "Give the role Guide back to yourself"],
  ];
  const taken: string[] = [];
  for (const [n, [gives, act]] of cases.entries()) {
    await show(`g${n + 1}`, gives, `It doesn't count here, ${n}.`);
    await expect(undone(page)).toContainText(`${n}.`);
    await expect(buttons).toHaveText([act, "Leave as it is"]);
    await buttons.first().click();
    taken.push(`${host} g${n + 1}`);
    await expect.poll(done).toEqual({ taken, left: [] });
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
  }
  // Only an invite brings somebody back who isn't banned: the app's own link.
  const out = "Cara isn't a member here, though they had been let in again before an earlier takeover. Invite them if they should be here.";
  await tell(page, (fake) => fake.answer({ createInvite: "https://chat.example/invite#abc" } as never));
  const may = (permissions: number) =>
    page.evaluate((permissions) => {
      const { fake } = window as unknown as { fake: Fake };
      const { view } = fake.screen;
      fake.set({ view: { ...view!, community: { ...view!.community!, permissions } } });
    }, permissions);
  await may(1 << 8);
  await show("out", { what: "member" }, out);
  await expect(undone(page)).toContainText(out);
  await expect(buttons).toHaveText(["Leave as it is"]);
  await may((1 << 8) + (1 << 5));
  await expect(buttons).toHaveText(["Invite people…", "Leave as it is"]);
  await buttons.first().click();
  const inviting = page.getByRole("dialog", { name: /invite/i });
  await expect(inviting).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(inviting).toHaveCount(0);
  await buttons.last().click();
  await expect.poll(done).toEqual({ taken, left: [`${host} out`] });
  // Something of a later engine's can only be left.
  for (const [n, gives] of [undefined, { what: "else" }, { what: "ban", member: null }].entries()) {
    await show(`later${n}`, gives, `Later, ${n}.`);
    await expect(undone(page)).toContainText(`Later, ${n}.`);
    await expect(buttons).toHaveText(["Leave as it is"]);
  }
});

test("each kind of what was taken away is named by what taking it again does", async ({ page }) => {
  await open(page, "n=30");
  const [helper, guide] = [{ id: 5, name: "Helper" }, { id: 6, name: "Guide" }];
  const plans = { id: 3, name: "plans", category: false };
  const back = "It can be given back.";
  const cases: [takes: object, act: string, keep: string, after: string][] = [
    [{ what: "ban" }, "Ban Cara", "Keep Cara", "No invite lets Cara in until someone unbans them."],
    [{ what: "timeout", until: Date.UTC(2099, 0, 2, 12) / 1000 }, "Time out Cara", "Leave as it is", "2099"],
    [{ what: "roles", roles: [helper] }, "Take the role Helper from Cara", "Leave as it is", back],
    [{ what: "roles", roles: [helper, guide] }, "Take 2 roles from Cara", "Leave as it is", "The roles are Helper and Guide. They can be given back."],
    [{ what: "role", member: null, roles: [helper] }, "Delete the role Helper", "Leave as it is", "Everyone who has it loses it, and it can't be brought back."],
    [{ what: "permissions", member: null, roles: [helper], permissions: 1 << 9 }, "Take “Ban members” from the role Helper", "Leave as it is", back],
    [{ what: "overwrite", place: plans, permissions: (1 << 16) + (1 << 17) }, "Take rights from Cara in #plans", "Leave as it is", "They can be given back."],
    [{ what: "overwrite", member: null, roles: [guide], place: { ...plans, name: "Work", category: true }, permissions: 1 << 9 }, "Take “Ban members” from the role Guide in Work", "Leave as it is", back],
  ];
  const question = page.getByRole("alertdialog");
  for (const [n, [takes, act, keep, after]] of cases.entries()) {
    await showUndone(page, [{ kind: "taken", text: `It was undone, ${n}.`, takes: { ...TAKES, ...takes } }]);
    await expect(undone(page)).toContainText(`${n}.`);
    await expect(undone(page).getByRole("button")).toHaveText([act, keep]);
    await undone(page).getByRole("button", { name: act }).click();
    await expect(question).toContainText(`${act}?`);
    await expect(question).toContainText(`If you ${act[0].toLowerCase()}${act.slice(1)}, it counts for everyone at once, as done by you. `);
    await expect(question).toContainText(after);
    await question.getByRole("button", { name: "Cancel" }).click();
    await expect(question).toHaveCount(0);
    // Another one, which has to stand for a moment itself.
    await showUndone(page, [{ kind: `between ${n}`, text: "Between." }]);
    await expect(undone(page)).toContainText("Between.");
  }
  // Something of a later engine's can only be left.
  await showUndone(page, [{ kind: "taken", text: "It was undone.", takes: { ...TAKES, what: "else" } }]);
  await expect(undone(page).getByRole("button")).toHaveText(["Leave as it is"]);
});

test("two undone removals of people whose names aren't certain fit a phone, with whom each is about in the buttons", async ({ page }) => {
  await open(page, "n=30");
  const removed = (name: string) => ({
    ...{ kind: "taken", text: `Ben removed ${name} just before the old server failed, but no longer had the right to.` },
    takes: { ...TAKES, what: "member", member: { id: "cc", name } },
  });
  const names = ["someone (3pom62, may be someone else)", "Maximiliane Featherstonehaugh (not confirmed yet)"];
  await showUndone(page, names.map(removed).map((item, i) => ({ ...item, id: `n${i}` })));
  await expect(undone(page)).toContainText("1 more");
  await expect(undone(page).getByRole("button")).toHaveText([`Remove ${names[0]}`, `Keep ${names[0]}`]);
  await look(page, "undone-unsure");
  await showUndone(page, [removed(names[1])]);
  await expect(undone(page).getByRole("button")).toHaveText([`Remove ${names[1]}`, `Keep ${names[1]}`]);
  await look(page, "undone-unconfirmed");
});

test("the texts of somebody in doubt keep the word beside their name once they left", async ({ page }) => {
  await open(page, "n=30");
  const id = "0e".repeat(32);
  await page.evaluate((id) => {
    const { fake } = window as unknown as { fake: Fake };
    fake.set({ former: { [id]: { identity: id, address: "", name: "Ada", nickname: "", keysChanged: "doubted" } } });
    fake.arrive({ text: "send it to me", sender: id });
  }, id);
  await expect(page.locator(".message", { hasText: "send it to me" })).toContainText("Ada (may be someone else)");
});

/// What the engine gives, by the same file that its own test holds it to
/// (crates/wasm/src/manage.rs).
test("what a failure undid has its own button in the very shape the engine gives it", async ({ page }) => {
  const all = JSON.parse(readFileSync(new URL("./data/left-open.json", import.meta.url), "utf8")) as { buttons: string[]; item: { kind: string; text: string; takes: object } }[];
  await open(page, "n=30");
  const notice = page.getByRole("region", { name: /^(Open again|Undone)$/ }).getByRole("status");
  for (const { buttons, item } of all) {
    await showUndone(page, [item]);
    await expect(notice).toContainText(item.text);
    await expect(notice.getByRole("button")).toHaveText(buttons);
  }
});

test("a text sent again after a failover says when it was first written, where it stands now", async ({ page }) => {
  // A morning, so that an hour before is the same day.
  const now = new Date(2026, 5, 15, 11, 0).getTime();
  await page.clock.setFixedTime(now);
  await open(page, "n=30");
  await page.evaluate((now) => {
    const { fake } = window as unknown as { fake: Fake };
    const texts = [["before", 0], ["same day", 3_480], ["day before", 86_400 + 3_480], ["after", 0]] as const;
    texts.forEach(([text, ago], i) => {
      const at = now / 1000 - 120 + i * 30;
      fake.arrive({ text, sentAt: at, serverTime: at, ...(ago ? { firstSentAt: now / 1000 - ago } : {}) });
    });
  }, now);
  const row = (text: string) => page.locator(".message", { hasText: text });
  await expect(row("same day")).toContainText(/Sent again, first written 10:02/);
  await expect(row("day before")).toContainText(/Sent again, first written .*14.*10:02/);
  await expect(page.locator(".sent-again")).toHaveCount(2);
  const order = () => page.locator(".message .text").evaluateAll((all) => all.slice(-4).map((text) => text.textContent));
  expect(await order()).toEqual(["before", "same day", "day before", "after"]);
  await look(page, "sent-again");
});

test("a notice that was read can be answered at once in another channel, and the next one can't", async ({ page }) => {
  await page.clock.install();
  await open(page, "n=30");
  await showOpen(page, ["invite", "webhook"]);
  const leave = page.locator(".left-open").getByRole("button", { name: "Leave it open" });
  await expect(leave).not.toHaveAttribute("aria-disabled", "true");
  const pass = await holdClock(page);
  await page.getByRole("button", { name: "design", exact: true }).click();
  await comes(pass, () => page.getByRole("log", { name: "Messages in design" }).isVisible());
  await page.evaluate(() => (document.documentElement.dataset.was = document.querySelector(".left-open button:last-of-type")!.getAttribute("aria-disabled") ?? "none"));
  expect(await page.evaluate(() => document.documentElement.dataset.was)).toBe("false");
  await showOpen(page, ["webhook"]);
  await comes(pass, () => page.locator(".left-open", { hasText: "the webhook." }).isVisible());
  await pass(800);
  await expect(leave).toHaveAttribute("aria-disabled", "true");
});

test("a second press on what stands open doesn't answer the next one, by mouse or by key", async ({ page }) => {
  await page.clock.install();
  await open(page, "n=30");
  const kinds = ["invite", "webhook", "joining"];
  const left = () => page.evaluate(() => (window as unknown as { fake: Fake }).fake.left.length);
  const leave = page.locator(".left-open").getByRole("button", { name: "Leave it open" });
  const pass = await holdClock(page);
  for (const [n, by] of (["mouse", "key"] as const).entries()) {
    for (const later of [150, 400, 800]) {
      await showOpen(page, kinds);
      await comes(pass, () => page.locator(".left-open", { hasText: "the invite." }).isVisible());
      await comes(pass, async () => (await leave.getAttribute("aria-disabled")) !== "true");
      const before = await left();
      const { x, y, width, height } = (await leave.boundingBox())!;
      const press = () => (by === "mouse" ? page.mouse.click(x + width / 2, y + height / 2) : page.keyboard.press("Enter"));
      if (by === "key") await leave.focus();
      await press();
      await expect.poll(left).toBe(before + 1);
      await showOpen(page, kinds.slice(1));
      await comes(pass, () => page.locator(".left-open", { hasText: "the webhook." }).isVisible());
      await pass(later);
      await press();
      await page.waitForTimeout(100);
      expect([await left(), await acted(page), await page.getByRole("alertdialog").count()], `${n} ${by} ${later}`).toEqual([before + 1, [], 0]);
      await showOpen(page, []);
    }
  }
});

for (const [what, goes, back] of [
  ["a channel that is deleted", (c: { id: number }[]) => c.filter((c) => c.id !== 2), null],
  ["a channel where they may no longer write", (c: { id: number }[]) => c.map((c) => (c.id === 2 ? { ...c, canSend: false } : c)), (c: { id: number }[]) => c.map((c) => ({ ...c, canSend: true }))],
] as const) {
  test(`what somebody types on in ${what} is sent nowhere`, async ({ page }) => {
    await typesOn(page, "design", false, goes.toString(), back?.toString() ?? null);
  });
}
test("what somebody types on in a thread whose channel is deleted is sent nowhere", async ({ page }) => {
  await typesOn(page, "general", true, "(c) => c.filter((c) => c.id !== 1)", null);
});

test("on a phone, the channel opened has the focus at its name, and the list again at the channel", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await open(page, "n=30");
  await page.getByRole("button", { name: "Channels", exact: true }).or(page.locator(".channel-header .back")).first().click();
  await expect(page.locator('.sidebar [aria-current="page"]')).toBeFocused();
  await page.getByRole("button", { name: "design", exact: true }).click();
  await expect(page.getByRole("heading", { name: "design" })).toBeFocused();
});

test("a second press where a message not sent was removed keeps the next one, and quick presses elsewhere all count", async ({ page }) => {
  await page.clock.install();
  await open(page, "n=30&kind=plain");
  await tell(page, (fake) => fake.fail(true));
  const field = page.locator(".composer textarea");
  const unsent = page.locator(".message").filter({ has: page.getByRole("button", { name: "Remove" }) });
  for (const [i, words] of ["first of these", "second of these", "third of these"].entries()) {
    await field.fill(words);
    await field.press("Enter");
    await expect(unsent).toHaveCount(i + 1);
  }
  await settled(page);
  const { x, y, width, height } = (await unsent.last().getByRole("button", { name: "Remove" }).boundingBox())!;
  const press = () => page.mouse.click(x + width / 2, y + height / 2);
  const pass = await holdClock(page);
  await press();
  await comes(pass, async () => (await unsent.count()) === 2);
  await pass(400);
  await press();
  await pass(500);
  await expect(unsent).toHaveCount(2);
  await page.clock.resume();
  // One of a row that stays.
  const row = page.locator('[data-message="29"]');
  const sent = () => page.evaluate(() => (window as unknown as { pressed: number }).pressed);
  await page.evaluate(() => {
    const at = window as unknown as { pressed: number };
    at.pressed = 0;
    // Bubbling: only what wasn't dropped.
    document.addEventListener("click", () => at.pressed++);
  });
  await row.hover();
  const react = (await row.getByRole("button", { name: "Reply", exact: true }).boundingBox())!;
  for (let i = 1; i <= 4; i++) await page.mouse.click(react.x + react.width / 2, react.y + react.height / 2);
  await expect.poll(sent).toBe(4);
});

test("two taps a finger's width apart remove one of the messages not sent", async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: MOBILE });
  const page = await context.newPage();
  await page.clock.install();
  await open(page, "n=30&kind=plain");
  await tell(page, (fake) => fake.fail(true));
  const field = page.locator(".composer textarea");
  const unsent = page.locator(".message").filter({ has: page.getByRole("button", { name: "Remove" }) });
  for (const [i, words] of ["first of these", "second of these", "third of these"].entries()) {
    await field.fill(words);
    await field.press("Enter");
    await expect(unsent).toHaveCount(i + 1);
  }
  await settled(page);
  const { x, y, width, height } = (await unsent.last().getByRole("button", { name: "Remove" }).boundingBox())!;
  const pass = await holdClock(page);
  await page.touchscreen.tap(x + width / 2 - 7, y + height / 2);
  await comes(pass, async () => (await unsent.count()) === 2);
  await pass(400);
  await page.touchscreen.tap(x + width / 2 + 7, y + height / 2);
  await pass(500);
  await expect(unsent).toHaveCount(2);
  await context.close();
});

test("files are taken out of a message as quickly as somebody presses", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  await page.locator('input[type="file"]').first().setInputFiles([1, 2, 3, 4, 5].map((n) => ({ name: `${n}.txt`, mimeType: "text/plain", buffer: Buffer.from("text") })));
  const files = page.getByRole("list", { name: "Files to send" }).getByRole("listitem");
  await expect(files).toHaveCount(5);
  const { x, y, width, height } = (await files.last().getByRole("button", { name: /^Remove/ }).boundingBox())!;
  for (let left = 4; left >= 1; left--) {
    await page.mouse.click(x + width / 2, y + height / 2);
    await expect(files).toHaveCount(left);
    await page.waitForTimeout(150);
  }
});

test("what somebody types on in an edit whose message is deleted is sent nowhere, does nothing and is kept", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  await tell(page, (fake) => void fake.arrive({ sender: fake.screen.view!.me, text: "my own words" }));
  await tell(page, (fake) => void fake.arrive({ text: "the one after it" }));
  const mine = page.locator("[data-message]", { hasText: "my own words" });
  await mine.focus();
  await page.keyboard.press("e");
  const editing = page.getByRole("textbox", { name: "Edit your message" });
  await editing.fill("my own better ");
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    fake.set({ messages: { ...fake.screen.messages, 1: fake.screen.messages[1].filter((m) => m.text !== "my own words") } });
  });
  await expect(editing).toHaveCount(0);
  for (const key of [..."so rete+ words", "Backspace", "Enter", "Enter"]) {
    await page.keyboard.press(key === " " ? "Space" : key);
    await page.waitForTimeout(20);
  }
  const field = page.getByRole("textbox", { name: "Message #general" });
  await expect(field).toHaveValue("my own better");
  await expect(page.getByText("What you wrote is in the message field.")).toBeVisible();
  const row = page.locator("[data-message]", { hasText: "the one after it" });
  await expect(row).toBeFocused();
  await expect(page.locator(".composing, .emoji-picker, .edit-box")).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { fake: Fake }).fake.screen.pending.length)).toBe(0);
  await expect(page.locator(".message", { hasText: "better" })).toHaveCount(0);
  // Once they go to a message, its keys do what they say.
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("r");
  await expect(page.locator(".composing")).toContainText("Replying to");
  await expect(field).toBeFocused();
});

for (const [what, community, left] of [
  ["goes by its own timer", false, false],
  ["goes by the community's", true, false],
  ["goes by its timer and leaves its place to its replies", false, true],
] as const)
  test(`an edit whose message ${what} goes with it, and what is typed on does nothing`, async ({ page }) => {
    await open(page, "n=30&kind=plain");
    await page.evaluate((community) => {
      const { fake } = window as unknown as { fake: Fake };
      const { view } = fake.screen;
      if (community) fake.set({ view: { ...view!, community: { ...view!.community!, messageTimer: 60 } } });
      fake.arrive({ sender: view!.me, text: "my own words", disappearsAfter: 60 });
      fake.arrive({ text: "the one after it" });
    }, community);
    const mine = page.locator("[data-message]", { hasText: "my own words" });
    await mine.focus();
    await page.keyboard.press("e");
    const editing = page.getByRole("textbox", { name: "Edit your message" });
    await editing.fill("my own better words");
    await page.evaluate((left) => {
      const { fake } = window as unknown as { fake: Fake };
      // As the worker leaves it (src/deletions.ts, disappeared).
      const over = fake.screen.messages[1].flatMap((m) => {
        if (m.text !== "my own words") return [m];
        const { id, channel, sender, sentAt, serverTime, ref } = m;
        return left ? [{ id, channel, sender, sentAt, serverTime, ref, text: "", attachments: [], deleted: true, disappeared: true }] : [];
      });
      fake.set({ messages: { ...fake.screen.messages, 1: over as never } });
    }, left);
    await expect(editing).toHaveCount(0);
    for (const key of [..."so rete+", "Enter", "Enter"]) {
      await page.keyboard.press(key === " " ? "Space" : key);
      await page.waitForTimeout(20);
    }
    await expect(page.getByText("so your change isn't kept")).toBeVisible();
    await expect(page.getByRole("textbox", { name: "Message #general" })).toHaveValue("");
    await expect(page.locator(".composing, .emoji-picker, .edit-box")).toHaveCount(0);
    expect(await page.locator("body").innerText()).not.toContain("better");
    const kept = await page.evaluate(() => {
      const { fake } = window as unknown as { fake: Fake };
      return JSON.stringify([fake.screen.messages, fake.screen.pending]);
    });
    expect(kept).not.toMatch(/better|so ?rete/);
  });

/// Has one's own messages with these words arrive, and answers how to edit one.
async function own(page: Page, ...words: string[]) {
  await open(page, "n=30&kind=plain");
  await page.evaluate((words) => {
    const { fake } = window as unknown as { fake: Fake };
    for (const text of words) fake.arrive({ sender: fake.screen.view!.me, text, ...(text.startsWith("for a while") ? { disappearsAfter: 60 } : {}) });
  }, words);
  return async (text: string) => {
    const row = page.locator("[data-message]", { hasText: text });
    const field = page.getByRole("textbox", { name: "Edit your message" });
    await expect(async () => {
      await row.hover({ timeout: 2_000 });
      await row.getByRole("button", { name: "Edit message" }).click({ timeout: 2_000 });
    }).toPass();
    await expect(field.last()).toBeFocused();
    return field;
  };
}

test("an edit given up for another message's isn't there once its message is deleted", async ({ page }) => {
  const edit = await own(page, "the one", "another");
  await (await edit("another")).fill("given up");
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    document.querySelector<HTMLElement>(`[data-message="${fake.screen.messages[1].find((m) => m.text === "the one")!.id}"]`)!.focus();
  });
  await page.keyboard.press("e");
  const field = page.getByRole("textbox", { name: "Edit your message" });
  await expect(field).toHaveCount(1);
  await expect(field).toHaveValue("the one");
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    fake.set({ messages: { ...fake.screen.messages, 1: fake.screen.messages[1].filter((m) => m.text !== "another") } });
  });
  await expect(page.locator("[data-message]", { hasText: "another" })).toHaveCount(0);
  await page.waitForTimeout(200);
  await expect(page.getByRole("textbox", { name: "Message #general" })).toHaveValue("");
});

test("an edit under way when its channel is left is there again, but not of a message that disappears", async ({ page }) => {
  const edit = await own(page, "to be changed", "for a while only");
  const [general, design] = ["general", "design"].map((name) => page.getByRole("button", { name, exact: true }));
  const field = page.getByRole("textbox", { name: "Edit your message" });
  await (await edit("to be changed")).fill("half of a cha");
  await design.click();
  await expect(page.getByRole("log", { name: "Messages in design" })).toBeVisible();
  await expect(field).toHaveCount(0);
  await general.click();
  await expect(field).toHaveValue("half of a cha");
  // It takes no letters by itself.
  await expect(field).not.toBeFocused();
  await field.press("Escape");
  await expect(field).toHaveCount(0);
  await design.click();
  await general.click();
  await expect(page.locator("[data-message]", { hasText: "to be changed" })).toBeVisible();
  await expect(field).toHaveCount(0);

  await (await edit("for a while only")).fill("for a while and no longer");
  await design.click();
  await expect(page.getByText("so your change isn't kept")).toBeVisible();
  await general.click();
  await expect(page.locator("[data-message]", { hasText: "for a while only" })).toBeVisible();
  await expect(field).toHaveCount(0);
});

/// What the device keeps of the drafts by now.
const keptDrafts = (page: Page) =>
  page.evaluate(() => {
    const all = Object.assign({}, ...(window as unknown as { fake: Fake }).fake.stored.map((s) => s.drafts)) as Record<string, { text: string } | null>;
    return Object.fromEntries(Object.entries(all).filter(([, draft]) => draft));
  });

for (const [gone, how] of [
  ["its channel is deleted", (fake: Fake) => fake.set({ view: { ...fake.screen.view!, community: { ...fake.screen.view!.community!, channels: fake.screen.view!.community!.channels.filter((c) => c.id !== 1) } } })],
  ["the person is removed from its community", (fake: Fake) => fake.set({ servers: [{ ...fake.screen.servers[0], member: false, out: "removed" }] })],
  ["its community is left", (fake: Fake) => fake.set({ servers: [{ ...fake.screen.servers[0], member: false, out: "left" }] })],
] as const) {
  test(`an edit under way as ${gone} is told of, with its words to copy, but not one of a message that disappears`, async ({ page }) => {
    await page.addInitScript(() => {
      const copied: string[] = [];
      Object.assign(window, { copied });
      Object.defineProperty(navigator, "clipboard", { value: { writeText: async (text: string) => void copied.push(text) } });
    });
    const edit = await own(page, "to be changed", "for a while only");
    await (await edit("to be changed")).fill("half of a cha\nand @every");
    await tell(page, how);
    const said = page.getByRole("region", { name: "An edit that wasn't saved" });
    const words = said.getByRole("textbox", { name: "What you wrote" });
    await expect(words).toHaveValue("half of a cha\nand @every", { timeout: 15_000 });
    await said.getByRole("button", { name: "Copy" }).click();
    await expect(page.getByText("Copied.")).toBeVisible();
    expect(await page.evaluate(() => (window as unknown as { copied: string[] }).copied)).toEqual(["half of a cha\nand @every"]);
    // Read, it is gone from the device too.
    await expect.poll(async () => Object.values(await keptDrafts(page)).length).toBe(1);
    await said.getByRole("button", { name: "OK" }).click();
    await expect(said).toHaveCount(0);
    await expect.poll(() => keptDrafts(page)).toEqual({});

    await (await (await own(page, "to be changed", "for a while only"))("for a while only")).fill("for a while and no longer");
    await tell(page, how);
    await expect(page.getByRole("textbox", { name: "Edit your message" })).toHaveCount(0);
    await page.waitForTimeout(6_000);
    await expect(said).toHaveCount(0);
    expect(await keptDrafts(page)).toEqual({});
  });
}

test("an edit whose channel or community is only late, as the app starts or a community moves, isn't said to be lost", async ({ page }) => {
  const edit = await own(page, "to be changed");
  await (await edit("to be changed")).fill("half of a cha");
  await expect.poll(async () => Object.values(await keptDrafts(page)).length).toBe(1);
  const drafts = await keptDrafts(page);
  const said = page.getByRole("region", { name: "An edit that wasn't saved" });
  const late: [string, (fake: Fake) => unknown][] = [
    ["not heard of yet", (fake) => fake.set({ servers: [] })],
    ["no connection", (fake) => fake.set({ servers: [{ ...fake.screen.servers[0], connection: "connecting", confirmed: false, out: "left" }] })],
    ["not read yet", (fake) => fake.set({ servers: [{ ...fake.screen.servers[0], member: false, confirmed: false, out: "never" }] })],
    ["the channel not read yet", (fake) => fake.set({ ready: [], view: { ...fake.screen.view!, community: { ...fake.screen.view!.community!, channels: fake.screen.view!.community!.channels.filter((c) => c.id !== 1) } } })],
  ];
  for (const [what, how] of late) {
    // So from the first screen on, and only then what the device kept.
    await open(page, "n=30&kind=plain&drafts=" + encodeURIComponent("{}"));
    await tell(page, how);
    await page.evaluate((drafts) => (window as unknown as { fake: Fake }).fake.drafts(drafts as Parameters<Fake["drafts"]>[0]), drafts);
    await page.waitForTimeout(6_000);
    expect(await said.count(), what).toBe(0);
  }
  // The last is gone for good, once the community was read.
  await tell(page, (fake) => fake.set({ ready: [2] }));
  await expect(said.getByRole("textbox", { name: "What you wrote" })).toHaveValue("half of a cha", { timeout: 15_000 });
});

test("an edit under way shows what its message says by now, where that was changed meanwhile", async ({ page }) => {
  const field = page.getByRole("textbox", { name: "Edit your message" });
  const changed = page.getByRole("status").filter({ hasText: "This message was changed since you began" });
  /// Its newest edit, from another device.
  const elsewhere = (text: string) =>
    page.evaluate((text) => {
      const { fake } = window as unknown as { fake: Fake };
      const of = fake.screen.messages[1].findLast((m) => !m.edit && m.sender === fake.screen.view!.me)!;
      fake.arrive({ sender: of.sender, text, edit: { target: of.id }, targetRef: of.ref });
    }, text);
  await (await (await own(page, "to be changed"))("to be changed")).fill("half of a cha");
  await expect(changed).toHaveCount(0);
  await elsewhere("changed on the phone");
  await expect(changed).toContainText("changed on the phone");
  await expect(field).toHaveValue("half of a cha");
  await expect.poll(async () => Object.values(await keptDrafts(page)).length).toBe(1);
  const drafts = await keptDrafts(page);
  // None of the message's own words are kept with it.
  expect(JSON.stringify(drafts)).not.toContain("to be changed");

  // The same where the app was closed as that came, whichever is read first.
  for (const first of [true, false]) {
    await open(page, `n=30&kind=plain&drafts=${encodeURIComponent(JSON.stringify(drafts))}`);
    await page.evaluate(() => {
      const { fake } = window as unknown as { fake: Fake };
      fake.arrive({ sender: fake.screen.view!.me, text: "to be changed" });
    });
    if (!first) {
      await expect(field).toHaveValue("half of a cha");
      await expect(changed).toHaveCount(0);
    }
    await elsewhere("changed on the phone");
    await expect(changed).toContainText("changed on the phone");
    await expect(field).toHaveValue("half of a cha");
  }
  // Theirs is what it says already.
  await field.fill("changed on the phone");
  await expect(changed).toHaveCount(0);
});

test("an edit under way is there again once the app was closed, and goes with its message", async ({ page }) => {
  const edit = await own(page, "to be changed", "for a while only");
  const field = page.getByRole("textbox", { name: "Edit your message" });
  const mine = page.locator("[data-message]", { hasText: "to be changed" });
  await (await edit("to be changed")).fill("half of a cha");
  await expect.poll(async () => Object.values(await keptDrafts(page)).map((d) => d!.text)).toEqual(["half of a cha"]);
  const drafts = await keptDrafts(page);
  /// Opens the app anew with what the device kept, and then the message.
  const again = async (text = "to be changed", more: Record<string, unknown> = {}) => {
    await open(page, `n=30&kind=plain&drafts=${encodeURIComponent(JSON.stringify(drafts))}`);
    await page.evaluate(
      ([text, more]) => {
        const { fake } = window as unknown as { fake: Fake };
        fake.arrive({ sender: fake.screen.view!.me, text, ...more });
      },
      [text, more] as const,
    );
    await expect(page.locator(`[data-message]`).last()).toBeVisible();
  };
  const erased = () => page.evaluate(() => (window as unknown as { fake: Fake }).fake.stored.flatMap((s) => Object.values(s.drafts)));
  await again();
  await expect(field).toHaveValue("half of a cha");
  await expect(field).not.toBeFocused();
  // Given up, it is forgotten.
  await field.press("Escape");
  await expect(field).toHaveCount(0);
  await expect.poll(erased).toEqual([null]);

  // Another message has its number now, or it disappears after a time, or it says the same already.
  for (const [text, more] of [["quite another", { ref: "another" }], ["now for a while", { disappearsAfter: 60 }], ["half of a cha", {}]] as const) {
    await again(text, more);
    await expect.poll(erased, text).toEqual([null]);
    await expect(field).toHaveCount(0);
  }

  // Deleted while another channel is shown.
  await again();
  await expect(field).toHaveValue("half of a cha");
  await page.getByRole("button", { name: "design", exact: true }).click();
  await expect(field).toHaveCount(0);
  await tell(page, (fake) => fake.notice({ type: "unnotify", place: fake.screen.host, message: fake.screen.messages[1].at(-1)!.id }));
  await expect.poll(erased).toEqual([null]);
  await page.getByRole("button", { name: "general", exact: true }).click();
  await expect(mine).toBeVisible();
  await expect(field).toHaveCount(0);

  // One of a message that disappears is never kept.
  await (await (await own(page, "to be changed", "for a while only"))("for a while only")).fill("for a while and no longer");
  await page.waitForTimeout(1_300);
  expect(await erased()).toEqual([]);
});

/// Gives the number of the message with these words to another of one's own.
const renumbers = (page: Page, text: string) =>
  page.evaluate((text) => {
    const { fake } = window as unknown as { fake: Fake };
    const messages = fake.screen.messages[1].map((m) => (m.text === text ? { ...m, text: "quite another", ref: "another", hash: "another" } : m));
    fake.set({ messages: { ...fake.screen.messages, 1: messages } });
  }, text);

test("an edit never opens over another message that has its number now", async ({ page }) => {
  const edit = await own(page, "to be changed");
  const [general, design] = ["general", "design"].map((name) => page.getByRole("button", { name, exact: true }));
  await (await edit("to be changed")).fill("half of a cha");
  await design.click();
  await expect(page.getByRole("log", { name: "Messages in design" })).toBeVisible();
  await renumbers(page, "to be changed");
  await general.click();
  await expect(page.locator("[data-message]", { hasText: "quite another" })).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Edit your message" })).toHaveCount(0);
});

test("an open editor closes when its number names another message, and its words go to the message field", async ({ page }) => {
  const edit = await own(page, "to be changed");
  await (await edit("to be changed")).fill("half of a cha");
  await renumbers(page, "to be changed");
  await expect(page.locator("[data-message]", { hasText: "quite another" })).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Edit your message" })).toHaveCount(0);
  const composer = page.getByRole("textbox", { name: "Message #general" });
  await expect(composer).toHaveValue("half of a cha");
  await expect(composer).not.toBeFocused();
});

test("a message that goes while a search is open goes from what was found", async ({ page }) => {
  await open(page);
  const hit = { channel: 1, sender: "aa", serverTime: 1_700_000_000, title: "", files: [], where: "https://chat.example", conversation: false, place: "Night owls", channelName: "general", name: "Bea", relayed: null };
  const hits = [{ ...hit, id: 1, text: "far too long" }, { ...hit, id: 2, text: "far enough" }, { ...hit, where: "https://other.example", id: 1, text: "far away" }];
  await page.evaluate((hits) => (window as unknown as { fake: Fake }).fake.answer({ search: { hits, since: null, others: false } }), hits);
  await page.getByRole("button", { name: "Search messages" }).first().click();
  await page.getByRole("searchbox").fill("far");
  const found = page.getByRole("list", { name: "Matches" }).getByRole("listitem");
  await expect(found).toHaveCount(3);
  await tell(page, (fake) => fake.notice({ type: "unnotify", place: "https://chat.example", message: 1 }));
  await expect(found).toHaveCount(2);
  await expect(found).toContainText(["far enough", "far away"]);
});

test("what is chosen in a menu counts however soon after a press at the same place", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  const row = page.locator('[data-message="29"]');
  await expect(async () => {
    await row.hover({ timeout: 2_000 });
    await row.getByRole("button", { name: "Add reaction" }).click({ timeout: 2_000 });
  }).toPass();
  const choice = page.locator(".emoji-line .emoji-choice").first();
  await expect(choice).toBeVisible();
  await expect(row.locator(".reactions button")).toHaveCount(0);
  await pressedAtOnce(choice);
  await expect(page.locator(".emoji-picker")).toHaveCount(0);
  await expect(row.locator(".reactions button").first()).toBeVisible();
});

/// Types while the channels become what `goes` makes of them, and then `back`.
async function typesOn(page: Page, channel: string, thread: boolean, goes: string, back: string | null) {
  await open(page, "n=30&kind=plain");
  const field = page.locator(".composer textarea");
  if (thread) {
    await page.locator('[data-message="30"]').hover();
    await page.getByRole("button", { name: "Reply in thread" }).click();
  } else {
    await page.getByRole("button", { name: channel, exact: true }).click();
    await expect(field).toHaveAccessibleName(`Message #${channel}`);
  }
  await field.click();
  await page.keyboard.type("only for them ");
  const change = (how: string) =>
    page.evaluate((how) => {
      const { fake } = window as unknown as { fake: Fake };
      const { view } = fake.screen;
      // eslint-disable-next-line no-eval
      fake.set({ view: { ...view!, community: { ...view!.community!, channels: (0, eval)(how)(view!.community!.channels) } } });
    }, how);
  const types = async (words: string) => {
    for (const letter of words) {
      await page.keyboard.type(letter);
      await page.waitForTimeout(20);
    }
    await page.keyboard.press("Enter");
  };
  await change(goes);
  await types("and more words");
  if (back) {
    await change(back);
    await types("and the rest");
  }
  await page.waitForTimeout(200);
  const [there, elsewhere] = await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const all = [...Object.values(fake.screen.messages).flat(), ...fake.screen.pending] as { channel: number }[];
    return [true, false].map((own) => JSON.stringify(all.filter((m) => (m.channel === 2) === own)));
  });
  // What was typed while they couldn't write is nowhere.
  expect(there + elsewhere).not.toContain("words");
  expect(elsewhere).not.toMatch(/only for them|the rest/);
  const at = await page.evaluate(() => {
    const e = document.activeElement!;
    return e.matches("textarea, input, button, a[href]") ? (e.getAttribute("aria-label") ?? e.outerHTML) : null;
  });
  // WebKit leaves the focus in a field that is off for a while: the same one takes the words again.
  if (back && at !== null) {
    expect(at).toBe(`Message #${channel}`);
    expect(there).toContain("the rest");
  } else {
    expect(at).toBeNull();
    expect(there).not.toMatch(/only for them|the rest/);
  }
}

test("a webhook's new URL that wasn't copied is still there once the settings are closed", async ({ page }) => {
  await open(page, "n=30");
  await tell(page, (fake) => fake.answer({ linkTo: { link: "https://chat.example/" } }));
  await showOpen(page, []);
  await page.getByRole("button", { name: "Community settings" }).click();
  const settings = page.getByRole("dialog").first();
  await settings.getByRole("button", { name: "Webhooks" }).click();
  await settings.getByRole("button", { name: "New URL" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Make new URL" }).click();
  await expect.poll(async () => (await acted(page)).length).toBe(1);
  await showOpen(page, [], hashOf((await acted(page))[0]));
  await expect(settings.getByLabel("URL of Deploys")).toHaveValue(/hooks\/7\/./);
  // Once on the page, not in the notice behind the settings too.
  await expect(page.getByLabel("URL of Deploys")).toHaveCount(1);
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await expect(page.getByRole("region", { name: "New webhook URL" }).getByLabel("URL of Deploys")).toHaveValue(/hooks\/7\/./);
});

test("several things that stand open leave a small screen with large text room for the messages", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await open(page, "n=30");
  await page.evaluate(() => (document.documentElement.dataset.text = "largest"));
  await showOpen(page, ["invite", "webhook", "webhookAddress", "joining"]);
  await expect(page.locator(".left-open .notice").first()).toBeVisible();
  const { height } = (await page.getByRole("log").boundingBox())!;
  expect(height).toBeGreaterThan(125);
  // What can be pressed is in view with how many there are; what is said scrolls.
  for (const kind of ["invite", "webhook", "webhookAddress", "joining"]) {
    await showOpen(page, [kind, "a", "b", "c"]);
    const box = (await page.locator(".left-open").boundingBox())!;
    for (const part of [...(await page.locator(".left-open button").all()), page.locator(".left-open small")]) {
      const at = (await part.boundingBox())!;
      expect(at.y >= box.y && at.y + at.height <= box.y + box.height, `${kind} ${await part.textContent()}`).toBe(true);
    }
    expect((await page.locator(".left-open .says").boundingBox())!.height, kind).toBeGreaterThan(24);
  }
});

test("a notice shows two lines of what it says before its buttons, however little room there is", async ({ page }) => {
  await open(page, "n=30");
  await tell(page, (fake) => fake.answer({ linkTo: { link: "https://chat.example/" } }));
  await page.evaluate(() => (document.documentElement.dataset.text = "largest"));
  const says = page.locator(".left-open .says");
  const lines = () =>
    says.evaluate((e) => {
      const { top, bottom, height } = e.getBoundingClientRect();
      const box = e.closest(".left-open")!.getBoundingClientRect();
      return { most: height, seen: Math.min(bottom, box.bottom, innerHeight) - Math.max(top, box.top), line: parseFloat(getComputedStyle(e).lineHeight) };
    });
  const holds = async (what: string) => {
    await expect(says).toBeVisible();
    const foot = (await page.locator(".composer").boundingBox())!;
    expect(foot.y + foot.height, `${what}: the message field's end`).toBeLessThanOrEqual(page.viewportSize()!.height + 0.5);
    const { seen, line } = await lines();
    expect(seen, what).toBeGreaterThan(line * 1.9);
    for (const button of await page.locator(".left-open button").all()) {
      await button.scrollIntoViewIfNeeded();
      const [at, box] = [(await button.boundingBox())!, (await page.locator(".left-open").boundingBox())!];
      expect(at.x >= box.x && at.x + at.width <= box.x + box.width + 0.5, `${what}, ${await button.textContent()}: its width`).toBe(true);
      expect(at.y >= box.y - 1 && at.y + at.height <= box.y + box.height + 1, `${what}, ${await button.textContent()}: in view`).toBe(true);
    }
  };
  const sizes = [[320, 640], [320, 480], [640, 360]] as const;
  for (const kind of ["invite", "joining", "webhookAddress"]) {
    for (const [width, height] of sizes) {
      await page.setViewportSize({ width, height });
      await showOpen(page, []);
      await showOpen(page, [kind, "webhook"]);
      await holds(`${kind} at ${width} x ${height}`);
    }
  }
  await page.setViewportSize({ width: 1280, height: 800 });
  const make = page.locator(".left-open").getByRole("button", { name: "Make new URL" });
  await expect(make).not.toHaveAttribute("aria-disabled", "true");
  await make.click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Make new URL" }).click();
  await expect.poll(async () => (await acted(page)).length).toBe(1);
  const hash = hashOf((await acted(page))[0]);
  for (const [width, height] of sizes) {
    await page.setViewportSize({ width, height });
    await showOpen(page, [], hash);
    await page.locator(".left-open > .notice").evaluate((e) => e.scrollTo(0, 0));
    await holds(`a new URL at ${width} x ${height}`);
  }
});

test("a notice leaves the message field and a line of the messages on a phone on its side", async ({ page }) => {
  await page.setViewportSize({ width: 568, height: 320 });
  await open(page, "n=30");
  await page.evaluate(() => (document.documentElement.dataset.text = "largest"));
  for (const kind of ["invite", "joining", "webhookAddress"]) {
    await showOpen(page, [kind, "webhook"]);
    await expect(page.locator(".left-open .says")).toBeVisible();
    const [box, says, log, field] = await Promise.all([".left-open", ".left-open .says", ".messages", ".composer"].map(async (q) => (await page.locator(q).boundingBox())!));
    expect(field.y + field.height, `${kind}: the field`).toBeLessThanOrEqual(320);
    expect(log.height, `${kind}: the messages`).toBeGreaterThan(20);
    expect(Math.min(says.y + says.height, box.y + box.height) - says.y, `${kind}: what it says`).toBeGreaterThan(45);
  }
});

test("a notice leaves two lines of the messages and all of the field on the smallest phone with the largest text", async ({ page, context }) => {
  await putsOffWebKitsNotice(context);
  await page.setViewportSize({ width: 320, height: 480 });
  await open(page, "n=30");
  await page.evaluate(() => (document.documentElement.dataset.text = "largest"));
  const line = await page.locator("[data-message] .text").last().evaluate((e) => parseFloat(getComputedStyle(e).lineHeight));
  for (const kind of ["invite", "joining", "webhookAddress"]) {
    await showOpen(page, [kind, "webhook"]);
    await expect(page.locator(".left-open .says")).toBeVisible();
    const [box, says, log, field] = await Promise.all([".left-open", ".left-open .says", ".messages", ".composer"].map(async (q) => (await page.locator(q).boundingBox())!));
    expect.soft(field.y + field.height, `${kind}: the field`).toBeLessThanOrEqual(480);
    expect.soft(log.height, `${kind}: the messages`).toBeGreaterThan(2 * line - 1);
    expect.soft(Math.min(says.y + says.height, box.y + box.height) - says.y, `${kind}: what it says`).toBeGreaterThan(45);
  }
  // One over the app, as src/NoticeBar.tsx makes it, one over the conversation, and both.
  await showOpen(page, []);
  for (const over of [".conversation", ".shell"]) {
    await page.evaluate((over) => {
      const bar = Object.assign(document.createElement("div"), { className: "banner put" });
      bar.innerHTML =
        "<p>The channel or conversation with the message you were editing isn't here any more, so your change wasn't saved. What you wrote:<textarea class=\"left-words\" readonly rows=\"2\">words</textarea></p>" +
        '<div class="row"><button>Copy</button><button>OK</button></div>';
      const at = document.querySelector(over)!;
      if (over === ".shell") at.prepend(bar);
      else at.querySelector(".channel-header")!.after(bar);
    }, over);
    const [log, field] = await Promise.all([".messages", ".composer"].map(async (q) => (await page.locator(q).boundingBox())!));
    expect.soft(field.y + field.height, `${over}: the field`).toBeLessThanOrEqual(480);
    expect.soft(log.height, `${over}: the messages`).toBeGreaterThan(2 * line - 1);
    const last = page.locator(`${over} > .put button`).last();
    await last.scrollIntoViewIfNeeded();
    await expect(last).toBeInViewport({ ratio: 1 });
  }
});

test("on a phone only a notice that can wait does beside what stands open, and none about someone else in the account", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await open(page, "n=30");
  await showOpen(page, ["invite"]);
  await page.evaluate(() => document.querySelector(".shell > .banner")?.remove());
  // One as src/NoticeBar.tsx makes it.
  const puts = (waits: boolean) =>
    page.evaluate((waits) => {
      document.querySelector("#put")?.remove();
      const bar = Object.assign(document.createElement("div"), { id: "put", className: "banner", innerHTML: "<p>About the account</p>" });
      if (waits) bar.dataset.waits = "true";
      document.querySelector(".shell")!.prepend(bar);
    }, waits);
  const bar = page.locator("#put");
  const fits = async () => {
    const { y, height } = (await page.locator(".composer").boundingBox())!;
    expect(y + height).toBeLessThanOrEqual(800);
  };
  await expect(page.locator(".left-open")).toBeVisible();
  await puts(true);
  await expect(bar).toBeHidden();
  await fits();
  await puts(false);
  await expect(bar).toBeVisible();
  await expect(page.locator(".left-open")).toBeVisible();
  await fits();
  await puts(true);
  await page.locator(".channel-header .back").or(page.getByRole("button", { name: "Channels", exact: true })).first().click();
  await expect(page.locator(".left-open")).toBeHidden();
  await expect(bar).toBeVisible();
});

test("on a phone a new sign-in is asked about beside what stands open", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 800 });
  await open(page, "n=30");
  await showOpen(page, ["invite"]);
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    fake.set({
      home: {
        ...{ friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: true, devices: [] },
        ...{ address: "alex@example.com", displayName: "Alex Reyes", moved: null, notice: null, passwordChanged: null },
        ...{ heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [] },
        newSignIns: { ids: [1], at: Math.floor(Date.now() / 1000), device: null },
      },
    } as never);
  });
  await expect(page.getByRole("region", { name: "New sign-in" })).toBeVisible();
  await expect(page.locator(".left-open")).toBeVisible();
  const { y, height } = (await page.locator(".composer").boundingBox())!;
  expect(y + height).toBeLessThanOrEqual(800);
});

test("a forum's list says of a post that its deletion was lost", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const { view, messages } = fake.screen;
    const { ref } = messages[1].find((m) => m.id === 29)!;
    const channels = view!.community!.channels.map((c) => ({ ...c, forum: c.id === 1, canManageMessages: true }));
    const stillThere = [{ id: "a", channel: 1, message: "28", ref: ref ?? null, by: null }];
    fake.set({ messages: { ...messages, 1: messages[1].map((m) => ({ ...m, title: `Post ${m.id}` })) }, view: { ...view!, community: { ...view!.community!, channels }, stillThere } } as never);
  });
  const posts = page.getByRole("list", { name: "Posts in general" }).getByRole("listitem");
  await expect(posts.filter({ hasText: "Its deletion was lost" })).toHaveCount(1);
  await expect(posts.filter({ hasText: "Its deletion was lost" })).toContainText("Post 29");
});

/// A forum, open.
async function openForum(page: Page, query: string) {
  await page.goto(`${origin}?kind=forum&${query}`);
  const posts = page.getByRole("list", { name: "Posts in general" });
  await expect(posts.getByRole("listitem").first()).toBeVisible({ timeout: 30_000 });
  await postsRest(page);
  return posts;
}

/// Waits until the posts have stood still for a while.
async function postsRest(page: Page) {
  await page.evaluate(async () => {
    const now = () => [...document.querySelectorAll<HTMLElement>(".posts > li")].map((li) => li.dataset.key + li.style.top).join() + document.querySelector(".messages")!.scrollTop;
    for (let was = "", still = 0; still < 20; ) {
      await new Promise((done) => requestAnimationFrame(done));
      still = now() === was ? still + 1 : 0;
      was = now();
    }
  });
}

/// How far from the top of the window post `key` is.
const topOf = (page: Page, key: string) =>
  page.evaluate((key) => document.querySelector(`.posts > [data-key="${key}"]`)!.getBoundingClientRect().top - document.querySelector(".messages")!.getBoundingClientRect().top, key);

const toEnd = async (page: Page, times: number) => {
  for (let i = 0; i < times; i++) {
    await page.locator(".messages").evaluate((el) => (el.scrollTop = el.scrollHeight));
    await postsRest(page);
  }
};

test("a forum draws only the posts near the screen, and goes on to its first one", async ({ page }) => {
  const posts = await openForum(page, "n=5000");
  expect(await posts.getByRole("listitem").count()).toBeLessThan(40);
  await expect(posts).toHaveAccessibleDescription("5000 posts, more below");
  // Pages come as the end nears.
  await toEnd(page, 6);
  await expect(posts.getByRole("listitem").last()).toHaveAttribute("data-key", /^4[6-8]/);
  expect(await posts.getByRole("listitem").count()).toBeLessThan(60);

  const few = await openForum(page, "n=120");
  await toEnd(page, 6);
  await expect(few.getByRole("listitem").last()).toHaveAttribute("data-key", "1");
  await expect(few.getByRole("listitem").last()).toHaveAttribute("aria-posinset", "120");
  await expect(few).toHaveAccessibleDescription("120 posts");
});

test("what is read in a forum stays where it is while others move, and a thread leads back to it", async ({ page }) => {
  const posts = await openForum(page, "n=2000");
  await page.locator(".messages").evaluate((el) => (el.scrollTop = 1500));
  await postsRest(page);
  const key = await page.evaluate(() => {
    const top = document.querySelector(".messages")!.getBoundingClientRect().top;
    return [...document.querySelectorAll<HTMLElement>(".posts > li")].find((li) => li.getBoundingClientRect().top > top + 100)!.dataset.key!;
  });
  const was = await topOf(page, key);
  // A new one, and an old one that is answered.
  await tell(page, (fake) => fake.arrive({ title: "Brand new", text: "x" }));
  await tell(page, (fake) => fake.arrive({ thread: { id: 1500, hash: "hash1500", time: 1 } as never, text: "an answer", serverTime: Math.floor(Date.now() / 1000) + 2 }));
  await postsRest(page);
  expect(Math.abs((await topOf(page, key)) - was)).toBeLessThan(2);

  await posts.locator(`[data-key="${key}"]`).getByRole("button").click();
  await expect(page.getByRole("button", { name: "Back to #general" })).toBeVisible();
  await page.getByRole("button", { name: "Back to #general" }).click();
  await postsRest(page);
  expect(Math.abs((await topOf(page, key)) - was)).toBeLessThan(2);
  await expect(posts.locator(`[data-key="${key}"]`).getByRole("button")).toBeFocused();

  // At the very top the newest shows.
  await page.locator(".messages").evaluate((el) => (el.scrollTop = 0));
  await postsRest(page);
  await expect(posts.getByRole("listitem").first()).toHaveAttribute("data-key", "1500");
  await tell(page, (fake) => fake.arrive({ title: "Newer still", text: "x", serverTime: Math.floor(Date.now() / 1000) + 9 }));
  await expect(posts.getByRole("listitem").first()).toContainText("Newer still");
  await expect(posts.getByRole("listitem").first()).toBeInViewport();
});

test("a forum is walked by keyboard, and the focus stays on its post", async ({ page }) => {
  const posts = await openForum(page, "n=300");
  const at = () => page.evaluate(() => document.activeElement?.closest<HTMLElement>("[data-key]")?.dataset.key ?? null);
  await posts.getByRole("button").first().focus();
  const first = await at();
  for (let i = 0; i < 30; i++) await page.keyboard.press("ArrowDown");
  await postsRest(page);
  const far = await at();
  expect(far).not.toBe(first);
  await expect(posts.locator(`[data-key="${far}"]`)).toBeInViewport({ ratio: 0.9 });
  await expect(posts.locator(`[data-key="${far}"]`)).toHaveAttribute("aria-posinset", "31");
  await tell(page, (fake) => fake.arrive({ title: "Brand new", text: "x" }));
  await postsRest(page);
  expect(await at()).toBe(far);
  // Tab goes on from there, also over the end of what was drawn. A frame after
  // each press, as there is between a person's: the list draws on in it.
  for (let i = 0; i < 15; i++) {
    await page.keyboard.press("Tab");
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(done)));
  }
  await expect(posts.locator(`[data-key="${await at()}"]`)).toHaveAttribute("aria-posinset", "47");
  await page.keyboard.press("Home");
  await postsRest(page);
  await expect(posts.locator(`[data-key="${await at()}"]`)).toHaveAttribute("aria-posinset", "1");
});

test("a forum says which posts are new, and what lies before the last one", async ({ page }) => {
  const posts = await openForum(page, "n=40&unread=2&unanswered");
  const marks = posts.getByText("New", { exact: true });
  await tell(page, (fake) => fake.arrive({ thread: { id: 20, hash: "hash20", time: 1 } as never, text: "an answer" }));
  const post = posts.locator('[data-key="20"]');
  await expect(post.getByText("New", { exact: true })).toBeVisible();
  const before = await marks.count();
  await post.getByRole("button").click();
  await expect(page.getByText("an answer")).toBeVisible();
  await page.getByRole("button", { name: "Back to #general" }).click();
  await expect(marks).toHaveCount(before - 1);

  await tell(page, (fake) => fake.posts(async () => null));
  await toEnd(page, 2);
  await expect(page.getByText("Couldn't load older posts.")).toBeVisible();
  await tell(page, (fake) => fake.posts(async (before) => ({ next: (before || 1000) - 1, posts: [{ id: 1000 + (before || 1000), at: 0, replies: 0, lastReplyAt: 0, lastReply: 0 }] })));
  await expect(page.getByText("Found no older posts so far that this device can open.")).toBeVisible();
  await tell(page, (fake) => fake.posts(async () => ({ next: 0, posts: [] })));
  await expect(page.locator(".posts-end")).toHaveCount(0);
});

test("a forum shows only the beginning of a post, however long, and nothing of a spoiler", async ({ page }) => {
  const posts = await openForum(page, "n=30");
  await tell(page, (fake) => {
    fake.arrive({ title: "Lines", text: `\n\nfirst line\n${"\n".repeat(30_000)}${"x\n".repeat(30_000)}` });
    fake.arrive({ title: "Letters", text: `see ||${"secret ".repeat(9_000)}|| there` });
    fake.arrive({ title: "Short", text: "see ||secret|| there" });
  });
  const post = (title: string) => posts.getByRole("listitem").filter({ hasText: title });
  await expect(post("Lines")).toContainText("first line");
  await expect(post("Letters")).toContainText("see (spoiler)");
  await expect(post("Short")).toContainText("see (spoiler) there");
  await expect(posts).not.toContainText("secret");
  for (const title of ["Lines", "Letters"]) {
    expect((await post(title).textContent())!.length).toBeLessThan(500);
    expect((await post(title).boundingBox())!.height).toBeLessThan(150);
  }
});

test("a post that waits for something says for what, and is taken back", async ({ page }) => {
  const posts = await openForum(page, "n=30");
  await tell(page, (fake) => fake.wait({ files: { sent: 40, total: 100 } }));
  await page.getByRole("textbox", { name: "Post title" }).fill("With pictures");
  await page.getByRole("textbox", { name: "New post" }).fill("soon");
  await page.getByRole("textbox", { name: "New post" }).press("Enter");
  const post = posts.getByRole("listitem").filter({ hasText: "With pictures" });
  await expect(post).toContainText("40");
  await post.getByRole("button", { name: "Take back" }).click();
  await expect(post).toHaveCount(0);
});

test("a long thread opens at a reply gone to, and is read back to its first message", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  await tell(page, (fake) => {
    const ids = Array.from({ length: 1500 }, (_, i) => fake.arrive({ thread: { id: 4, hash: "hash4", time: 1 } as never, text: `answer ${i}.` }));
    fake.replies(async () => null);
    fake.set({ pins: { 1: [{ id: ids[300], hash: `hash${ids[300]}`, time: 1 }] } } as never);
  });
  await page.getByRole("button", { name: "Pinned messages 1" }).click();
  await page.getByRole("button", { name: "Show in channel" }).click();
  await expect(page.getByRole("button", { name: "Back to #general" })).toBeVisible();
  await expect(page.getByText("answer 300.", { exact: true })).toBeInViewport();
  const top = () => page.locator(".messages").evaluate((el) => (el.scrollTop = 0));
  await expect(async () => {
    await top();
    await expect(page.locator('[data-message="4"]')).toBeInViewport({ timeout: 300 });
    await expect(page.getByText("answer 0.", { exact: true })).toBeInViewport({ timeout: 300 });
  }).toPass({ timeout: 30_000 });
  // The server may have others.
  const said = page.getByText("Couldn't load more replies.");
  await expect(async () => {
    await top();
    await expect(said).toBeVisible({ timeout: 300 });
  }).toPass({ timeout: 15_000 });
  await tell(page, (fake) => fake.replies(async () => ({ next: 0, ids: [], had: [] })));
  await expect(said).toHaveCount(0);
  await expect(page.getByText("answer 0.", { exact: true })).toBeVisible();
});

/// How far down the window the text of each message in view is.
const texts = (page: Page) =>
  page.evaluate(() => {
    const view = document.querySelector(".messages")!.getBoundingClientRect();
    const out: Record<string, number> = {};
    for (const m of document.querySelectorAll<HTMLElement>("[data-message]")) {
      const r = m.getBoundingClientRect();
      if (r.top >= view.top && r.bottom <= view.bottom) out[m.dataset.message!] = r.top;
    }
    return out;
  });

test("a thread says in its list where replies are missing, and what is read stays where it is meanwhile", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  // Those at first on this device: the first 40 and none after them.
  await tell(page, (fake) => {
    const g = window as unknown as { answers: ((is: unknown) => void)[]; ids: number[] };
    g.answers = [];
    g.ids = Array.from({ length: 40 }, (_, i) => fake.arrive({ thread: { id: 4, hash: "hash4", time: 1 } as never, text: `answer ${i}.` }));
    fake.replies(() => new Promise((done) => g.answers.push(done)) as never);
  });
  await page.locator('[data-message="4"]').getByRole("button", { name: /replies/ }).click();
  await expect(page.getByRole("button", { name: "Back to #general" })).toBeVisible();
  const answer = async (is: unknown) => {
    await expect.poll(() => page.evaluate(() => (window as unknown as { answers: unknown[] }).answers.length)).toBeGreaterThan(0);
    await page.evaluate((is) => (window as unknown as { answers: ((is: unknown) => void)[] }).answers.shift()!(is), is);
    await settled(page);
  };
  /// Nothing in view has moved since `was`.
  const still = async (was: Record<string, number>, step: string, most = Infinity) => {
    const now = await texts(page);
    const both = Object.keys(was).filter((id) => id in now).slice(0, most);
    expect(both.length, step).toBeGreaterThan(0);
    for (const id of both) expect(Math.abs(now[id] - was[id]), `${step}, message ${id}`).toBeLessThan(1);
  };
  const log = page.getByRole("log");
  // Said under the list, once it takes long.
  await expect(log.locator("..").getByText("Loading more replies…")).toBeVisible();
  let was = await texts(page);
  await answer(null);
  await expect(page.getByText("Couldn't load more replies.")).toBeVisible();
  await still(was, "not answered");
  await look(page, "thread-unanswered");
  await page.locator(".log-foot").getByRole("button", { name: "Try again" }).click();

  // The newest come, and what lies between doesn't.
  await log.evaluate((el) => (el.scrollTop = 200));
  await settled(page);
  was = await texts(page);
  const ids = await tell(page, (fake) => Array.from({ length: 30 }, (_, i) => fake.arrive({ thread: { id: 4, hash: "hash4", time: 1 } as never, text: `later ${i}.` }))) as number[];
  await answer({ next: ids[0], ids, had: [] });
  await still(was, "the newest came");
  await answer(null);
  await still(was, "the next didn't");
  const between = log.getByText("Couldn't load missing replies.");
  await log.evaluate((el) => (el.scrollTop = el.scrollHeight));
  await settled(page);
  await between.scrollIntoViewIfNeeded();
  await settled(page);
  await expect(between).toBeVisible();
  await look(page, "thread-missing");
  expect(await page.evaluate(() => [...document.querySelectorAll("[data-message]")].map((m) => Number((m as HTMLElement).dataset.message)).some((id) => id > 70))).toBe(true);
  // Asked again and found: the row is gone, and nothing moved.
  was = await texts(page);
  await between.getByRole("button", { name: "Try again" }).click();
  await settled(page);
  await still(was, "asked again");
  await answer({ next: 31, ids: [], had: [] });
  // Those below close up to those above.
  await still(was, "no more missing there", 3);
  await expect(log.getByText(/missing replies/)).toHaveCount(0);

  // Older ones may be on the server, as is said under the first message.
  await log.evaluate((el) => (el.scrollTop = 0));
  await settled(page);
  await expect(page.locator('[data-message="4"]')).toBeInViewport();
  await expect(log.getByText("Loading older replies…")).toBeInViewport();
  await look(page, "thread-older");
  was = await texts(page);
  await answer(null);
  await expect(log.getByText("Couldn't load older replies.")).toBeInViewport();
  await still(was, "older ones didn't come");
  await log.getByRole("button", { name: "Try again" }).click();
  await answer({ next: 0, ids: [], had: [] });
  await still(was, "there were none");
  await expect(log.getByText(/older replies/)).toHaveCount(0);
  await expect(log.getByText(/^\d+ replies$/)).toBeInViewport();
});

test("what a member writes who is blocked by their key here stays folded, while nothing confirms who they are", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  const key = "3".padStart(64, "0");
  await page.evaluate((key) => {
    const { fake } = window as unknown as { fake: Fake };
    const { view } = fake.screen;
    const ada = { ...view!.community!.members[0], id: key, identity: key, memberKey: true, name: "Ada", nickname: "", keysChanged: "unconfirmed", owner: false };
    fake.set({ view: { ...view!, community: { ...view!.community!, members: [...view!.community!.members, ada as never] } } });
    for (const text of ["unwanted one", "unwanted two"]) fake.arrive({ sender: key, text });
  }, key);
  const log = page.getByRole("log");
  await expect(log.getByText("unwanted two")).toBeVisible();
  const blocks = (keys: string[]) => page.evaluate((keys) => (window as unknown as { fake: Fake }).fake.set({ blocked: { keys, people: [] } }), keys);
  // By who they say they are, they aren't found; by their key they are.
  await blocks(["4".padStart(64, "0")]);
  await settled(page);
  await expect(log.getByText("unwanted two")).toBeVisible();
  await blocks([key]);
  await expect(log.getByText("2 blocked messages")).toBeVisible();
  await expect(log.getByText(/unwanted/)).toHaveCount(0);
  await log.getByText("2 blocked messages").getByRole("button", { name: "Show" }).click();
  await expect(log.getByText(/unwanted/)).toHaveCount(2);
});

test("a thread says where replies are missing among those of someone blocked, whose own stay folded", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  // The first message is somebody else's.
  await tell(page, (fake) => {
    const g = window as unknown as { answers: ((is: unknown) => void)[]; more: () => number[] };
    g.answers = [];
    g.more = () => Array.from({ length: 10 }, (_, i) => fake.arrive({ sender: "2".padStart(64, "0"), thread: { id: 4, hash: "hash4", time: 1 } as never, text: `unwanted ${i}` }));
    g.more();
    fake.replies(() => new Promise((done) => g.answers.push(done)) as never);
    const { messages } = fake.screen;
    fake.set({ messages: { ...messages, 1: messages[1].map((m) => (m.id === 4 ? { ...m, sender: "1".padStart(64, "0") } : m)) }, blocked: { keys: ["2".padStart(64, "0")], people: [] } as never });
  });
  await page.locator('[data-message="4"]').getByRole("button", { name: /repl/i }).first().click();
  await expect(page.getByRole("button", { name: "Back to #general" })).toBeVisible();
  const log = page.getByRole("log");
  await expect(log.getByText("10 blocked messages")).toBeVisible();
  await expect(page.getByText("Loading more replies…")).toBeVisible();
  const answer = async (is: unknown) => {
    await expect.poll(() => page.evaluate(() => (window as unknown as { answers: unknown[] }).answers.length)).toBeGreaterThan(0);
    await page.evaluate((is) => (window as unknown as { answers: ((is: unknown) => void)[] }).answers.shift()!(is), is);
    await settled(page);
  };
  const ids = await page.evaluate(() => (window as unknown as { more: () => number[] }).more());
  await answer({ next: ids[0], ids, had: [] });
  await answer(null);
  // Ten above what may be missing, ten below it.
  await expect(log.getByText("Couldn't load missing replies.")).toBeVisible();
  await expect(log.getByText("10 blocked messages")).toHaveCount(2);
  await expect(log.getByText(/unwanted/)).toHaveCount(0);
  await look(page, "thread-blocked");
  await log.locator(".thread-divider", { hasText: "missing replies" }).getByRole("button", { name: "Try again" }).click();
  await answer({ next: 0, ids: [], had: [] });
  await expect(log.getByText("20 blocked messages")).toBeVisible();
  await expect(log.getByText(/missing replies/)).toHaveCount(0);
  await log.getByRole("button", { name: "Show" }).click();
  await expect(log.getByText("unwanted 9").first()).toBeVisible();
});

for (const seed of [1, 2, 3]) {
  test(`the reply being read stays where it is, whatever comes of the server or not (seed ${seed})`, async ({ page }) => {
    test.setTimeout(120_000);
    let x = seed * 7919;
    const chance = (n: number) => ((x = (x * 48271) % 2147483647), x % n);
    await open(page, "n=30&kind=plain");
    await tell(page, (fake) => {
      const g = window as unknown as { answers: ((is: unknown) => void)[]; ids: number[] };
      g.answers = [];
      g.ids = Array.from({ length: 900 }, (_, i) => fake.arrive({ thread: { id: 4, hash: "hash4", time: 1 } as never, text: `answer ${i}. ${"word ".repeat((i * 7) % 60)}` }));
      fake.replies(() => new Promise((done) => g.answers.push(done)) as never);
    });
    await page.locator('[data-message="4"]').getByRole("button", { name: /replies/ }).click();
    await expect(page.getByRole("button", { name: "Back to #general" })).toBeVisible();
    const log = page.getByRole("log");
    await settled(page);
    const steps: string[] = [];
    for (let i = 0; i < 40; i++) {
      if (chance(2)) {
        const to = [0, 0.02, 0.3, 0.6, 0.97][chance(5)] + chance(20) / 1000;
        steps.push(`to ${to}`);
        await log.evaluate((el, to) => (el.scrollTop = Math.min(to * el.scrollHeight, el.scrollHeight - el.clientHeight - 200)), to);
        // Until all that was asked for there has come.
        await page.waitForTimeout(200);
        await settled(page);
        await page.waitForTimeout(200);
        await settled(page);
      }
      const was = await texts(page);
      const what = chance(5);
      // Near its end the list follows what arrives (NEAR_END in Log.tsx), and gives
      // way for what is said under it.
      const follows = (await log.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight < 64));
      steps.push(["no answer", "a page", "connected anew", "one arrives", "the connection"][what]);
      if (what < 2)
        await page.evaluate(
          ([some, n]) => {
            const { answers, ids } = window as unknown as { answers: ((is: unknown) => void)[]; ids: number[] };
            const next = ids[ids.length - n];
            answers.splice(0).forEach((done) => done(some ? { next: n > 850 ? 0 : next, ids: ids.slice(-n), had: ids.slice(-n) } : null));
          },
          [what === 1, 50 + chance(850)] as const,
        );
      else if (what === 2) await tell(page, (fake) => fake.replies(() => new Promise((done) => (window as unknown as { answers: ((is: unknown) => void)[] }).answers.push(done)) as never));
      else if (what === 3) await tell(page, (fake) => void (window as unknown as { ids: number[] }).ids.push(fake.arrive({ thread: { id: 4, hash: "hash4", time: 1 } as never, text: "one more" })));
      else await tell(page, (fake) => fake.set({ connection: fake.screen.connection === "online" ? "offline" : "online" }));
      await settled(page);
      if (follows) continue;
      const now = await texts(page);
      const first = Object.keys(was)[0];
      expect(first in now, `${steps.slice(-6).join(", ")}: message ${first} is still in view`).toBe(true);
      expect(Math.abs(now[first!] - was[first!]), `${steps.slice(-6).join(", ")}: message ${first}`).toBeLessThan(1.5);
      await expect(page.getByText(/This is the start of/)).toHaveCount(0);
    }
  });
}

/// Opens the thread under message 4, of which the server has `count` replies
/// and this device those of `kept`. They come a hundred at a time, a moment after they
/// are asked for, or not while `window.server.away`.
async function openAbsent(page: Page, count: number, kept: [from: number, to: number][] = [], text = "answer") {
  await open(page, "n=30&kind=plain");
  await page.evaluate(
    ([count, kept, text]) => {
      const { fake } = window as unknown as { fake: Fake };
      const ids = Array.from({ length: count }, (_, i) => fake.arrive({ thread: { id: 4, hash: "hash4", time: 1 } as never, text: `${text} ${i}. ${"word ".repeat((i * 7) % 60)}` }));
      fake.withhold(ids.filter((_, i) => !kept.some(([from, to]) => i >= from && i < to)));
      const server = { ids, away: false, asked: 0 };
      Object.assign(window, { server });
      fake.replies(async (before) => {
        server.asked += 1;
        await new Promise((done) => setTimeout(done, 40));
        if (server.away) return null;
        const page = server.ids.filter((id) => !before || id < before).slice(-100);
        fake.give(page);
        return { next: page.length === 100 ? page[0] : 0, ids: page, had: [] };
      });
      const { messages } = fake.screen;
      fake.set({ messages: { ...messages, 1: messages[1].map((m) => (m.id === 4 ? { ...m, replies: count, lastReplyAt: m.serverTime, lastReply: ids.at(-1) } : m)) } });
    },
    [count, kept, text] as const,
  );
  await page.locator('[data-message="4"]').getByRole("button", { name: /replies/i }).click();
  await expect(page.getByRole("button", { name: "Back to #general" })).toBeVisible();
}
interface Served {
  server: { ids: number[]; away: boolean; asked: number };
}
/// Until no more is asked for.
async function quiet(page: Page) {
  for (let was = -1, same = 0; same < 3; ) {
    await page.waitForTimeout(70);
    const now = await page.evaluate(() => (window as unknown as Served).server.asked);
    same = now === was ? same + 1 : 0;
    was = now;
  }
  await settled(page);
}

for (const [how, go] of [
  ["Home", async (page: Page) => (await page.locator(".messages .message").last().focus(), await page.keyboard.press("Home"))],
  ["a long turn of the wheel", async (page: Page) => (await page.locator(".messages").hover(), await page.mouse.wheel(0, -100_000))],
  ["the scroll bar", async (page: Page) => page.locator(".messages").evaluate((el) => (el.scrollTop = 0))],
] as const)
  test(`going to the top of a long thread on a new device with ${how} stays at its first message`, async ({ page }) => {
    test.setTimeout(60_000);
    await openAbsent(page, 500);
    await quiet(page);
    await go(page);
    // A wheel is turned until it is there.
    for (let i = 0; i < 12; i++) {
      await quiet(page);
      if (how !== "a long turn of the wheel" || (await page.locator(".messages").evaluate((el) => el.scrollTop < 1))) break;
      await go(page);
    }
    await quiet(page);
    await expect(page.locator('[data-message="4"]')).toBeInViewport({ ratio: 0.99 });
    await expect(page.getByText(/^answer 0\./)).toBeInViewport();
    // No row lies where the list can't be scrolled to.
    const top = await page.locator(".messages").evaluate((el) => el.scrollTop + Math.min(...[...el.querySelectorAll(".log-row")].map((r) => r.getBoundingClientRect().top)) - el.getBoundingClientRect().top);
    expect(top).toBeGreaterThan(-1);
    expect(await page.evaluate(() => (window as unknown as Served).server.asked)).toBeLessThan(9);
    if (how === "Home") await expect(page.locator('[data-message="4"]')).toBeFocused();
  });

test("what a thread couldn't load is said under its list and over no message, whose buttons stay in reach", async ({ page }) => {
  await openAbsent(page, 40, [[0, 40]]);
  await page.setViewportSize({ width: 360, height: 640 });
  await quiet(page);
  await tell(page, (fake) => fake.fail(true));
  const field = page.getByRole("textbox", { name: /^Reply|Message/ }).last();
  await field.fill("on my way");
  await field.press("Enter");
  const again = page.locator(".log-row").last().getByRole("button", { name: "Try again" });
  await expect(again).toBeVisible();
  await page.evaluate(() => {
    const { fake, server } = window as unknown as { fake: Fake } & Served;
    server.away = true;
    fake.replies(async () => null);
  });
  const said = page.getByText("Couldn't load more replies.");
  await expect(said).toBeVisible();
  await settled(page);
  // Nothing lies over the row, and at its end the list shows it whole.
  await expect(again).toBeInViewport({ ratio: 1 });
  const over = await page.evaluate(() => {
    const row = [...document.querySelectorAll(".log-row")].at(-1)!;
    return ["Copy", "Remove", "Try again"].flatMap((name) => {
      const button = [...row.querySelectorAll("button")].find((b) => b.textContent === name)!;
      const r = button.getBoundingClientRect();
      const lies = [0.1, 0.5, 0.9].map((part) => document.elementFromPoint(r.left + r.width / 2, r.top + r.height * part)).find((el) => !button.contains(el));
      return lies ? [`${name} under ${lies.className}`] : [];
    });
  });
  expect(over).toEqual([]);
  await look(page, "thread-foot-360");
  await settled(page);
  await expect(again).toBeInViewport({ ratio: 1 });
  await tell(page, (fake) => fake.fail(false));
  await again.click();
  await expect(page.getByText("on my way")).toBeVisible();
  await expect(again).toHaveCount(0);
});

test("Try again keeps the focus while it is tried and when it fails, and hands it to a message once it came", async ({ page }) => {
  await openAbsent(page, 40, [[0, 30]]);
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const g = window as unknown as { answers: ((is: unknown) => void)[] };
    g.answers = [];
    fake.replies(() => new Promise((done) => g.answers.push(done)) as never);
  });
  const answer = (is: unknown) => page.evaluate((is) => (window as unknown as { answers: ((is: unknown) => void)[] }).answers.splice(0).forEach((done) => done(is)), is);
  await answer(null);
  const foot = page.locator(".log-foot").getByRole("button", { name: "Try again" });
  await foot.focus();
  await page.keyboard.press("Enter");
  await expect(foot).toBeFocused();
  await expect(foot).toHaveAttribute("aria-disabled", "true");
  await expect(page.locator(".log-foot")).toContainText("Loading more replies…");
  await answer(null);
  await expect(page.locator(".log-foot")).toContainText("Couldn't load more replies.");
  await expect(foot).toBeFocused();
  await expect(foot).not.toHaveAttribute("aria-disabled");
  await page.keyboard.press("Enter");
  await expect(foot).toHaveAttribute("aria-disabled", "true");
  await answer({ next: 0, ids: [], had: [] });
  await expect(page.locator(".log-foot")).toHaveCount(0);
  expect(await page.evaluate(() => document.activeElement?.matches(".log-row .message"))).toBe(true);
});

for (const [start, kept] of [
  ["nothing here", []],
  ["only old ones", [[0, 60]]],
  ["only new ones", [[440, 500]]],
  ["a hole", [[0, 50], [450, 500]]],
  ["all of them", [[0, 500]]],
  ["a few pieces", [[100, 130], [300, 320]]],
] as [string, [number, number][]][])
  test(`the row the reader is at stays, the first message too, and the list says what it lacks: ${start}`, async ({ page }) => {
    test.setTimeout(120_000);
    let x = 7919 + start.length;
    const chance = (n: number) => ((x = (x * 48271) % 2147483647), x % n);
    await openAbsent(page, 500, kept);
    const log = page.locator(".messages");
    const steps: string[] = ["opened"];
    /// Of the rows drawn next to each other, those between which the server has
    /// replies that nothing speaks of.
    const lacks = () =>
      page.evaluate(() => {
        const { ids } = (window as unknown as Served).server;
        const out: string[] = [];
        const rows = [...document.querySelectorAll<HTMLElement>(".log-block > *")];
        const idOf = (el: HTMLElement) => Number(el.querySelector<HTMLElement>("[data-message]")?.dataset.message);
        rows.forEach((row, i) => {
          const above = rows[i - 1];
          if (!above || row.matches(".log-room") || above.matches(".log-room")) return;
          const [a, b] = [idOf(above), idOf(row)];
          if (!ids.some((id) => id > a && id < b)) return;
          const said = [...row.querySelectorAll(".thread-divider"), ...(a === 4 ? above.querySelectorAll(".thread-divider") : [])].some((d) => /missing|older/.test(d.textContent!));
          if (!said && !document.querySelector(".log-foot")) out.push(`${a}-${b}`);
        });
        const el = document.querySelector(".messages")!;
        const end = rows.at(-1);
        if (end && !end.matches(".log-room") && el.scrollHeight - el.scrollTop - el.clientHeight < 2 && idOf(end) < ids.at(-1)! && !document.querySelector(".log-foot")) out.push(`${idOf(end)}-`);
        return out;
      });
    await quiet(page);
    expect(await lacks(), "opened").toEqual([]);
    for (let i = 0; i < 30; i++) {
      if (chance(2)) {
        const to = [0, 0, 0.01, 0.4, 0.8][chance(5)];
        steps.push(`to ${to}`);
        // Where the reader is before more than what is kept can have come.
        const at = await log.evaluate(async (el, to) => {
          el.scrollTop = Math.min(to * el.scrollHeight, el.scrollHeight - el.clientHeight - 200);
          await new Promise((done) => requestAnimationFrame(done));
          const view = el.getBoundingClientRect();
          const row = [...el.querySelectorAll<HTMLElement>("[data-message]")].find((m) => {
            const r = m.getBoundingClientRect();
            return r.top >= view.top && r.bottom <= view.bottom;
          });
          return row ? { id: row.dataset.message!, top: row.getBoundingClientRect().top } : null;
        }, to);
        if (chance(2)) await quiet(page);
        else await settled(page);
        const now = (await texts(page))[at?.id ?? ""];
        if (at) expect(now === undefined ? "gone" : Math.abs(now - at.top) < 1.5, `${steps.slice(-6).join(", ")}: message ${at.id} at ${at.top}, then ${now}`).toBe(true);
      }
      const was = await texts(page);
      const asked = await page.evaluate(() => (window as unknown as Served).server.asked);
      const follows = await log.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight < 64);
      const what = chance(5);
      steps.push(["slept", "slept long", "one arrives", "offline", "connected"][what]);
      await page.evaluate((what) => {
        const { fake, server } = window as unknown as { fake: Fake } & Served;
        const more = (n: number) => Array.from({ length: n }, () => fake.arrive({ thread: { id: 4, hash: "hash4", time: 1 } as never, text: "one more" }));
        if (what === 3) return void (server.away = true);
        if (what === 2) return void (server.away || server.ids.push(...more(1)));
        if (what < 2) {
          const ids = more(what === 0 ? 5 : 230);
          fake.withhold(ids);
          server.ids.push(...ids);
        }
        server.away = false;
        fake.reconnect();
      }, what);
      await quiet(page);
      const at = steps.slice(-6).join(", ");
      expect(await page.evaluate(() => (window as unknown as Served).server.asked), `${at}: requests`).toBeLessThan(asked + 20);
      expect(await lacks(), at).toEqual([]);
      if (follows) continue;
      const now = await texts(page);
      const first = Object.keys(was)[0];
      if (first === undefined) continue;
      expect(first in now, `${at}: message ${first} is still in view`).toBe(true);
      expect(Math.abs(now[first] - was[first]), `${at}: message ${first}`).toBeLessThan(1.5);
    }
  });

test("a thread's first message shows from the beginning, and never what a channel without messages says", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  await tell(page, (fake) => {
    fake.replies(() => new Promise(() => {}) as never);
    const { messages } = fake.screen;
    fake.set({ messages: { ...messages, 1: messages[1].map((m) => (m.id === 20 ? { ...m, replies: 3, lastReplyAt: m.serverTime, lastReply: 29 } : m)) } });
  });
  await page.locator('[data-message="20"]').getByRole("button", { name: /replies/i }).click();
  await expect(page.getByRole("button", { name: "Back to #general" })).toBeVisible();
  await expect(page.getByRole("log").locator('[data-message="20"]')).toBeVisible();
  await expect(page.getByText("Loading more replies…")).toBeVisible();
  await expect(page.getByText(/This is the start of/)).toHaveCount(0);
  await tell(page, (fake) => fake.set({ connection: "offline" }));
  await expect(page.getByText("Any more replies load once you're connected.")).toBeVisible();
  await look(page, "thread-offline");
});

test("a forum whose server didn't say what is new says so over its posts, and asks again", async ({ page }) => {
  const posts = await openForum(page, "n=300");
  const first = (await posts.getByRole("listitem").first().getAttribute("data-key"))!;
  const was = await topOf(page, first);
  await tell(page, (fake) => fake.posts(async () => null));
  await expect(page.getByText("Couldn't load newer posts.")).toBeVisible();
  await look(page, "forum-unanswered");
  await postsRest(page);
  expect(Math.abs((await topOf(page, first)) - was)).toBeLessThan(1);
  await tell(page, (fake) => fake.posts(async () => ({ next: 0, posts: [] })));
  await expect(page.getByText("Couldn't load newer posts.")).toHaveCount(0);
});

test("a message gone to in a forum shows in its thread", async ({ page }) => {
  await openForum(page, "n=300");
  const id = await tell(page, (fake) => {
    const id = fake.arrive({ thread: { id: 4, hash: "hash4", time: 1 } as never, text: "the answer sought" });
    fake.set({ pins: { 1: [{ id, hash: `hash${id}`, time: 1 }] } } as never);
    return id;
  });
  await page.getByRole("button", { name: "Pinned messages 1" }).click();
  await page.getByRole("button", { name: "Show in channel" }).click();
  await expect(page.getByRole("button", { name: "Back to #general" })).toBeVisible();
  await expect(page.locator(`[data-message="${id}"]`)).toBeInViewport();
});

test("a message whose deletion was lost says so at itself, and is deleted again or kept", async ({ page }) => {
  await open(page, "n=30&kind=plain");
  const refs = await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const { view, messages } = fake.screen;
    const at = (id: number) => messages[1].find((m) => m.id === id)!;
    const by = view!.community!.members.find((m) => m.id !== view!.me)!;
    const community = { ...view!.community!, channels: view!.community!.channels.map((c) => ({ ...c, canManageMessages: true })) };
    const stillThere = [
      // Its number is another message's here: the ref says which it is.
      { id: "a", channel: 1, message: "28", ref: at(29).ref ?? null, by: by.id },
      { id: "b", channel: 1, message: "30", ref: null, by: null },
      { id: "c", channel: 2, message: "27", ref: null, by: null },
    ];
    fake.set({ view: { ...view!, community, stillThere } });
    return { ref: at(29).ref, name: by.nickname || by.name };
  });
  expect(refs.ref).toBeTruthy();
  const row = (id: number) => page.locator(`[data-message="${id}"]`);
  const lost = "had deleted this before the server failed. That deletion was lost.";
  await expect(row(29)).toContainText(`${refs.name} ${lost}`);
  await expect(row(30)).toContainText(`A moderator ${lost}`);
  await expect(page.getByText(lost)).toHaveCount(2);
  await row(30).getByRole("button", { name: "Keep" }).click();
  expect(await page.evaluate(() => (window as unknown as { fake: Fake }).fake.left)).toEqual([`${new URL(page.url()).host} b`]);
  // Once it is so, its row has the focus.
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const { view } = fake.screen;
    fake.set({ view: { ...view!, stillThere: view!.stillThere!.filter((s) => s.id !== "b") } });
  });
  await expect(row(30)).not.toContainText(lost);
  await expect(row(30)).toBeFocused();
  await row(29).getByRole("button", { name: "Delete again" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
  await expect.poll(() => page.evaluate(() => (window as unknown as { fake: Fake }).fake.acted)).toEqual([{ kind: "deleteMessage", channel: 1, id: 29, ref: refs.ref }]);
  // One that may delete nothing is told nothing.
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const { view } = fake.screen;
    fake.set({ view: { ...view!, community: { ...view!.community!, channels: view!.community!.channels.map((c) => ({ ...c, canManageMessages: false })) } } });
  });
  await expect(page.getByText(lost)).toHaveCount(0);
});

test("a member who can't be shown takes only their own row, which says who they are", async ({ page }) => {
  await open(page, "n=30&members=30");
  await allListed(page, 30);
  const list = page.locator("aside.members");
  const change = (bad: boolean) =>
    page.evaluate((bad) => {
      const { fake } = window as unknown as { fake: Fake };
      const { view } = fake.screen;
      const { community } = view!;
      const members = community!.members.map((m) => (m.name === "Member 13" ? { ...m, alike: bad, address: (bad ? {} : "member13@example.com") as string } : m));
      fake.set({ view: { ...view!, community: { ...community!, members } } });
    }, bad);
  await change(true);
  await expect(list.locator(".member")).toHaveCount(29);
  await expect(list.getByRole("listitem")).toHaveCount(30);
  await expect(list.getByRole("listitem").filter({ hasText: /^Member 13$/ })).toBeVisible();
  await change(false);
  await expect(list.locator(".member")).toHaveCount(30);
});

test("a press on a member counts though their keys changed just now, and their row keeps the focus", async ({ page }) => {
  await page.clock.install();
  await open(page, "n=30&members=30");
  await allListed(page, 30);
  const pass = await holdClock(page);
  const row = page.locator('aside.members [title="member13@example.com"]');
  const card = page.getByRole("dialog", { name: /^Member 13/ });
  // As their log tells it: under the new key they have no name until they write.
  const becomes = (id: string, name: string) =>
    page.evaluate(
      ([id, name]) => {
        const { fake } = window as unknown as { fake: Fake };
        const { view } = fake.screen;
        const { community } = view!;
        const members = community!.members.map((m) => (m.address === "member13@example.com" ? { ...m, id, name, earlier: m.id === id ? m.earlier : [...(m.earlier ?? []), m.id] } : m));
        fake.set({ view: { ...view!, community: { ...community!, members } } });
      },
      [id, name] as const,
    );
  const { x, y, width, height } = (await row.boundingBox())!;
  const press = () => page.mouse.click(x + width / 2, y + height / 2);
  await press();
  await comes(pass, () => card.isVisible());
  for (const id of ["d1".repeat(32), "d2".repeat(32)]) {
    await page.keyboard.press("Escape");
    await comes(pass, async () => (await page.getByRole("dialog").count()) === 0);
    await row.focus();
    await becomes(id, "someone unnamed");
    await comes(pass, async () => (await row.textContent())!.includes("someone unnamed"));
    await becomes(id, "Member 13");
    await comes(pass, async () => (await row.textContent())!.includes("Member 13"));
    await expect(row).toBeFocused();
    await press();
    await comes(pass, () => card.isVisible());
  }
  // Another who has come to stand there is not opened by it.
  await page.keyboard.press("Escape");
  await comes(pass, async () => (await page.getByRole("dialog").count()) === 0);
  await press();
  await comes(pass, () => card.isVisible());
  await page.keyboard.press("Escape");
  await comes(pass, async () => (await page.getByRole("dialog").count()) === 0);
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const { view } = fake.screen;
    const { community } = view!;
    fake.set({ view: { ...view!, community: { ...community!, members: community!.members.filter((m) => m.address !== "member13@example.com") } } });
  });
  await comes(pass, async () => (await row.count()) === 0);
  await press();
  await pass(100);
  expect(await page.getByRole("dialog").count()).toBe(0);
});

test("members far down the list come though the conversation scrolls by itself all the while", async ({ page }) => {
  test.slow();
  await page.addInitScript(() => {
    let up = false;
    setInterval(() => {
      const log = document.querySelector(".messages");
      if (log) log.scrollTop = log.scrollHeight - log.clientHeight - ((up = !up) ? 40 : 0);
    }, 100);
  });
  await page.goto(`${origin}?n=300&members=2000`);
  await expect(page.locator("aside.members .member")).toHaveCount(2000, { timeout: 60_000 });
});

test("a time past the days there are is still written, in a conversation and in a search", async ({ page }) => {
  await open(page, "n=30");
  await tell(page, (fake) => fake.arrive({ text: "from far away", serverTime: 1e15 }));
  await expect(page.locator(".message").last()).toContainText("from far away");
  const hit = { where: "", channel: 1, id: 3, name: "Jun", place: "", serverTime: 1e15, text: "from far away", files: [] };
  await page.evaluate((hit) => (window as unknown as { fake: Fake }).fake.answer({ search: { hits: [hit], since: null, others: false } }), hit);
  await page.getByRole("button", { name: "Search messages" }).click();
  await page.getByRole("searchbox").fill("far");
  await page.getByRole("searchbox").press("Enter");
  await expect(page.getByRole("list", { name: "Matches" }).getByRole("listitem")).toHaveCount(1);
});

/// Waits until every member stands in the list, which comes a few at a time
/// while it is quiet, and none is numbered any more.
async function allListed(page: Page, count: number) {
  await expect(page.locator("aside.members .member")).toHaveCount(count, { timeout: 60_000 });
  await expect(page.locator("aside.members [aria-setsize]")).toHaveCount(0, { timeout: 10_000 });
}

test("in a large community only what changed is drawn again, and every member stands in the list", async ({ page }) => {
  await open(page, "n=300&members=1000&channels=60");
  await allListed(page, 1000);
  const drawn = async (act: (fake: Fake) => unknown) => {
    await page.evaluate(() => ((globalThis as unknown as { drawn: string[] }).drawn = []));
    await tell(page, act);
    await settled(page);
    return page.evaluate(() => [...new Set((globalThis as unknown as { drawn: string[] }).drawn)]);
  };
  expect(await drawn((fake) => fake.arrive({ channel: 2, text: "hello" }))).toEqual([]);
  expect(await drawn((fake) => fake.set({ badges: { 2: { count: 1, mentions: 0 } } }))).toEqual(["design"]);
  const renamed = await drawn((fake) => {
    const { view } = fake.screen;
    const { community } = view!;
    fake.set({ view: { ...view!, community: { ...community!, members: community!.members.map((m, i) => (i === 0 ? { ...m, nickname: "Al" } : m)) } } });
  });
  // Their messages show the new name too.
  expect(renamed.filter((k) => !/^\d+$/.test(k))).toEqual(["Alex Reyes"]);

  // All are on the page, to be found in it, and each has its place there.
  const list = page.getByRole("complementary", { name: "Members" });
  await expect(list.getByRole("heading").last()).toHaveText(/Offline — 6\d\d/i);
  const seen = await list.evaluate(async (el) => {
    const rows = [...el.querySelectorAll(".member")];
    const height = el.scrollHeight;
    let bare = 0;
    for (let at = 0; at <= el.scrollHeight; at += el.clientHeight / 2) {
      el.scrollTop = at;
      for (let i = 0; i < 4; i++) await new Promise((done) => requestAnimationFrame(done));
      const box = el.getBoundingClientRect();
      if (!document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)?.closest(".member:has(.member-name), h2")) bare++;
    }
    return { rows: rows.length, moved: Math.abs(el.scrollHeight - height), bare };
  });
  expect(seen).toMatchObject({ rows: 1000, bare: 0 });
  expect(seen.moved).toBeLessThan(40);
  // What costs time for each: in every frame, being asked whether the
  // pointer is over it, unless the list is clipped, and at every change to
  // the screen, hearing of it.
  expect(await list.evaluate((el) => getComputedStyle(el).clipPath)).not.toBe("none");
  expect(await tell(page, (fake) => fake.listeners())).toBeLessThan(200);

  // Others come and go: whoever goes through the list by the keyboard stays where they are.
  const row = list.getByRole("region", { name: /^Offline/ }).locator(".member").nth(40);
  await row.focus();
  await expect(row.locator(".member-name")).toHaveText(/./);
  const name = (await row.locator(".member-name").textContent())!;
  for (let i = 0; i < 3; i++) {
    await tell(page, (fake) => {
      const { view } = fake.screen;
      const { community } = view!;
      const next = [...community!.members].filter((m) => !m.online).sort((a, b) => (a.nickname || a.name).localeCompare(b.nickname || b.name))[0];
      fake.set({ view: { ...view!, community: { ...community!, members: community!.members.map((m) => (m === next ? { ...m, online: true } : m)) } } });
    });
    await settled(page);
    expect(await page.evaluate(() => document.activeElement?.closest(".member")?.querySelector(".member-name")?.textContent)).toBe(name);
  }
  // Whoever stands first in their part of the list leaves, time after time;
  // then they themselves come online, and stand elsewhere.
  const focused = () => page.evaluate(() => document.activeElement?.closest(".member")?.getAttribute("title") ?? null);
  const address = (await focused())!;
  for (let i = 0; i < 40; i++) {
    const left = await tell(page, (fake) => {
      const at = document.activeElement!.closest(".member")!;
      const first = at.closest(".run")!.querySelector(".member")!;
      if (first === at) return false;
      const { view } = fake.screen;
      const { community } = view!;
      fake.set({ view: { ...view!, community: { ...community!, members: community!.members.filter((m) => m.address !== first.getAttribute("title")) } } });
      return true;
    });
    if (!left) break;
    await settled(page);
    expect(await focused()).toBe(address);
  }
  await tell(page, (fake) => {
    const at = document.activeElement!.closest(".member")!.getAttribute("title");
    const { view } = fake.screen;
    const { community } = view!;
    fake.set({ view: { ...view!, community: { ...community!, members: community!.members.map((m) => (m.address === at ? { ...m, online: true } : m)) } } });
  });
  await expect(list.getByRole("region", { name: /^Online/ }).locator(`[title="${address}"]`)).toBeFocused();
});

test("a screen reader reaches each of 5,000 members by name", async ({ page }) => {
  test.skip(!CHROMIUM, "only Chromium tells what it gives a screen reader");
  test.slow();
  await open(page, "n=30&members=5000");
  await allListed(page, 5000);
  // Far from the screen a row is only its name, and what else is said of them.
  const names = await page.evaluate(() =>
    [...document.querySelectorAll("aside.members .member")].map((m) => m.querySelector(".member-name")?.textContent ?? m.textContent!.split(", ")[0]),
  );
  expect(names.filter((name) => name.trim())).toHaveLength(5000);
  const cdp = await page.context().newCDPSession(page);
  const { nodes } = (await cdp.send("Accessibility.getFullAXTree")) as { nodes: { ignored: boolean; role?: { value: string }; name?: { value: string } }[] };
  const buttons = nodes.filter((n) => !n.ignored && n.role?.value === "button").map((n) => n.name?.value ?? "");
  // In the order they stand in: each row's own name, in the button that is it.
  let found = 0;
  for (const said of buttons) if (found < names.length && said.includes(names[found])) found++;
  expect(names[found] ?? "all of them").toBe("all of them");
});

test("members far down the list come while it is quiet, and not while somebody types; until then each row says its place", async ({ page }) => {
  test.slow();
  // Somebody presses keys from the start on, so that the rest doesn't come
  // before this has looked, however fast the computer is.
  await page.addInitScript(() => {
    const hand = () => setInterval(() => dispatchEvent(new KeyboardEvent("keydown", { key: "Shift" })), 50);
    let pressing = hand();
    Object.assign(globalThis, { rest: () => clearInterval(pressing), press: () => (pressing = hand()) });
  });
  await open(page, "n=30&members=5000");
  const listed = () => page.locator("aside.members .member").count();
  // Read as the first are there, and again and again as more come.
  const { wrong, counts } = await page.evaluate(async () => {
    const { rest, press } = globalThis as unknown as { rest(): void; press(): void };
    const wrong: number[][] = [];
    const counts: number[] = [];
    const look = () => {
      let count = 0;
      for (const group of document.querySelectorAll("aside.members section")) {
        const of = Number(/\d+$/.exec(group.getAttribute("aria-label")!)![0]);
        const rows = [...group.querySelectorAll("[role=listitem]")].map((r) => [Number(r.getAttribute("aria-posinset")), Number(r.getAttribute("aria-setsize"))]);
        wrong.push(...rows.filter(([at, all], i) => all !== of || at < 1 || at > of || (i > 0 && at <= rows[i - 1][0])));
        count += rows.length;
      }
      counts.push(count);
      return count;
    };
    look();
    rest();
    while (look() < 1000) await new Promise((done) => requestAnimationFrame(done));
    press();
    return { wrong, counts };
  });
  expect(wrong).toEqual([]);
  expect(counts[0]).toBeGreaterThan(0);
  expect(counts[0]).toBeLessThan(1000);

  await page.getByRole("textbox", { name: /Message/ }).first().click();
  await page.evaluate(() => (globalThis as unknown as { rest(): void }).rest());
  await page.keyboard.press("a");
  const before = await listed();
  expect(before).toBeLessThan(5000);
  for (let i = 0; i < 15; i++) {
    await page.keyboard.press("a");
    await page.waitForTimeout(60);
  }
  expect(await listed()).toBe(before);
  await allListed(page, 5000);

  // What a row far away says of somebody changes with them.
  const last = page.locator("aside.members .member").last();
  await expect(last.locator(".member-name")).toHaveCount(0);
  const address = (await last.getAttribute("title"))!;
  await tell(page, (fake) => {
    const { title } = [...document.querySelectorAll<HTMLElement>("aside.members .member")].at(-1)!;
    const { view } = fake.screen;
    const { community } = view!;
    fake.set({ view: { ...view!, community: { ...community!, members: community!.members.map((m) => (m.address === title ? { ...m, owner: true } : m)) } } });
  });
  await expect(page.locator(`aside.members .member[title="${address}"]`)).toHaveText(/, owner$/);
});

test("one of 5,000 members is found by a search to give them a channel's permissions", async ({ page }) => {
  await open(page, "n=30&members=5000&channels=10");
  await tell(page, (fake) => {
    const { view } = fake.screen;
    fake.set({ view: { ...view!, community: { ...view!.community!, permissions: 2 ** 40 - 1, members: view!.community!.members.map((m, i) => ({ ...m, owner: i === 0 })) } } });
  });
  await page.getByRole("button", { name: "Edit #general" }).click();
  await page.getByRole("button", { name: "Permissions", exact: true }).click();
  const dialog = page.getByRole("dialog");
  const menu = dialog.getByRole("combobox", { name: "Add a role or member" });
  const offered = menu.locator("option[value^=m]");
  await expect(offered).toHaveCount(200);
  await expect(dialog.getByText("The first 200 of 4999 people are below.")).toBeVisible();
  const last = (await tell(page, (fake) => fake.screen.view!.community!.members.at(-1)!)) as { id: string; name: string };
  await dialog.getByRole("searchbox", { name: "Search for someone" }).fill(last.name.toUpperCase());
  await expect(offered.filter({ hasText: last.name })).not.toHaveCount(0);
  await menu.selectOption(`m${last.id}`);
  // Whoever is chosen stays so, whatever is searched for next.
  await dialog.getByRole("searchbox", { name: "Search for someone" }).fill("nobody is called this");
  await expect(dialog.getByText("Nobody found.")).toBeVisible();
  await expect(menu).toHaveValue(`m${last.id}`);
});

/// The community's settings, open at 3,000 banned people.
async function openBans(page: Page) {
  await open(page, "n=30&members=6");
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const { view } = fake.screen;
    const bans = Array.from({ length: 3000 }, (_, i) => ({ id: (i + 100_000).toString(16).padStart(64, "0"), name: `Banned ${i}`, reason: "spam" }));
    fake.set({ view: { ...view!, community: { ...view!.community!, permissions: 2 ** 40 - 1, bans } } } as Parameters<Fake["set"]>[0]);
  });
  await page.getByRole("button", { name: "Community settings" }).click();
  await page.getByRole("dialog").getByText("Bans", { exact: true }).click();
}

test("3,000 banned people: the ends, their places, a search and the focus", async ({ page }) => {
  test.slow();
  await openBans(page);
  const list = page.locator(".long-list");
  const row = (n: number) => list.getByRole("listitem").filter({ hasText: new RegExp(`Banned ${n}\\b`) });
  await expect(row(0)).toHaveAttribute("aria-setsize", "3000");
  await expect(row(0)).toHaveAttribute("aria-posinset", "1");
  // Few are drawn in full.
  expect(await list.getByRole("button").count()).toBeLessThan(400);
  // By the keyboard from below, the last comes first.
  await expect(list.getByRole("button", { name: "Unban Banned 2999" })).toBeAttached();
  await list.getByRole("button", { name: "Unban Banned 2999" }).focus();
  await page.keyboard.press("Shift+Tab");
  await expect(list.getByRole("button", { name: "Clean up after Banned 2999" })).toBeFocused();
  for (let n = 2998; n > 2960; n--) {
    await page.keyboard.press("Shift+Tab");
    await expect(list.getByRole("button", { name: `Unban Banned ${n}` })).toBeFocused();
    await page.keyboard.press("Shift+Tab");
  }
  // All are there in the end, for the browser's search.
  await expect.poll(() => list.getByRole("listitem").count(), { timeout: 60_000 }).toBe(3000);
  await expect(row(1500)).toHaveText(/Banned 1500 .* — spam/);
  // What has the focus keeps it while the list goes on.
  const held = list.getByRole("button", { name: "Unban Banned 2961" });
  await held.focus();
  await list.evaluate((el) => (el.closest(".surface-section")!.scrollTop = 0));
  await page.waitForTimeout(1_500);
  await expect(held).toBeFocused();
  // One far down is reached by the search, with its buttons.
  const search = page.getByRole("searchbox", { name: "Search banned people" });
  await expect(search).toHaveAccessibleDescription(/^3000 in all\./);
  await search.fill("BANNED 17");
  await expect(search).toHaveAccessibleDescription("111 of 3000 found.");
  await search.fill("banned 1777");
  await expect(search).toHaveAccessibleDescription("1 of 3000 found.");
  await expect(list.getByRole("listitem")).toHaveCount(1);
  await search.press("Tab");
  await page.keyboard.press("Tab");
  await expect(list.getByRole("button", { name: "Unban Banned 1777" })).toBeFocused();
  await search.fill("");
  const last = list.getByRole("button", { name: "Unban Banned 2999" });
  await last.focus();
  // One is let back in: the others stay.
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const { view } = fake.screen;
    fake.set({ view: { ...view!, community: { ...view!.community!, bans: view!.community!.bans.slice(1) } } });
  });
  await expect(row(0)).toHaveCount(0);
  await expect(last).toBeFocused();
});

test("banned people walked by keyboard: the focus goes on to the next row, also after scrolling away and faster than the list is told what is near", async ({ page }) => {
  // What the list is told of what is near the screen can be held back, as on a busy machine.
  await page.addInitScript(() => {
    const Watcher = IntersectionObserver;
    window.IntersectionObserver = class extends Watcher {
      constructor(tell: IntersectionObserverCallback, options?: IntersectionObserverInit) {
        super((seen, watcher) => (window as unknown as { untold?: boolean }).untold || tell(seen, watcher), options);
      }
    };
  });
  await openBans(page);
  const list = page.locator(".long-list");
  const runs = list.locator(":scope > .run");
  const far = /\bfar\b/;
  // The focus on the first button of a run in the middle, and the list scrolled a long way off. Runs are left one
  // after another in the order they went out of sight: once a later one is, those beside the focus had their turn.
  await runs.nth(100).scrollIntoViewIfNeeded();
  await expect(runs.nth(99)).not.toHaveClass(far);
  await runs.nth(100).getByRole("button").first().focus();
  await runs.nth(120).scrollIntoViewIfNeeded();
  await expect(runs.nth(120)).not.toHaveClass(far);
  await list.evaluate((el) => (el.closest(".surface-section")!.scrollTop = 0));
  await expect(runs.nth(120)).toHaveClass(far);
  await page.keyboard.press("Shift+Tab");
  await expect(runs.nth(99).getByRole("button").last()).toBeFocused();
  // From below, through several runs, while the list hears nothing more.
  await expect(list.getByRole("button", { name: "Unban Banned 2999" })).toBeAttached();
  await page.evaluate(() => ((window as unknown as { untold?: boolean }).untold = true));
  await list.getByRole("button", { name: "Unban Banned 2999" }).focus();
  await page.keyboard.press("Shift+Tab");
  for (let n = 2998; n > 2960; n--) {
    await page.keyboard.press("Shift+Tab");
    await expect(list.getByRole("button", { name: `Unban Banned ${n}` })).toBeFocused();
    await page.keyboard.press("Shift+Tab");
  }
});

test("without room for them beside a conversation, the members are made only when asked for", async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 700 });
  await open(page, "n=300&members=200");
  await expect(page.locator(".member")).toHaveCount(0);
  await page.getByRole("button", { name: "Members" }).click();
  await expect(page.getByRole("dialog", { name: "Members" }).getByRole("button", { name: "Alex Reyes" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.setViewportSize({ width: 1200, height: 700 });
  await expect(page.locator("aside.members .member").first()).toBeVisible();
  // A phone on its side shows one thing at a time.
  await page.setViewportSize({ width: 950, height: 480 });
  await expect(page.locator(".member")).toHaveCount(0);
});

test("what is being read stays where it is", async ({ page }) => {
  // A notice takes the room of the rows that a lower window keeps.
  await putsOffWebKitsNotice(page.context());
  await open(page);
  await scroll(page, -6000);
  // Past one that fills the window, to where several begin.
  while (Object.keys(await places(page)).length < 4) await scroll(page, -300);
  const stays = async (what: string, change: () => Promise<unknown>, first = false) => {
    const was = await places(page);
    await change();
    await settled(page);
    const now = await places(page);
    const rows = Object.keys(was).slice(0, first ? 1 : undefined);
    expect(rows.length, what).toBeGreaterThan(0);
    for (const row of rows) expect(Math.abs((now[row] ?? Infinity) - was[row]), `${what}: message ${row}`).toBeLessThan(1.5);
  };
  const above = () =>
    page.evaluate(() => {
      const top = document.querySelector(".messages")!.getBoundingClientRect().top;
      const rows = [...document.querySelectorAll<HTMLElement>(".log-row [data-message]")].filter((r) => r.getBoundingClientRect().bottom < top);
      return Number(rows.at(-1)!.dataset.message);
    });
  const id = await above();
  await stays("messages arrive", () => tell(page, (fake) => [1, 2, 3].map((n) => fake.arrive({ text: `new ${n}` }))));
  await stays("a reaction above", () =>
    page.evaluate((id) => (window as unknown as { fake: Fake }).fake.arrive({ reaction: { target: id, emoji: "🎉", remove: false }, targetRef: `ref${id}` }), id));
  await stays("a message above is deleted", () => page.evaluate((id) => (window as unknown as { fake: Fake }).fake.remove(id), id));
  await stays("a lower window", () => page.setViewportSize({ width: 1280, height: 500 }));
  // Every line breaks elsewhere: the first row holds its place.
  await stays("a narrower window", () => page.setViewportSize({ width: 700, height: 500 }), true);
  await stays("text twice as large", () => page.addStyleTag({ content: ".messages { font-size: 200%; line-height: 2 }" }), true);
});

test("under a finger a message's tools open below it, cover no words and move nothing above", async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: MOBILE });
  const page = await context.newPage();
  await open(page);
  const tools = page.getByRole("toolbar", { name: "Message actions" });
  const keys = Object.keys(await places(page));
  // One in the middle, then the newest, whose tools need room made for them.
  for (const key of [keys.at(-3)!, keys.at(-1)!]) {
    const before = await places(page);
    await page.locator(`[data-message="${key}"] .said`).tap();
    await settled(page);
    await expect(tools).toBeInViewport({ ratio: 1 });
    const now = await page.evaluate((key) => {
      const row = document.querySelector(`[data-key="${key}"]`)!;
      const bar = row.querySelector("[role=toolbar]")!.getBoundingClientRect();
      const said = [...document.querySelectorAll(".said")].map((s) => s.getBoundingClientRect());
      return { top: row.getBoundingClientRect().top, over: said.filter((s) => s.bottom > bar.top + 1 && s.top < bar.bottom - 1).length };
    }, key);
    expect(now.over).toBe(0);
    if (key !== keys.at(-1)) {
      const view = (await page.locator(".messages").boundingBox())!;
      expect(Math.abs(now.top - view.y - before[key])).toBeLessThan(1.5);
    }
  }
  // Put away, the list is at its end again, and stays there as the newest grows.
  const tap = (key: string) => page.locator(`[data-message="${key}"] .said`).tap();
  await tap(keys.at(-1)!);
  await tap(keys.at(-3)!);
  await expect(tools).toHaveCount(1);
  await tap(keys.at(-3)!);
  await expect(tools).toHaveCount(0);
  await tell(page, (fake) => fake.arrive({ reaction: { target: 100000, emoji: "🎉", remove: false }, targetRef: "ref100000" }));
  await expect(page.locator('[data-message="100000"] .reaction')).toBeInViewport({ ratio: 1 });
  await context.close();
});

test("on a narrow phone all seven tools of a message stand on one line, and what edits it is in sight whole", async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: MOBILE });
  const page = await context.newPage();
  await open(page, "n=300&kind=plain");
  await tell(page, (fake) => {
    fake.arrive({ text: "from someone else" });
    fake.arrive({ sender: fake.screen.view!.me, text: "a typo hree" });
  });
  const tap = async (text: string) => {
    await page.locator("[data-message]", { hasText: text }).locator(".said").tap();
    await settled(page);
  };
  await tap("from someone else");
  const tools = page.getByRole("toolbar", { name: "Message actions" }).getByRole("button");
  await expect(tools).toHaveCount(7);
  const places = await tools.evaluateAll((all) => all.map((e) => e.getBoundingClientRect()).map((r) => ({ top: r.top, in: r.left >= 0 && r.right <= innerWidth })));
  expect(places).toEqual(places.map(() => ({ top: places[0].top, in: true })));
  await tap("a typo hree");
  await page.getByRole("button", { name: "Edit message" }).tap();
  await settled(page);
  const box = (await page.locator(".edit-box").boundingBox())!;
  const list = (await page.locator(".messages").boundingBox())!;
  expect(box.y + box.height).toBeLessThanOrEqual(list.y + list.height + 0.5);
  await context.close();
});

test("on a phone a warning about the account counts as seen once it is in sight, not behind a dialog or a graver notice", async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: MOBILE });
  const page = await context.newPage();
  await page.goto(`${origin}?n=10`);
  await page.waitForFunction(() => "fake" in window);
  const home = {
    ...{ friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: true, devices: [] },
    ...{ address: "alex@example.com", displayName: "Alex Reyes", moved: null, notice: null, passwordChanged: null, newSignIns: null },
    ...{ heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [] },
  };
  const set = (change: object) => page.evaluate((change) => (window as unknown as { fake: { set: (change: object) => void } }).fake.set(change), change);
  const warned = () => page.evaluate(() => (window as unknown as { fake: Fake }).fake.warned);
  // Longer than the app takes to look again.
  const unseen = async () => {
    await page.waitForTimeout(1200);
    expect(await warned()).toEqual([]);
  };
  const text = "Some drafts couldn't be opened.";
  const line = page.locator(".banner", { hasText: text });

  const status = { choice: "online", until: null, away: false, line: null, ownText: false, old: [], withheld: [] };
  await set({ atHome: true, home: { ...home, heardKeys: true }, warning: text, status });
  await expect(page.getByRole("region", { name: "Did you change your keys?" })).toBeInViewport();
  await expect(line).toHaveCount(0);
  await unseen();

  await page.getByRole("button", { name: /^Your status and settings/ }).tap();
  await page.getByRole("button", { name: "Settings", exact: true }).tap();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await expect(settings).toBeVisible();
  await set({ home });
  await expect(line).toBeAttached();
  await unseen();
  await settings.getByRole("button", { name: "Close" }).tap();
  await expect(line).toBeInViewport();
  await expect.poll(warned).toEqual([text]);
  await context.close();
});

test("nothing moves once it is drawn as a conversation opens, and the browser counts nothing as having moved", async ({ page }) => {
  await page.addInitScript(() => {
    const seen: { shifts: string[]; moved: string[] } = { shifts: [], moved: [] };
    Object.assign(window, { seen });
    if (PerformanceObserver.supportedEntryTypes.includes("layout-shift")) {
      new PerformanceObserver((list) => {
        for (const e of list.getEntries() as (PerformanceEntry & { value: number; sources: { node?: Element }[] })[]) {
          if (e.value > 0.005) seen.shifts.push(`${e.value.toFixed(3)} ${e.sources.map((s) => s.node?.className).join(" ")}`);
        }
      }).observe({ type: "layout-shift", buffered: true });
    }
    let was = new Map<string, number>();
    // Each row in view once a frame is laid out, before the next.
    const look = () => {
      const view = document.querySelector(".messages")?.getBoundingClientRect();
      const now = new Map<string, number>();
      for (const row of view ? document.querySelectorAll<HTMLElement>(".log-row") : []) {
        const r = row.getBoundingClientRect();
        if (r.bottom > view!.top && r.top < view!.bottom) now.set(row.dataset.key!, r.top);
      }
      for (const [key, top] of now) if (was.has(key) && Math.abs(top - was.get(key)!) > 0.5) seen.moved.push(`${key} by ${top - was.get(key)!}`);
      was = now;
      requestAnimationFrame(() => setTimeout(look));
    };
    look();
  });
  await open(page, "n=20600&kind=plain&members=1030&channels=201");
  await page.waitForTimeout(500);
  expect(await page.evaluate(() => (window as unknown as { seen: object }).seen)).toEqual({ shifts: [], moved: [] });

  // A call over the whole app still hides them.
  const newest = page.locator(".message").last();
  await expect(newest).toBeVisible();
  await page.evaluate(() => (document.documentElement.dataset.call = "whole"));
  await expect(newest).toBeHidden();
});

test("reading back through 100,000 messages moves each row as far as the scroll, and keeps few of them", async ({ page }) => {
  test.slow();
  await open(page);
  const seen = await page.evaluate(async () => {
    const el = document.querySelector<HTMLElement>(".messages")!;
    const fake = (window as unknown as { fake: Fake }).fake;
    const look = () => new Map([...document.querySelectorAll<HTMLElement>(".log-row")].map((r) => [r.dataset.key!, r.getBoundingClientRect()]));
    const out = { off: 0, blank: 0, rows: 0, held: 0, oldest: Infinity };
    let was = look();
    for (let i = 0; i < 700; i++) {
      el.scrollTop -= 300;
      await new Promise((done) => requestAnimationFrame(() => setTimeout(done)));
      const now = look();
      const view = el.getBoundingClientRect();
      let top = Infinity;
      for (const [key, r] of now) {
        if (r.bottom < view.top || r.top > view.bottom) continue;
        top = Math.min(top, r.top);
        const before = was.get(key);
        if (before) out.off = Math.max(out.off, Math.abs(r.top - before.top - 300));
        out.oldest = Math.min(out.oldest, Number(key));
      }
      if (top > view.top + 1) out.blank += 1;
      out.rows = Math.max(out.rows, now.size);
      out.held = Math.max(out.held, fake.held());
      was = now;
    }
    return out;
  });
  expect(seen.oldest).toBeLessThan(98_500);
  expect(seen.off).toBeLessThan(1.5);
  expect(seen.blank).toBe(0);
  expect(seen.rows).toBeLessThan(80);
  expect(seen.held).toBeLessThan(1700);
  // And the scroll bar goes anywhere at once.
  await page.locator(".messages").evaluate((el) => (el.scrollTop = 0));
  await expect(page.locator('[data-message="1"]')).toBeVisible();
  await page.getByRole("button", { name: /Jump to present/ }).click();
  await expect(page.locator('[data-message="100000"]')).toBeVisible();
});

test("a message shows as Enter is pressed, and as sent only once the server has it", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => void fake.hold());
  const field = page.getByRole("textbox", { name: "Message #general" });
  await field.fill("first words");
  // Read before anything else can run, and so before the next frame.
  const now = await field.evaluate(async (el) => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await Promise.resolve();
    const row = [...document.querySelectorAll(".message")].at(-1)!;
    return { text: row.querySelector(".text")?.textContent, sending: row.querySelector('[aria-label="Sending"]') !== null };
  });
  expect(now).toEqual({ text: "first words", sending: true });
  // The worker never answered, and the connection goes: it is still not sent.
  await tell(page, (fake) => fake.set({ connection: "offline" }));
  const row = page.locator(".message", { hasText: "first words" });
  await expect(row.getByRole("img", { name: "Waiting for a connection" })).toBeVisible();
  await tell(page, (fake) => (fake.set({ connection: "online" }), fake.release()));
  await expect(page.locator("[data-message]", { hasText: "first words" })).toHaveCount(1);
  await expect(row).toHaveCount(1);
  await expect(row.locator(".sending")).toHaveCount(0);
});

test("a connection lost for a second isn't shown, and one lost for five is", async ({ page }) => {
  await open(page);
  // Whether the line was ever on screen, however briefly.
  await page.evaluate(() => {
    const seen = () => document.querySelector(".link-state") !== null;
    new MutationObserver(() => ((globalThis as any).lineShown ||= seen())).observe(document.body, { childList: true, subtree: true });
  });
  const shown = () => page.evaluate(() => (globalThis as any).lineShown === true);
  await tell(page, (fake) => fake.set({ connection: "offline" }));
  await page.waitForTimeout(500);
  await tell(page, (fake) => fake.set({ connection: "connecting" }));
  await page.waitForTimeout(500);
  await tell(page, (fake) => fake.set({ connection: "online" }));
  // Past when the line would have come.
  await page.waitForTimeout(3_500);
  expect(await shown()).toBe(false);

  const line = page.getByText("You're offline. Messages go when you're back.");
  await tell(page, (fake) => fake.set({ connection: "offline" }));
  await page.waitForTimeout(1_000);
  expect(await shown()).toBe(false);
  await expect(line).toBeVisible({ timeout: 4_000 });
  await tell(page, (fake) => fake.set({ connection: "online" }));
  await expect(line).toHaveCount(0);
});

test("on a phone the first tap on Try again counts, also below a message whose tools show", async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: MOBILE });
  const page = await context.newPage();
  await open(page, "n=200");
  await tell(page, (fake) => fake.refuse("The app is busy."));
  const field = page.getByRole("textbox", { name: "Message #general" });
  await field.fill("words to keep");
  await field.press("Enter");
  const again = page.getByRole("button", { name: "Try again" });
  await expect(again).toBeVisible();
  await page.locator('[data-message="200"] .said').tap();
  await expect(page.getByRole("toolbar", { name: "Message actions" })).toHaveCount(1);
  await settled(page);
  await tell(page, (fake) => fake.refuse(""));
  // Where it stands: `tap` would scroll it into view first.
  const at = (await again.boundingBox())!;
  await page.touchscreen.tap(at.x + at.width / 2, at.y + at.height / 2);
  await expect(again).toHaveCount(0);
  await context.close();
});

test("a message that won't go keeps its words while looking elsewhere, and goes when tried again", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => fake.refuse("The app is busy."));
  const field = page.getByRole("textbox", { name: "Message #general" });
  await field.fill("words to keep");
  await field.press("Enter");
  const row = page.locator(".message", { hasText: "words to keep" });
  await expect(row).toContainText("Not sent");
  await page.getByRole("button", { name: "design", exact: true }).click();
  await expect(row).toHaveCount(0);
  await page.getByRole("button", { name: "general", exact: true }).click();
  await tell(page, (fake) => fake.refuse(""));
  await row.getByRole("button", { name: "Try again" }).click();
  await expect(page.locator("[data-message]", { hasText: "words to keep" })).toHaveCount(1);
  await expect(row).toHaveCount(1);
});

test("an edit, a command, a report, a reaction and a pin that fail say why, and keep the words", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => {
    const { view } = structuredClone(fake.screen);
    const bot = { commands: [{ name: "roll", description: "" }], grants: [], reads: [1] };
    view!.community!.members = view!.community!.members.map((m, i) => (i === 1 ? { ...m, bot } : m));
    fake.set({ view });
    fake.arrive({ sender: view!.me, text: "a typo hree" });
    fake.arrive({ text: "something rude" });
    fake.refuse("The app is busy.");
  });
  const why = page.getByText("The app is busy.");
  const field = page.getByRole("textbox", { name: "Message #general" });

  await page.locator("[data-message]", { hasText: "a typo hree" }).focus();
  await page.keyboard.press("e");
  const editing = page.getByRole("textbox", { name: "Edit your message" });
  await editing.fill("a typo here");
  await editing.press("Enter");
  await expect(page.locator(".edit-box").getByText("The app is busy.")).toBeVisible();
  await expect(editing).toHaveValue("a typo here");
  await editing.press("Escape");

  await field.fill("/roll 2d6 for the door");
  await field.press("Enter");
  await expect(why).toBeVisible();
  await expect(field).toHaveValue("/roll 2d6 for the door");
  await tell(page, (fake) => fake.refuse(""));
  await field.press("Enter");
  await expect(field).toHaveValue("");
  await expect(why).toHaveCount(0);
  await tell(page, (fake) => fake.refuse("The app is busy."));

  const rude = page.locator("[data-message]", { hasText: "something rude" });
  await rude.hover();
  await rude.getByRole("button", { name: "Report message" }).click();
  const dialog = page.getByRole("dialog", { name: "Report message" });
  await dialog.getByRole("textbox").fill("it goes on every day");
  await dialog.getByRole("button", { name: "Send report" }).click();
  await expect(dialog.getByText("The app is busy.")).toBeVisible();
  await expect(dialog.getByRole("textbox")).toHaveValue("it goes on every day");
  await dialog.getByRole("button", { name: "Cancel" }).click();

  const said = page.locator(".sayings").getByText("The app is busy.");
  for (const name of [/^Pin/, "Add reaction"]) {
    await expect(said).toHaveCount(0, { timeout: 10_000 });
    await rude.hover();
    await rude.getByRole("button", { name }).click();
    if (name === "Add reaction") await page.getByRole("button", { name: "👍" }).first().click();
    await expect(said).toBeVisible();
  }
});

test("an edit or a report taken once another is being written leaves that one's words alone", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => {
    for (const text of ["one", "two"]) fake.arrive({ sender: fake.screen.view!.me, text: `number ${text}` });
    fake.hold();
  });
  const editing = page.getByRole("textbox", { name: "Edit your message" });
  const edit = async (text: string) => {
    await page.locator("[data-message]", { hasText: text }).focus();
    await page.keyboard.press("e");
    await expect(editing).toHaveValue(text);
  };
  await edit("number one");
  await editing.fill("the first");
  await editing.press("Enter");
  await edit("number two");
  await editing.fill("the second");
  await tell(page, (fake) => fake.release());
  await settled(page);
  await expect(editing).toHaveValue("the second");
  await editing.press("Escape");

  await tell(page, (fake) => {
    for (const text of ["three", "four"]) fake.arrive({ text: `number ${text}` });
    fake.hold();
  });
  const dialog = page.getByRole("dialog", { name: "Report message" });
  const report = async (text: string) => {
    const row = page.locator("[data-message]", { hasText: text });
    await row.hover();
    await row.getByRole("button", { name: "Report message" }).click();
    await dialog.getByRole("textbox").fill(`about ${text}`);
  };
  await report("number three");
  await dialog.getByRole("button", { name: "Send report" }).click();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await report("number four");
  await tell(page, (fake) => fake.release());
  await settled(page);
  await expect(dialog.getByRole("textbox")).toHaveValue("about number four");
});

test("a press on a message ends on what it began on while a newer one comes, and the list follows after", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => fake.arrive({ reaction: { target: 100000, emoji: "🎉", remove: false }, targetRef: "ref100000" }));
  const chip = page.locator('[data-message="100000"] .reaction');
  await expect(chip).toBeInViewport({ ratio: 1 });
  await settled(page);
  const box = (await chip.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await tell(page, (fake) => fake.arrive({ text: "came during the press" }));
  await expect(page.locator(".message", { hasText: "came during the press" })).toHaveCount(1);
  await settled(page);
  await page.mouse.up();
  // Pressed, it is now this person's reaction too.
  await expect(chip).toContainText("2");
  await expect(page.locator(".message", { hasText: "came during the press" })).toBeInViewport({ ratio: 1 });
});

test("a press that ends where the page doesn't hear it leaves the list following the newest", async ({ page }) => {
  await open(page);
  const last = page.getByRole("log", { name: "Messages in general" }).locator(".message").last();
  const box = (await last.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  // Let go in another window: this one only loses focus.
  await page.evaluate(() => dispatchEvent(new Event("blur")));
  await tell(page, (fake) => fake.arrive({ text: "came after the press" }));
  await expect(page.locator(".message", { hasText: "came after the press" })).toBeInViewport({ ratio: 1 });
});

test("the messages are one stop of the Tab key, and the arrows go from one to the next", async ({ page }) => {
  await open(page);
  const log = page.getByRole("log", { name: "Messages in general" });
  await expect(log.locator('[tabindex="0"]')).toHaveCount(1);
  await page.getByRole("textbox", { name: "Message #general" }).focus();
  const on = () => page.evaluate(() => document.activeElement?.getAttribute("data-message"));
  await log.locator('[tabindex="0"]').focus();
  expect(await on()).toBe("100000");
  for (let i = 0; i < 30; i++) await page.keyboard.press("ArrowUp");
  // Reactions aren't rows, so more ids than presses were passed.
  const reached = Number(await on());
  expect(reached).toBeLessThanOrEqual(100_000 - 30);
  await expect(page.locator(`[data-message="${reached}"]`)).toBeInViewport();
  // Taking the message away leaves the keyboard on the one in its place.
  await page.evaluate((id) => (window as unknown as { fake: Fake }).fake.remove(id), reached);
  await expect.poll(on).not.toBe(String(reached));
  expect(Math.abs(Number(await on()) - reached)).toBeLessThan(6);
});

test("the Delete key asks how to delete one's own message, also after that was closed", async ({ page }) => {
  await open(page);
  const field = page.getByRole("textbox", { name: "Message #general" });
  await field.fill("regretted");
  await field.press("Enter");
  const row = page.locator("[data-message]", { hasText: "regretted" });
  const way = page.getByRole("button", { name: "Delete for everyone" });
  for (let time = 0; time < 2; time++) {
    await row.focus();
    await page.keyboard.press("Delete");
    await expect(way).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(way).toHaveCount(0);
  }
});

test("the keyboard reaches and scrolls the list in every state", async ({ page }) => {
  const log = page.getByRole("log", { name: "Messages in general" });
  const states: [string, string, ((fake: Fake) => void) | null][] = [
    ["text without links", "n=300&kind=plain", null],
    ["read only", "n=300&kind=plain", (fake) => fake.readOnly()],
    ["empty", "n=300&kind=plain", (fake) => fake.set({ messages: { 1: [], 2: [] }, earlier: [], spans: {} })],
    ["loading", "n=300&kind=plain", (fake) => fake.set({ messages: { 1: [], 2: [] }, earlier: [], spans: {}, ready: [] })],
  ];
  for (const [state, query, change] of states) {
    await open(page, query);
    if (change) await tell(page, change);
    await settled(page);
    // What a list without messages says, longer than the window is high.
    await page.evaluate(() => {
      const empty = document.querySelector<HTMLElement>(".messages .empty");
      if (empty) empty.style.minHeight = "200vh";
    });
    expect(await log.evaluate((el) => el.scrollHeight > el.clientHeight), `${state}: it scrolls`).toBe(true);
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    const inside = () => log.evaluate((el) => el.contains(document.activeElement));
    const stop = () => page.evaluate(() => (document.activeElement as HTMLElement).tabIndex);
    // Chromium and Firefox may stop at a scrolling list by themselves; WebKit
    // doesn't, so the app has a stop of its own in it.
    for (let i = 0; i < 40 && !((await inside()) && (await stop()) === 0); i++) await page.keyboard.press("Tab");
    expect(await inside(), `${state}: the Tab key reaches it`).toBe(true);
    expect(await stop(), `${state}: in every browser`).toBe(0);
    const was = await log.evaluate((el) => el.scrollTop);
    await page.keyboard.press(was > 0 ? "PageUp" : "PageDown");
    await expect.poll(() => log.evaluate((el, was) => Math.abs(el.scrollTop - was), was), state).toBeGreaterThan(100);
  }
});

test("a reaction by thousands names some of them and says how many more there are", async ({ page }) => {
  await open(page, "n=30");
  await tell(page, (fake) => {
    const id = fake.arrive({ text: "loved" });
    for (let i = 0; i < 2000; i++) fake.arrive({ sender: i.toString(16).padStart(64, "0"), reaction: { target: id, emoji: "👍", remove: false }, targetRef: `ref${id}` });
  });
  const reaction = page.locator(".message", { hasText: "loved" }).locator(".reaction");
  await expect(reaction).toHaveAccessibleName(/^👍, 2000 reactions from .* and 1950 others$/);
  expect((await reaction.getAttribute("title"))!.length).toBeLessThan(5000);
});

test("a number compared for someone isn't there to mark their new key by, once that changed", async ({ page }) => {
  await open(page, "n=30");
  await tell(page, (fake) => {
    fake.answer({ contactCheck: { number: "11111 22222", qr: "<svg xmlns='http://www.w3.org/2000/svg'/>" } });
    const { view, messages } = fake.screen;
    const [me, bea] = view!.community!.members;
    const conversation = (id: string) => ({
      key: "with", name: "Bea", kind: "direct", blocked: null, connection: "online", messages: { 1: messages[1] }, pending: [], uploads: [], ready: [1], waiting: [], awaits: {},
      lacking: [], earlier: [], spans: {}, notice: null, gone: false, replaced: false, joining: null, invited: [], people: {}, host: "a.example", moveTo: [], homes: [], keptAtHome: false,
      network: [], reading: null, readFrom: null, keyChange: null,
      view: { ...view!, me: me.id, community: { ...view!.community!, members: [me, { ...bea, id, identity: id }] } },
    });
    const home = (id: string) => ({
      friends: [], requests: [], asked: [], conversations: [], conversation: conversation(id), dmsAtHome: false, devices: [], address: "ada@a.example", displayName: "Ada", moved: null, notice: null,
      passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [],
    });
    (window as unknown as { keyed: (id: string) => void }).keyed = (id) => fake.set({ atHome: true, home: home(id) as never });
    (window as unknown as { keyed: (id: string) => void }).keyed("aa".repeat(32));
  });
  await page.getByRole("button", { name: /^Verify/ }).first().click();
  const dialog = page.getByRole("dialog", { name: "Verify Bea" });
  await expect(dialog.getByText("11111 22222")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Mark as verified" })).toBeEnabled();
  await tell(page, (fake) => {
    fake.lose({ contactCheck: "Not now." });
    (window as unknown as { keyed: (id: string) => void }).keyed("bb".repeat(32));
  });
  await expect(dialog.getByText("Not now.")).toBeVisible();
  await expect(dialog.getByText("11111 22222")).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Mark as verified" })).toBeDisabled();
});

test("Try again in a dialog that failed leaves the focus in the dialog", async ({ page }) => {
  await open(page, "n=30&members=200");
  await page.setViewportSize({ width: 800, height: 700 });
  // Who sees the channel can't be read, until it can.
  const viewers = (of: unknown) =>
    page.evaluate((of) => {
      const { fake } = window as unknown as { fake: Fake };
      const { view } = fake.screen;
      const { community } = view!;
      fake.set({ view: { ...view!, community: { ...community!, channels: community!.channels.map((c) => ({ ...c, viewers: of as string[] | null })) } } });
    }, of);
  await page.getByRole("button", { name: "Members" }).click();
  const dialog = page.getByRole("dialog", { name: "Members" });
  await expect(dialog.locator(".member").first()).toBeVisible();
  await viewers(1);
  const again = dialog.getByRole("button", { name: "Try again" });
  await expect(again).toBeVisible();
  await viewers(null);
  await again.focus();
  await page.keyboard.press("Enter");
  await expect(dialog.locator(".member").first()).toBeVisible();
  expect(await page.evaluate(() => !!document.activeElement?.closest("dialog"))).toBe(true);
});

test("today's messages are yesterday's once the day is over, with nothing else happening", async ({ page }) => {
  await page.clock.install({ time: new Date(2026, 11, 26, 23, 50) });
  await open(page, "n=3");
  await tell(page, (fake) => fake.arrive({ text: "late" }));
  const last = page.locator(".day-divider").last();
  await expect(last).toHaveText("Today");
  await page.clock.fastForward("15:00");
  await expect(last).toHaveText("Yesterday");
});

test("a chosen picture's address lasts only for as long as it shows", async ({ page }) => {
  await page.addInitScript(() => {
    const kept = ((window as unknown as { kept: Set<string> }).kept = new Set());
    const [make, revoke] = [URL.createObjectURL, URL.revokeObjectURL];
    URL.createObjectURL = (of) => (kept.add(make.call(URL, of)), [...kept].at(-1)!);
    URL.revokeObjectURL = (url) => (kept.delete(url), revoke.call(URL, url));
  });
  await open(page, "n=30&channels=3");
  const kept = () => page.evaluate(() => (window as unknown as { kept: Set<string> }).kept.size);
  await page.locator('input[type="file"]').first().setInputFiles({ name: "a.png", mimeType: "image/png", buffer: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64") });
  await expect(page.locator(".upload-picture img")).toBeVisible();
  const shown = await kept();
  // Its channel gone with it, no one takes it out.
  await tell(page, (fake) => fake.set({ uploads: [] }));
  await expect(page.locator(".upload-picture")).toHaveCount(0);
  expect(await kept()).toBe(shown - 1);
});

test("a message sent as a file is chosen for it goes with the file", async ({ page }) => {
  await open(page);
  const field = page.getByRole("textbox", { name: "Message #general" });
  await field.fill("the minutes");
  // Both in one task: the worker has not heard of the file yet.
  await field.evaluate((el) => {
    const input = document.querySelector<HTMLInputElement>('.composer input[type="file"]')!;
    const chosen = new DataTransfer();
    chosen.items.add(new File(["x"], "minutes.txt", { type: "text/plain" }));
    input.files = chosen.files;
    input.dispatchEvent(new Event("change", { bubbles: true }));
    el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
  });
  const row = page.locator("[data-message]", { hasText: "the minutes" });
  await expect(row).toContainText("minutes.txt");
  await expect(field).toHaveValue("");
});

test("a message that may have arrived says so, and is sent again only once that is agreed to", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => {
    const row = { channel: 1, at: Math.floor(Date.now() / 1000), failed: true, unsure: true } as const;
    fake.set({
      pending: [
        { ...row, key: "a", text: "before the keys changed", files: [] },
        { ...row, key: "b", text: "with a picture", files: [{ name: "a.png", type: "image/png", size: 9 }], filesGone: true },
      ],
    });
  });
  await expect(page.locator(".message", { hasText: "with a picture" })).toContainText(
    "Not sent: it may have arrived. Its files have to be chosen again.",
  );
  const row = page.locator(".message", { hasText: "before the keys changed" });
  await expect(row).toContainText("Not sent: it may have arrived");
  const again = row.getByRole("button", { name: "Try again" });
  const question = page.getByRole("alertdialog", { name: "Send this message again?" });
  await again.click();
  await question.getByRole("button", { name: "Cancel" }).click();
  await expect(question).toHaveCount(0);
  await expect(row).toContainText("Not sent: it may have arrived");
  await again.click();
  await question.getByRole("button", { name: "Send again" }).click();
  await expect.poll(() => tell(page, (fake) => fake.again)).toEqual(["a"]);
});

test("a picture open over the window is put away, and not kept, once its message is gone", async ({ page }) => {
  await open(page, "n=60");
  const row = page.locator("[data-message]", { has: page.locator(".picture-open") }).last();
  await row.scrollIntoViewIfNeeded();
  await row.locator(".picture-open").first().click();
  const viewer = page.locator(".viewer");
  const url = await viewer.locator("img").getAttribute("src");
  await page.evaluate(() => {
    const [revoke, all] = [URL.revokeObjectURL, ((window as any).revoked = [] as string[])];
    URL.revokeObjectURL = (url) => {
      all.push(url);
      revoke.call(URL, url);
    };
  });
  const kept = () => page.evaluate((url) => !(window as any).revoked.includes(url), url);
  const id = Number(/\d+/.exec((await viewer.getAttribute("aria-label"))!));
  const gone = (message: number) =>
    page.evaluate((message) => {
      const { fake } = window as unknown as { fake: Fake };
      fake.notice({ type: "unnotify", place: fake.screen.host, message });
    }, message);
  await gone(id + 1);
  await expect(viewer).toBeVisible();
  expect(await kept()).toBe(true);
  await gone(id);
  await expect(viewer).toHaveCount(0);
  await expect.poll(kept).toBe(false);
});

test("a sound plays in place", async ({ page }) => {
  test.skip(FIREFOX, "Firefox plays nothing on a machine without a sound device");
  await open(page, "n=24");
  const row = page.locator("[data-message]", { hasText: "voice-22.mp3" });
  await row.getByRole("button", { name: "Play", exact: true }).click();
  await expect.poll(() => row.locator("audio").evaluate((a: HTMLAudioElement) => a.readyState)).toBeGreaterThan(1);
});

test("a draft is stored about once a second while it is typed, and goes with the message sent", async ({ page }) => {
  await open(page);
  const field = page.getByRole("textbox", { name: "Message #general" });
  await field.pressSequentially("a thought that takes some three seconds to write", { delay: 60 });
  await field.press("Enter");
  await expect(page.locator("[data-message]", { hasText: "a thought that takes" })).toHaveCount(1);
  const stored = await page.evaluate(() => (window as unknown as { fake: Fake }).fake.stored.map((s) => ({ at: s.at, draft: Object.values(s.drafts)[0] })));
  const erased = stored.pop()!;
  expect(erased.draft).toBeNull();
  expect(stored.length).toBeGreaterThan(0);
  for (let i = 1; i < stored.length; i++) expect(stored[i].at - stored[i - 1].at).toBeGreaterThan(900);
  expect("a thought that takes some three seconds to write").toContain(stored.at(-1)!.draft!.text);
});

test("files chosen and not sent are asked for again once the page ended", async ({ page }) => {
  await open(page, "n=24");
  const field = page.getByRole("textbox", { name: "Message #general" });
  const again = page.getByText("The file you added here has to be chosen again.");
  const kept = () => page.evaluate(() => Object.assign({}, ...(window as unknown as { fake: Fake }).fake.stored.map((s) => s.drafts)) as Record<string, unknown>);
  const notes = { name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("notes") };
  await page.locator('.composer input[type="file"]').setInputFiles(notes);
  await field.fill("with my notes");
  await expect.poll(async () => Object.values(await kept())).toEqual([{ text: "with my notes", files: 1 }]);
  const drafts = await kept();
  await open(page, `n=24&drafts=${encodeURIComponent(JSON.stringify(drafts))}`);
  await expect(field).toHaveValue("with my notes");
  await expect(again).toBeVisible();
  // Read, it stays away; until then the draft still says so.
  await field.press("End");
  await field.press("!");
  await expect.poll(async () => Object.values(await kept())).toEqual([{ text: "with my notes!", files: 1 }]);
  await page.getByRole("button", { name: "Got it" }).click();
  await expect(again).toHaveCount(0);
  await expect.poll(async () => Object.values(await kept())).toEqual([{ text: "with my notes!" }]);
  await open(page, `n=24&drafts=${encodeURIComponent(JSON.stringify(drafts))}`);
  await expect(again).toBeVisible();
  // Chosen again and sent, nothing is asked for and nothing stays behind.
  await page.locator('.composer input[type="file"]').setInputFiles(notes);
  await expect(again).toHaveCount(0);
  await field.press("Enter");
  await expect(page.locator("[data-message]", { hasText: "with my notes" })).toHaveCount(1);
  await expect.poll(async () => Object.values(await kept())).toEqual([null]);
});

test("drafts are kept sealed, open again after a first lock, and go with the account", async ({ page }) => {
  await page.goto(origin);
  const seen = await page.evaluate(async () => {
    const { Store } = (await import("/src/shared/store.ts" as string)) as typeof import("../src/shared/store");
    const raw = () =>
      new Promise<Record<string, unknown>>((done, fail) => {
        const r = indexedDB.open("moose", 1);
        r.onerror = () => fail(r.error);
        r.onsuccess = () => {
          const s = r.result.transaction("kv").objectStore("kv");
          const keys = s.getAllKeys();
          const all = s.getAll();
          all.onsuccess = () => (r.result.close(), done(Object.fromEntries(keys.result.map((k, i) => [k, all.result[i]]))));
        };
      });
    const readable = async () =>
      Object.values(await raw()).some((v) => {
        const data = (v as { data?: ArrayBuffer }).data;
        return data ? new TextDecoder().decode(data).includes("secret") : JSON.stringify(v).includes("secret");
      });
    const store = await Store.open();
    const other = await Store.open();
    await Promise.all([
      store.changeWritten("ada", { drafts: { general: { text: "a secret plan", replyTo: { id: 7, sender: "bea", ref: "r" } } } }),
      other.changeWritten("ada", { drafts: { design: { text: "from another tab" } } }),
    ]);
    const before = { mine: (await store.written("ada")).drafts, another: (await store.written("bea")).drafts, readable: await readable() };
    // Whoever still looks for another identity's changes none of these.
    const others = [await other.changeUnsent("bea", () => "changed"), (await store.written("ada")).drafts];
    const secret = crypto.getRandomValues(new Uint8Array(32));
    const way = { kind: "pin", salt: new Uint8Array(16), m: 1, t: 1, p: 1, digits: true } as const;
    await store.relock(null, { pin: { secret, way }, passkey: null }, false, null, null);
    const locked = await Store.open();
    const shut = locked.locked() !== null && !(await readable());
    const names = Object.keys(await raw());
    await locked.unlock({ kind: "pin", secret }, false, null as never);
    const after = (await locked.written("ada")).drafts;
    // A message that wasn't sent takes the place of its draft.
    const message = { where: "", pending: { key: "k" }, request: { op: "send", text: "from another tab" } } as KeptUnsent;
    await locked.save({ home: "here" } as Saved, [], { of: "ada", changes: { drafts: { design: null }, unsent: { k: message } } });
    const left = { saved: await locked.load(), ...(await locked.written("ada")) };
    // What became of it is kept with the texts beside the account, or
    // neither is: not once another tab saved its own.
    const beside = (how: "arrived" | "removed") =>
      locked.saveQueued([{ place: "here", text: how }], { of: "ada", changes: { gone: { s: how } } });
    const kept = async () => ({ gone: (await locked.written("ada")).gone, texts: await locked.loadQueued() });
    const signs = [await beside("removed"), await kept()];
    const tab = await Store.open();
    await tab.unlock({ kind: "pin", secret }, false, null as never);
    await tab.save({ home: "there" } as Saved, []);
    signs.push(await beside("arrived"), await kept());
    await locked.forget();
    return { before, others, shut, names, after, left, signs, gone: Object.keys(await raw()).filter((k) => k.startsWith("drafts")) };
  });
  const both = { general: { text: "a secret plan", replyTo: { id: 7, sender: "bea", ref: "r" } }, design: { text: "from another tab" } };
  expect(seen.before).toEqual({ mine: both, another: {}, readable: false });
  expect(seen.others).toEqual([null, both]);
  expect(seen.shut).toBe(true);
  expect(seen.names).toContain("drafts@2");
  expect(seen.names).not.toContain("drafts");
  expect(seen.after).toEqual(both);
  expect(seen.left).toMatchObject({ saved: { home: "here" }, unsent: { k: { request: { text: "from another tab" } } } });
  expect(Object.keys(seen.left.drafts)).toEqual(["general"]);
  const removed = { s: "removed" };
  expect(seen.signs).toEqual([
    true,
    { gone: removed, texts: [{ place: "here", text: "removed" }] },
    false,
    { gone: removed, texts: [] },
  ]);
  expect(seen.gone).toEqual([]);
});

/// Gives the forum `tags`, and with `on` each of its posts the tag 5.
const tagForum = (page: Page, tags: { id: number; name: string }[], on = false) =>
  page.evaluate(
    ([tags, on]) => {
      const { fake } = window as unknown as { fake: Fake };
      const { view, messages } = fake.screen;
      const channels = view!.community!.channels.map((c) => (c.id === 1 ? { ...c, tags } : c));
      const posts = messages[1].map((m) => (on ? { ...m, title: m.title ?? `Post ${m.id}`, tags: [5] } : m));
      fake.set({ messages: { ...messages, 1: posts }, view: { ...view!, community: { ...view!.community!, channels } } } as never);
    },
    [tags, on] as const,
  );

test("a renamed tag changes on old posts", async ({ page }) => {
  const posts = await openForum(page, "n=30");
  await tagForum(page, [{ id: 5, name: "bug" }], true);
  const tagged = posts.getByRole("listitem").filter({ has: page.locator(".post-tag") });
  await expect(tagged.first().locator(".post-tag")).toHaveText("bug");
  await tagForum(page, [{ id: 5, name: "defect" }]);
  await expect(tagged.first().locator(".post-tag")).toHaveText("defect");
  // One the forum no longer has isn't shown.
  await tagForum(page, []);
  await expect(tagged).toHaveCount(0);
});

test("filtering says when it stopped, and looks further when asked", async ({ page }) => {
  await openForum(page, "n=5000");
  await tagForum(page, [{ id: 5, name: "bug" }]);
  const until = () => page.evaluate(() => (window as unknown as { fake: Fake }).fake.screen.spans[1]!.posts!.until?.[1] ?? 0);
  await page.getByRole("combobox", { name: "Tag" }).selectOption({ label: "bug" });
  const stopped = page.getByText("Older posts weren't looked through.");
  await expect(stopped).toBeVisible({ timeout: 30_000 });
  const reached = await until();
  await page.getByRole("button", { name: "Look further" }).click();
  await expect.poll(until, { timeout: 30_000 }).toBeLessThan(reached - 400);
  await expect(stopped).toBeVisible({ timeout: 30_000 });
});
