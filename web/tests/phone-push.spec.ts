// Notifications in the Android app, on the built app: its worker and the
// phone's side (PushBridge.java) are stood in for.

import { test, expect, type Page } from "@playwright/test";
import type { NotifyState, Screen } from "../src/protocol";
import { watchConsole } from "./console";
import { baseScreen } from "./fake/screen";

watchConsole();

const screen = {
  ...baseScreen(),
  host: "here.example",
  atHome: true,
  servers: [{ host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, home: true, member: true, out: null, confirmed: true, heard: true }],
  home: {
    friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: false, devices: [],
    address: "ada@here.example", displayName: "Ada", moved: null, notice: null,
    passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [],
  },
} as unknown as Screen;

const off: NotifyState = { on: false, text: true, levels: {}, push: null, refused: [] };
const KEY = "B".repeat(87);
const ENDPOINT = "https://push.example/up";

interface Phone {
  allowed: "yes" | "ask" | "no";
  /// What Android says once the person was asked.
  then: "yes" | "ask" | "no";
  register: Record<string, unknown>;
  endpoint: string | null;
  waits: boolean;
  /// How long the other app takes to answer a registration.
  slow: number;
  /// A call the phone never answers.
  silent: string;
  /// The app says there is news after each registration; `anew`: with another address each time.
  news: boolean;
  anew: boolean;
  own: boolean;
  others: boolean;
  awake: boolean;
  /// Every call but `state`, with its values.
  calls: string[][];
}

const works = { endpoint: ENDPOINT, p256dh: "p", auth: "a", by: "ntfy" };

async function open(page: Page, notify: NotifyState, phone: Partial<Phone> = {}, path = "/", account = true) {
  await page.addInitScript((given) => {
    const phone = { allowed: "ask", then: "yes", endpoint: null, own: false, others: true, awake: true, calls: [], ...given } as unknown as Phone;
    const bridge = {
      onmessage: null as ((event: { data: string }) => void) | null,
      postMessage(text: string) {
        const [id, call, ...rest] = text.split(" ");
        const values = rest.map((v) => new TextDecoder().decode(Uint8Array.from(atob(v), (c) => c.charCodeAt(0))));
        if (call !== "state") phone.calls.push([call, ...values]);
        if (call === "allow") phone.allowed = phone.then;
        if (call === "battery") phone.awake = true;
        if (call === "register" && phone.register.endpoint) phone.endpoint = phone.register.endpoint as string;
        const state = { allowed: phone.allowed, by: phone.endpoint && "ntfy", endpoint: phone.endpoint, waits: !!phone.waits, own: phone.own, others: phone.others, awake: phone.awake };
        const answer = ["state", "allow", "battery"].includes(call) ? state : call === "register" ? phone.register : { ok: true };
        if (call === "register" && phone.anew) phone.endpoint = `https://push.example/${phone.calls.length}`;
        if (call === "register" && phone.news) setTimeout(() => dispatchEvent(new Event("moosepush")), 20);
        if (call === phone.silent) return;
        setTimeout(() => bridge.onmessage?.({ data: JSON.stringify({ id, ...answer }) }), call === "register" ? (phone.slow ?? 0) : 0);
      },
    };
    Object.assign(globalThis, { moosePush: bridge, phone });
  }, { register: works, ...phone });
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `self.asked = [];
        const screen = ${JSON.stringify({ ...screen, notify })};
        const show = () => postMessage({ type: "screen", change: { set: screen } });
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request);
          let value = null;
          if (request.op === "init") value = { account: ${account} };
          if (request.op === "lockState") value = { pin: null, passkey: null, idle: 0, remote: false };
          if (request.op === "pushKey") value = self.keyless ? null : "${KEY}";
          if (request.op === "notify") screen.notify = { ...screen.notify, ...(request.on === undefined ? {} : { on: request.on, push: null }) };
          if (request.op === "pushSubscription") screen.notify = { ...screen.notify, push: request.subscription ? { on: true } : { on: false, problem: request.problem } };
          if (request.op === "pushSubscription") value = self.takes ?? "yes";
          postMessage({ id, reply: { ok: true, value } });
          if (${account} && ["init", "notify", "pushSubscription"].includes(request.op)) show();
        };`,
    }),
  );
  await page.goto(path);
  if (!account) return;
  await expect(page.getByRole("button", { name: "Settings", exact: true })).toBeVisible();
}

