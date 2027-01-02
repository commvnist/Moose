// The Privacy and security page: what its first line says for every state of
// what it depends on, and the page itself on the built app, with a stand-in
// for its worker.

import { expect, test, type Page } from "@playwright/test";
import type { NoticeItem } from "../src/notices";
import { checksOf, headline, type Facts } from "../src/protection";
import { keyAskAt } from "../src/shared/keyAsk";
import { isOutdated, newKeyOf, nextLook, seenAfter } from "../src/shared/newKey";
import type { AccountInfo } from "../src/shared/pieces";
import type { KeyStoreState, LastUse, Screen } from "../src/shared/protocol";
import { STRICT_CHOICES, strictOf } from "../src/shared/strict";
import { watchConsole } from "./console";
import { NAMED } from "./engine";
import { baseScreen } from "./fake/screen";
import { inDesktopApp } from "./desktopApp";

watchConsole();
test.use(NAMED);

const shots = process.env.E2E_SHOTS;

const me = { device: "d1", label: "Laptop", addedAt: 1_700_000_000, letInBy: null, current: true };
const other = { device: "d2", label: "Phone", addedAt: 1_700_000_000, letInBy: null, current: false };
const here: LastUse = { device: "d1", used: 1 };

const home = (devices: object[], lacking: object | null) =>
  ({
    friends: [], requests: [], asked: [], conversations: [], conversation: null, devices,
    address: "ada@here.example", hex: "01".repeat(32), name: "Ada", notice: null,
    passwordChanged: null, newSignIns: null, listsChangedAt: null, listsFrom: null, lacking, renewalDue: false, newCode: false,
  }) as unknown as NonNullable<Screen["home"]>;

const server = { host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, member: false, out: "never", confirmed: true, heard: true } as unknown as NonNullable<Screen["server"]>;

const STORES: (KeyStoreState | "unknown" | null)[] = [
  null, "unknown", "used", "waits", "none", "failed", "signedOut", "password", "room",
];
const notice = (level: NoticeItem["level"]): NoticeItem => ({ id: level, level, name: level, text: level, actions: [] });

test("every combination of states gives the right line, unknowns included", () => {
  let seen = 0;
  let well = 0;
  // One `expect` for each of so many would take minutes.
  const wrong: string[] = [];
  for (const recoveryState of ["held", "plain", "copy", "shut", "gone", "unknown"] as Screen["recoveryState"][])
    for (const devices of [[me], [me, other]])
      for (const uses of [null, [here]])
        for (const connection of ["online", "offline"])
          for (const store of STORES)
            for (const forgets of [false, true])
            for (const asks of [undefined, false, true])
              for (const lacking of [null, { items: ["friends"], names: "friends" }])
                for (const reached of [true, false])
                  for (const standing of [[], [notice("tip")], [notice("act")], [notice("ask"), notice("tip")]]) {
                    const facts = {
                      screen: { recoveryState, home: reached ? home(devices, lacking) : null, connection },
                      uses,
                      system: store === null ? null : store === "unknown" ? undefined : { kind: null, state: store },
                      asks,
                      forgets,
                    } as Facts;
                    const line = headline(standing, checksOf(facts));
                    const first = standing.find((n) => n.level !== "tip");
                    const unknown =
                      !reached || recoveryState === "unknown" || !uses || connection !== "online" || store === "unknown" || store === "failed" || (store === "none" && asks === undefined);
                    const todo =
                      reached &&
                      (["plain", "copy"].includes(recoveryState) ||
                        (["shut", "gone"].includes(recoveryState) && devices.length < 2) ||
                        ["waits", "signedOut", "password", "room"].includes(store ?? "") ||
                        (store === "none" && asks === false) ||
                        forgets ||
                        lacking !== null);
                    const expected = first ? "notice" : todo ? "todo" : unknown ? "unknown" : "protected";
                    const right =
                      line.is === expected && (line.is !== "notice" || line.notice === first) && (!("check" in line) || line.check.text !== "");
                    if (!right) wrong.push(JSON.stringify({ facts, standing, line, expected }));
                    seen++;
                    if (line.is === "protected") well++;
                  }
  expect(wrong.slice(0, 3)).toEqual([]);
  expect(seen).toBe(6 * 2 * 2 * 2 * 9 * 2 * 3 * 2 * 2 * 4);
  expect(well).toBeGreaterThan(0);
  expect(headline([], []).is).toBe("unknown");
});

