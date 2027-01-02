// What someone can send to freeze, fill or mislead another person's app:
// texts that take long to read, small files of huge pictures, endless lines,
// and names that turn around. Most of it needs no page; the rest is on the
// page as it is, on a made-up worker (tests/fake/client.ts), with no server.

import { expect, test, type Locator, type Page } from "@playwright/test";
import react from "@vitejs/plugin-react";
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import { fileName, looks, personName, visible, webLink } from "../src/shared/clean";
import { GROUPS } from "../src/emojiData";
import { foldedTo } from "../src/foldText";
import { legible } from "../src/legible";
import { onlyEmoji, parse, plain, type Block, type Inline } from "../src/shared/markdown";
import { mentionNames, mentionsShown, withTokens } from "../src/mentions";
import { mostTogether } from "../src/paint";
import { pictureSize } from "../src/pictureSize";
import type { ChatMessage, CustomEmoji } from "../src/shared/protocol";
import { fold } from "../src/shared/rich";
import { excerpt, words } from "../src/shared/search";
import { isEmoji, oneLine } from "../src/shared/status";
import { watchConsole } from "./console";
import type { Fake } from "./fake/client";
import { shippedPolicy } from "./fake/policy";
import { chance, mixed, nasty } from "./nasty";
import * as made from "./pictureFiles";
import { RECORDS, WEBKIT } from "./engine";

watchConsole();

/// Every emoji there is to choose.
const EMOJI = GROUPS.flatMap(({ emoji }) => emoji.split("\n").map((line) => line.slice(0, line.indexOf(" "))));

// -- Texts --------------------------------------------------------------------------

const NAMED = ["a", "herea", "e\u0301", "Ann Lee", "👩\u200d👩"].map((n, i) => ({ shown: `@${n}`, token: `<@&${i}>`, detail: "" }));

/// All that goes over a text someone else wrote, on the page and in the worker.
const READERS: Record<string, (text: string) => unknown> = {
  parse,
  plain,
  onlyEmoji: (t) => onlyEmoji(t, new Map([["ab", ""]])),
  "a link's host": (t) => webLink(`https://${t}`),
  "a link's path": (t) => webLink(`https://a.example/${t}`),
  visible,
  personName,
  fileName,
  looks,
  legible,
  oneLine,
  isEmoji,
  mentionNames: (t) => mentionNames(t, new Map(), new Map()),
  mentionsShown: (t) => mentionsShown(t, []),
  withTokens: (t) => withTokens(t, [], []),
  "withTokens, among names": (t) => withTokens(t, [], NAMED),
  words,
  excerpt: (t) => excerpt(t, ["zz"]),
};

/// The longest text the composer sends, and the longest an envelope holds; the
/// time a machine that is busy with other tests may take over one of them.
for (const [length, most] of [[4000, 60], [65_536, 400]]) {
  test(`no text of ${length} characters takes long to read`, () => {
    const slow: string[] = [];
    const texts = [...nasty(length)];
    for (const [i, [name, read]] of Object.entries(READERS).entries()) {
      for (const [j, [what, text]] of texts.entries()) {
        // Of the long ones each meets every fourth, which takes seconds; it
        // met all of them short.
        if (length > 4000 && (i + j) % 4) continue;
        // The best of three: another test may have had the processor.
        let best = Infinity;
        for (let i = 0; i < 3 && best > most; i++) {
          const began = performance.now();
          read(text);
          best = Math.min(best, performance.now() - began);
        }
        if (best > most) slow.push(`${name}: ${what}: ${best.toFixed()} ms`);
      }
    }
    expect(slow).toEqual([]);
  });
}