const calls = (page: Page) => page.evaluate(() => (globalThis as unknown as { phone: Phone }).phone.calls);
const change = (page: Page, to: Partial<Phone>) =>
  page.evaluate((to) => {
    Object.assign((globalThis as unknown as { phone: Phone }).phone, to, { calls: [] });
    document.dispatchEvent(new Event("visibilitychange"));
  }, to);
const asked = (page: Page, op: string) =>
  page.workers()[0].evaluate((op) => (self as unknown as { asked: { op: string }[] }).asked.filter((r) => r.op === op), op);

/// Puts a place where the worker keeps those a push can name.
const name = (page: Page, row: object) =>
  page.evaluate(
    (row) =>
      new Promise<void>((done) => {
        const opening = indexedDB.open("moose-push", 1);
        opening.onupgradeneeded = () => opening.result.createObjectStore("names", { keyPath: "id" });
        opening.onsuccess = () => {
          const tx = opening.result.transaction("names", "readwrite");
          tx.objectStore("names").put(row);
          tx.oncomplete = () => {
            opening.result.close();
            const channel = new BroadcastChannel("moose-push");
            channel.postMessage("changed");
            channel.close();
            done();
          };
        };
      }),
    row,
  );

async function settings(page: Page) {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Settings" });
  await dialog.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Notifications" }).click();
  return dialog;
}

test("the phone is asked for nothing until notifications are turned on, and then told where they come from", async ({ page }) => {
  await open(page, off);
  const dialog = await settings(page);
  const box = dialog.getByRole("checkbox", { name: /Show notifications/ });
  await expect(box).toBeEnabled();
  await name(page, { id: "id1", name: "Büro", place: "here.example", conversation: false, until: null });
  expect((await calls(page)).filter(([call]) => call !== "off" && call !== "names")).toEqual([]);

  await box.check();
  await expect(dialog.getByText("They reach this device with Moose closed too, through ntfy.")).toBeVisible();
  const made = await calls(page);
  expect(made.map(([call]) => call)).toContain("allow");
  // The person is there to choose an app.
  expect(made).toContainEqual(["register", KEY, "1", ""]);
  expect(made.filter(([call]) => call === "names").at(-1)).toEqual(["names", "id1", "Büro", "here.example", "0", ""]);
  expect((await asked(page, "pushSubscription")).at(-1)).toEqual({ op: "pushSubscription", subscription: { endpoint: ENDPOINT, p256dh: "p", auth: "a" }, by: "ntfy" });
  await page.screenshot({ path: "test-results/phone-push-on.png" });

  await name(page, { id: "quiet", until: 0 });
  await expect.poll(async () => (await calls(page)).at(-1)).toEqual(["names", "id1", "Büro", "here.example", "0", "", "quiet", "", "", "0", "0"]);

  await box.uncheck();
  await expect.poll(async () => (await calls(page)).at(-1)).toEqual(["off"]);
});

test("without an app that delivers them the settings say which to install, and coming back is enough", async ({ page }) => {
  await open(page, off, { register: { error: "none" } });
  const dialog = await settings(page);
  await dialog.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect(dialog.getByText("To be notified while Moose is closed, install the app ntfy, open it once, then come back here.")).toBeVisible();
  await page.screenshot({ path: "test-results/phone-push-none.png" });
  await change(page, { register: works });
  await expect(dialog.getByText("They reach this device with Moose closed too, through ntfy.")).toBeVisible();
  // Not asked again without need, but where the address changed.
  await change(page, {});
  await page.waitForTimeout(300);
  expect(await calls(page)).toEqual([]);
  await change(page, { endpoint: `${ENDPOINT}2`, register: { ...works, endpoint: `${ENDPOINT}2` } });
  await expect.poll(async () => ((await asked(page, "pushSubscription")).at(-1) as unknown as { subscription: { endpoint: string } }).subscription.endpoint).toBe(`${ENDPOINT}2`);
  expect(await calls(page)).toContainEqual(["register", KEY, "0", ""]);
});

