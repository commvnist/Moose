// A device's lock by the phone's fingerprint or face, on the built app: its
// worker and the phone's side (FingerBridge.java) are stood in for.

import { test, expect, type Page } from "@playwright/test";
import type { LockState, Screen } from "../src/shared/protocol";
import { watchConsole } from "./console";
import { baseScreen } from "./fake/screen";

watchConsole();

const screen = {
  ...baseScreen(),
  host: "here.example",
  atHome: true,
  home: {
    friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: false, devices: [],
    address: "ada@here.example", displayName: "Ada", moved: null, notice: null,
    passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, renewalDue: null, newCode: false,
  },
} as unknown as Screen;

const lock: LockState = { pin: true, digits: true, asks: true, account: false, idle: 60, remote: false, remoteOffered: false };

interface Phone {
  state: string;
  /// What a question for the finger is answered with, one after the other.
  says: object[];
  calls: string[];
}

async function open(page: Page, phone: Partial<Phone>, locked: object | null, state: Partial<LockState> = {}) {
  await page.addInitScript((given) => {
    const phone = { state: "yes", says: [], calls: [], ...given } as Phone;
    const bridge = {
      onmessage: null as ((event: { data: string }) => void) | null,
      postMessage(text: string) {
        const [id, call, ...rest] = text.split(" ");
        if (call !== "state") phone.calls.push([call, ...rest].join(" "));
        const answer = call === "state" ? { state: phone.state } : call === "off" ? { ok: true } : phone.says.shift();
        if (answer) setTimeout(() => bridge.onmessage?.({ data: JSON.stringify({ id, ...answer }) }));
      },
    };
    Object.assign(globalThis, { mooseFinger: bridge, phone });
  }, phone);
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `self.asked = [];
        const lock = ${JSON.stringify({ ...lock, ...state })};
        const show = () => postMessage({ type: "screen", change: { set: ${JSON.stringify(screen)} } });
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request);
          let value = null;
          if (request.op === "init") value = ${JSON.stringify(locked ? { locked } : { account: true })};
          if (request.op === "unlock") value = { account: true, wrongTries: 0, totalTries: 0 };
          if (request.op === "lockState") value = lock;
          if (request.op === "lockFinger") request.finger ? (lock.finger = true) : delete lock.finger;
          const wrong = request.op === "lockCheck" && request.current.pin !== "123456";
          postMessage({ id, reply: wrong ? { ok: false, message: "That isn't your current PIN or password.", code: "WRONG" } : { ok: true, value } });
          if (request.op === "unlock" || (request.op === "init" && ${!locked})) show();
        };`,
    }),
  );
  await page.goto("/");
}

const calls = (page: Page) => page.evaluate(() => (globalThis as unknown as { phone: Phone }).phone.calls);
const asked = (page: Page, op: string) =>
  page.workers()[0].evaluate((op) => (self as unknown as { asked: { op: string }[] }).asked.filter((r) => r.op === op), op);
const says = (page: Page, ...next: object[]) => page.evaluate((next) => void (globalThis as unknown as { phone: Phone }).phone.says.push(...next), next);

const locked = { pin: { digits: true }, finger: { sealed: "-_8" } };
const opened = (page: Page) => expect(page.getByRole("button", { name: "Settings", exact: true })).toBeVisible();

test("a locked device asks for the finger by itself, and opens with it", async ({ page }) => {
  await open(page, { says: [{ opened: "AQ==" }] }, locked);
  await opened(page);
  expect(await calls(page)).toEqual(["open +/8"]);
  expect(await asked(page, "unlock")).toEqual([{ op: "unlock", finger: "AQ==" }]);
});

test("dismissed, or after too many tries, the PIN opens it", async ({ page }) => {
  await open(page, { says: [{ error: "cancelled" }] }, locked);
  const again = page.getByRole("button", { name: "Unlock with your finger or face" });
  await expect(again).toBeEnabled();
  await expect(page.getByLabel("Your PIN")).toBeVisible();
  await page.screenshot({ path: "test-results/finger-locked.png" });
  await says(page, { error: "locked" });
  await again.click();
  await expect(page.getByText("Too many tries. Use your PIN or password.")).toBeVisible();
  await page.getByLabel("Your PIN").fill("123456");
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await opened(page);
  expect(await asked(page, "lockFinger")).toEqual([]);
});

test("while the phone still asks for the finger, the PIN opens it", async ({ page }) => {
  await open(page, {}, locked);
  await expect.poll(() => calls(page)).toEqual(["open +/8"]);
  await expect(page.getByRole("button", { name: "Unlock with your finger or face" })).toBeDisabled();
  await page.getByLabel("Your PIN").fill("123456");
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await opened(page);
  expect(await asked(page, "unlock")).toEqual([{ op: "unlock", pin: "123456" }]);
});

test("once the phone's fingers changed, only the PIN opens it, and the lock forgets the finger", async ({ page }) => {
  await open(page, { says: [{ error: "changed" }] }, locked);
  await expect(page.getByText("Your fingerprints changed. Use your PIN or password.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Unlock with your finger or face" })).toHaveCount(0);
  await page.getByLabel("Your PIN").fill("123456");
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await opened(page);
  expect(await asked(page, "lockFinger")).toMatchObject([{ current: { pin: "123456" }, finger: null }]);
});

async function devices(page: Page) {
  await opened(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Settings" });
  await dialog.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Privacy and security" }).click();
  return dialog;
}

test("it is turned on with the PIN and the finger, and off with the PIN", async ({ page }) => {
  await open(page, { says: [{ opened: "AQ==", sealed: "Ag==" }] }, null);
  const dialog = await devices(page);
  await dialog.getByRole("button", { name: "Turn on fingerprint or face…" }).click();
  const pin = dialog.getByLabel("Current PIN or password");
  await pin.fill("000000");
  await dialog.getByRole("button", { name: "Turn on", exact: true }).click();
  await expect(dialog.getByText("That isn't your current PIN or password.")).toBeVisible();
  // The finger isn't asked for with a wrong PIN.
  expect(await calls(page)).toEqual([]);
  await pin.fill("123456");
  await dialog.getByRole("button", { name: "Turn on", exact: true }).click();
  const off = dialog.getByRole("button", { name: "Turn off fingerprint or face…" });
  await expect(off).toBeVisible();
  await page.screenshot({ path: "test-results/finger-on.png" });
  expect(await asked(page, "lockFinger")).toMatchObject([{ current: { pin: "123456" }, finger: { opened: "AQ==", sealed: "Ag==" } }]);
  await off.click();
  await pin.fill("123456");
  await dialog.getByRole("button", { name: "Turn off", exact: true }).click();
  await expect(dialog.getByRole("button", { name: "Turn on fingerprint or face…" })).toBeVisible();
  expect(await calls(page)).toEqual(["make", "off"]);
});

test("it isn't offered without a PIN that is asked for, nor where the phone can't", async ({ page }) => {
  await open(page, { state: "enrol" }, null);
  const dialog = await devices(page);
  await expect(dialog.getByText("Add a fingerprint in Android's settings first.")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Turn on fingerprint or face…" })).toBeDisabled();
  await open(page, { state: "no" }, null);
  await devices(page);
  await expect(dialog.getByText("Fingerprint or face")).toHaveCount(0);
  await open(page, {}, null, { pin: false, asks: false, digits: false });
  await devices(page);
  await expect(dialog.getByText("Fingerprint or face")).toHaveCount(0);
});
