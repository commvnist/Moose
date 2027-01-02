// Pushes in a browser, on the built app: its worker and the browser's own
// side of them are stood in for.

import { test, expect, type Page } from "@playwright/test";
import type { NotifyState, Screen } from "../src/shared/protocol";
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
    passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, renewalDue: null, newCode: false,
  },
} as unknown as Screen;

/// Opens the app where it may notify and has a subscription at the browser's
/// push service. `keyless`: the home can't be reached at first; `unfound`: it
/// doesn't find the push service at first; `refuses`: turning notifications
/// on or off fails.
async function open(page: Page, notify: Partial<NotifyState>, how: { keyless?: boolean; unfound?: boolean; refuses?: boolean } = {}) {
  await page.clock.install();
  await page.addInitScript(() => {
    const key = new Uint8Array(65).fill(4).buffer;
    const subscription = {
      endpoint: "https://push.example/1",
      options: { applicationServerKey: key },
      toJSON: () => ({ keys: { p256dh: "p", auth: "a" } }),
      unsubscribe: async () => true,
    };
    const registration = { pushManager: { getSubscription: async () => subscription, subscribe: async () => subscription } };
    Object.defineProperty(Notification, "permission", { get: () => "granted" });
    Notification.requestPermission = async () => "granted";
    navigator.serviceWorker.getRegistration = async () => registration as unknown as ServiceWorkerRegistration;
  });
  const KEY = Buffer.from(new Uint8Array(65).fill(4)).toString("base64url");
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `self.asked = [];
        self.keyless = ${how.keyless === true};
        self.unfound = ${how.unfound === true};
        const screen = ${JSON.stringify({ ...screen, notify: { on: true, text: true, levels: {}, push: null, refused: [], ...notify } })};
        const show = () => postMessage({ type: "screen", change: { set: screen } });
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request);
          if (request.op === "notify" && ${how.refuses === true}) return postMessage({ id, reply: { ok: false, message: "This browser couldn't do that just now." } });
          let value = null;
          if (request.op === "init") value = { account: true };
          if (request.op === "lockState") value = { pin: null, idle: 0, remote: false };
          if (request.op === "pushKey") value = self.keyless ? null : "${KEY}";
          if (request.op === "notify") screen.notify = { ...screen.notify, on: request.on };
          if (request.op === "pushSubscription") screen.notify = { ...screen.notify, push: self.unfound ? { on: false, problem: "Not found." } : request.subscription ? { on: true } : { on: false, problem: request.problem } };
          if (request.op === "pushSubscription") value = self.unfound ? "no" : "yes";
          if (["init", "notify", "pushSubscription"].includes(request.op)) show();
          postMessage({ id, reply: { ok: true, value } });
        };`,
    }),
  );
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Settings", exact: true })).toBeVisible();
}

const asked = (page: Page, op: string) =>
  page.workers()[0].evaluate((op) => (self as unknown as { asked: { op: string; subscription?: unknown }[] }).asked.filter((r) => r.op === op), op);

test("pushes that came so far aren't ended by a start without the home, which is asked again", async ({ page }) => {
  await open(page, { push: { on: true } }, { keyless: true });
  await expect.poll(async () => (await asked(page, "pushKey")).length).toBe(1);
  await page.clock.runFor(5_000);
  expect(await asked(page, "pushSubscription")).toEqual([]);
  await page.workers()[0].evaluate(() => ((self as unknown as { keyless: boolean }).keyless = false));
  await page.clock.runFor(61_000);
  await expect.poll(async () => (await asked(page, "pushSubscription")).map((r) => !!r.subscription)).toEqual([true]);
  // Taken: nothing more is asked.
  await page.clock.runFor(180_000);
  expect(await asked(page, "pushKey")).toHaveLength(2);
});

test("a push service the home doesn't find just now is given to it again, until it takes it", async ({ page }) => {
  await open(page, { push: null }, { unfound: true });
  await expect.poll(async () => (await asked(page, "pushSubscription")).length).toBe(1);
  await page.clock.runFor(61_000);
  await expect.poll(async () => (await asked(page, "pushSubscription")).length).toBe(2);
  await page.workers()[0].evaluate(() => ((self as unknown as { unfound: boolean }).unfound = false));
  await page.clock.runFor(61_000);
  await expect.poll(async () => (await asked(page, "pushSubscription")).length).toBe(3);
  // Taken: nothing more is asked.
  await page.clock.runFor(180_000);
  expect(await asked(page, "pushSubscription")).toHaveLength(3);
});

test("notifications that couldn't be turned off are still shown as on, and why", async ({ page }) => {
  await open(page, { push: { on: true } }, { refuses: true });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Settings" });
  await dialog.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Notifications" }).click();
  const box = dialog.getByRole("checkbox", { name: /Show notifications/ });
  await expect(box).toBeChecked();
  await box.click();
  await expect(page.getByText("This browser couldn't do that just now.")).toBeVisible();
  await expect(box).toBeChecked();
});
