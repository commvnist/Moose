// What the first page says where the desktop app couldn't mend what is stored
// here, on the built app: its worker and the app's side are stood in for.

import { test, expect, type Page } from "@playwright/test";
import { watchConsole } from "./console";
import { inDesktopApp } from "./desktopApp";
import { lasting } from "./engine";

watchConsole();

test("where what is stored here can't be mended yet, only the person has it opened as it is", async ({ page }) => {
  await inDesktopApp(page, () => ({
    mend: async (when) => {
      sessionStorage.setItem("asked", `${sessionStorage.getItem("asked") ?? ""}${when} `);
      return { mended: 0 };
    },
  }));
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `onmessage = ({ data: { id, request } }) =>
        postMessage({ id, reply: request.op === "init" ? { ok: false, message: "It can't be mended yet.", code: "IN_USE" } : { ok: true, value: null } });`,
    }),
  );
  await page.goto("/");
  const asked = () => page.evaluate(() => sessionStorage.getItem("asked"));
  await expect(page.getByRole("heading", { name: "What Moose stored here is still in use" })).toBeVisible();
  await expect(page.getByText("It can't be mended yet.")).toBeVisible();
  await expect(page.getByText("What is stored here may then be deleted", { exact: false })).toBeVisible();
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/damaged-in-use.png` });
  await expect(page.getByRole("alert")).toHaveCount(0);
  await page.getByRole("button", { name: "Reload" }).click();
  // The same page again says that it was tried.
  await expect(page.getByRole("alert")).toHaveText(/^Still in use\./);
  await expect(page.getByText("It can't be mended yet.")).toBeVisible();
  expect(await asked()).toBeNull();
  await Promise.all([page.waitForEvent("load"), page.getByRole("button", { name: "Open it as it is" }).click()]);
  expect(await asked()).toBe("anyway ");
});

test("an account that left and that something still uses can be deleted all the same, and the page goes on once one is", async ({ page }) => {
  await inDesktopApp(page, () => ({
    mend: async (when) => {
      sessionStorage.setItem("asked", when);
      return { mended: 0 };
    },
  }));
  let code = "LEFT_IN_USE";
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `onmessage = ({ data: { id, request } }) => {
        if (request.op === "init" && "${code}" === "UNDELETED") postMessage({ type: "leaving", says: "It is tried again.", stay: true });
        postMessage({ id, reply: request.op === "init" ? { ok: false, message: "It couldn't be deleted.", code: "${code}" } : { ok: true, value: null } });
      };`,
    }),
  );
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "What Moose stored here isn't deleted yet" })).toBeVisible();
  await expect(page.getByText("It couldn't be deleted.")).toBeVisible();
  code = "UNDELETED";
  await Promise.all([page.waitForEvent("load"), page.getByRole("button", { name: "Delete it all the same" }).click()]);
  expect(await page.evaluate(() => sessionStorage.getItem("asked"))).toBe("anyway");
  await expect(page.getByRole("status").getByText("It is tried again.")).toBeVisible();
  await expect(page.getByText("It couldn't be deleted.")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Reload" })).toBeDisabled();
  await Promise.all([page.waitForEvent("load"), page.workers()[0].evaluate(() => postMessage({ type: "leaving", says: null }))]);
});

for (const { app, code, copy } of [
  { app: "desktop", code: "MEND_FULL", copy: true },
  { app: "desktop", code: "FULL", copy: false },
  { app: "phone", code: "MEND_FULL", copy: false },
  { app: "phone", code: "IN_USE", copy: false },
  { app: "desktop", code: "MEND_UNREAD", copy: false },
  { app: "phone", code: "MEND_UNREAD", copy: false },
]) {
  test(`nobody is stuck where nothing opens: ${app}, ${code}`, async ({ page }) => {
    if (app === "desktop") await inDesktopApp(page, () => ({}));
    await page.addInitScript(
      ({ app, copy }) => {
        const asked = (call: string) => {
          sessionStorage.setItem("asked", `${sessionStorage.getItem("asked") ?? ""}${call} `);
          return { mended: 0, whole: true, ...(copy && call === "kept" && { kept: "/home/ada/Mended", made: Date.UTC(2026, 11, 26, 12) }) };
        };
        const mend = (when: string) => Promise.resolve(asked(when));
        const keys = {
          onmessage: null as ((event: { data: string }) => void) | null,
          postMessage(text: string) {
            const [id, call] = text.split(" ");
            setTimeout(() => keys.onmessage?.({ data: JSON.stringify({ id, ...asked(call.replace(/^mend/, "").toLowerCase()) }) }));
          },
        };
        Object.assign(globalThis, app === "phone" ? { mooseKeys: keys } : { mooseDesktop: { ...(globalThis as unknown as { mooseDesktop: object }).mooseDesktop, mend } });
      },
      { app, copy },
    );
    await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
      route.fulfill({
        contentType: "text/javascript",
        body: `onmessage = ({ data: { id, request } }) =>
          postMessage({ id, reply: request.op === "init" ? { ok: false, message: "It can't open yet.", code: "${code}" } : { ok: true, value: null } });`,
      }),
    );
    await page.goto("/");
    await expect(page.getByText("It can't open yet.")).toBeVisible();
    await expect(page.getByRole("heading", { name: "This device is out of space" })).toBeVisible({ visible: code.endsWith("FULL") });
    await expect(page.getByRole("heading", { name: "What Moose stored here couldn't be read" })).toBeVisible({ visible: code === "MEND_UNREAD" });
    // Nobody could open a copy on a phone, and there is none.
    if (app === "phone") await expect(page.getByText(/\bcopy\b/)).toHaveCount(0);
    if (copy) {
      await page.getByRole("button", { name: "Delete that copy" }).click();
      await expect(page.getByText("Delete the copy?", { exact: false })).toBeFocused();
      if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/full-copy.png` });
      await page.getByRole("button", { name: "Delete the copy", exact: true }).click();
      await expect(page.getByText("The copy is deleted. Reload to try again.")).toBeVisible();
      expect(await page.evaluate(() => sessionStorage.getItem("asked"))).toContain("drop ");
    } else await expect(page.getByRole("button", { name: "Delete that copy" })).toHaveCount(0);
    const open = page.getByRole("button", { name: "Open it as it is" });
    if (code === "FULL") return expect(open).toHaveCount(0);
    await expect(page.getByText("What is stored here may then be deleted, with every message that is only on this device.", { exact: false })).toBeVisible();
    await Promise.all([page.waitForEvent("load"), open.click()]);
    expect(await page.evaluate(() => sessionStorage.getItem("asked"))).toContain("anyway ");
  });
}