test("whatever is written, a second of it is read in time and loses no word", () => {
  const seed = 20261228;
  const next = chance(seed);
  const flat = (nodes: Inline[]): string => nodes.map((n) => (typeof n === "string" ? n : "text" in n ? n.text : "c" in n ? flat(n.c) : `:${n.name}:`)).join("");
  const said = (b: Block) => (b.t === "p" || b.t === "quote" ? b.lines.map(flat).join("") : b.t === "h" ? flat(b.c) : b.t === "pre" ? b.text : b.items.map(flat).join(""));
  let texts = 0;
  for (const until = Date.now() + 1000; Date.now() < until; texts++) {
    const text = mixed(next, 1 + Math.floor(next() ** 3 * 4000));
    const began = performance.now();
    const blocks = parse(text);
    const took = performance.now() - began;
    if (took > 100) expect(parse(text), `seed ${seed}, text ${texts} took ${took} ms`).toBeNull();
    // Its letters, in order, but for addresses, which are shown another way,
    // and what a block of code is said to be in, which isn't shown.
    if (text.includes("http")) continue;
    const letters = (t: string) => t.replace(text.includes("```a") ? /[^\p{Emoji_Presentation}\u0301]/gu : /[^a\p{Emoji_Presentation}\u0301]/gu, "");
    expect(letters(blocks.map(said).join("")), `seed ${seed}, text ${texts}: ${JSON.stringify(text)}`).toBe(letters(text));
  }
  expect(texts).toBeGreaterThan(50);
});

test("code ends at as many backticks as it began with, and other runs stay as written", () => {
  const code = (text: string) => parse(text).flatMap((b) => (b.t === "p" ? b.lines.flat() : []));
  expect(code("a `b` c")).toEqual(["a ", { t: "code", text: "b" }, " c"]);
  expect(code("``a`b`` c")).toEqual([{ t: "code", text: "a`b" }, " c"]);
  expect(code("```a`` `b`")).toEqual(["```a`` ", { t: "code", text: "b" }]);
  expect(code("`".repeat(30) + "a" + "`".repeat(29))).toEqual(["`".repeat(30) + "a" + "`".repeat(29)]);
});

test("a long message is folded at whole lines, and no spoiler loses its end", () => {
  const tall = (blocks: Block[]) => blocks.reduce((n, b) => n + (b.t === "p" || b.t === "quote" ? b.lines.length : b.t === "pre" ? b.text.split("\n").length : b.t === "h" ? 1 : b.items.length), 0);
  expect(foldedTo(parse("a\n".repeat(39) + "a"), 40)).toBeNull();
  expect(tall(foldedTo(parse("\n".repeat(60_000)), 40)!)).toBe(40);
  expect(tall(foldedTo(parse("- a\n".repeat(500)), 40)!)).toBe(40);
  expect(tall(foldedTo(parse(`\`\`\`\n${"a\n".repeat(500)}\n\`\`\``), 40)!)).toBe(40);
  // Wide signs fill a line sooner.
  expect(foldedTo(parse("字".repeat(3000)), 60)).not.toBeNull();
  expect(foldedTo(parse("a\t".repeat(1000)), 60)).not.toBeNull();
  // One line without end.
  const [line] = foldedTo(parse("👍".repeat(30_000)), 40)!;
  expect(line.t === "p" && line.lines[0][0]).toMatch(/^(👍){1500,1600}$/u);
  const secret = foldedTo(parse(`${"a\n".repeat(39)}||${"b".repeat(400)}||\nc`), 40)!;
  expect(JSON.stringify(secret)).toContain(`{"t":"spoiler","c":["${"b".repeat(400)}"]}`);
});

test("a match in a long message is shown around the word found", () => {
  const text = `${"some words ".repeat(300)}Needle ${"and more ".repeat(9000)}`;
  const shown = excerpt(text, ["needle"]);
  expect(shown.filter((s) => s.marked).map((s) => s.text)).toEqual(["Needle"]);
  expect(shown.map((s) => s.text).join("").length).toBeLessThan(700);
  const far = excerpt(`${"some words ".repeat(5000)}Needle and more`, ["needle"]);
  expect(far.filter((s) => s.marked).map((s) => s.text)).toEqual(["Needle"]);
  expect(excerpt(`${"İ ".repeat(20_000)}needle`, ["needle"]).some((s) => s.marked)).toBe(true);
  expect(excerpt(`needle${"e".repeat(60_000)}`, ["needle"]).map((s) => s.text).join("").length).toBeLessThanOrEqual(501);
  expect(excerpt("a short one", ["short"])).toEqual([{ text: "a", marked: false }, { text: " ", marked: false }, { text: "short", marked: true }, { text: " ", marked: false }, { text: "one", marked: false }]);
});