test("refused in Android, the settings say so and lead to where it is allowed", async ({ page }) => {
  await open(page, off, { then: "no" });
  const dialog = await settings(page);
  const box = dialog.getByRole("checkbox", { name: /Show notifications/ });
  await box.click();
  await expect(dialog.getByText("Android doesn't let Moose show notifications.")).toBeVisible();
  await expect(box).toBeDisabled();
  await page.screenshot({ path: "test-results/phone-push-refused.png" });
  await dialog.getByRole("button", { name: "Open Android's settings" }).click();
  expect((await calls(page)).at(-1)).toEqual(["settings"]);
  await change(page, { allowed: "yes" });
  await expect(box).toBeEnabled();
});

test("a message shows by the phone while nobody looks, goes when it is deleted, and a tap opens its place", async ({ page }) => {
  await open(page, { ...off, on: true, push: { on: true } }, { allowed: "yes" });
  await expect.poll(async () => (await calls(page)).map(([call]) => call)).toContain("register");
  const says = (message: object) => page.workers()[0].evaluate((m) => postMessage(m), message);
  const notice = { type: "notify", title: "Ada in Büro", body: "hi", tag: "here.example", place: "here.example", conversation: false, message: 7 };
  await page.evaluate(() => (document.hasFocus = () => true));
  await says(notice);
  await page.waitForTimeout(200);
  expect((await calls(page)).filter(([call]) => call === "show")).toEqual([]);
  await page.evaluate(() => (document.hasFocus = () => false));
  await says(notice);
  await expect.poll(async () => (await calls(page)).at(-1)).toEqual(["show", "here.example", "0", "Ada in Büro", "hi"]);
  await says({ type: "unnotify", place: "here.example", message: 6 });
  await says({ type: "unnotify", place: "here.example", message: 7 });
  await expect.poll(async () => (await calls(page)).filter(([call]) => call === "close")).toEqual([["close", "here.example"]]);

  const tap = (query: string) => page.evaluate((detail) => dispatchEvent(new CustomEvent("mooseopen", { detail })), query);
  await tap("open=elsewhere.example&c=0");
  await page.waitForTimeout(200);
  expect(await asked(page, "switch")).toEqual([]);
  await tap("open=here.example&c=0");
  await expect.poll(() => asked(page, "switch")).toEqual([{ op: "switch", host: "here.example" }]);
});

test("turned on, the phone is asked once for an address, also while its answer takes long", async ({ page }) => {
  await open(page, off, { slow: 700 });
  const dialog = await settings(page);
  await dialog.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect.poll(async () => (await calls(page)).filter(([call]) => call === "register").length).toBe(1);
  // Back from the other app, which Android showed for a moment.
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(dialog.getByText("They reach this device with Moose closed too, through ntfy.")).toBeVisible();
  await page.waitForTimeout(1000);
  expect((await calls(page)).filter(([call]) => call === "register")).toEqual([["register", KEY, "1", ""]]);
});

test("another address that comes while the app is looked at goes to the home, and a server that is down is said", async ({ page }) => {
  await open(page, { ...off, on: true, push: { on: true } }, { allowed: "yes" });
  await expect.poll(async () => (await asked(page, "pushSubscription")).length).toBe(1);
  const dialog = await settings(page);
  const news = (to: Partial<Phone>) =>
    page.evaluate((to) => {
      Object.assign((globalThis as unknown as { phone: Phone }).phone, to);
      dispatchEvent(new Event("moosepush"));
    }, to);
  await news({ endpoint: `${ENDPOINT}2`, register: { ...works, endpoint: `${ENDPOINT}2` } });
  await expect.poll(async () => ((await asked(page, "pushSubscription")).at(-1) as unknown as { subscription: { endpoint: string } }).subscription.endpoint).toBe(`${ENDPOINT}2`);
  await news({ waits: true });
  await expect(dialog.getByText("ntfy can't reach its server just now. Notifications come once it can.")).toBeVisible();
  await expect(dialog.getByText("They reach this device")).toHaveCount(0);
  await news({ waits: false });
  await expect(dialog.getByText("They reach this device with Moose closed too, through ntfy.")).toBeVisible();
});