test("a device tells of a new recovery key until it counts, and seven days from when it first saw it", () => {
  const DAY = 86_400_000;
  const [due, by] = [7 * DAY, "d2"];
  const key = { key: "new", by, since: 0, due: due / 1000 };
  const at = (now: number, byPassword: typeof key | null = key) => ({ byPassword, waiting: byPassword && now < due ? byPassword : null, all: [{ device: by, label: "Phone" }] }) as unknown as AccountInfo;
  const tells = { due: due / 1000, by, device: "Phone", here: false };

  // It waits: everywhere, until its day.
  const first = seenAfter(undefined, at(DAY), true, DAY);
  expect(first).toEqual({ of: "new", at: DAY });
  expect(newKeyOf(at(DAY), first, "d1", DAY)).toEqual({ ...tells, counts: false });
  expect(newKeyOf(at(DAY), first, by, DAY)).toEqual({ ...tells, counts: false, here: true });
  expect([isOutdated(at(DAY), due - 1), isOutdated(at(DAY), due), isOutdated(at(due), due)]).toEqual([false, true, false]);
  expect([nextLook(at(DAY), first, DAY), nextLook(at(DAY), first, due - 5)]).toEqual([DAY, 5]);

  // A device that heard of it a day late goes on for that day.
  expect(newKeyOf(at(due), first, "d1", due)).toEqual({ ...tells, counts: true });
  expect(newKeyOf(at(due), first, by, due)).toBeNull();
  expect(newKeyOf(at(due), first, "d1", 8 * DAY)).toBeNull();
  expect(nextLook(at(due), first, 8 * DAY)).toBeNull();

  // Steps held back until it counted are told of all the same, and what was so
  // before this device came isn't.
  const late = seenAfter(undefined, at(30 * DAY), true, 30 * DAY);
  expect(newKeyOf(at(30 * DAY), late, "d1", 36 * DAY)).toEqual({ ...tells, counts: true });
  expect(seenAfter(undefined, at(30 * DAY), false, 30 * DAY)).toBeUndefined();

  // It goes with its device, and looking again doesn't begin anew.
  expect(seenAfter(first, at(2 * DAY, null), true, 2 * DAY)).toBeUndefined();
  expect(seenAfter(first, at(2 * DAY), false, 2 * DAY)).toBe(first);
});

test("the recovery key is asked about 30 days after it was saved, then after 90, then every 180", () => {
  const day = 86_400_000;
  const entry = (times: number) => [{ id: "asked" as const, of: "key", times, addedAt: 1000 * day }];
  expect([0, 1, 2, 3, 9].map((times) => keyAskAt(entry(times), "key")! / day - 1000)).toEqual([30, 90, 180, 180, 180]);
  // Nothing is known of a key that was never shown to be at hand, such as a new one.
  expect(keyAskAt(entry(0), "another")).toBeNull();
  expect(keyAskAt([], "key")).toBeNull();
});

// -- The page ------------------------------------------------------------------

const lock = { pin: false, digits: false, asks: false, account: false, idle: null, remote: false, remoteOffered: true };

async function open(page: Page, changed: Partial<Screen> = {}, answers: Record<string, unknown> = {}) {
  const screen = {
    ...baseScreen(), host: "here.example", atHome: true, server, home: home([me, other], null), ...changed,
  };
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `const answers = { init: { account: true }, lockState: ${JSON.stringify(lock)}, lastUses: ${JSON.stringify([here])}, ...${JSON.stringify(answers)} };
        self.asked = [];
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request);
          postMessage({ id, reply: { ok: true, value: answers[request.op] ?? null } });
          if (request.op === "init") postMessage({ type: "screen", change: { set: ${JSON.stringify(screen)} } });
        };`,
    }),
  );
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Settings", exact: true }).or(page.getByRole("button", { name: /^Your status and settings/ })).first()).toBeVisible();
}

async function privacy(page: Page) {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Settings", exact: true });
  await dialog.getByRole("button", { name: "Privacy and security", exact: true }).click();
  return dialog.getByRole("region", { name: "Privacy and security", exact: true });
}

const askedFor = (page: Page, op: string) =>
  page.workers()[0].evaluate((op) => (self as unknown as { asked: { op: string }[] }).asked.filter((r) => r.op === op), op);