/// The phone's side for the app's own worker: `mendStart` and `mendAgain` are
/// answered with `is`, at once or once the page calls `answer`; after the
/// person's word nothing is known to be whole. `opened`: what the page itself opens.
const phone = (page: Page, is: object, waits: boolean) =>
  page.addInitScript(
    ({ is, waits }) => {
      const opened: string[] = [];
      for (const name of ["open", "deleteDatabase"] as const) {
        const its = IDBFactory.prototype[name] as (...args: unknown[]) => IDBOpenDBRequest;
        IDBFactory.prototype[name] = function (this: IDBFactory, ...args: unknown[]) {
          opened.push(String(args[0]));
          return its.apply(this, args);
        };
      }
      let answer = () => {};
      const answered = waits ? new Promise<void>((done) => (answer = done)) : Promise.resolve();
      const asked: string[] = [];
      const says = async (call: string): Promise<object> => {
        asked.push(call);
        if (call === "freeSpace") return { bytes: 1e11 };
        if (call === "keyStore") return { kind: "none", run: "1" };
        if (call === "mendAnyway") sessionStorage.setItem("anyway", "1");
        if (call !== "mendStart" && call !== "mendAgain") return { mended: 0, whole: true };
        await answered;
        return sessionStorage.getItem("anyway") ? { mended: 0, whole: false } : is;
      };
      const keys = {
        onmessage: null as ((event: { data: string }) => void) | null,
        postMessage(text: string) {
          const [id, call] = text.split(" ");
          void says(call).then((said) => keys.onmessage?.({ data: JSON.stringify({ id, ...said }) }));
        },
      };
      Object.assign(globalThis, { mooseKeys: keys, opened, asked, answer });
    },
    { is, waits },
  );
const phoneAsked = (page: Page) => page.evaluate(() => (globalThis as unknown as { asked: string[] }).asked);
const pageOpened = (page: Page) => page.evaluate(() => (globalThis as unknown as { opened: string[] }).opened);
/// What is there, whoever made it: the page, its worker or the service worker.
const databases = (page: Page) => page.evaluate(async () => (await indexedDB.databases()).map((each) => each.name));

