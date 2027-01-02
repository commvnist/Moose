// Writing a message: what Enter hands over and when, whom a name means, and
// what never goes unsaid. The page as it is, on a made-up worker
// (tests/fake/client.ts), with no server.

import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, test, type Page } from "@playwright/test";
import react from "@vitejs/plugin-react";
import { createServer, type ViteDevServer } from "vite";
import type { Request } from "../src/shared/protocol";
import type { Fake } from "./fake/client";
import { shippedPolicy } from "./fake/policy";
import { watchConsole } from "./console";

watchConsole();

const path = (p: string) => fileURLToPath(new URL(p, import.meta.url));
let server: ViteDevServer;
let origin: string;

/// The talk and the mute key at work beside the page, as in a call, and what
/// they did.
const KEYS = `
import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { useMuteKey, useTalkKey } from "/src/callHotkeys.ts";
import { setVoiceSettings } from "/src/voice.ts";
export function mount(did) {
  setVoiceSettings({ mode: "ptt", talkKey: "F8", muteKey: "F9" });
  const calls = { setTalking: (on) => did.push(on), toggleMuted: () => did.push("mute") };
  function Keys() {
    useMuteKey(calls, true);
    useTalkKey(calls, true);
    return null;
  }
  createRoot(document.createElement("div")).render(createElement(Keys));
}`;

/// A page with nothing but the field for a new password.
const PASSWORD = `
import { useState, createElement } from "react";
import { createRoot } from "react-dom/client";
import { NewPassword } from "/src/NewPassword.tsx";
export function mount() {
  function Form() {
    const [password, setPassword] = useState("");
    const [disabled, setDisabled] = useState(false);
    globalThis.setAloneDisabled = setDisabled;
    return createElement(NewPassword, { hint: "a-hint", value: password, onChange: setPassword, names: ["ada"], noSuggestion: true, disabled });
  }
  const at = document.body.appendChild(document.createElement("form"));
  at.id = "alone";
  at.onsubmit = (e) => e.preventDefault();
  createRoot(at).render(createElement(Form));
}`;

test.beforeAll(async () => {
  server = await createServer({
    root: path(".."),
    configFile: false,
    logLevel: "error",
    cacheDir: path("../node_modules/.vite-writing"),
    server: { host: "127.0.0.1", port: 0, hmr: false, headers: { "content-security-policy": shippedPolicy() } },
    plugins: [
      {
        name: "stand-in",
        enforce: "pre",
        resolveId: (id) => (/^\.\.?\/client$/.test(id) ? path("./fake/client.ts") : id === "/password-alone.js" || id === "/keys-alone.js" ? id : undefined),
        load: (id) => (id === "/password-alone.js" ? PASSWORD : id === "/keys-alone.js" ? KEYS : undefined),
      },
      react(),
    ],
  });
  await server.listen();
  origin = server.resolvedUrls!.local[0];
});

test.afterAll(() => server.close());

async function open(page: Page, query = "n=20&kind=plain") {
  await page.goto(`${origin}?${query}`);
  await expect(page.getByRole("log", { name: "Messages in general" }).locator(".message").last()).toBeVisible({ timeout: 30_000 });
}
const tell = (page: Page, act: (fake: Fake) => unknown) =>
  page.evaluate((source) => (0, eval)(`(${source})`)((window as unknown as { fake: Fake }).fake) as unknown, act.toString());
const field = (page: Page, channel = "general") => page.getByRole("textbox", { name: `Message #${channel}` });
const said = (page: Page, text: string | RegExp) => page.getByRole("log").getByRole("article").filter({ hasText: text });
/// What of `op` the page asked of the worker.
async function asked<O extends Request["op"]>(page: Page, op: O) {
  const all = await page.evaluate(async () => {
    const src = "/src/session.ts";
    const { client } = (await import(src)) as { client: { requests: Request[] } };
    return JSON.parse(JSON.stringify(client.requests)) as Request[];
  });
  return all.filter((r): r is Extract<Request, { op: O }> => r.op === op);
}
const add = (page: Page, name: string) => page.locator('form input[type="file"]').setInputFiles({ name, mimeType: "text/plain", buffer: Buffer.from("words") });
/// In light and dark, on a computer and a phone, where a folder is named.
async function pictured(page: Page, name: string) {
  const dir = process.env.E2E_SHOTS;
  if (!dir) return;
  const was = page.viewportSize()!;
  for (const [width, height, on] of [[1280, 720, ""], [390, 780, "-phone"]] as const) {
    await page.setViewportSize({ width, height });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.waitForTimeout(700);
      await page.screenshot({ path: `${dir}/${name}${on}-${colorScheme}.png` });
    }
  }
  await page.setViewportSize(was);
}