test("an address nobody confirmed isn't said to work, nor one without HTTPS", async ({ page }) => {
  await open(page, { ...off, on: true, push: { on: true } }, { allowed: "yes", endpoint: ENDPOINT, register: { error: "failed", by: "ntfy" }, slow: 1000 });
  const dialog = await settings(page);
  await expect(dialog.getByRole("checkbox", { name: /Show notifications/ })).toBeChecked();
  await expect(dialog.getByText("They reach this device")).toHaveCount(0, { timeout: 1 });
  await expect(dialog.getByText("ntfy didn't answer, so you aren't notified while Moose is closed. Open it, then come back here.")).toBeVisible();
  // Asked again on each return, as nothing was given to the home.
  await change(page, { register: { error: "insecure", by: "ntfy" } });
  await expect(dialog.getByText("ntfy uses a server without HTTPS, and Moose can't send to one.", { exact: false })).toBeVisible();
});

test("allowed no more in Android's settings, that is said where they are on", async ({ page }) => {
  await open(page, { ...off, on: true, push: { on: true } }, { allowed: "ask" });
  const dialog = await settings(page);
  await expect(dialog.getByText("Android doesn't let Moose show notifications.")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Open Android's settings" })).toBeVisible();
  await expect(dialog.getByText("They reach this device")).toHaveCount(0);
  await expect(dialog.getByRole("checkbox", { name: /Show notifications/ })).not.toBeChecked();
});

test("an answer the phone loses doesn't keep it from being told the names later", async ({ page }) => {
  await page.clock.install();
  await open(page, { ...off, on: true, push: { on: true } }, { allowed: "yes", silent: "names" });
  await expect.poll(async () => (await calls(page)).filter(([call]) => call === "names").length).toBe(1);
  await change(page, { silent: "" });
  await name(page, { id: "id1", name: "Büro", place: "here.example", conversation: false, until: null });
  await page.clock.runFor(31_000);
  await expect.poll(async () => (await calls(page)).at(-1)).toEqual(["names", "id1", "Büro", "here.example", "0", ""]);
});

const registered = async (page: Page) => (await calls(page)).filter(([call]) => call === "register").length;

test("a registration that fails isn't begun again and again while the app is looked at", async ({ page }) => {
  await open(page, { ...off, on: true, push: { on: true } }, { allowed: "yes", register: { error: "insecure", by: "ntfy" }, news: true });
  await expect.poll(() => registered(page)).toBe(1);
  await page.waitForTimeout(2_000);
  expect(await registered(page)).toBe(1);
  // The person comes back, having mended it.
  await change(page, { register: works, news: false });
  await expect.poll(() => registered(page)).toBe(1);
});

test("nor is one that gives another address each time", async ({ page }) => {
  await open(page, { ...off, on: true, push: { on: true } }, { allowed: "yes", news: true, anew: true });
  await expect.poll(() => registered(page)).toBeGreaterThan(0);
  await page.waitForTimeout(3_000);
  expect(await registered(page)).toBeLessThan(4);
});

test("an address that changes each time is asked for ever more seldom", async ({ page }) => {
  await page.clock.install();
  await open(page, { ...off, on: true, push: { on: true } }, { allowed: "yes", news: true, anew: true });
  await expect.poll(() => registered(page)).toBeGreaterThan(0);
  for (let s = 0; s < 240; s += 2) await page.clock.runFor(2_000);
  expect(await registered(page)).toBeLessThan(10);
});

for (const comes of [true, false])
  test(`where the home doesn't answer at all, that is said and tried again${comes ? ", with pushes that came before" : ""}`, async ({ page }) => {
    await page.clock.install();
    await open(page, comes ? { ...off, on: true, push: { on: true } } : off, { allowed: "yes" });
    await page.workers()[0].evaluate(() => void Object.assign(self, { keyless: true }));
    if (comes) await change(page, { endpoint: "https://push.example/other", register: { ...works, endpoint: "https://push.example/other" } });
    const dialog = await settings(page);
    if (!comes) await dialog.getByRole("checkbox", { name: /Show notifications/ }).check();
    await expect(dialog.getByText("Your server couldn't take this device's push address just now. Moose tries again.")).toBeVisible();
    await expect(dialog.getByText("They reach this device")).toHaveCount(0);
    for (const round of [1, 2]) {
      const before = (await asked(page, "pushKey")).length;
      await page.clock.runFor(65_000);
      await expect.poll(async () => (await asked(page, "pushKey")).length, { message: `round ${round}` }).toBe(before + 1);
    }
    await page.workers()[0].evaluate(() => void Object.assign(self, { keyless: false }));
    await page.clock.runFor(65_000);
    await expect(dialog.getByText("They reach this device with Moose closed too, through ntfy.")).toBeVisible();
  });

test("where the home can't take the address just now, that is said and tried again", async ({ page }) => {
  await page.clock.install();
  await open(page, off, { allowed: "yes" });
  await page.workers()[0].evaluate(() => void Object.assign(self, { takes: "later" }));
  const dialog = await settings(page);
  await dialog.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect(dialog.getByText("Your server couldn't take this device's push address just now. Moose tries again.")).toBeVisible();
  await expect(dialog.getByText("They reach this device")).toHaveCount(0);
  // Busy for two rounds more.
  for (const round of [1, 2]) {
    const before = await registered(page);
    await page.clock.runFor(65_000);
    await expect.poll(() => registered(page), { message: `round ${round}` }).toBe(before + 1);
  }
  const before = await registered(page);
  await page.workers()[0].evaluate(() => void Object.assign(self, { takes: "yes" }));
  await page.clock.runFor(30_000);
  expect(await registered(page)).toBe(before);
  await page.clock.runFor(35_000);
  await expect(dialog.getByText("They reach this device with Moose closed too, through ntfy.")).toBeVisible();
});

test("turned off while they are still being turned on, nothing is given to the home", async ({ page }) => {
  await open(page, off, { allowed: "yes", slow: 800 });
  const box = (await settings(page)).getByRole("checkbox", { name: /Show notifications/ });
  await box.check();
  await expect.poll(() => registered(page)).toBe(1);
  await box.uncheck();
  await page.waitForTimeout(1_500);
  expect(await asked(page, "pushSubscription")).toEqual([]);
  await expect(box).not.toBeChecked();
  expect((await calls(page)).map(([call]) => call)).toContain("off");
});

test("at a start without an account, pushes of an earlier one end", async ({ page }) => {
  await open(page, off, { allowed: "yes", endpoint: ENDPOINT }, "/", false);
  await expect.poll(async () => (await calls(page)).map(([call]) => call)).toContain("off");
});

test("the first time, a server that is down promises nothing; a missing app has its link", async ({ page }) => {
  await open(page, off, { allowed: "yes", register: { error: "wait", by: "ntfy" }, waits: true });
  const dialog = await settings(page);
  await dialog.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect(dialog.getByText("ntfy can't reach its server just now. Open Moose again once it can.")).toBeVisible();
  await expect(dialog.getByRole("link", { name: "Get ntfy" })).toHaveCount(0);
  await change(page, { register: { error: "none" }, waits: false });
  await expect(dialog.getByRole("link", { name: "Get ntfy" })).toBeVisible();
  await page.screenshot({ path: "test-results/phone-push-none.png" });
});

// The app's own line.

const LINE = `moose-line:${"ab".repeat(32)}`;
const own = { allowed: "yes" as const, own: true, others: false, awake: true, register: { ...works, endpoint: LINE, by: "Moose" } };

test("the app's own line opens once the home has its address, and needs no other app", async ({ page }) => {
  await open(page, off, own);
  const dialog = await settings(page);
  await dialog.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect(dialog.getByText("They reach this device with Moose closed too. Pushes carry", { exact: false })).toBeVisible();
  const made = await calls(page);
  expect(made).toContainEqual(["register", KEY, "1", ""]);
  expect(made).toContainEqual(["listens"]);
  expect((await asked(page, "pushSubscription")).at(-1)).toMatchObject({ subscription: { endpoint: LINE } });
  await expect(dialog.getByLabel("How notifications reach this phone")).toHaveCount(0);
  await page.screenshot({ path: "test-results/phone-push-own.png" });
});

test("a line that is another account's is given up, and the phone gets a new one", async ({ page }) => {
  await open(page, off, own);
  await page.workers()[0].evaluate(() => void Object.assign(self, { takes: "again" }));
  const dialog = await settings(page);
  await dialog.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect.poll(async () => (await calls(page)).filter(([call]) => call === "register" || call === "off").slice(-3)).toEqual([
    ["register", KEY, "1", ""],
    ["off"],
    ["register", KEY, "1", "own"],
  ]);
  const ended = (await calls(page)).filter(([call]) => call === "off").length;
  // Not without end.
  await page.waitForTimeout(500);
  expect((await calls(page)).filter(([call]) => call === "off")).toHaveLength(ended);
});

test("a server from before the app's own line gets another app's address, or says which to install", async ({ page }) => {
  await open(page, off, own);
  await page.workers()[0].evaluate(() => void Object.assign(self, { takes: "no" }));
  const dialog = await settings(page);
  await page.evaluate(() => {
    const { phone, moosePush } = globalThis as unknown as { phone: Phone; moosePush: { postMessage(text: string): void } };
    const post = moosePush.postMessage.bind(moosePush);
    moosePush.postMessage = (text) => {
      if (text.includes(` register `) && text.endsWith(btoa("other"))) phone.register = { error: "none" };
      post(text);
    };
  });
  await dialog.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect(dialog.getByText("To be notified while Moose is closed, install the app ntfy", { exact: false })).toBeVisible();
  const made = await calls(page);
  expect(made).toContainEqual(["register", KEY, "1", "other"]);
  expect(made.filter(([call]) => call === "listens")).toEqual([]);
});

test("another app on the phone can be chosen, and the own line again", async ({ page }) => {
  await open(page, { ...off, on: true, push: { on: true } }, { ...own, others: true });
  const dialog = await settings(page);
  const way = dialog.getByLabel("How notifications reach this phone");
  await expect(way).toHaveValue("own");
  await change(page, { own: false, register: works });
  await way.selectOption("other");
  await expect.poll(() => calls(page)).toContainEqual(["register", KEY, "1", "other"]);
  await expect(dialog.getByText("They reach this device with Moose closed too, through ntfy.")).toBeVisible();
  await expect(way).toHaveValue("other");
  await change(page, { register: own.register });
  await way.selectOption("own");
  await expect.poll(() => calls(page)).toContainEqual(["register", KEY, "1", "own"]);
});

test("Android's question about the battery waits until the app is opened again", async ({ page }) => {
  await open(page, off, { ...own, awake: false });
  const dialog = await settings(page);
  await dialog.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect(dialog.getByText("Messages may come late while your phone sleeps.")).toBeVisible();
  await expect(page.getByRole("region", { name: "Messages may come late" })).toHaveCount(0);
});

test("asked at a later start, it is Android that asks", async ({ page }) => {
  await open(page, { ...off, on: true, push: { on: true } }, { ...own, awake: false });
  const notice = page.getByRole("region", { name: "Messages may come late" });
  await expect(notice).toBeVisible();
  await page.screenshot({ path: "test-results/phone-battery.png" });
  await notice.getByRole("button", { name: "Stay connected" }).click();
  await expect.poll(() => calls(page)).toContainEqual(["battery"]);
  await expect(notice).toHaveCount(0);
});

test("pictures of the settings in the Android app", async ({ page }) => {
  test.skip(!process.env.E2E_SHOTS, "only to look at");
  for (const [name, phone] of Object.entries({ own: { own: true, awake: false }, ntfy: { endpoint: ENDPOINT } })) {
    for (const width of [1280, 390]) {
      const fresh = await page.context().newPage();
      await open(fresh, { ...off, on: true, push: { on: true } } as NotifyState, { allowed: "yes", endpoint: ENDPOINT, ...phone });
      await fresh.setViewportSize({ width, height: 844 });
      await fresh.waitForTimeout(500);
      await fresh.screenshot({ path: `${process.env.E2E_SHOTS}/phone-${name}-${width}-first.png` });
      await fresh.setViewportSize({ width: 1280, height: 844 });
      await settings(fresh);
      await fresh.setViewportSize({ width, height: 844 });
      await fresh.waitForTimeout(500);
      await fresh.screenshot({ path: `${process.env.E2E_SHOTS}/phone-${name}-${width}.png` });
      await fresh.close();
    }
  }
});