for (const { app, code, copy } of [
  { app: "desktop", code: "LEFT_MEND_FULL", copy: true },
  { app: "desktop", code: "LEFT_FULL", copy: false },
  { app: "desktop", code: "LEFT_UNREAD", copy: false },
  { app: "phone", code: "LEFT_MEND_FULL", copy: false },
])
  test(`an account that left is spoken of as that, whatever else is wrong: ${app}, ${code}`, async ({ page }) => {
    if (app === "desktop") await inDesktopApp(page, () => ({}));
    await page.addInitScript(
      ({ app, copy }) => {
        const says = (call: string) => ({ mended: 0, whole: true, ...(copy && call === "kept" && { kept: "/home/ada/Mended", made: Date.UTC(2026, 11, 26, 12) }) });
        const keys = {
          onmessage: null as ((event: { data: string }) => void) | null,
          postMessage(text: string) {
            const [id, call] = text.split(" ");
            setTimeout(() => keys.onmessage?.({ data: JSON.stringify({ id, ...says(call.replace(/^mend/, "").toLowerCase()) }) }));
          },
        };
        Object.assign(globalThis, app === "phone" ? { mooseKeys: keys } : { mooseDesktop: { ...(globalThis as unknown as { mooseDesktop: object }).mooseDesktop, mend: (when: string) => Promise.resolve(says(when)) } });
      },
      { app, copy },
    );
    await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
      route.fulfill({
        contentType: "text/javascript",
        body: `onmessage = ({ data: { id, request } }) => {
          if (request.op === "init") postMessage({ type: "leaving", says: "It couldn't be deleted yet." });
          postMessage({ id, reply: request.op === "init" ? { ok: false, message: "Open the app again.", code: "${code}" } : { ok: true, value: null } });
        };`,
      }),
    );
    await page.goto("/");
    await expect(page.getByRole("heading", { name: "What Moose stored here isn't deleted yet" })).toBeVisible();
    if (copy) await expect(page.getByRole("button", { name: "Delete that copy" })).toBeVisible();
    else await expect(page.getByText(/\bcopy\b/)).toHaveCount(0);
    // Why first, and what else they can do after that; nothing of an account to come back to.
    const said = await page.locator("main, #root").first().innerText();
    const order = ["isn't deleted yet", "It couldn't be deleted yet.", "Reload", ...(copy ? ["Delete that copy"] : []), ...(code === "LEFT_FULL" ? [] : ["Delete it all the same"])];
    const at = order.map((words) => said.indexOf(words));
    expect(at).toEqual([...at].sort((a, b) => a - b));
    expect(at).not.toContain(-1);
    expect(said.split("It couldn't be deleted yet.")).toHaveLength(2);
    expect(said).not.toMatch(/out of space|Open it as it is|Open the app again|only on this device\. You'd|sign in again/);
    if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/left-${app}-${code}.png` });
  });

test("no database is opened before the app has looked at them, neither by the page nor by a worker", async ({ page }) => {
  await phone(page, { mended: 0, whole: true }, true);
  await page.goto("/");
  await expect.poll(() => phoneAsked(page)).toContain("mendStart");
  // Longer than a website's page waits for anything of this.
  await page.waitForTimeout(5_000);
  expect(await pageOpened(page)).toEqual([]);
  expect(await databases(page)).toEqual([]);
  await page.evaluate(() => (globalThis as unknown as { answer: () => void }).answer());
  await expect.poll(() => pageOpened(page)).toEqual(["moose-typed"]);
  await expect.poll(() => databases(page)).toEqual(expect.arrayContaining(["moose", "moose-typed"]));
});

test("what the app can't read is said to be that, and what is gone once it was opened as it is was damaged", async ({ page }) => {
  await page.addInitScript(() => localStorage.getItem("moose.hadAccount") ?? localStorage.setItem("moose.hadAccount", "1"));
  await phone(page, { error: "unread" }, false);
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "What Moose stored here couldn't be read" })).toBeVisible({ timeout: 15_000 });
  await expect(page.getByText("Restart this device, then open the app again.", { exact: false })).toBeVisible();
  await expect(page.getByText("still in use")).toHaveCount(0);
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/damaged-unread.png` });
  expect((await phoneAsked(page)).filter((call) => call === "mendStart" || call === "mendAgain")).toEqual(["mendStart", "mendAgain", "mendAgain", "mendAgain"]);
  expect(await pageOpened(page)).toEqual([]);
  expect(await databases(page)).toEqual([]);
  await page.getByRole("button", { name: "Open it as it is" }).click();
  // Said at each start until they are in again, though later ones find nothing damaged any more.
  for (const later of [false, true]) {
    if (later) {
      await page.evaluate(() => sessionStorage.clear());
      await phone(page, { mended: 0, whole: true }, false);
      await page.reload();
    }
    await expect(page.getByRole("heading", { name: "What Moose stored on this device was damaged" })).toBeVisible();
    await expect(page.getByText("The damage couldn't be mended", { exact: false })).toBeVisible();
    await expect(page.getByText(/may have deleted|\bcopy\b/)).toHaveCount(0);
  }
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/damaged-gone.png` });
});

test("the question whether the copy is to go is in view and has the focus on a small screen, and the page says who can read it and when it goes", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 600 });
  await page.addInitScript(() => localStorage.setItem("moose.hadAccount", "1"));
  await inDesktopApp(page, () => ({ mend: async () => ({ mended: 0 }) }));
  // In another year, whenever this runs, so that it is said with its year.
  const year = new Date().getFullYear() + 1;
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `onmessage = ({ data: { id, request } }) =>
        postMessage({ id, reply: { ok: true, value: request.op === "init" ? { account: false, fresh: true, copy: { at: "/home/ada/Mended", until: Date.UTC(${year}, 0, 26, 12) } } : null } });`,
    }),
  );
  await page.goto("/");
  await expect(page.getByText("Moose can't open that copy, but somebody with the skill may. It is deleted after Jan 26, " + year + ", and sooner if you sign out here or this device is removed from your account.", { exact: false })).toBeVisible();
  await page.getByRole("button", { name: "Delete that copy" }).click();
  await expect(page.getByText("Delete the copy?", { exact: false })).toBeFocused();
  await expect(page.getByText("Delete the copy?", { exact: false })).toBeInViewport({ ratio: 1 });
  for (const name of ["Delete the copy", "Keep it"]) await expect(page.getByRole("button", { name, exact: true })).toBeInViewport({ ratio: 1 });
});

test("where the account here can't be read nothing is deleted but at the person's word, and then they sign in again", async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 600 });
  await page.addInitScript(() => localStorage.setItem("moose.hadAccount", "1"));
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `onmessage = ({ data: { id, request } }) => {
        postMessage({ type: "asked", op: request.op });
        postMessage({ id, reply: request.op === "init" ? { ok: false, message: "The file that holds your account is missing on this device.", code: "UNREAD" } : { ok: true, value: request.op === "eraseDamaged" ? { account: false, fresh: true } : null } });
      };`,
    }),
  );
  await page.addInitScript(() => {
    const asked = ((globalThis as any).asked = [] as string[]);
    const { Worker } = globalThis;
    globalThis.Worker = class extends Worker {
      constructor(...args: ConstructorParameters<typeof Worker>) {
        super(...args);
        this.addEventListener("message", ({ data }) => data.type === "asked" && asked.push(data.op));
      }
    };
  });
  await page.goto("/");
  const title = page.getByRole("heading", { name: "Your account can't be opened on this device" });
  await expect(title).toBeVisible();
  await expect(page.getByText("The file that holds your account is missing on this device.")).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/unread.png` });
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("alert")).toHaveText("It still can't be read.");
  await page.getByRole("button", { name: "Sign in again instead…" }).click();
  await expect(page.getByText("Messages that are only on this device don't.", { exact: false })).toBeFocused();
  for (const name of ["Delete it and sign in again", "Keep it"]) await expect(page.getByRole("button", { name, exact: true })).toBeInViewport({ ratio: 1 });
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/unread-asked.png` });
  await page.getByRole("button", { name: "Keep it", exact: true }).click();
  expect(await page.evaluate(() => (globalThis as any).asked)).not.toContain("eraseDamaged");
  await page.getByRole("button", { name: "Sign in again instead…" }).click();
  await page.getByRole("button", { name: "Delete it and sign in again", exact: true }).click();
  await expect(page.getByRole("heading", { name: "What Moose stored on this device is deleted" })).toBeVisible();
  await expect(page.getByLabel("Password", { exact: true })).toBeVisible();
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/unread-erased.png` });
});