test("Enter hands over the words and files as they are, and the field is free at once", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => fake.wait({ files: { sent: 40, total: 100 } }));
  await add(page, "plan.txt");
  const chips = page.getByRole("list", { name: "Files to send" });
  await expect(chips.getByText("plan.txt")).toBeVisible();
  await field(page).fill("here is the plan");
  await field(page).press("Enter");
  await expect(field(page)).toHaveValue("");
  await expect(chips).toHaveCount(0);
  await field(page).pressSequentially("half a sente");
  const row = said(page, "here is the plan");
  await expect(row.getByText("Uploading its files: 40 %")).toBeVisible();
  await expect(row.getByText("plan.txt")).toBeVisible();
  await pictured(page, "waiting-message");

  // Another channel meanwhile changes nothing.
  await page.getByRole("button", { name: /design/ }).first().click();
  await expect(field(page, "design")).toHaveValue("");
  await page.getByRole("button", { name: /general/ }).first().click();
  await expect(row).toBeVisible();
  await expect(field(page)).toHaveValue("half a sente");
  expect((await asked(page, "send")).map((r) => [r.text, r.files?.length])).toEqual([["here is the plan", 1]]);

  await row.getByRole("button", { name: "Take back" }).click();
  await expect(row).toHaveCount(0);
  await expect(field(page)).toHaveValue("half a sente\nhere is the plan");
  await expect(chips.getByText("plan.txt")).toBeVisible();
  await tell(page, (fake) => fake.wait(undefined));
  await field(page).press("Enter");
  await expect(said(page, "here is the plan").getByRole("time")).toBeVisible();
  await expect(field(page)).toHaveValue("");
});

test("a message taken back that kept its files' hidden data doesn't have the next one keep it", async ({ page }) => {
  await open(page);
  const chips = page.getByRole("list", { name: "Files to send" });
  const hidden = page.getByRole("checkbox", { name: /^Remove hidden data/ });
  const finds = () => tell(page, (fake) => fake.set({ uploads: fake.screen.uploads.map((u) => ({ ...u, hidden: "goes" as const })) }));
  await add(page, "trip.txt");
  await expect(chips.getByText("trip.txt")).toBeVisible();
  await finds();
  await hidden.uncheck();
  await tell(page, (fake) => fake.wait({ until: Date.now() + 45_000 }));
  await field(page).fill("with its place");
  await field(page).press("Enter");
  await expect(chips).toHaveCount(0);
  await said(page, "with its place").getByRole("button", { name: "Take back" }).press("Enter");
  await expect(field(page)).toHaveValue("with its place");
  await finds();
  await expect(hidden).toBeChecked();
  expect((await asked(page, "takeBack")).map((r) => r.clean)).toEqual([true]);
  await add(page, "next.txt");
  await expect.poll(async () => (await asked(page, "attach")).at(-1)).toMatchObject({ clean: true });
  await expect(hidden).toBeChecked();

  // Nor does a box unticked for another file put back what was taken out.
  await field(page).fill("clean");
  await field(page).press("Enter");
  await expect(chips).toHaveCount(0);
  await add(page, "other.txt");
  await finds();
  await hidden.uncheck();
  const before = (await asked(page, "cleanUploads")).length;
  await said(page, "clean").getByRole("button", { name: "Take back" }).press("Enter");
  await expect(chips.getByText("next.txt")).toBeVisible();
  await expect(hidden).not.toBeChecked();
  await field(page).press("Enter");
  await expect(chips).toHaveCount(0);
  expect((await asked(page, "cleanUploads")).slice(before)).toEqual([]);
});