test("a host with letters that pass for others is shown as it is registered", () => {
  const shown = (host: string) => webLink(`https://${host}/`)!.text.slice(8, -1);
  for (const host of ["ıbm.example", "ŀinkedin.example", "paypaŉ.example", "ħsbc.example", "googĸe.example", "gооgle.example", "g೦೦gle.example", "ɑpple.example", "ạpple.example", "bạnk.example", "იოყ.example", "חוסן.example", "аррӏе.example", "一ー一.example", "ħsbc.tr", "ոսօ.example"])
    expect(shown(host), host).toMatch(/(^|\.)xn--/);
  for (const host of ["münchen.example", "łódź.example", "københavn.example", "çeşme.example", "việtnam.vn", "știri.ro", "ışık.com.tr", "əliyev.az", "għawdex.mt", "ラーメン.example", "пример.example", "παράδειγμα.example", "例え.example", "한국어.example", "ไทยแลนด์.example", "भारत.example", "مثال۱.example", "a-b.example"])
    expect(shown(host), host).toBe(host);
});

test("marks can't be piled up past a joiner", () => {
  const piled = visible(`a${"\u0301\u0302\u0303\u0304\u200d".repeat(50)}`);
  expect([...piled].filter((c) => /\p{M}/u.test(c)).length).toBeLessThanOrEqual(4);
  for (const real of ["می\u200cخواهم", "क्\u200dष"]) expect(visible(real)).toBe(real);
});

const message = (id: number, more: Partial<ChatMessage>): ChatMessage => ({ id, channel: 1, sender: "a1", sentAt: id, serverTime: id, text: "", attachments: [], ref: `r${id}`, ...more });

test("only an emoji is a reaction, and every one there is to choose is", () => {
  const react = (id: number, emoji: string, custom?: CustomEmoji) => message(id, { reaction: { target: 1, emoji, custom, remove: false }, targetRef: "r1" });
  const own = { name: "ok", type: "image/webp", image: "AAAA" };
  const [shown] = fold([message(1, { text: "hi" }), react(2, "👍"), react(3, "you fool"), react(4, "a\u202eb"), react(5, ":ok:", own), react(6, ":ok:")], "a1", true);
  expect(shown.reactions.map((r) => r.emoji)).toEqual(["👍", ":ok:"]);
  expect([...EMOJI, "👍🏽", "👩🏽‍🚀", "🇳🇴", "1️⃣", "🏴󠁧󠁢󠁳󠁣󠁴󠁿"].filter((e) => !isEmoji(e))).toEqual([]);
});

// -- Pictures ------------------------------------------------------------------------

test("a picture's size is read from every kind of file, the largest it says", () => {
  const size = (file: Buffer) => {
    const s = pictureSize(file);
    return s && [s.type.slice(6), s.width, s.height, s.frames, s.passes];
  };
  expect(size(made.png(300, 200))).toEqual(["png", 300, 200, 1, 1]);
  expect(size(made.png(30, 20, { frames: 3 }))).toEqual(["png", 30, 20, 3, 1]);
  expect(size(made.png(100_000, 100_000, { whole: false }))).toEqual(["png", 100_000, 100_000, 1, 1]);
  expect(size(made.webp(16_383, 16_383))).toEqual(["webp", 16_383, 16_383, 1, 1]);
  expect(size(made.webpLossy(640, 480))).toEqual(["webp", 640, 480, 1, 1]);
  expect(size(made.webpSaying([10, 10], 16_383, 9000))).toEqual(["webp", 16_383, 9000, 1, 1]);
  expect(size(made.webpSaying([12_000, 10], 20, 20))).toEqual(["webp", 12_000, 20, 1, 1]);
  expect(size(made.webpMoving([10, 10], 4000, 3000, 7))).toEqual(["webp", 4000, 3000, 7, 1]);
  expect(size(made.webpNested(100_000, 16_000))).toEqual(["webp", 16_000, 16_000, 1, 1]);
  expect(size(made.gif(20, 10))).toEqual(["gif", 20, 10, 1, 1]);
  // A browser makes the picture as large as its frames reach.
  expect(size(made.gif(20, 10, 5, [9000, 8000]))).toEqual(["gif", 9001, 8001, 5, 1]);
  expect(size(made.jpeg(4000, 3000, 9, 0xc2))).toEqual(["jpeg", 4000, 3000, 1, 9]);
  expect(size(made.avif(8000, 6000))).toEqual(["avif", 8000, 6000, 1, 1]);
  expect(size(made.bmp(8000, 6000))).toEqual(["bmp", 8000, 6000, 1, 1]);
  for (const none of ["", "RIFF", "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>", "GIF89a", "\x89PNG\r\n\x1a\n", "\xff\xd8\xff\xd9", "BM"]) expect(size(Buffer.from(none, "latin1")), none).toBeNull();
});