/// The page in both widths, light and dark; `whole`: with all there is to scroll.
async function look(page: Page, name: string, whole = false) {
  if (!shots) return;
  const tall = (height: string) =>
    page.getByRole("dialog", { name: "Settings", exact: true }).evaluate((dialog, height) => {
      for (const el of [dialog, dialog.querySelector(".settings-surface")] as HTMLElement[])
        for (const at of ["height", "max-height"]) el.style.setProperty(at, height, "important");
    }, height);

  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: !whole ? 900 : width === 390 ? 2900 : 2400 });
    // On a phone the settings fill the screen by themselves.
    if (whole) await tall(width === 390 ? "" : "2300px");
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.waitForTimeout(400);
      await page.screenshot({ path: `${shots}/${name}-${width}-${colorScheme}.png` });
    }
  }
  if (whole) await tall("");
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize({ width: 1280, height: 900 });
}

const everything = strictOf(STRICT_CHOICES.map((choice) => ({ choice, addedAt: 1 })));
const locked = { ...lock, pin: true, digits: true, asks: true, idle: 5, remote: true };
const off = { on: false, text: true, levels: {}, push: null, refused: false };
const link = { friendLink: "https://here.example/friend#AQAQAQAQAQAQAQAQAQAQAQAQAQAQAQAQAQAQAQAQAQE&name=Ada" };
const mallory = { identity: "b", name: "Mallory", since: 1_700_000_000 };
const full = home([me, other], null);
for (const [name, says, changed, answers] of [
  ["new", "One thing to do", { recoveryState: "plain", home: home([me], null) }, link],
  ["to-do", "One thing to do", { home: { ...home([me, other], null), renewalDue: true } as unknown as Screen["home"] }, link],
  ["three", "One thing to do", { home: { ...home([me, other], null), newSignIns: { ids: [1], at: 1_700_000_000, device: "Phone" }, listsFrom: 1_700_000_000_000 } as unknown as Screen["home"] }, link],
  ["everything", "You're protected", { strict: everything, blocked: { keys: [], people: [mallory] }, home: full }, { ...link, lockState: locked }],
] as [string, string, Partial<Screen>, Record<string, unknown>][]) {
  test(`the page stands whole at both widths: ${name}`, async ({ page }) => {
    await open(page, changed, answers);
    const its = await privacy(page);
    await expect(its.getByRole("region", { name: "How you're protected" })).toContainText(says);
    await look(page, `164-${name}`, true);
    await look(page, `165-${name}-top`);
    for (const width of [1280, 390]) {
      await page.setViewportSize({ width, height: 900 });
      expect(await its.evaluate((el) => el.scrollWidth - el.clientWidth), `${width}`).toBeLessThanOrEqual(0);
    }
    if (name !== "everything") return;
    await its.getByRole("button", { name: "Make this stricter: choose…" }).click();
    await expect(page.getByRole("dialog", { name: "Make this stricter" }).getByRole("checkbox", { checked: true })).toHaveCount(STRICT_CHOICES.length);
    await look(page, "166-everything-stricter");
  });
}

test("the app asks whether the recovery key is still at hand, and takes yes for an answer", async ({ page }) => {
  await open(page, { home: { ...full, keyAskAt: Date.now() - 1000 } });
  const asks = page.getByRole("region", { name: "Recovery key", exact: true });
  await expect(asks).toContainText("Do you still have your recovery key?");
  await expect(asks.getByRole("button", { name: "Later" })).toBeVisible();
  await asks.getByRole("button", { name: "Yes" }).click();
  await expect.poll(() => askedFor(page, "keyAsked")).toHaveLength(1);
});

test("whoever misplaced the recovery key is led on from the question about it", async ({ page }) => {
  await open(page, { home: { ...full, keyAskAt: Date.now() - 1000 }, recoveryState: "held" }, { newRecoveryKey: "FRESH-KEY" });
  await page.getByRole("region", { name: "Recovery key", exact: true }).getByRole("button", { name: "I can't find it" }).click();
  await expect(page.getByRole("dialog", { name: "New recovery key" })).toContainText("FRESH-KEY");
  await expect.poll(() => askedFor(page, "newRecoveryKey")).not.toEqual([]);
  expect(await askedFor(page, "keyAsked")).toEqual([]);
});

test("the recovery key isn't asked about before its time", async ({ page }) => {
  await open(page, { home: { ...full, keyAskAt: Date.now() + 86_400_000 } });
  await expect(page.getByRole("region", { name: "Recovery key", exact: true })).toHaveCount(0);
});