test("a photo whose hidden data is gone for good says so where the box is unticked", async ({ page }) => {
  await open(page);
  const chips = page.getByRole("list", { name: "Files to send" });
  const hidden = page.getByRole("checkbox", { name: /^Remove hidden data/ });
  const gone = chips.getByText("Its hidden data is already removed");
  await add(page, "trip.txt");
  await expect(chips.getByText("trip.txt")).toBeVisible();
  // Taken back with only its server still having it, without its hidden data.
  await tell(page, (fake) => fake.set({ uploads: fake.screen.uploads.map((u) => ({ ...u, hidden: "goes" as const, cleaned: true })) }));
  await expect(hidden).toBeChecked();
  await expect(gone).toHaveCount(0);
  await hidden.uncheck();
  await expect(gone).toBeVisible();
  await hidden.check();
  await expect(gone).toHaveCount(0);
});

test("a message can be written during slow mode, says when it goes, and one that waits for a word about its file says so", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => {
    const { community } = fake.screen.view!;
    fake.set({ view: { ...fake.screen.view!, community: { ...community!, channels: community!.channels.map((c) => ({ ...c, slowmode: 60, slowWait: 45, slowmodeExempt: false })) } } });
    fake.wait({ until: Date.now() + 45_000 });
  });
  await expect(page.getByText(/^Slow mode: your next message goes in \d+ seconds\. While it is on, this server sees who writes here\.$/)).toBeVisible();
  await field(page).fill("later then");
  await field(page).press("Enter");
  await expect(field(page)).toHaveValue("");
  await expect(said(page, "later then").getByText(/^Slow mode: goes in 4\d seconds$/)).toBeVisible();
  // The next one isn't: this one goes first.
  await expect(page.getByText("Slow mode: your next message goes once those before it have gone.")).toBeVisible();
  // Not where slow mode never holds this person back.
  const exempt = (is: boolean) =>
    tell(page, is ? (fake) => fake.set({ view: { ...fake.screen.view!, community: { ...fake.screen.view!.community!, channels: fake.screen.view!.community!.channels.map((c) => ({ ...c, slowmodeExempt: true, slowWait: 0, canManageMessages: false })) } } }) : (fake) => fake.set({ view: { ...fake.screen.view!, community: { ...fake.screen.view!.community!, channels: fake.screen.view!.community!.channels.map((c) => ({ ...c, slowmodeExempt: false, slowWait: 45 })) } } }));
  await exempt(true);
  await expect(page.getByText("Slow mode: your next message goes once those before it have gone.")).toHaveCount(0);
  await exempt(false);
  await tell(page, (fake) => fake.set({ pending: fake.screen.pending.map((p) => ({ ...p, waits: { until: Date.now() + 21_500_000 } })) }));
  await expect(said(page, "later then").getByText("Slow mode: goes in 5 hours 59 minutes")).toBeVisible();
  await tell(page, (fake) => fake.set({ pending: fake.screen.pending.map((p) => ({ ...p, waits: { stuck: [{ id: "t", name: "tune.flac" }] } })) }));
  await said(page, "later then").getByRole("button", { name: "Send as it is" }).click();
  await tell(page, (fake) => fake.set({ pending: fake.screen.pending.map((p) => ({ ...p, waits: { stuck: [{ id: "a", name: "a.jpg" }, { id: "b", name: "b.jpg" }, { id: "c", name: "c.jpg" }] } })) }));
  const row = said(page, "later then");
  await expect(row.getByText("Not sent yet: hidden data can't be removed from a.jpg, b.jpg and c.jpg")).toBeVisible();
  await pictured(page, "stuck-files");
  await row.getByRole("button", { name: "Send all 3 as they are" }).press("Enter");
  expect((await asked(page, "sendAsIs")).map((r) => r.files)).toEqual([["t"], ["a", "b", "c"]]);
});

