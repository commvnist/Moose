// What the Android app adds to its pages, on the built app: its worker and
// the phone's side are stood in for.

import { test, expect, type Page } from "@playwright/test";
import type { Screen } from "../src/protocol";
import { watchConsole } from "./console";
import { baseScreen } from "./fake/screen";

watchConsole();

const home = {
  friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: false, devices: [],
  address: "ada@here.example", displayName: "Ada", moved: null, notice: null,
  passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [],
};
const screen = {
  ...baseScreen(),
  host: "here.example",
  atHome: true,
  servers: [{ host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, home: true, member: true, out: null, confirmed: true, heard: true }],
  home,
} as unknown as Screen;

/// `account`: whether this device is signed in; `phone`: whether it is the Android app.
async function open(page: Page, path: string, account: boolean, phone = true) {
  if (phone) await page.addInitScript(() => void Object.assign(globalThis, { mooseKeys: { postMessage() {}, onmessage: null } }));
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `self.asked = [];
        const values = { init: { account: ${account} }, lockState: { pin: null, passkey: null, idle: 0, remote: false },
          preview: { name: "Book club", member_count: 3 }, linkAccept: { address: "ada@here.example" } };
        onmessage = ({ data }) => {
          if (!("id" in data)) return;
          self.asked.push(data.request);
          postMessage({ id: data.id, reply: { ok: true, value: values[data.request.op] ?? null } });
          if (data.request.op === "init" && ${account}) postMessage({ type: "screen", change: { set: ${JSON.stringify(screen)} } });
        };`,
    }),
  );
  await page.goto(path);
}

const nameField = (page: Page) => page.getByLabel("What should people call you?");

test("the name typed at an invite is there when the app opens it again, and the password isn't", async ({ page, context }) => {
  await open(page, "/invite#abc", false);
  await nameField(page).fill("Ada");
  await page.getByLabel("Choose a password").fill("a long secret of hers");
  await page.waitForTimeout(300);
  // The process ends: nothing of the page gets to run.
  const again = await context.newPage();
  await open(again, "/invite#abc", false);
  await expect(nameField(again)).toHaveValue("Ada");
  await expect(again.getByLabel("Choose a password")).toHaveValue("");
  const kept = await again.evaluate(async () => {
    const all: string[] = [JSON.stringify({ ...localStorage }), JSON.stringify({ ...sessionStorage })];
    for (const { name } of await indexedDB.databases()) {
      const db = await new Promise<IDBDatabase>((done) => {
        const opening = indexedDB.open(name!);
        opening.onsuccess = () => done(opening.result);
      });
      for (const store of db.objectStoreNames)
        all.push(await new Promise((done) => {
          const read = db.transaction(store).objectStore(store).getAll();
          read.onsuccess = () => done(JSON.stringify(read.result));
        }));
      db.close();
    }
    return all.join(" ");
  });
  expect(kept).toContain("Ada");
  expect(kept).not.toContain("secret");
  // Emptied by the person, it stays empty.
  await nameField(again).fill("");
  await again.waitForTimeout(300);
  await again.reload();
  await expect(nameField(again)).toBeVisible();
  await again.waitForTimeout(300);
  await expect(nameField(again)).toHaveValue("");
});

test("the website keeps no name", async ({ page, context }) => {
  await open(page, "/invite#abc", false, false);
  await nameField(page).fill("Ada");
  await page.waitForTimeout(300);
  const again = await context.newPage();
  await open(again, "/invite#abc", false, false);
  await expect(nameField(again)).toBeVisible();
  await again.waitForTimeout(300);
  await expect(nameField(again)).toHaveValue("");
  expect(await again.evaluate(async () => (await indexedDB.databases()).map((each) => each.name))).not.toContain("moose-typed");
});