lasting("where the worker can't store any more once there is room, a second one does it for it, and the page starts anew once", async ({ page }) => {
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `onmessage = async ({ data: { id, request } }) => {
        const says = (reply) => postMessage({ id, reply });
        if (request.op === "handOver") return request.to.postMessage("all of it"), says({ ok: true, value: true });
        if (request.op === "saveFor") {
          const all = await new Promise((done) => (request.from.onmessage = ({ data }) => done(data)));
          await (await caches.open("test")).put("/stored", new Response(all));
          return says({ ok: true, value: null });
        }
        if (request.op === "init") {
          says({ ok: true, value: { account: false, fresh: true } });
          setInterval(() => postMessage({ type: "anew" }), 200);
          return;
        }
        says({ ok: true, value: null });
      };`,
    }),
  );
  let loads = 0;
  page.on("load", () => loads++);
  await page.goto("/");
  await expect(page.getByText("There is room on this device again, so the app started anew.")).toBeVisible();
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/anew.png` });
  expect(await page.evaluate(async () => (await (await caches.open("test")).match("/stored"))!.text())).toBe("all of it");
  // A disk that is full over and over doesn't have it do so each time.
  await page.waitForTimeout(2_000);
  expect(loads).toBe(2);
});

test("a clock that was set back doesn't keep the page from starting anew", async ({ page }) => {
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `onmessage = ({ data: { id, request } }) => {
        postMessage({ id, reply: { ok: true, value: request.op === "init" ? { account: false, fresh: true } : request.op === "handOver" ? false : null } });
        if (request.op === "init") setInterval(() => postMessage({ type: "anew" }), 200);
      };`,
    }),
  );
  await page.addInitScript(() => sessionStorage.getItem("moose.anew") ?? sessionStorage.setItem("moose.anew", String(Date.now() + 86_400_000)));
  let loads = 0;
  page.on("load", () => loads++);
  await page.goto("/");
  await expect.poll(() => loads).toBe(2);
  await page.waitForTimeout(1_000);
  expect(loads).toBe(2);
});

test("a disk that is full again later has the page start anew once more, after five minutes and not before", async ({ page }) => {
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `onmessage = ({ data: { id, request } }) => {
        postMessage({ id, reply: { ok: true, value: request.op === "init" ? { account: false, fresh: true } : request.op === "handOver" ? false : null } });
        if (request.op === "init") setInterval(() => postMessage({ type: "anew" }), 200);
      };`,
    }),
  );
  // The last one was 295 seconds ago as the page opens.
  await page.addInitScript(() => sessionStorage.getItem("moose.anew") ?? sessionStorage.setItem("moose.anew", String(Date.now() - 295_000)));
  let loads = 0;
  page.on("load", () => loads++);
  await page.goto("/");
  await page.waitForTimeout(2_000);
  expect(loads).toBe(1);
  await expect.poll(() => loads, { timeout: 15_000 }).toBe(2);
  await page.waitForTimeout(2_000);
  expect(loads).toBe(2);
});

test("a page whose release is gone is loaded again once, not over and over where the same one comes back", async ({ page }) => {
  // A part of it is missing, and the server has another release by now.
  await page.route("/", (route) => (route.request().isNavigationRequest() ? route.fallback() : route.fulfill({ contentType: "text/html", body: '<script src="/assets/another.js"></script>' })));
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({ contentType: "text/javascript", body: `onmessage = ({ data: { id } }) => postMessage({ id, reply: { ok: false, message: "A part of the app didn't load.", code: "NO_PART" } });` }),
  );
  let loads = 0;
  page.on("load", () => loads++);
  await page.goto("/");
  await expect.poll(() => loads).toBe(2);
  await page.waitForTimeout(3_000);
  expect(loads).toBe(2);
});

test("where the browser can't tell whether somebody signed out here, only the person has the account opened", async ({ page }) => {
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `onmessage = ({ data: { id, request } }) =>
        postMessage({ id, reply: request.op === "init" && !request.stays ? { ok: false, message: "It isn't known.", code: "UNSURE" } : { ok: true, value: request.op === "init" ? { account: false } : null } });`,
    }),
  );
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Your account isn't opened yet" })).toBeVisible();
  await page.getByRole("button", { name: "Reload" }).click();
  await expect(page.getByText("It isn't known.")).toBeVisible();
  if (process.env.E2E_SHOTS) await page.screenshot({ path: `${process.env.E2E_SHOTS}/unsure.png` });
  await page.getByRole("button", { name: "I didn't sign out: open it" }).click();
  await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeVisible();
  // Said once, for that start alone.
  await page.reload();
  await expect(page.getByText("It isn't known.")).toBeVisible();
});