test("a key that belongs to an input method does nothing in the app, whichever way the browser says so", async ({ page }) => {
  await open(page);
  const box = field(page);
  const key = (key: string, how: object) => box.dispatchEvent("keydown", { key, bubbles: true, cancelable: true, ...how });
  // Safari says of its Enter only the number.
  const ways = [{ isComposing: true }, { keyCode: 229 }];
  await box.pressSequentially("@mar");
  const picker = page.getByRole("listbox", { name: "Mention someone" });
  await expect(picker).toBeVisible();
  for (const how of ways) for (const each of ["Enter", "Tab", "ArrowDown", "Escape"]) await key(each, how);
  await expect(picker).toBeVisible();
  await expect(box).toHaveValue("@mar");
  await box.press("Escape");
  await box.fill("にほんご");
  for (const how of ways) await key("Enter", how);
  await expect(box).toHaveValue("にほんご");
  expect(await asked(page, "send")).toEqual([]);

  await box.fill("mine");
  await box.press("Enter");
  await expect(said(page, "mine").getByRole("time")).toBeVisible();
  await box.press("ArrowUp");
  const edit = page.getByRole("textbox", { name: "Edit your message" });
  await edit.fill("mine, better");
  for (const how of ways) for (const each of ["Enter", "Escape"]) await edit.dispatchEvent("keydown", { key: each, bubbles: true, cancelable: true, ...how });
  await expect(edit).toHaveValue("mine, better");
  expect(await asked(page, "edit")).toEqual([]);
  await edit.press("Enter");
  await expect.poll(async () => (await asked(page, "edit")).length).toBe(1);
});

test("on Android, where every word is composed, the Enter that the input method leaves sends, and the one it takes doesn't", async ({ browser }) => {
  const context = await browser.newContext({ userAgent: "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Mobile Safari/537.36" });
  const page = await context.newPage();
  await open(page);
  const box = field(page);
  const enter = (how: object) => box.dispatchEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, isComposing: true, ...how });
  await box.fill("hello");
  await enter({ keyCode: 229 });
  await enter({ keyCode: 13, shiftKey: true });
  expect(await asked(page, "send")).toEqual([]);
  await enter({ keyCode: 13 });
  await expect.poll(async () => (await asked(page, "send")).map((r) => r.text)).toEqual(["hello"]);
  await expect(box).toHaveValue("");
  await context.close();
});

test("the keys of a call work while a word is composed, and one that is let go is heard", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "only Chromium composes on request");
  await open(page);
  await page.evaluate(async () => {
    const src = "/keys-alone.js";
    ((await import(src)) as { mount: (did: unknown[]) => void }).mount(((globalThis as any).did = []));
  });
  const did = () => page.evaluate(() => (globalThis as any).did as unknown[]);
  await field(page).focus();
  const cdp = await page.context().newCDPSession(page);
  // The settings are drawn by now.
  await expect.poll(async () => (await page.keyboard.press("F9"), (await did()).length)).toBeGreaterThan(0);
  await page.evaluate(() => void ((globalThis as any).did.length = 0));
  await page.keyboard.down("F8");
  await cdp.send("Input.imeSetComposition", { text: "に", selectionStart: 1, selectionEnd: 1 });
  await page.keyboard.up("F8");
  await expect.poll(did).toEqual([true, false]);
  await page.keyboard.press("F9");
  await expect.poll(did).toEqual([true, false, "mute"]);
  await page.keyboard.down("F8");
  await page.keyboard.up("F8");
  await expect.poll(did).toEqual([true, false, "mute", true, false]);
});

test("a message taken back leaves the title and the answer that another draft has, here and in a channel left since", async ({ page }) => {
  await open(page);
  // The list moves as a message goes into it, and the pointer is over another then.
  const reply = (text: string) =>
    expect(async () => {
      await said(page, text).hover();
      await said(page, text).getByRole("button", { name: "Reply", exact: true }).click({ timeout: 2_000 });
    }).toPass();
  const texts = await page.getByRole("log").getByRole("article").evaluateAll((all) => all.slice(-2).map((e) => e.querySelector(".text")?.textContent ?? ""));
  await tell(page, (fake) => fake.wait({ until: Date.now() + 45_000 }));
  await reply(texts[0]);
  await field(page).fill("the one that waits");
  await field(page).press("Enter");
  await reply(texts[1]);
  await field(page).fill("the draft");
  const answers = page.getByRole("status").filter({ hasText: "Replying to" });
  const to = await answers.textContent();
  await said(page, "the one that waits").getByRole("button", { name: "Take back" }).press("Enter");
  await expect(field(page)).toHaveValue("the draft\nthe one that waits");
  await expect(answers).toHaveText(to!);
  await expect(page.getByText(/^The message you took back was a reply to another message/)).toBeVisible();
});

