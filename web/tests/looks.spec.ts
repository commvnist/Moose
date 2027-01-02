// What has to stay readable and within reach, whatever the window, the text
// size and the name: on the built app, with a stand-in for its worker.

import { expect, test, type Page } from "@playwright/test";
import type { Channel, ConversationTab, ConversationScreen, LockState, Member, Screen, View } from "../src/shared/protocol";
import { watchConsole } from "./console";
import { FIREFOX, MOBILE } from "./engine";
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
  ...{ slowmode: 0, slowmodeExempt: true, slowWait: 0, voice: [], callStarted: null, overwrites: [], synced: true, viewers: null },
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

async function open(page: Page, more: Partial<Screen>, talking: ReturnType<typeof talk> | null = null, call: object | null = null) {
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
      ...{ requests: [], asked: [], conversations: friends.map((f, i) => ({ ...tab(i + 2, f.name), call })), conversation: talking, dmsAtHome: false, devices: [] },
      ...{ address: "ada@here.example", displayName: "Ada", moved: null, notice: null, passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false },
      ...{ listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [] },
    } as unknown as Screen["home"],
    ...more,
  };
  const lock = { pin: null, passkey: null, idle: 0, remote: false } as unknown as LockState;
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: true }, lockState: ${JSON.stringify(lock)}, invites: [], unfinished: [] };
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
const SIZES = ["small", "standard", "large", "largest"];
/// A call that someone else is in.
const CALL = { channel: 1, names: ["Maren Holt"], mine: false, startedAt: 0, canConnect: true };
/// The name in the bar over a conversation is whole, and each of its buttons
/// is in the window and hit in its middle.
async function whole(page: Page, what: string) {
  const name = await room(page, ".channel-header .channel-name");
  expect(name.shown, `${what}: the name`).toBeGreaterThanOrEqual(name.whole - 0.1);
  const missed = await page.locator(".channel-header button:visible").evaluateAll((buttons) =>
    buttons
      .filter((b) => {
        const { x, y, width, height } = b.getBoundingClientRect();
        return x < 0 || x + width > innerWidth || !b.contains(document.elementFromPoint(x + width / 2, y + height / 2));
      })
      .map((b) => b.ariaLabel ?? b.textContent),
  );
  expect(missed, `${what}: buttons out of reach`).toEqual([]);
}
/// How many lines the bar takes, by the middles of what it holds.
const lines = (page: Page) =>
  page.locator(".channel-header").evaluate((bar) => {
    const middles = [...bar.querySelectorAll("h1, button")].map((c) => c.getBoundingClientRect()).filter((r) => r.width > 1).map((r) => r.y + r.height / 2);
    return middles.sort((a, b) => a - b).filter((m, i) => i === 0 || m - middles[i - 1] > 12).length;
  });