test("in the Android app the page has what only a phone needs", async ({ page }) => {
  await page.addInitScript(() => {
    const answers = (state: object) => {
      const bridge = {
        onmessage: null as ((event: { data: string }) => void) | null,
        postMessage(text: string) {
          setTimeout(() => bridge.onmessage?.({ data: JSON.stringify({ id: text.split(" ")[0], ...state }) }));
        },
      };
      return bridge;
    };
    Object.assign(globalThis, {
      mooseKeys: answers({}),
      mooseFinger: answers({ state: "yes" }),
      moosePush: answers({ allowed: "yes", by: null, endpoint: null, waits: false, own: true, others: true, awake: true }),
      mooseUpdates: { open() {} },
    });
  });
  const notify = { on: true, text: true, levels: {}, push: null, refused: false };
  await open(page, { home: full, notify } as unknown as Partial<Screen>, { ...link, lockState: locked, systemState: { kind: "android", state: "used" } });
  const its = await privacy(page);
  await expect(its.getByRole("button", { name: "Open…" })).toHaveCount(1);
  await expect(its.getByLabel("How notifications reach this phone")).toHaveValue("own");
  await look(page, "167-phone", true);
});

test("the page says that all is well once everything it goes by is", async ({ page }) => {
  await open(page);
  const its = await privacy(page);
  const line = its.getByRole("region", { name: "How you're protected" });
  await expect(line).toContainText("You're protected");
  for (const name of ["Getting back in", "Where you're signed in", "Who can reach you", "What others learn", "Advanced"]) {
    await expect(its.getByRole("heading", { name, exact: true })).toHaveCount(1);
  }
  await look(page, "160-protected");
});

test("the page names what couldn't be checked, and doesn't say that all is well", async ({ page }) => {
  await open(page, {}, { lastUses: null });
  const line = (await privacy(page)).getByRole("region", { name: "How you're protected" });
  await expect(line).toContainText("Not everything could be checked");
  await expect(line).not.toContainText("You're protected");
  await look(page, "160-unknown");
});

test("the most serious notice shows alone over the app, and all of them on the page", async ({ page }) => {
  const heard = { ...home([me, other], null), renewalDue: true, listsFrom: 1_700_000_000_000 } as unknown as Screen["home"];
  await open(page, { home: heard });
  await expect(page.getByRole("region", { name: "A device signed out" })).toHaveCount(1);
  await look(page, "161-one-notice");
  const line = (await privacy(page)).getByRole("region", { name: "How you're protected" });
  await expect(line).toContainText("One thing to do");
  await expect(line).toContainText("A device signed out. Type your password to make new keys.");
  await expect(line.getByRole("list", { name: "Other notices" })).toContainText("Your saved lists last changed");
  await look(page, "161-notices");
});

test("a question about the account doesn't wait behind the disk or the server", async ({ page }) => {
  await inDesktopApp(page, () => ({ freeSpace: async () => ({ bytes: 1e8 }) }));
  const at = home([me], null);
  await open(page, { home: at });
  await expect(page.getByRole("region", { name: "This computer's disk" })).toBeVisible();
  await expect(page.locator(".shell > .banner")).toHaveCount(1);
  await expect((await privacy(page)).getByRole("region", { name: "How you're protected" })).toContainText("disk is almost full");
  for (const change of ["newSignIns", "passwordChanged"]) {
    await page.unrouteAll();
    await open(page, { home: { ...at, [change]: { ids: [1], at: 1_700_000_000, device: "Phone" } } as unknown as Screen["home"] });
    await expect(page.locator(".shell > .banner")).toHaveCount(1);
    await expect(page.getByRole("region", { name: /^(New sign-in|Your password)/ })).toBeVisible();
  }
});

test("each stricter choice stands with its cost, and is made alone or with all others", async ({ page }) => {
  await open(page);
  await (await privacy(page)).getByRole("button", { name: "Make this stricter: choose…" }).click();
  const dialog = page.getByRole("dialog", { name: "Make this stricter" });
  const boxes = dialog.getByRole("checkbox");
  await expect(boxes).toHaveCount(STRICT_CHOICES.length);
  for (const label of await dialog.locator("label.toggle").all()) await expect(label.locator("small")).not.toBeEmpty();
  await look(page, "162-stricter");
  await dialog.getByRole("checkbox", { name: "No friend requests from strangers" }).click();
  await expect.poll(() => askedFor(page, "strict")).toEqual([{ op: "strict", choices: ["noStrangers"], on: true }]);
  await dialog.getByRole("button", { name: "Turn all on" }).click();
  await expect.poll(async () => (await askedFor(page, "strict")).at(-1)).toEqual({ op: "strict", choices: [...STRICT_CHOICES], on: true });
});