test("a title that comes back to a field with another goes into its text", async ({ page }) => {
  await open(page);
  const back = (now: object | undefined, words: object) =>
    page.evaluate(
      async ([now, words]) => {
        const src = "/src/drafts.ts";
        return ((await import(src)) as { backTo: (...of: unknown[]) => unknown }).backTo(now, words);
      },
      [now, words] as const,
    );
  const [one, other] = [{ id: 1, sender: "a" }, { id: 2, sender: "a" }];
  expect(await back(undefined, { text: "words", title: "T", replyTo: one })).toEqual({ draft: { text: "words", title: "T", replyTo: one }, lost: false });
  expect(await back({ text: "draft", title: "Mine", files: 1 }, { text: "words", title: "T", files: 2 })).toEqual({ draft: { text: "draft\nT\nwords", title: "Mine", files: 3 }, lost: false });
  expect(await back({ text: "draft", replyTo: one }, { text: "words", replyTo: other })).toEqual({ draft: { text: "draft\nwords", replyTo: one }, lost: true });
});

test("a message taken back before its files were taken has them in the field, and says why one isn't", async ({ page }) => {
  await open(page);
  const chips = page.getByRole("list", { name: "Files to send" });
  const sendAndTakeBack = async () => {
    await tell(page, (fake) => fake.slowFiles(true));
    await add(page, "plan.txt");
    await expect(chips.getByText("plan.txt")).toBeVisible();
    await field(page).fill("here is the plan");
    await field(page).press("Enter");
    await expect(chips).toHaveCount(0);
    await said(page, "here is the plan").getByRole("button", { name: "Take back" }).click();
    await expect(field(page)).toHaveValue("here is the plan");
    await expect(chips.getByText("plan.txt")).toBeVisible();
  };
  await sendAndTakeBack();
  await field(page).press("Enter");
  await expect(chips).toHaveCount(0);
  await tell(page, (fake) => fake.slowFiles(false));
  await expect.poll(async () => (await asked(page, "send")).map((r) => [r.text, r.files?.length])).toEqual([["here is the plan", 1]]);
  await expect(said(page, "here is the plan").getByText("plan.txt")).toBeVisible();

  await tell(page, (fake) => fake.slowFiles(true));
  await field(page).fill("");
  await add(page, "other.txt");
  await field(page).fill("and another");
  await field(page).press("Enter");
  // By a key: a second click at the same place so soon counts as one double click (src/ui/presses.ts).
  await said(page, "and another").getByRole("button", { name: "Take back" }).press("Enter");
  await expect(chips.getByText("other.txt")).toBeVisible();
  await tell(page, (fake) => fake.slowFiles(false, "other.txt is too large."));
  await expect(page.getByText("other.txt is too large.")).toBeVisible();
  await expect(chips).toHaveCount(0);
  await expect(field(page)).toHaveValue("and another");
  // One taken out before it was taken goes with nothing.
  await tell(page, (fake) => fake.slowFiles(true));
  await add(page, "third.txt");
  await chips.getByRole("button", { name: "Remove third.txt" }).click();
  await expect(chips).toHaveCount(0);
  await tell(page, (fake) => fake.slowFiles(false));
  await expect.poll(async () => (await asked(page, "unattach")).length).toBe(1);
  await field(page).press("Enter");
  await expect.poll(async () => (await asked(page, "send")).at(-1)).toMatchObject({ text: "and another", files: [] });
});

test("a message that waits stands below all that went since", async ({ page }) => {
  await open(page);
  const last = () => page.getByRole("log").getByRole("article").evaluateAll((all) => all.slice(-3).map((e) => /waits|second|third/.exec(e.textContent!)?.[0] ?? ""));
  await tell(page, (fake) => fake.wait({ files: { sent: 40, total: 100 } }));
  await field(page).fill("this waits");
  await field(page).press("Enter");
  await expect(said(page, "this waits").getByText(/^Uploading/)).toBeVisible();
  // Those after it have nothing to wait for.
  await tell(page, (fake) => fake.hold());
  await field(page).fill("second");
  await field(page).press("Enter");
  await expect(said(page, "second")).toBeVisible();
  expect((await last()).slice(-2)).toEqual(["second", "waits"]);
});