test.describe("under a finger", () => {
  test.use({ hasTouch: true, isMobile: MOBILE, viewport: { width: 360, height: 740 } });

  for (const [state, call] of [["to call", null], ["to join a call", CALL]] as const)
    test(`a phone shows whom a conversation is with, beside every button and at every text size: ${state}`, async ({ page }) => {
      // A notice stands over it all, which takes room too.
      await open(page, { atHome: true, recoveryState: "plain" }, talk(2, "Maren Holt"), call);
      await expect(page.locator(".call-start button")).toHaveAccessibleName(call ? "Join the call" : "Call");
      for (const width of [360, 390])
        for (const size of SIZES) {
          await page.setViewportSize({ width, height: 740 });
          await page.locator(".composer textarea").blur();
          await textSize(page, size);
          await expect(page.locator(".banner")).toBeVisible();
          await whole(page, `${size} at ${width}`);
          // As the keyboard opens, nothing in the bar moves.
          await page.locator(".composer textarea").focus();
          const high = await page.locator(".channel-header").evaluate((e) => e.getBoundingClientRect().height);
          await page.setViewportSize({ width, height: 440 });
          await expect(page.locator(".banner")).toBeHidden();
          await whole(page, `${size} at ${width}, over the keyboard`);
          expect(await page.locator(".channel-header").evaluate((e) => e.getBoundingClientRect().height), `${size} at ${width}: its height`).toBe(high);
        }
    });

  // What the keyboard leaves of a usual phone, and of the smallest.
  for (const [width, height] of [[360, 380], [320, 260]] as const)
    for (const [size, notice] of [["standard", null], ["largest", null], ["standard", "refused"], ["largest", "refused"]] as const)
      test(`somebody who writes over the open keyboard reads that nothing is sent, beside all of the field: ${width}x${height}, ${size}${notice ? ", with a message refused" : ""}`, async ({ page }) => {
        const warning = "This device is full. Free up about 0.1 GB on it: until then nothing is sent or received. Copy what you haven't sent before you close the app.";
        const [banner, line, field] = [page.locator(".banner"), page.getByText("Device full: nothing is sent.", { exact: true }), page.locator(".composer textarea")];
        await page.setViewportSize({ width, height: height + 260 });
        const refused = notice && "Your message wasn't sent, because this device can't store it. Your words are still here.";
        await open(page, { atHome: true, recoveryState: "plain", warning, storageFails: "full" }, { ...talk(2, "Maren Holt"), notice: refused });
        await textSize(page, size);
        await expect(banner).toContainText("This device is full.");
        await expect(line).toBeHidden();
        await field.fill("One more thing");
        await page.setViewportSize({ width, height });
        await expect(line).toBeVisible();
        await expect(banner).toBeHidden();
        const box = async (of: ReturnType<Page["locator"]>) => (await of.boundingBox())!;
        const [says, all, text] = [await box(line), await box(page.locator(".composer")), await box(field)];
        expect(says.height, "one line").toBeLessThan(1.5 * (await line.evaluate((e) => parseFloat(getComputedStyle(e).lineHeight))));
        expect(says.y + says.height, "above the field").toBeLessThanOrEqual(all.y);
        expect(all.y + all.height, "all of the field").toBeLessThanOrEqual(height);
        expect(text.height, "a line of it").toBeGreaterThanOrEqual(36);
        for (const each of [line, field, page.locator(".composer .send")]) await expect(each).toBeInViewport({ ratio: 1 });
        await page.locator(".composer .send").click({ trial: true });
        await expect(page.locator(".channel-header .back")).toBeInViewport({ ratio: 1 });
        // The keyboard goes.
        await page.setViewportSize({ width, height: height + 260 });
        await expect(line).toBeHidden();
        for (const each of [".rail", ".channel-tools"]) await expect(page.locator(each)).toBeVisible();
        await expect(banner).toContainText("This device is full.");
      });

  test("no other notice stands over the open keyboard", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 380 });
    await open(page, { atHome: true, recoveryState: "plain", warning: "Your lists couldn't be read." }, talk(2, "Maren Holt"));
    await expect(page.locator(".banner")).toBeVisible();
    await page.locator(".composer textarea").focus();
    await expect(page.locator(".banner")).toBeHidden();
    await expect(page.locator(".while-writing")).toHaveCount(0);
  });

  // Each at the middle of what is pressed, with the notice's height between
  // where it is and where it would go.
  const PRESSED = { "the status in the rail": ".rail button[aria-label^='Your status']", "the way back": ".channel-header button:has(svg)", "a line of the conversation": ".messages .empty" };
  for (const [what, selector] of Object.entries(PRESSED))
    for (const way of ["a click", "a long press as the keyboard goes", "a tap"])
      test(`${way} on ${what} beside the open keyboard reaches it, and the notice is back after it`, async ({ page }) => {
        await page.setViewportSize({ width: 412, height: 480 });
        await open(page, { atHome: true, recoveryState: "plain" }, talk(2, "Maren Holt"));
        const banner = page.locator(".banner");
        await expect(banner).toBeVisible();
        await page.locator(".composer textarea").focus();
        await expect(banner).toBeHidden();
        const target = page.locator(selector).first();
        await target.evaluate((e) => e.addEventListener("click", () => void ((globalThis as { hit?: true }).hit = true), { capture: true }));
        const at = () => target.evaluate((e) => new Promise<number>((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(e.getBoundingClientRect().y)))));
        const { x, y, width, height } = (await target.boundingBox())!;
        const middle = [x + width / 2, y + height / 2] as const;
        if (way === "a tap") await page.touchscreen.tap(...middle);
        else {
          const before = await at();
          await page.mouse.move(...middle);
          await page.mouse.down();
          if (way !== "a click") {
            await page.waitForTimeout(700);
            // The line in the middle of what is left goes with the height.
            if (selector !== PRESSED["a line of the conversation"]) await page.setViewportSize({ width: 412, height: 780 });
          }
          // Pressed, a button is a little smaller.
          expect(Math.abs((await at()) - before), "how far it moved").toBeLessThan(2);
          await expect(banner).toBeHidden();
          await page.mouse.up();
        }
        await expect.poll(() => page.evaluate(() => (globalThis as { hit?: true }).hit)).toBe(true);
        await expect(banner).toBeVisible();
      });

  test("a notice is back however the typing ends", async ({ page }) => {
    await page.setViewportSize({ width: 412, height: 480 });
    await open(page, { atHome: true, recoveryState: "plain" }, talk(2, "Maren Holt"));
    const [banner, field] = [page.locator(".banner"), page.locator(".composer textarea")];
    // Those of a call, which go by the same.
    await page.locator(".conversation").evaluate((e) => e.insertAdjacentHTML("afterbegin", '<div class="call-people">In this call</div>'));
    const typing = async (on: boolean) => {
      for (const each of [banner, page.locator(".call-people")]) await expect(each).toBeVisible({ visible: !on });
    };
    await typing(false);
    // A press that is cancelled, as by scrolling, and one whose release no page hears of.
    for (const [type, buttons] of [["pointercancel", 0], ["pointermove", 0]] as const) {
      await field.focus();
      await typing(true);
      await page.evaluate(() => {
        document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, buttons: 1, pointerId: 7 }));
        (document.activeElement as HTMLElement).blur();
      });
      await page.waitForTimeout(200);
      await typing(true);
      await page.evaluate(([type, buttons]) => void document.body.dispatchEvent(new PointerEvent(type, { bubbles: true, buttons, pointerId: 7 })), [type, buttons] as const);
      await typing(false);
    }
    // The Tab key, backwards: past the last button Firefox goes on to its own.
    await field.focus();
    await typing(true);
    for (let n = 0; n < 8 && (await page.evaluate(() => !!document.activeElement?.closest(".composer"))); n++) await page.keyboard.press("Shift+Tab");
    await typing(false);
    // Forwards, past the last button: the browser's own have the focus, the
    // page's last one keeps it in name. Said here as Firefox says it, since
    // no page run by a test ever loses it.
    await field.focus();
    await typing(true);
    const browsers = (on: boolean) =>
      page.evaluate((on) => {
        document.hasFocus = () => !on;
        dispatchEvent(new FocusEvent(on ? "blur" : "focus"));
      }, on);
    await browsers(true);
    await typing(false);
    await browsers(false);
    await typing(true);
    // The keyboard's own button: the field keeps the focus.
    await field.focus();
    await typing(true);
    await page.setViewportSize({ width: 412, height: 780 });
    await expect(banner).toBeVisible();
    await expect(field).toBeFocused();
    await page.setViewportSize({ width: 412, height: 480 });
    await typing(true);
    // The composer went with its conversation.
    await page.evaluate(() => document.querySelector(".composer")!.remove());
    await typing(false);
  });

  test("a phone on its side keeps the bar on one line", async ({ page }) => {
    await page.setViewportSize({ width: 740, height: 360 });
    await open(page, { atHome: true }, talk(2, "Maren Holt"));
    await textSize(page, "largest");
    expect(await lines(page)).toBe(1);
  });

  test("a finger beside the bell's middle doesn't start a call", async ({ page }) => {
    await open(page, { atHome: true }, talk(2, "Maren Holt"));
    const bell = page.locator(".channel-tools > :has(+ .call-start)");
    const hit = await bell.evaluate((e) => {
      const { x, y, width, height } = e.getBoundingClientRect();
      return [-14, 0, 14, 21].map((by) => e.contains(document.elementFromPoint(x + width / 2 + by, y + height / 2)));
    });
    expect(hit).toEqual([true, true, true, true]);
  });

  test("an empty conversation says with whom it is", async ({ page }) => {
    await open(page, { atHome: true }, talk(2, "Maren Holt"));
    await expect(page.locator(".messages .empty")).toHaveText("This is the start of your conversation with Maren Holt. Say hello!");
  });

  test("a hint too long for the message field ends with dots", async ({ page }) => {
    await open(page, { atHome: true }, talk(3, LONG));
    const field = page.locator(".composer textarea");
    if (!FIREFOX) {
      const hint = await field.evaluate((e) => {
        const { overflowX, textOverflow, whiteSpace } = getComputedStyle(e, "::placeholder");
        return { overflowX, textOverflow, whiteSpace };
      });
      expect(hint).toEqual({ overflowX: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" });
      return;
    }
    // Firefox cuts the hint of a field with several lines and draws no dots,
    // whatever a style sheet tells it: the app cuts it (ui/hint.ts).
    const whole = `Message ${LONG}`;
    await page.setViewportSize({ width: 1280, height: 800 });
    await expect(field).toHaveAttribute("placeholder", whole);
    await expect(field).not.toHaveAttribute("title");
    for (const width of [320, 412]) {
      await page.setViewportSize({ width, height: 800 });
      await textSize(page, "largest");
      // As cut for this size, not as it was the moment before.
      const over = () => field.evaluate((e) => e.scrollWidth - e.clientWidth);
      await expect.poll(over, `${width}`).toBeLessThanOrEqual(0);
      await page.evaluate(() => new Promise((drawn) => requestAnimationFrame(() => requestAnimationFrame(drawn))));
      await expect(field).toHaveAttribute("placeholder", /^Message \S.*…$/);
      await expect(field).toHaveAttribute("title", whole);
      await expect.poll(over, `${width}`).toBeLessThanOrEqual(0);
    }
  });

  test("the message field keeps room for words beside its buttons at every text size", async ({ page }) => {
    await open(page, { atHome: true }, talk(3, LONG));
    for (const width of [320, 360, 368, 412, 601, 640, 700, 800]) {
      await page.setViewportSize({ width, height: 800 });
      for (const size of SIZES) {
        await textSize(page, size);
        const letters = () => page.locator(".composer textarea").evaluate((e) => e.clientWidth / parseFloat(getComputedStyle(e).fontSize));
        await expect.poll(letters, `${size} at ${width}`).toBeGreaterThan(8);
      }
    }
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

  test("a friend's buttons end at the row's end on every line they take", async ({ page }) => {
    await open(page, { atHome: true });
    await page.locator(".channel", { hasText: "Friends" }).click();
    for (const size of SIZES) {
      await textSize(page, size);
      const ends = await page.locator(".people li").first().evaluate((row) => {
        const lines = new Map<number, number>();
        for (const b of row.querySelectorAll("button")) {
          const { top, height, right } = b.getBoundingClientRect();
          const middle = Math.round(top + height / 2);
          lines.set(middle, Math.max(lines.get(middle) ?? 0, right));
        }
        return [...lines.values()].map((right) => row.getBoundingClientRect().right - right);
      });
      expect(Math.max(...ends), size).toBeLessThan(16);
    }
  });

  test("the field for a friend's address keeps its width beside large text", async ({ page }) => {
    await open(page, { atHome: true });
    await page.locator(".channel", { hasText: "Friends" }).click();
    await textSize(page, "largest");
    expect((await page.locator(".add-friend input").boundingBox())!.width).toBeGreaterThan(200);
  });
});

/// A channel with bots that read it and a message pinned, and a thread in it.
const CHANNEL = "announcements";
const busy = (): Partial<Screen> => {
  const bots = [5, 6].map((n) => member(n, n === 5 ? "Weather bot" : "Library bot", { bot: { commands: [], grants: [], reads: [1] } }));
  const post = { id: 1, channel: 1, sender: who(2), sentAt: 0, serverTime: 1, text: "The room is booked.", title: "", hash: "h1", attachments: [], ref: "r1" };
  return {
    view: view("Book club", [channel(1, CHANNEL, "What we read this month, and where we meet to talk about it")], [ada, member(2, "Maren Holt"), ...bots]),
    messages: { 1: [post] },
    pins: { 1: [{ id: post.id, hash: post.hash }] },
  } as unknown as Partial<Screen>;
};

/// What is wrong with the bar at every 12th width, at each text size.
/// Where the app is laid out anew (600 and 700 px, and 56.25 rem of each text
/// size), with a pixel to either side, and some between.
const WIDTHS = [320, 360, 420, 500, 560, ...[600, 700, 810, 900, 1035, 1215].flatMap((at) => [at - 1, at, at + 1]), 650, 750, 860, 950, 1000, 1100, 1280, 1600].sort((a, b) => a - b);
const sweep = async (page: Page) => {
  const wrong: string[] = [];
  for (const size of SIZES) {
    await textSize(page, size);
    for (const width of WIDTHS) {
      await page.setViewportSize({ width, height: 800 });
      const said = await page.locator(".channel-header").evaluate((bar) => {
        const box = (e: Element | Range) => e.getBoundingClientRect();
        const { paddingLeft, paddingRight } = getComputedStyle(bar);
        const line = bar.clientWidth - parseFloat(paddingLeft) - parseFloat(paddingRight);
        const [lead, title, name, tools] = ["lead", "title", "name", "tools"].map((c) => bar.querySelector(`.channel-${c}`)!);
        const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
        const text = document.createRange();
        text.selectNodeContents(name);
        const whole = box(text).width;
        // The way back and the marks of the name, which stand beside it.
        const beside = box(title).left - box(lead).left + box(name.parentElement!).width - box(name).width;
        const out: string[] = [];
        // What stands beside the conversation leaves it room for a name.
        if (line < 11 * rem) out.push(`the bar has ${line / rem} rem`);
        if (box(name).width < Math.min(whole, line - beside - rem / 2 - 1) - 0.1) out.push(`the name has ${box(name).width} of ${whole}`);
        // Below the name, what a phone says there has its width.
        const second = title.querySelector("h1 + *")!;
        if (innerWidth <= 600 && getComputedStyle(second).display !== "none" && box(second).width < box(title).width - 1) out.push(`the line under the name has ${box(second).width}`);
        const buttons = [...tools.querySelectorAll("button")].filter((b) => box(b).width > 1);
        for (const b of bar.querySelectorAll("button")) if (box(b).width > 1 && (box(b).left < box(bar).left || box(b).right > innerWidth)) out.push(`${b.ariaLabel ?? b.textContent} is outside`);
        const under = box(tools).top > box(name).bottom - 1;
        const lines = new Set(buttons.map((b) => Math.round(box(b).top + box(b).height / 2))).size;
        // One line of them, unless a line can't hold them.
        const all = buttons.reduce((sum, b) => sum + box(b).width + rem / 4, 0);
        if (lines > 1 && all < line) out.push(`the buttons take ${lines} lines`);
        // Under the name only where they don't fit beside it.
        if (under && beside + whole + box(tools).width + 4 * rem < line) out.push(`two lines for ${beside + whole + box(tools).width} of ${line}`);
        return out;
      });
      wrong.push(...said.map((what) => `${size} at ${width}: ${what}`));
    }
  }
  return wrong;
};

for (const hasTouch of [false, true])
  test.describe(hasTouch ? "at every width, under a finger" : "at every width", () => {
    test.use({ hasTouch, isMobile: hasTouch && MOBILE });

    test("the bar shows a channel's whole name beside its bots and pins", async ({ page }) => {
      await open(page, busy());
      await expect(page.locator(".channel-bots")).toBeVisible();
      expect(await sweep(page)).toEqual([]);
    });

    test("the bar shows a thread's name beside the way back", async ({ page }) => {
      await open(page, busy());
      await page.locator(".message").hover();
      await page.keyboard.press("Escape");
      await page.locator(".message").focus();
      await page.keyboard.press("t");
      await expect(page.locator(".channel-header .channel-name")).toHaveText("Thread");
      expect(await sweep(page)).toEqual([]);
    });

    test("the bar shows whom a conversation is with", async ({ page }) => {
      await open(page, { atHome: true }, talk(2, "Maren Holt"));
      expect(await sweep(page)).toEqual([]);
    });

    test("the bar shows whom a call to join is with", async ({ page }) => {
      await open(page, { atHome: true }, talk(2, "Maren Holt"), CALL);
      expect(await sweep(page)).toEqual([]);
    });
  });

test("a library and an item's page keep within a narrow window, and say that a list can't be opened", async ({ page }) => {
  const title = `${"An item with a long name ".repeat(3)}of a tool`;
  const file = `${"a-very-long-file-name-".repeat(5)}.bin`;
  const inItem = { thread: { id: 1, hash: "hash1" } };
  const message = (id: number, more: object) => ({ id, channel: 1, sender: who(1), sentAt: id, serverTime: id, text: "", attachments: [], ref: `ref${id}`, hash: `hash${id}`, ...more });
  const version = (id: number, more: object, said: object = {}) =>
    message(id, { ...inItem, title: `${id}.0`, text: "What is new.", library: { version: { preRelease: false, withdrawn: null, number: 0, madeFrom: null, ...said }, ...more } });
  const files = [{ name: file, size: 84_000_000, sha256: "ab".repeat(32) }];
  await page.setViewportSize({ width: 360, height: 740 });
  await open(page, {
    view: view("Book club", [{ ...channel(1, "downloads"), library: true, publishers: [who(1)] }], [ada]),
    messages: {
      1: [
        message(1, { title, text: "About it.", library: { item: "releases" } }),
        version(2, { files }, { withdrawn: "crashes at start" }),
        version(3, { list: true, unopened: true }, { preRelease: true }),
        version(4, { files }),
      ],
    },
    spans: { 1: { from: 0, before: 0, gap: null, posts: { until: null, total: 1, given: [[0, Number.MAX_SAFE_INTEGER]], asking: null, sort: "activity", headlined: true } } },
  } as unknown as Partial<Screen>);

  /// Nothing is wider than the window, and no button is out of it.
  const fits = async (what: string) => {
    const out = await page.locator(".library, dialog[open]").evaluateAll((boxes) =>
      boxes.flatMap((box) => [
        ...(box.scrollWidth > box.clientWidth ? [box.className] : []),
        ...[...box.querySelectorAll("button")].filter((b) => b.getBoundingClientRect().right > innerWidth).map((b) => b.textContent),
      ]),
    );
    expect(out, what).toEqual([]);
  };
  const list = page.getByRole("region", { name: "Library downloads" });
  const back = page.getByRole("button", { name: "Channels" });
  await expect(list.or(page.getByRole("button", { name: /^downloads \(library\)/ })).first()).toBeVisible();
  if (!(await list.isVisible())) await page.getByRole("button", { name: /^downloads \(library\)/ }).click();
  await expect(back).toBeVisible();
  await expect(list.getByRole("button", { name: /latest 4\.0/ })).toBeVisible();
  for (const size of SIZES) {
    await textSize(page, size);
    await fits(`the list, ${size}`);
  }
  await list.getByRole("button", { name: /latest 4\.0/ }).click();
  const unopened = page.getByRole("listitem", { name: "3.0", exact: true });
  await expect(unopened.getByText("This version's list of files couldn't be opened.")).toBeVisible();
  await expect(unopened.getByRole("button", { name: "Try again" })).toBeVisible();
  await expect(unopened.getByRole("button", { name: /^Download/ })).toHaveCount(0);
  await expect(page.getByRole("listitem", { name: "2.0", exact: true })).toContainText("Withdrawn: crashes at start");
  for (const size of SIZES) {
    await textSize(page, size);
    await fits(`the item, ${size}`);
  }
  await page.getByRole("button", { name: "New release" }).click();
  await page.getByLabel("Files to publish").setInputFiles({ name: file, mimeType: "application/octet-stream", buffer: Buffer.from("x") });
  await fits("the form");
});