test("what another stricter choice sets or keeps back is said where it shows", async ({ page }) => {
  const strict = strictOf([{ choice: "noStrangers", addedAt: 1 }, { choice: "hidePush", addedAt: 1 }]);
  const notify = { ...off, on: true };
  const text = page.getByRole("checkbox", { name: /^Show message text/ });
  const untold = page.getByText("you aren't told when someone adds you by it");
  await open(page, { notify }, link);
  await expect((await privacy(page)).getByRole("region", { name: "Your friend link" })).toBeVisible();
  await expect(untold).toHaveCount(0);
  await page.getByRole("button", { name: "Notifications", exact: true }).click();
  await expect(text).toBeChecked();
  await expect(text).toBeEnabled();
  await page.unrouteAll();
  await open(page, { notify, strict }, link);
  await expect((await privacy(page)).getByRole("region", { name: "Your friend link" })).toContainText("you aren't told when someone adds you by it");
  await look(page, "169-friend-link-no-strangers", true);
  await page.getByRole("button", { name: "Notifications", exact: true }).click();
  await expect(text).toBeDisabled();
  await expect(text).not.toBeChecked();
  await expect(page.getByText("“Hide text and sender in notifications” sets this")).toBeVisible();
  await look(page, "168-text-hidden");
});

test("a choice about the lock asks for a PIN on a device without one", async ({ page }) => {
  const strict = strictOf([{ choice: "lockAway", addedAt: 1 }]);
  await open(page, { strict });
  await expect(page.getByRole("region", { name: "Finish making this device stricter" })).toContainText("needs a PIN or password");
  await page.unrouteAll();
  await open(page, { strict }, { lockState: { ...lock, pin: true, digits: true, asks: true } });
  await (await privacy(page)).getByRole("combobox", { name: "Lock again after" }).waitFor();
  await expect(page.getByRole("combobox", { name: "Lock again after" })).toBeDisabled();
  await expect(page.getByText("Finish making this device stricter")).toHaveCount(0);
});

// -- Notifications ---------------------------------------------------------------

const talk = { ...home([me], null), conversations: [{ key: "k", kind: "direct", name: "Bea", host: "here.example", other: null, unread: false, count: 0, muted: false, call: null, replaced: false, mentions: 0, heard: true }] } as unknown as Screen["home"];
/// `says`: what the browser's own question is answered with.
async function browserAsks(page: Page, says: NotificationPermission) {
  await page.addInitScript((says) => {
    const at = globalThis as unknown as { questions: number; Notification: unknown };
    at.questions = 0;
    at.Notification = class {
      static permission = "default";
      static async requestPermission() {
        at.questions++;
        return (this.permission = says);
      }
    };
  }, says);
}

test("notifications are offered once, with the first conversation, and refusing ends it", async ({ page }) => {
  await browserAsks(page, "granted");
  const offer = page.getByRole("region", { name: "Notifications" });
  await open(page, { notify: off });
  await expect(page.getByRole("button", { name: "Settings", exact: true })).toBeVisible();
  await expect(offer).toHaveCount(0);
  await page.unrouteAll();
  await open(page, { notify: off, home: talk });
  await expect(offer).toContainText("Get notified when someone writes to you?");
  await look(page, "163-notify-offer");
  expect(await page.evaluate(() => (globalThis as unknown as { questions: number }).questions)).toBe(0);
  await offer.getByRole("button", { name: "No thanks" }).click();
  await expect(offer).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("button", { name: "Settings", exact: true })).toBeVisible();
  await page.waitForTimeout(500);
  await expect(offer).toHaveCount(0);
  expect(await askedFor(page, "notify")).toEqual([]);
});

test("only a press on the offer turns notifications on", async ({ page }) => {
  await browserAsks(page, "granted");
  await open(page, { notify: off, home: talk });
  expect(await askedFor(page, "notify")).toEqual([]);
  await page.getByRole("region", { name: "Notifications" }).getByRole("button", { name: "Turn on" }).click();
  await expect.poll(() => askedFor(page, "notify")).toEqual([{ op: "notify", on: true }]);
  await expect(page.getByRole("region", { name: "Notifications" })).toHaveCount(0);
});