test("a name written like the app's own word for another member, or shared with one, notifies nobody else", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => {
    const { community } = fake.screen.view!;
    const names: Record<number, string> = { 1: "Sam", 2: "Sam (member2@example.com)", 3: "Ann Lee", 4: "Ann Lee", 5: "Ann" };
    fake.set({ view: { ...fake.screen.view!, community: { ...community!, members: community!.members.map((m, i) => (names[i] ? { ...m, name: names[i] } : m)) } } });
  });
  const box = field(page);
  const last = async () => (await asked(page, "send")).at(-1)?.text;
  await box.pressSequentially("@sam (");
  await box.fill("");
  await box.pressSequentially("@sam");
  await expect(page.getByRole("option", { name: "@Sam (member2@example.com) (member3@example.com)" })).toBeVisible();
  await box.fill("@Ann Lee hello");
  await box.press("Enter");
  await expect.poll(last).toBe("@Ann Lee hello");
  const id = (n: number) => `<@${n.toString(16).padStart(64, "0")}>`;
  await box.fill("@Ann hello");
  await box.press("Enter");
  await expect.poll(last).toBe(`${id(6)} hello`);
  // Taken back with the keyboard, a pick is none.
  await box.pressSequentially("@sam");
  await page.getByRole("option", { name: "@Sam (member2@example.com) (member3@example.com)" }).click();
  await box.press("ControlOrMeta+z");
  const undone = await box.inputValue();
  await box.press("End");
  await box.pressSequentially("!");
  await box.press("Enter");
  await expect.poll(last).toBe(undone.includes("(member3@example.com)") ? `${id(3)} !` : `${undone}!`);
});

test("of two members of one name each mention means the one that was picked, and says which", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => {
    const { community } = fake.screen.view!;
    fake.set({ view: { ...fake.screen.view!, community: { ...community!, members: community!.members.map((m, i) => (i === 2 || i === 3 ? { ...m, name: "Sam" } : m)) } } });
  });
  const box = field(page);
  const pick = async (address: string) => {
    await box.pressSequentially("@sam");
    await page.getByRole("option", { name: new RegExp(address) }).click();
  };
  await box.pressSequentially("ask ");
  await pick("member3@example\\.com");
  await box.pressSequentially("or ");
  await pick("member4@example\\.com");
  await expect(box).toHaveValue("ask @Sam (member3@example.com) or @Sam (member4@example.com) ");
  await box.press("Enter");
  const id = (n: number) => `<@${n.toString(16).padStart(64, "0")}>`;
  await expect.poll(async () => (await asked(page, "send")).map((r) => r.text)).toEqual([`ask ${id(3)} or ${id(4)}`]);
  await expect(box).toHaveValue("");
  // The first taken out again, the other stays who it was.
  await pick("member3@example\\.com");
  await box.press("ControlOrMeta+a");
  await box.press("Delete");
  await pick("member4@example\\.com");
  await box.press("Enter");
  await expect.poll(async () => (await asked(page, "send")).at(-1)!.text).toBe(id(4));
});

test("a text too long for a message is kept whole, says by how much, and isn't sent", async ({ page }) => {
  await open(page);
  const text = "word ".repeat(1_000) + "end";
  await field(page).fill(text);
  await expect(field(page)).toHaveValue(text);
  await expect(page.getByText(/^This is 1,003 characters too long: one message takes 4,000\./)).toBeVisible();
  await pictured(page, "too-long");
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeDisabled();
  await field(page).press("Enter");
  expect(await asked(page, "send")).toEqual([]);
  await expect(field(page)).toHaveValue(text);
  await field(page).fill(text.slice(0, 4_000));
  await expect(page.getByText(/too long/)).toHaveCount(0);
  await field(page).press("Enter");
  await expect.poll(async () => (await asked(page, "send"))[0]?.text.length).toBe(4_000 - 1);
});