test("no file made from a picture's by chance stops the reading of its size", () => {
  const next = chance(99);
  const files = [made.png(30, 20, { frames: 3 }), made.webp(64, 64), made.webpMoving([10, 10], 40, 30, 7), made.gif(20, 10, 5), made.jpeg(400, 300, 9), made.avif(80, 60)];
  for (const until = Date.now() + 500; Date.now() < until; ) {
    const file = Buffer.from(files[Math.floor(next() * files.length)]);
    for (let i = 0; i <= next() * 4; i++) file[Math.floor(next() * file.length)] = Math.floor(next() * 256);
    const began = performance.now();
    pictureSize(file.subarray(0, Math.ceil(next() * file.length)));
    expect(performance.now() - began).toBeLessThan(200);
  }
});

test("every address of a picture is made in one place", () => {
  const src = fileURLToPath(new URL("../src/", import.meta.url));
  const makes = readdirSync(src, { recursive: true, encoding: "utf8" })
    .map((f) => f.replaceAll("\\", "/"))
    .filter((f) => /\.tsx?$/.test(f) && /createObjectURL\(|createImageBitmap\(|data:image\/(?!svg\+xml;charset=utf-8,\$\{encodeURIComponent\((own|shown)\.qr\)\})/.test(readFileSync(src + f, "utf8")));
  // opened.ts: sounds, videos and files being saved. save.ts: a large file being saved. pictures.ts: videos.
  expect(makes.sort()).toEqual(["log/opened.ts", "log/save.ts", "paint.ts", "pictures.ts"]);
});

// -- On the page ---------------------------------------------------------------------

const path = (p: string) => fileURLToPath(new URL(p, import.meta.url));
let server: ViteDevServer;

test.beforeAll(async () => {
  server = await createServer({
    root: path(".."),
    configFile: false,
    logLevel: "error",
    cacheDir: path("../node_modules/.vite-hostile"),
    server: { host: "127.0.0.1", port: 0, hmr: false, headers: { "content-security-policy": shippedPolicy() } },
    plugins: [{ name: "stand-in", enforce: "pre", resolveId: (id) => (/^\.\.?\/client$/.test(id) ? path("./fake/client.ts") : undefined) }, react()],
  });
  await server.listen();
});
test.afterAll(() => server.close());

async function open(page: Page, before = 30) {
  await page.goto(`${server.resolvedUrls!.local[0]}?n=${before}&kind=plain`);
  await expect(page.locator(".message").last()).toBeVisible({ timeout: 30_000 });
}
type Sent = Parameters<Fake["arrive"]>[0];
const arrive = (page: Page, m: Sent, files: Record<string, string> = {}) =>
  page.evaluate(
    ([m, files]) => {
      const { fake } = window as unknown as { fake: Fake };
      Object.assign(fake.files, files);
      return fake.arrive(m);
    },
    [m, files] as const,
  );
const file = (name: string, type: string, size: number) => ({ blob: "", name, type, size, readSecret: "", key: "" });
const row = (page: Page, id: number) => page.locator(`[data-message="${id}"]`);
const b64url = (file: Buffer) => file.toString("base64url");

test("a small file of a huge picture is painted nowhere", async ({ page }) => {
  await open(page);
  const huge = made.webp(16_383, 16_383);
  const small = made.webp(64, 64);
  const emoji = [{ name: "huge", type: "image/webp", image: b64url(huge) }, { name: "small", type: "image/png", image: b64url(small) }, { name: "moves", type: "image/webp", image: b64url(made.webpMoving([64, 64], 64, 64, 3)) }];
  const url = "https://a.example/";
  const id = await arrive(page, {
    text: `:huge: :small: :moves: ${url}`,
    emoji,
    previews: [{ url, title: "A page", description: "", site: "", imageType: "image/webp", image: b64url(huge) }],
    attachments: [file("huge.webp", "image/webp", huge.length), file("drawn.png", "image/png", 90), file("small.webp", "image/webp", small.length)],
  }, { "huge.webp": huge.toString("base64"), "drawn.png": Buffer.from("<svg xmlns='http://www.w3.org/2000/svg' width='90' height='90'/>").toString("base64"), "small.webp": small.toString("base64") });
  await arrive(page, { reaction: { target: id, emoji: ":huge:", custom: emoji[0], remove: false }, targetRef: `ref${id}` });
  const it = row(page, id);
  await expect(it.locator(".text")).toContainText(":huge:  :moves:");
  await expect(it.locator(".text img")).toHaveAttribute("alt", ":small:");
  await expect(it.locator(".link-preview")).toContainText("A page");
  await expect(it.locator(".reaction")).toContainText(":huge:");
  await expect(it.getByText("This picture is too large to show here.")).toBeVisible();
  await expect(it.getByText("This file isn't a picture that can be shown here.")).toBeVisible();
  await expect(it.locator(".picture-open")).toHaveCount(1);
  // It can still be had as a file, and isn't tried again to no end.
  await expect(it.locator(".attachment", { hasText: "too large" }).getByRole("button")).toHaveText(["Download"]);
  const sides = await it.locator("img").evaluateAll((all) => all.map((i) => (i as HTMLImageElement).naturalWidth));
  expect(sides).toEqual([64, 64]);
});

test("large pictures show by small copies, and whole once opened", async ({ page }) => {
  await open(page);
  const large = made.webp(7000, 7000);
  const files = Array.from({ length: 6 }, (_, i) => `${i}.webp`);
  const id = await arrive(page, { attachments: files.map((name) => file(name, "image/webp", large.length)) }, Object.fromEntries(files.map((name) => [name, large.toString("base64")])));
  const it = row(page, id);
  await expect(it.locator(".picture-open img")).toHaveCount(6, { timeout: 30_000 });
  await expect.poll(() => it.locator("img").evaluateAll((all) => all.map((i) => (i as HTMLImageElement).naturalWidth))).toEqual(Array(6).fill(1024));
  await it.getByRole("button", { name: "Open 5.webp" }).click();
  await expect.poll(() => page.locator(".viewer img").evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBe(7000);
});

test("the copy of a large picture stands as it was taken, lets through what it did, and one that can't be made leaves the picture itself", async ({ page }) => {
  await open(page);
  // The upper left red, the rest blue; or nothing there at all.
  const drawn = (type: string, clear: boolean) =>
    page.evaluate(
      async ([type, clear]) => {
        const canvas = new OffscreenCanvas(2400, 1600);
        const c = canvas.getContext("2d")!;
        c.fillStyle = "#00f";
        c.fillRect(0, 0, 2400, 1600);
        if (clear) c.clearRect(0, 0, 1200, 800);
        else (c.fillStyle = "#f00"), c.fillRect(0, 0, 1200, 800);
        const bytes = new Uint8Array(await (await canvas.convertToBlob({ type })).arrayBuffer());
        let text = "";
        for (let i = 0; i < bytes.length; i += 8192) text += String.fromCharCode(...bytes.subarray(i, i + 8192));
        return btoa(text);
      },
      [type, clear] as const,
    );
  const jpeg = Buffer.from(await drawn("image/jpeg", false), "base64");
  // Held upright: to be turned a quarter to the right.
  const exif = Buffer.from("ffe10022457869660000" + "4d4d002a00000008" + "0001" + "011200030000000100060000" + "00000000", "hex");
  const turned = Buffer.concat([jpeg.subarray(0, 2), exif, jpeg.subarray(2)]);
  const clear = Buffer.from(await drawn("image/png", true), "base64");
  const send = async (name: string, type: string, bytes: Buffer) => row(page, await arrive(page, { attachments: [file(name, type, bytes.length)] }, { [name]: bytes.toString("base64") })).locator(".picture-open img");
  const seen = (img: Locator) =>
    img.evaluate(async (el: HTMLImageElement) => {
      await el.decode();
      const { naturalWidth: width, naturalHeight: height } = el;
      const c = new OffscreenCanvas(width, height).getContext("2d")!;
      c.drawImage(el, 0, 0);
      const at = (x: number, y: number) => [...c.getImageData(Math.floor(width * x), Math.floor(height * y), 1, 1).data].map((v) => (v > 127 ? 1 : 0)).join("");
      return { small: Math.min(width, height) < 1100, tall: height > width, corners: [at(0.2, 0.2), at(0.8, 0.2), at(0.2, 0.8), at(0.8, 0.8)] };
    });
  const [red, blue] = ["1001", "0011"];
  expect(await seen(await send("turned.jpg", "image/jpeg", turned))).toEqual({ small: true, tall: true, corners: [blue, red, blue, blue] });
  expect(await seen(await send("clear.png", "image/png", clear))).toEqual({ small: true, tall: false, corners: ["0000", blue, blue, blue] });
  await page.evaluate(() => (window.createImageBitmap = () => Promise.reject(new Error("not here"))));
  expect(await seen(await send("whole.jpg", "image/jpeg", jpeg))).toEqual({ small: false, tall: false, corners: [red, blue, blue, blue] });
});

test("how much is painted at once goes by the device, and one of the largest fits everywhere", () => {
  expect(mostTogether(8, false)).toBe(200_000_000);
  expect(mostTogether(undefined, false)).toBe(200_000_000);
  expect(mostTogether(4, false)).toBe(120_000_000);
  expect(mostTogether(2, false)).toBe(60_000_000);
  for (const memory of [undefined, 4, 8]) expect(mostTogether(memory, true)).toBe(60_000_000);
});

test("on a phone what is in view has its room before what isn't", async ({ browser }) => {
  const context = await browser.newContext({ viewport: { width: 390, height: 700 }, hasTouch: true, isMobile: true });
  const page = await context.newPage();
  await open(page);
  // Moving ones, which have no copy: 12 million points each, so five fit.
  const moves = made.webpMoving([2000, 2000], 2000, 2000, 2);
  const files = Array.from({ length: 10 }, (_, i) => `${i}.webp`);
  const id = await arrive(page, { attachments: files.map((name) => file(name, "image/webp", moves.length)) }, Object.fromEntries(files.map((name) => [name, moves.toString("base64")])));
  const it = row(page, id);
  await expect(it.locator(".picture-open")).toHaveCount(5);
  await expect(it.getByText("Not shown yet: the pictures around it are very large.")).toHaveCount(5);
  for (const at of [9, 0, 5]) {
    await it.locator(".attachment").nth(at).scrollIntoViewIfNeeded();
    await expect(it.locator(".attachment").nth(at).locator(".picture-open img")).toBeVisible();
  }
  await context.close();
});

test("a few huge pictures keep no ordinary one from showing, nor do those that can't be shown", async ({ page }) => {
  // All of it is on the page at once.
  await page.setViewportSize({ width: 1200, height: 5000 });
  await open(page);
  const people = await page.evaluate(() => (window as unknown as { fake: Fake }).fake.screen.view!.community!.members.map((m) => m.id));
  // Moving ones, which have no small copy.
  const large = made.webpMoving([2000, 2000], 2000, 2000, 2);
  const camera = made.webp(8192, 6144);
  // It says two sizes, so no browser shows it.
  const empty = made.webpSaying([10, 10], 7070, 7070);
  const send = (kind: string, file_: Buffer, count: number, by: number) => {
    const names = Array.from({ length: count }, (_, i) => `${kind}${i}.webp`);
    return arrive(page, { sender: people[by], attachments: names.map((name) => file(name, "image/webp", file_.length)) }, Object.fromEntries(names.map((name) => [name, file_.toString("base64")])));
  };
  const broken = await send("empty", empty, 4, 1);
  await expect(row(page, broken).getByText("This picture can't be shown.")).toHaveCount(4);
  const photo = await send("camera", camera, 1, 2);
  await expect(row(page, photo).locator(".picture-open")).toHaveCount(1);
  // Of one who sends as many as it takes, each smaller than the others' photos.
  await send("large", large, 4, 1);
  for (const kind of ["many", "more"]) await send(kind, made.webpMoving([1900, 1900], 1900, 1900, 2), 10, 1);
  await expect(page.getByText("Not shown yet").first()).toBeAttached();
  const phone = await send("phone", made.webpMoving([2000, 1990], 2000, 1990, 2), 1, 3);
  await expect(row(page, phone).locator(".picture-open")).toHaveCount(1);
  const small = await send("small", made.webp(300, 300), 1, 1);
  await expect(row(page, small).locator(".picture-open")).toHaveCount(1);
  // Nor is one taken away for good that showed: in view it is there again.
  await row(page, photo).scrollIntoViewIfNeeded();
  await expect(row(page, photo).locator(".picture-open")).toHaveCount(1);
});

test("a video that grows past what can be shown is stopped while it plays", async ({ page }) => {
  test.skip(WEBKIT, RECORDS);
  await open(page);
  // One the browser makes itself.
  const video = await page.evaluate(async () => {
    const canvas = document.createElement("canvas");
    canvas.width = 64;
    canvas.height = 48;
    const draw = canvas.getContext("2d")!;
    const recorder = new MediaRecorder(canvas.captureStream(20), { mimeType: "video/webm" });
    const parts: Blob[] = [];
    recorder.ondataavailable = (e) => parts.push(e.data);
    const over = new Promise((done) => (recorder.onstop = done));
    recorder.start();
    for (let i = 0; i < 30; i++) {
      draw.fillStyle = `rgb(${i * 8} 0 0)`;
      draw.fillRect(0, 0, 64, 48);
      await new Promise((done) => setTimeout(done, 50));
    }
    recorder.stop();
    await over;
    return btoa(String.fromCharCode(...new Uint8Array(await new Blob(parts).arrayBuffer())));
  });
  const id = await arrive(page, { attachments: [file("grows.webm", "video/webm", 9000)] }, { "grows.webm": video });
  const it = row(page, id);
  await it.getByRole("button", { name: /Play/ }).click();
  const shown = it.locator("video");
  await expect.poll(() => shown.evaluate((v) => (v as HTMLVideoElement).videoWidth)).toBe(64);
  // As it does when a later part is larger.
  await shown.evaluate((v) => {
    Object.defineProperty(v, "videoWidth", { get: () => 9000 });
    Object.defineProperty(v, "videoHeight", { get: () => 9000 });
    v.dispatchEvent(new Event("resize"));
  });
  await expect(it.getByText("Its picture is too large to play here")).toBeVisible();
  await expect(shown).toHaveCount(0);
});

test("a message of 60,000 lines shows its beginning, and more from the keyboard where it is read", async ({ page }) => {
  await open(page, 400);
  const id = await arrive(page, { text: Array.from({ length: 60_000 }, (_, i) => (i % 9 ? "" : `${i}`)).join("\n") });
  const after = await arrive(page, { text: "the next" });
  const it = row(page, id);
  const tall = () => it.evaluate((e) => e.getBoundingClientRect().height);
  await expect(row(page, after)).toBeVisible();
  expect(await tall()).toBeLessThan(1200);
  await row(page, after).focus();
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("Enter");
  const more = it.getByRole("button", { name: "Show more" });
  // Past the buttons before it.
  for (let i = 0; i < 9 && !(await more.evaluate((e) => e === document.activeElement)); i++) await page.keyboard.press("ArrowRight");
  await expect(more).toBeFocused();
  const top = () => it.evaluate((e) => Math.round(e.getBoundingClientRect().top));
  const before = await top();
  await page.keyboard.press("Enter");
  await expect.poll(tall).toBeGreaterThan(5000);
  expect(Math.abs((await top()) - before)).toBeLessThanOrEqual(1);
  await expect(more).toBeFocused();
  // As much of it once it was out of view.
  await page.keyboard.press("ArrowDown");
  await expect(row(page, after)).toBeFocused();
  await page.keyboard.press("Home");
  await expect(it).toHaveCount(0);
  await page.keyboard.press("End");
  await expect(it).toHaveCount(1);
  expect(await tall()).toBeGreaterThan(5000);
});

test("a long message shown whole can be folded again, and its beginning is in view", async ({ page }) => {
  await open(page);
  const id = await arrive(page, { text: Array.from({ length: 200 }, (_, i) => `line ${i}`).join("\n") });
  const it = row(page, id);
  await it.getByRole("button", { name: "Show more" }).click();
  await expect(it).toContainText("line 199");
  await it.getByRole("button", { name: "Show less" }).click();
  await expect(it).not.toContainText("line 199");
  await expect(it.getByText("line 0", { exact: false }).first()).toBeInViewport();
});

test("a file's name is shown and saved without what turns it around", async ({ page }) => {
  await open(page);
  const small = made.webp(64, 64);
  const turned = "photo\u202Egpj.exe";
  const id = await arrive(page, { attachments: [file(turned, "image/webp", small.length), file(turned, "audio/mpeg", 9), file(turned, "video/mp4", 9), file(turned, "text/plain", 9)] }, { [turned]: small.toString("base64") });
  const it = row(page, id);
  await it.getByRole("button", { name: "Open photogpj.exe" }).click();
  const viewer = page.locator(".viewer");
  await expect(viewer.locator("header strong")).toHaveText("photogpj.exe");
  const saved = page.waitForEvent("download");
  await viewer.getByRole("button", { name: "Download" }).click();
  expect((await saved).suggestedFilename()).toBe("photogpj.exe");
  await page.keyboard.press("Escape");
  expect(await it.evaluate((e) => e.outerHTML)).not.toContain("\u202E");
});

test("a message shows some of a thousand kinds of reactions, and more when asked", async ({ page }) => {
  await open(page);
  const id = await arrive(page, { text: "loved" });
  const all = [...new Set(EMOJI)].slice(0, 1000);
  await page.evaluate(([id, all]) => {
    const { fake } = window as unknown as { fake: Fake };
    for (const emoji of all) fake.arrive({ reaction: { target: id, emoji, remove: false }, targetRef: `ref${id}` });
  }, [id, all] as const);
  const it = row(page, id);
  await expect(it.locator(".reaction")).toHaveCount(21);
  await it.getByRole("button", { name: "980 more kinds of reactions" }).click();
  await expect(it.locator(".reaction")).toHaveCount(121);
});

test("a custom emoji that has no room is said so in plain words, and the others stay", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("moose.emoji", JSON.stringify([{ name: "kept", type: "image/webp", image: "UklGRhwAAABXRUJQVlA4TBAAAAAvP8APAAcQEREAAAAAAAAA" }])));
  await open(page);
  await page.evaluate(() => {
    const set = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      if (key === "moose.emoji") throw new DOMException("Failed to execute 'setItem' on 'Storage': Setting the value exceeded the quota.", "QuotaExceededError");
      set.call(this, key, value);
    };
  });
  const said = await page.evaluate(async () => {
    const { keep, library } = (await import(/* @vite-ignore */ "/src/emoji.ts" as string)) as typeof import("../src/emoji");
    let why = "";
    try {
      keep({ name: "more", type: "image/webp", image: "AAAA" });
    } catch (e) {
      why = (e as Error).message;
    }
    return { why, names: library().map((e) => e.name) };
  });
  expect(said).toEqual({ why: "This browser's storage for the app is full, so this wasn't saved. The emoji you have are as they were.", names: ["kept"] });
});