test("a new password can be looked at as it is typed, wherever one is chosen", async ({ page }) => {
  await open(page);
  await page.evaluate(async () => {
    const src = "/password-alone.js";
    ((await import(src)) as { mount: () => void }).mount();
  });
  const alone = page.locator("#alone");
  const typed = alone.getByLabel("New password");
  await typed.fill("four plain words here");
  await expect(typed).toHaveAttribute("type", "password");
  await alone.getByRole("button", { name: "Show the password" }).click();
  await expect(typed).toHaveAttribute("type", "text");
  await expect(typed).toHaveValue("four plain words here");
  await alone.getByRole("button", { name: "Hide the password" }).click();
  await expect(typed).toHaveAttribute("type", "password");
  // It is hidden again once it was handed in, or nobody looks.
  const ends: [string, () => Promise<unknown>][] = [
    ["handed in", () => typed.press("Enter")],
    [
      "busy",
      async () => {
        await page.evaluate(() => (globalThis as any).setAloneDisabled(true));
        // Both at once would change nothing.
        await expect(typed).toBeDisabled();
        await page.evaluate(() => (globalThis as any).setAloneDisabled(false));
      },
    ],
    [
      "out of sight",
      () =>
        page.evaluate(() => {
          Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
          document.dispatchEvent(new Event("visibilitychange"));
          delete (document as any).visibilityState;
        }),
    ],
  ];
  for (const [how, end] of ends) {
    await alone.getByRole("button", { name: "Show the password" }).click();
    await expect(typed).toHaveAttribute("type", "text");
    await end();
    await expect(typed, how).toHaveAttribute("type", "password");
  }
  // No other field for one, and nobody else asks whether a key is composed.
  const src = path("../src/");
  const files = readdirSync(src, { recursive: true, encoding: "utf8" }).filter((f) => /\.tsx?$/.test(f));
  const has = (what: RegExp) => files.filter((f) => what.test(readFileSync(src + f, "utf8"))).map((f) => f.replaceAll("\\", "/"));
  expect(has(/At least 12 characters/)).toEqual(["NewPassword.tsx"]);
  expect(has(/isComposing/)).toEqual(["ui/composing.ts"]);
});

test("what was written for a channel that was deleted is there to copy", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: /design/ }).first().click();
  await field(page, "design").fill("a long thought");
  await page.getByRole("button", { name: /general/ }).first().click();
  await expect(field(page)).toBeVisible();
  await tell(page, (fake) => {
    const { community } = fake.screen.view!;
    fake.set({ ready: [1], view: { ...fake.screen.view!, community: { ...community!, channels: community!.channels.filter((c) => c.id !== 2) } } });
  });
  const notice = page.getByRole("region", { name: "A message that wasn't sent" });
  await expect(notice.getByRole("textbox", { name: "What you wrote" })).toHaveValue("a long thought", { timeout: 15_000 });
  await expect(notice.getByRole("button", { name: "Copy" })).toBeVisible();
  await notice.getByRole("button", { name: "OK" }).click();
  await expect(notice).toHaveCount(0);
  const kept = await page.evaluate(() => Object.assign({}, ...(window as unknown as { fake: Fake }).fake.stored.map((s) => s.drafts)) as Record<string, unknown>);
  expect(Object.values(kept).filter(Boolean)).toEqual([]);
});

test("a draft that two tabs have open is sent once", async ({ page, context }) => {
  await open(page);
  await field(page).fill("only once");
  const kept = () => page.evaluate(() => Object.assign({}, ...(window as unknown as { fake: Fake }).fake.stored.map((s) => s.drafts)) as Record<string, unknown>);
  await expect.poll(async () => Object.values(await kept()).length).toBe(1);
  const other = await context.newPage();
  await open(other, `n=20&kind=plain&drafts=${encodeURIComponent(JSON.stringify(await kept()))}`);
  await expect(field(other)).toHaveValue("only once");
  await field(page).press("Enter");
  await expect(field(other)).toHaveValue("");
  // Not what was changed since.
  await field(page).fill("this one");
  await field(other).fill("that one");
  await field(page).press("Enter");
  await expect(field(page)).toHaveValue("");
  await other.waitForTimeout(300);
  await expect(field(other)).toHaveValue("that one");
});
