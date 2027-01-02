// What a library holds, as its messages say it (shared/library.ts), and its
// pages against a real server.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { test, expect, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { PEERS, PORT, originsOf } from "../playwright.config";
import { holdsVersion, itemsOf, mayDeleteReported, type LibraryNote, type NotedFile, type ReportedNote } from "../src/shared/library";
import type { ChatMessage } from "../src/shared/protocol";
import { fold } from "../src/shared/rich";
import { watchConsole } from "./console";
import { CHROMIUM, passkeys } from "./engine";
import { accountCode, signInCode } from "./settings";

watchConsole();

const OWNER = "owner";
const OTHER = "other";
const ROOT = 1;

const file = (name: string): NotedFile => ({ name, size: 5, sha256: "ab".repeat(32) });

function message(id: number, more: Partial<ChatMessage> = {}): ChatMessage {
  return { id, channel: 1, sender: OWNER, sentAt: id, serverTime: id, text: "", attachments: [], ref: `ref${id}`, hash: `hash${id}`, ...more };
}

const item = (kind: "releases" | "document" = "releases") => message(ROOT, { title: "Tools", text: "what it is", library: { item: kind } });

const inItem = { thread: { id: ROOT, hash: `hash${ROOT}` } };

function version(id: number, files: string[], more: Partial<ChatMessage> = {}, said: Partial<NonNullable<LibraryNote["version"]>> = {}): ChatMessage {
  const version = { preRelease: false, withdrawn: null, number: 0, madeFrom: null, ...said };
  return message(id, { ...inItem, title: `v${id}`, text: "notes", library: { version, files: files.map(file) }, ...more });
}

const addition = (id: number, to: number, files: string[], more: Partial<ChatMessage> = {}) =>
  message(id, { ...inItem, library: { addsTo: { version: to, ref: `ref${to}` }, files: files.map(file) }, ...more });

const edit = (id: number, of: number, state: NonNullable<LibraryNote["state"]>, more: Partial<ChatMessage> = {}) =>
  message(id, { ...inItem, edit: { target: of }, targetRef: `ref${of}`, title: `v${of}`, text: "notes", library: { state }, ...more });

const items = (list: ChatMessage[], mayPublish: (who: string) => boolean = () => true, me = OWNER) => itemsOf(fold(list, me, true), me, mayPublish);

const names = (list: ChatMessage[]) => items(list)[0].versions[0].files.map((f) => f.name);

test("files added by someone else are not the version's", () => {
  const list = [item(), version(2, ["a"]), addition(3, 2, ["theirs"], { sender: OTHER }), addition(4, 2, ["elsewhere"], { thread: { id: 9, hash: "hash9" } })];
  // Nor one that names another version of that number.
  list.push(message(5, { ...inItem, library: { addsTo: { version: 2, ref: "another" }, files: [file("renamed")] } }));
  expect(names(list)).toEqual(["a"]);
});

test("added files show with their version", () => {
  const list = [item(), version(2, ["a", "b"]), addition(3, 2, ["c", "A"]), version(4, ["d"])];
  const [first, second] = items(list)[0].versions;
  expect(first.files.map((f) => f.name)).toEqual(["d"]);
  expect(second.files.map((f) => [f.name, f.message, f.index])).toEqual([
    ["a", 2, 0],
    ["b", 2, 1],
    ["c", 3, 0],
  ]);
});

test("a version whose list can't be opened says so", () => {
  const broken = version(2, []);
  broken.library = { ...broken.library!, unopened: true };
  expect(items([item(), broken])[0].versions[0].unopened).toBe(true);
  expect(items([item(), version(2, ["a"])])[0].versions[0].unopened).toBe(false);
});

test("latest skips pre-releases and withdrawn ones", () => {
  const list = [item(), version(2, ["a"]), version(3, ["b"], {}, { preRelease: true }), version(4, ["c"], {}, { withdrawn: "" })];
  expect(items(list)[0].latest?.message).toBe(2);
  expect(items([item(), version(3, ["b"], {}, { preRelease: true })])[0].latest).toBe(null);
  // Of a document the highest number counts, not the last one published.
  const document = [item("document"), version(2, ["a"], {}, { number: 2 }), version(3, ["b"], {}, { number: 1 })];
  expect(items(document)[0].latest?.message).toBe(2);
});

test("two fourth versions both show and name each other", () => {
  const list = [item("document"), version(2, ["a"], {}, { number: 4 }), version(3, ["b"], { sender: OTHER }, { number: 4 }), version(4, ["c"], {}, { number: 3 })];
  const { versions, latest } = items(list)[0];
  expect(versions.map((v) => [v.message, v.beside])).toEqual([
    [3, [2]],
    [2, [3]],
    [4, []],
  ]);
  expect(latest?.message).toBe(3);
});

test("no more than 1000 files of one version show", () => {
  const many = Array.from({ length: 999 }, (_, i) => `${i}`);
  const list = [item(), version(2, many), addition(3, 2, ["last", "one too many"])];
  const files = names(list);
  expect(files).toHaveLength(1000);
  expect(files.at(-1)).toBe("last");
});

test("someone who may no longer publish keeps their versions, marked", () => {
  const list = [item(), version(2, ["a"], { sender: OTHER }), version(3, ["b"])];
  const versions = items(list, (who) => who === OWNER)[0].versions;
  expect(versions.map((v) => [v.by, v.mayPublishNow])).toEqual([
    [OWNER, true],
    [OTHER, false],
  ]);
  // An item with no version yet is its maker's alone to see.
  expect(items([item()])).toHaveLength(1);
  expect(items([item()], () => true, OTHER)).toHaveLength(0);
});

test("the newest edit alone counts", () => {
  const withdrawn = edit(3, 2, { preRelease: false, withdrawn: "crashes" });
  const back = edit(4, 2, { preRelease: true, withdrawn: null });
  // Another member's changes nothing.
  const theirs = edit(5, 2, { preRelease: false, withdrawn: "" }, { sender: OTHER });
  const [v] = items([item(), version(2, ["a"]), withdrawn, back, theirs])[0].versions;
  expect([v.preRelease, v.withdrawn]).toEqual([true, null]);
  const [before] = items([item(), version(2, ["a"]), withdrawn])[0].versions;
  expect([before.preRelease, before.withdrawn]).toEqual([false, "crashes"]);
  expect(before.files.map((f) => f.name)).toEqual(["a"]);
});

/// An edit of the item's first message, as `sender` sends it.
const rename = (id: number, title: string, text: string, sender = OWNER) =>
  message(id, { ...inItem, sender, edit: { target: ROOT }, targetRef: `ref${ROOT}`, title, text });

test("an edited item shows its newest name and about", () => {
  const list = [item(), version(2, ["a"]), rename(3, "Toolbox", "new words"), rename(4, "Kit", "")];
  const [kit] = items(list);
  expect([kit.name, kit.about, kit.kind]).toEqual(["Kit", "", "releases"]);
  expect(kit.versions).toHaveLength(1);
});

test("somebody else's edit of an item changes nothing", () => {
  const [its] = items([item(), version(2, ["a"]), rename(3, "Theirs", "mine now", OTHER)]);
  expect([its.name, its.about]).toEqual(["Tools", "what it is"]);
});

test("a withdrawal undone makes the version the latest again", () => {
  const list = [item(), version(2, ["a"]), version(3, ["b"]), edit(4, 3, { preRelease: false, withdrawn: "crashes" })];
  expect(items(list)[0].latest?.message).toBe(2);
  const [back] = items([...list, edit(5, 3, { preRelease: false, withdrawn: null })]);
  expect(back.latest?.message).toBe(3);
  expect(back.latest?.withdrawn).toBe(null);
});

test("a report of an item's edit offers no delete", () => {
  const state = { preRelease: false, withdrawn: null };
  const ofItem: ReportedNote = { edit: { version: null } };
  const ofVersion: ReportedNote = { edit: { version: state } };
  expect(mayDeleteReported(ofItem, true, item())).toBe(false);
  expect(mayDeleteReported(ofItem, true, null)).toBe(false);
  // Marked as a version's by a changed app.
  expect(mayDeleteReported(ofVersion, true, item())).toBe(false);
  expect(mayDeleteReported(ofVersion, true, version(2, ["a"]))).toBe(true);
  // The version isn't here, so its edit doesn't go alone.
  expect(mayDeleteReported(ofVersion, true, null)).toBe(false);
  expect(mayDeleteReported(ofVersion, true, version(2, ["a"], { deleted: true }))).toBe(false);
  expect(mayDeleteReported(null, true, version(2, ["a"]))).toBe(false);
  // A chat's edit is deleted as before.
  expect(mayDeleteReported(null, false, null)).toBe(true);
});

test("a version not listed still counts against deleting its item", () => {
  expect(holdsVersion([item(), version(2, ["a"], { deleting: true })], ROOT)).toBe(true);
  expect(holdsVersion([item(), version(2, ["a"], { deleted: true })], ROOT)).toBe(false);
  expect(holdsVersion([item()], ROOT)).toBe(false);
});

// -- The pages ------------------------------------------------------------------

const AT = PORT + 85;
const ORIGIN = `http://localhost:${AT}`;
const DB = `${process.env.E2E_DB ?? "moose_e2e"}_library`;
const PASSWORD = "correct horse battery";
const databaseUrl = () => `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${DB}`;

async function startServer(): Promise<ChildProcess> {
  execFileSync("psql", [process.env.MOOSE_TEST_DATABASE_URL!, "-qc", `DROP DATABASE IF EXISTS ${DB} WITH (FORCE)`, "-c", `CREATE DATABASE ${DB}`]);
  const media = `${tmpdir()}/moose_e2e_media_${DB}`;
  mkdirSync(media, { recursive: true });
  const server = spawn("../target/debug/moosed", ["serve"], {
    env: {
      ...process.env,
      MOOSE_DATABASE_URL: databaseUrl(),
      MOOSE_DOMAIN: "localhost",
      MOOSE_LISTEN: `127.0.0.1:${AT}`,
      MOOSE_WEB_ORIGIN: ORIGIN,
      MOOSE_WEB_DIR: "dist",
      MOOSE_MEDIA_DIR: media,
      MOOSE_PEER_ORIGINS: `${PEERS},${originsOf([{ domain: "localhost", port: AT }])}`,
    },
    stdio: "ignore",
  });
  await expect.poll(() => fetch(`http://127.0.0.1:${AT}/healthz`).then((r) => r.ok, () => false), { timeout: 30_000 }).toBe(true);
  return server;
}

/// A browser profile. It saves files through a private copy, which ends in a
/// download a test can read, and keeps hold of the app's worker, to ask it
/// what no button does.
async function person(browser: Browser): Promise<{ context: BrowserContext; page: Page }> {
  const context = await browser.newContext();
  await context.addInitScript(() => {
    Object.assign(window, { showSaveFilePicker: undefined });
    const seen: Record<string, number> = {};
    const walk = (x: unknown) => {
      if (!x || typeof x !== "object") return;
      const o = x as Record<string, unknown>;
      if (typeof o.id === "number" && typeof o.name === "string" && "kind" in o) seen[o.name] = o.id;
      for (const v of Object.values(o)) walk(v);
    };
    const Real = Worker;
    const tapped = class extends Real {
      constructor(url: string | URL, options?: WorkerOptions) {
        super(url, options);
        if (!/\/worker-[\w-]+\.js/.test(String(url))) return;
        Object.assign(window, { engine: this, channelIds: seen });
        this.addEventListener("message", (e: MessageEvent) => {
          if (e.data?.type === "screen") walk(e.data.change);
        });
      }
    };
    Object.assign(window, { Worker: tapped });
  });
  const page = await context.newPage();
  await passkeys(page);
  return { context, page };
}

/// Asks the page's worker for `request` in the channel `name`, and answers
/// whether it was done.
const asks = (page: Page, name: string, request: object) =>
  page.evaluate(
    ([name, request]) => {
      const { engine, channelIds } = window as unknown as { engine: Worker; channelIds: Record<string, number> };
      return new Promise<boolean>((done) => {
        engine.addEventListener("message", (e: MessageEvent) => {
          if (e.data?.id === -1) done(e.data.reply.ok);
        });
        engine.postMessage({ id: -1, request: { ...(request as object), channel: channelIds[name as string] } });
      });
    },
    [name, request] as const,
  );

async function enters(page: Page, link: string, name: string, password?: string) {
  await page.goto(link);
  const founds = link.includes("/claim#");
  if (founds) await page.getByLabel("Community name").fill("Book club");
  await page.getByLabel("What should people call you?").fill(name);
  if (password) await page.getByLabel("Choose a password").fill(password);
  else await page.getByRole("button", { name: "Use a passkey instead" }).click();
  await page.getByRole("button", { name: founds ? "Create community" : "Join Book club" }).click();
  await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
}

const agree = (page: Page) => page.getByRole("alertdialog").locator(".actions > button").last().click();

/// Whatever it says is unread there.
const channelButton = (page: Page, name: string) => page.getByRole("button", { name: new RegExp(`^${name} \\(library\\)(\\W.*)?$`) });
const library = (page: Page, name = "downloads") => page.getByRole("region", { name: `Library ${name}` });

/// Shows the list of the library `name`, from wherever the page is.
async function openLibrary(page: Page, name = "downloads") {
  const back = page.getByRole("button", { name: `Back to #${name}` });
  if (await back.isVisible()) await back.click();
  else await channelButton(page, name).click({ timeout: 30_000 });
  await expect(library(page, name)).toBeVisible();
}

const row = (page: Page, item: string) => library(page).getByRole("button", { name: new RegExp(`^${item}`) });

async function openItem(page: Page, item: string) {
  await openLibrary(page);
  await row(page, item).click({ timeout: 60_000 });
  await expect(page.getByRole("heading", { name: item, level: 1 })).toBeVisible();
}

async function createLibrary(page: Page, name: string, roles: string[] = []) {
  await page.getByRole("button", { name: "Create channel", exact: true }).click();
  await page.getByRole("radio", { name: "Library" }).check();
  await page.getByLabel("Channel name").fill(name);
  for (const role of roles) await page.getByRole("group", { name: "Who can publish?" }).getByRole("checkbox", { name: role }).check();
  await page.getByRole("button", { name: "Create channel" }).last().click();
  await expect(channelButton(page, name)).toBeVisible({ timeout: 30_000 });
}

async function newItem(page: Page, kind: "Releases" | "Document", name: string) {
  await page.getByRole("button", { name: "New item" }).click();
  const dialog = page.getByRole("dialog", { name: "New item" });
  await dialog.getByRole("radio", { name: kind }).check();
  await dialog.getByLabel("Name", { exact: true }).fill(name);
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("heading", { name, level: 1 })).toBeVisible({ timeout: 30_000 });
}

interface Chosen {
  name: string;
  mimeType: string;
  buffer: Buffer;
}
const chosen = (name: string, size = 3000): Chosen => ({ name, mimeType: "application/octet-stream", buffer: randomBytes(size) });

const publishing = (page: Page, title: string) => page.getByRole("dialog", { name: title });

/// Fills in the form that `title` names, open already, and publishes.
async function publishes(page: Page, title: string, files: Chosen[], version?: string, notes?: string) {
  const dialog = publishing(page, title);
  await dialog.getByLabel(/^Files? to publish$/).setInputFiles(files);
  if (version !== undefined) await dialog.getByLabel("Version name").fill(version);
  if (notes !== undefined) await dialog.getByLabel(/^What('s new| changed)$/).fill(notes);
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(dialog).toHaveCount(0, { timeout: 120_000 });
}

async function release(page: Page, files: Chosen[], version: string, notes = "notes") {
  await page.getByRole("button", { name: "New release" }).click();
  await publishes(page, "New release", files, version, notes);
}

const versionOf = (page: Page, name: string) => page.getByRole("listitem", { name, exact: true });

/// The bytes of `file` as the page saves them.
async function downloads(page: Page, version: Locator, file: string, warns?: string): Promise<Buffer> {
  const saved = page.waitForEvent("download");
  await version.getByRole("button", { name: `Download ${file}` }).click({ timeout: 60_000 });
  if (warns !== undefined) {
    await expect(page.getByRole("alertdialog")).toContainText(warns);
    await agree(page);
  }
  const download = await saved;
  expect(download.suggestedFilename()).toBe(file);
  return readFileSync((await download.path())!);
}

test.describe.serial("a library's pages", () => {
  test.skip(!CHROMIUM, "what differs between engines is how a file is saved, which save.spec.ts tries in each");

  let server: ChildProcess;
  let ada: Page;
  let erin: Page;
  let erins: BrowserContext;
  let invite: string;

  test.afterAll(async () => {
    server?.kill();
  });

  test("two members publish, update, withdraw and download a release, byte for byte", async ({ browser }) => {
    server = await startServer();
    const out = execFileSync("../target/debug/moosed", ["claim-link"], { env: { ...process.env, MOOSE_DATABASE_URL: databaseUrl(), MOOSE_DOMAIN: "localhost" } }).toString();
    ({ page: ada } = await person(browser));
    await enters(ada, `${ORIGIN}/claim#${out.match(/claim#(\S+)/)![1]}`, "Ada");
    await ada.getByRole("button", { name: "Invite people" }).click();
    invite = await ada.getByLabel("Community invite link").inputValue();
    await ada.getByRole("button", { name: "Close" }).click();
    ({ page: erin, context: erins } = await person(browser));
    await enters(erin, invite, "Erin", PASSWORD);

    await ada.getByRole("button", { name: "Community settings" }).click();
    await ada.getByRole("button", { name: "Roles", exact: true }).click();
    await ada.getByRole("button", { name: "New role…" }).click();
    await ada.getByLabel("New role name").fill("Makers");
    await ada.getByRole("button", { name: "Create", exact: true }).click();
    await ada.getByRole("button", { name: "Close" }).click();
    await ada.getByRole("complementary", { name: "Members" }).locator('button[title="erin@localhost"]').click();
    await ada.getByRole("checkbox", { name: "Makers" }).check();
    await ada.getByRole("button", { name: "Close" }).click();
    await createLibrary(ada, "downloads", ["Makers"]);

    await openLibrary(ada);
    await newItem(ada, "Releases", "Tools");
    const setup = chosen("setup.bin", 300_000);
    const deb = chosen("tools.deb");
    await release(ada, [setup, deb], "1.0", "the first");

    await openLibrary(erin);
    await expect(row(erin, "Tools")).toContainText("latest 1.0", { timeout: 60_000 });
    await expect(row(erin, "Tools")).toContainText("2 files");
    await openItem(erin, "Tools");
    const first = versionOf(erin, "1.0");
    await expect(first).toContainText("the first");
    expect((await downloads(erin, first, "setup.bin")).equals(setup.buffer)).toBe(true);
    expect((await downloads(erin, first, "tools.deb")).equals(deb.buffer)).toBe(true);
    await first.getByText("Details").first().click();
    await expect(first.getByText(createHash("sha256").update(setup.buffer).digest("hex"))).toBeVisible();
    // Another's version is theirs to change.
    await expect(first.getByRole("button", { name: "Edit" })).toHaveCount(0);
    await expect(first.getByRole("button", { name: "Delete" })).toHaveCount(0);
    await expect(first.getByRole("button", { name: "Add files" })).toHaveCount(0);

    // Erin publishes the next, having published nothing here before.
    await erin.getByRole("button", { name: "New release" }).click();
    await expect(publishing(erin, "New release").getByText("The server can tell that you published here, but not what.")).toBeVisible();
    const next = chosen("setup.bin");
    await publishes(erin, "New release", [next], "1.1", "the second");
    await openItem(ada, "Tools");
    await expect(versionOf(ada, "1.1").getByText("Latest")).toBeVisible({ timeout: 60_000 });
    expect((await downloads(ada, versionOf(ada, "1.1"), "setup.bin")).equals(next.buffer)).toBe(true);

    // Ada changes the notes of hers, and adds a file.
    await versionOf(ada, "1.0").getByRole("button", { name: "Edit" }).click();
    await ada.getByRole("dialog", { name: "Edit 1.0" }).getByLabel("What's new").fill("the first, explained");
    await ada.getByRole("dialog", { name: "Edit 1.0" }).getByRole("button", { name: "Save" }).click();
    const late = chosen("late.txt");
    await versionOf(ada, "1.0").getByRole("button", { name: "Add files" }).click();
    await publishes(ada, "Add files to 1.0", [late]);
    await expect(first).toContainText("the first, explained", { timeout: 60_000 });
    expect((await downloads(erin, first, "late.txt")).equals(late.buffer)).toBe(true);

    await openItem(erin, "Tools");
    await versionOf(erin, "1.1").getByRole("button", { name: "Withdraw" }).click();
    await erin.getByRole("dialog", { name: "Withdraw 1.1" }).getByLabel("Reason").fill("crashes at start");
    await erin.getByRole("dialog", { name: "Withdraw 1.1" }).getByRole("button", { name: "Withdraw" }).click();
    const withdrawn = versionOf(ada, "1.1");
    await expect(withdrawn).toContainText("Withdrawn: crashes at start", { timeout: 60_000 });
    await expect(versionOf(ada, "1.0").getByText("Latest")).toBeVisible();
    expect((await downloads(ada, withdrawn, "setup.bin", "Withdrawn: crashes at start.")).equals(next.buffer)).toBe(true);

    // A publisher deletes their own, and whoever manages messages another's.
    await release(erin, [chosen("gone.txt")], "1.2");
    await expect(versionOf(ada, "1.2")).toBeVisible({ timeout: 60_000 });
    await versionOf(erin, "1.2").getByRole("button", { name: "Delete" }).click();
    await expect(erin.getByRole("alertdialog")).toContainText("1 file goes with it, for good. You can't undo this.");
    await agree(erin);
    await expect(versionOf(ada, "1.2")).toHaveCount(0, { timeout: 60_000 });
    await withdrawn.getByRole("button", { name: "Delete" }).click();
    await agree(ada);
    await expect(versionOf(erin, "1.1")).toHaveCount(0, { timeout: 60_000 });
    await expect(versionOf(erin, "1.0")).toBeVisible();
  });

  test("a document gets its next number, and two at once are both kept", async () => {
    await openLibrary(ada);
    await newItem(ada, "Document", "Rules");
    await ada.getByRole("button", { name: "Upload new version" }).click();
    await publishes(ada, "Upload new version", [chosen("rules.txt")], undefined, "the first");
    await expect(versionOf(ada, "Version 1")).toBeVisible({ timeout: 30_000 });
    await openItem(erin, "Rules");
    await expect(versionOf(erin, "Version 1")).toBeVisible({ timeout: 60_000 });

    // Both begin from the first, before either has published.
    for (const page of [ada, erin]) await page.getByRole("button", { name: "Upload new version" }).click();
    await publishes(ada, "Upload new version", [chosen("rules.txt")], undefined, "Ada's");
    await publishes(erin, "Upload new version", [chosen("rules.txt")], undefined, "Erin's");
    for (const page of [ada, erin]) {
      await expect(versionOf(page, "Version 2")).toHaveCount(2, { timeout: 60_000 });
      await expect(page.getByText("Two people made version 2. Both are kept.")).toHaveCount(2);
    }

    // A file dropped on the document is its next version.
    const dropped = await ada.evaluateHandle(() => {
      const data = new DataTransfer();
      data.items.add(new File(["dropped"], "dropped.txt"));
      return data;
    });
    const page = ada.locator(".library");
    await page.dispatchEvent("dragover", { dataTransfer: dropped });
    await page.dispatchEvent("drop", { dataTransfer: dropped });
    const dialog = publishing(ada, "Upload new version");
    await expect(dialog.getByRole("list", { name: "Chosen files" })).toContainText("dropped.txt");
    await dialog.getByRole("button", { name: "Publish" }).click();
    await expect(versionOf(ada, "Version 3")).toBeVisible({ timeout: 60_000 });
  });

  test("a new member sees the latest version in the list", async ({ browser }) => {
    await openItem(ada, "Tools");
    await release(ada, [chosen("setup.bin")], "2.0");
    const { page: sam } = await person(browser);
    await enters(sam, invite, "Sam");
    await openLibrary(sam);
    await expect(row(sam, "Tools")).toContainText("latest 2.0", { timeout: 90_000 });
    await expect(row(sam, "Rules")).toContainText("version 3", { timeout: 60_000 });
    // Sam holds no role picked, so may only read.
    await expect(sam.getByRole("button", { name: "New item" })).toHaveCount(0);
    await sam.context().close();
  });

  test("nobody but administrators can publish until roles are picked", async () => {
    await createLibrary(ada, "papers");
    await openLibrary(ada, "papers");
    await expect(ada.getByRole("button", { name: "New item" })).toBeEnabled({ timeout: 30_000 });
    await openLibrary(erin, "papers");
    await expect(erin.getByText("Nothing is in papers yet.")).toBeVisible({ timeout: 30_000 });
    await expect(erin.getByRole("button", { name: "New item" })).toHaveCount(0);
    // Asked for all the same, it is refused.
    expect(await asks(erin, "papers", { op: "createItem", kind: "releases", name: "Sneaked", about: "" })).toBe(false);
    await ada.reload();
    await openLibrary(ada, "papers");
    await expect(ada.getByText("Nothing is in papers yet.")).toBeVisible({ timeout: 30_000 });
  });

  test("a publication cut off by closing the app can be continued or deleted, and on another device only deleted", async ({ browser }) => {
    const small = chosen("notes.txt", 100);
    const big: Chosen = { name: "big.bin", mimeType: "application/octet-stream", buffer: Buffer.alloc(40_000_000) };
    for (let at = 0; at < big.buffer.length; at += 4096) big.buffer.writeUInt32LE(at + 1, at);
    // Through files: the browser takes no more than 50 MB from memory.
    const path = (f: Chosen) => {
      const at = test.info().outputPath(f.name);
      writeFileSync(at, f.buffer);
      return at;
    };
    const paths = [path(small), path(big)];

    /// Publishes both from `page`, and closes it with the large one half up.
    const cutOff = async (page: Page, version: string) => {
      let pieces = 0;
      let reached!: () => void;
      const half = new Promise<void>((done) => (reached = done));
      await erins.route("**/v1/media/**", async (route) => {
        const range = route.request().headers()["content-range"] ?? "";
        const large = Number(range.split("/")[1]) > 1_000_000 && !range.startsWith("bytes *");
        // The second piece never arrives.
        if (route.request().method() !== "PUT" || !large || ++pieces !== 2) return route.continue();
        reached();
      });
      await page.getByRole("button", { name: "New release" }).click();
      const dialog = publishing(page, "New release");
      await dialog.getByLabel("Files to publish").setInputFiles(paths);
      await dialog.getByLabel("Version name").fill(version);
      await dialog.getByRole("button", { name: "Publish" }).click();
      await half;
      await page.close();
      await erins.unroute("**/v1/media/**");
    };
    const again = async () => {
      const page = await erins.newPage();
      await passkeys(page);
      await page.goto(ORIGIN);
      await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
      return page;
    };

    await openLibrary(erin);
    await newItem(erin, "Releases", "Field kit");
    await cutOff(erin, "9.0");

    // Erin's other device, signed in by password, can only delete it.
    const code = await accountCode(erin);
    const other = await browser.newContext();
    const laptop = await other.newPage();
    await laptop.goto(ORIGIN);
    await laptop.getByLabel("Your name here").fill("erin");
    await laptop.getByRole("textbox", { name: "Password" }).fill(PASSWORD);
    await signInCode(laptop, code);
    await laptop.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(laptop.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await openLibrary(laptop);
    const left = laptop.getByRole("region", { name: /^Unfinished: / });
    await expect(left).toContainText("It was begun on another device: it can only be deleted here.", { timeout: 60_000 });
    await expect(left.getByRole("button", { name: "Continue" })).toHaveCount(0);
    await expect(left.getByRole("button", { name: "Delete" })).toBeVisible();

    erin = await again();
    await openItem(erin, "Field kit");
    const here = erin.getByRole("region", { name: "Unfinished: Field kit" });
    await expect(here).toContainText("1 of 2 files up.", { timeout: 60_000 });
    const chooser = erin.waitForEvent("filechooser");
    await here.getByRole("button", { name: "Continue" }).click();
    await (await chooser).setFiles(paths);
    await expect(versionOf(erin, "9.0")).toBeVisible({ timeout: 120_000 });
    await expect(here).toHaveCount(0);
    await openItem(ada, "Field kit");
    const done = versionOf(ada, "9.0");
    expect((await downloads(ada, done, "big.bin")).equals(big.buffer)).toBe(true);
    expect((await downloads(ada, done, "notes.txt")).equals(small.buffer)).toBe(true);

    // Another, given up from the other device.
    await cutOff(erin, "9.1");
    await laptop.reload();
    await openLibrary(laptop);
    await left.getByRole("button", { name: "Delete" }).click({ timeout: 60_000 });
    await agree(laptop);
    await expect(left).toHaveCount(0, { timeout: 30_000 });
    erin = await again();
    await openItem(erin, "Field kit");
    await expect(versionOf(erin, "9.0")).toBeVisible({ timeout: 60_000 });
    await expect(erin.getByRole("region", { name: /^Unfinished: / })).toHaveCount(0);
    await expect(versionOf(erin, "9.1")).toHaveCount(0);
    await other.close();
  });

  test("following an item notifies once of its next version, whatever its size", async () => {
    await openItem(erin, "Tools");
    await erin.getByRole("button", { name: "Follow this item" }).click();
    const follow = erin.getByRole("checkbox", { name: /^Follow/ });
    // She published there, and so follows it until she says otherwise.
    await expect(follow).toBeChecked();
    await follow.uncheck();
    await expect(follow).not.toBeChecked();
    await follow.check();
    await expect(follow).toBeChecked();
    await erin.keyboard.press("Escape");
    // The browser's Notification, recorded, with permission given.
    await erin.evaluate(() => {
      const shown: (string | undefined)[] = [];
      class Recorded {
        static permission = "granted";
        static requestPermission = () => Promise.resolve("granted");
        onclick: (() => void) | null = null;
        constructor(_title: string, options?: { body?: string }) {
          shown.push(options?.body);
        }
        close() {}
      }
      Object.assign(window, { Notification: Recorded, shownNotifications: shown });
    });
    const shown = () => erin.evaluate(() => (window as unknown as { shownNotifications: string[] }).shownNotifications);
    await erin.getByRole("button", { name: "Settings", exact: true }).click();
    const settings = erin.getByRole("dialog", { name: "Settings", exact: true });
    await settings.getByRole("button", { name: "Notifications", exact: true }).click();
    await settings.getByRole("checkbox", { name: /Show notifications/ }).check();
    await settings.getByRole("button", { name: "Close" }).click();
    await erin.getByRole("button", { name: "general", exact: true }).click();
    await erin.evaluate(() => {
      document.hasFocus = () => false;
      window.dispatchEvent(new Event("blur"));
    });

    await openItem(ada, "Tools");
    await release(
      ada,
      Array.from({ length: 12 }, (_, i) => chosen(`part-${i}.bin`, 100)),
      "3.0",
      "twelve files",
    );
    await expect.poll(shown, { timeout: 60_000 }).toEqual(["twelve files"]);
    // The next one comes alone too, so the first raised nothing more.
    await release(ada, [chosen("one.bin", 100)], "3.1", "one file");
    await expect.poll(shown, { timeout: 60_000 }).toEqual(["twelve files", "one file"]);
  });

  test("the maker renames an item, and a withdrawal is undone", async ({ browser }) => {
    await openLibrary(ada);
    await newItem(ada, "Releases", "Draft");
    await release(ada, [chosen("draft.bin", 100)], "0.1", "early");
    await openLibrary(erin);
    await expect(row(erin, "Draft")).toContainText("latest 0.1", { timeout: 60_000 });

    // Erin stays on the list, and never opens it.
    await ada.locator(".library-tools").getByRole("button", { name: "Edit" }).click();
    const dialog = ada.getByRole("dialog", { name: "Edit item" });
    await dialog.getByLabel("Name", { exact: true }).fill("Nightly builds");
    await dialog.getByLabel("About").fill("built each night");
    await dialog.getByRole("button", { name: "Save" }).click();
    await expect(dialog).toHaveCount(0, { timeout: 30_000 });
    await expect(ada.getByRole("heading", { name: "Nightly builds", level: 1 })).toBeVisible({ timeout: 30_000 });
    await expect(row(erin, "Nightly builds")).toContainText("latest 0.1", { timeout: 60_000 });
    await expect(row(erin, "Draft")).toHaveCount(0);
    // One who joins later hears of the name from the list too.
    const { page: kim } = await person(browser);
    await enters(kim, invite, "Kim");
    await openLibrary(kim);
    await expect(row(kim, "Nightly builds")).toBeVisible({ timeout: 90_000 });
    await kim.context().close();
    // Search finds it by the new name.
    await erin.getByRole("button", { name: "Search messages" }).click();
    await erin.getByRole("searchbox", { name: "Search messages" }).fill("nightly");
    await expect(erin.getByRole("list", { name: "Matches" })).toContainText("Nightly builds", { timeout: 60_000 });
    await erin.getByRole("dialog", { name: /^Search/ }).getByRole("button", { name: "Close" }).click();

    await openItem(erin, "Nightly builds");
    await expect(erin.getByText("built each night")).toBeVisible();
    await expect(erin.locator(".library-tools").getByRole("button", { name: "Edit" })).toHaveCount(0);

    const mine = versionOf(ada, "0.1");
    const theirs = versionOf(erin, "0.1");
    await mine.getByRole("button", { name: "Withdraw", exact: true }).click();
    await ada.getByRole("dialog", { name: "Withdraw 0.1" }).getByLabel("Reason").fill("broken");
    await ada.getByRole("dialog", { name: "Withdraw 0.1" }).getByRole("button", { name: "Withdraw" }).click();
    await expect(theirs).toContainText("Withdrawn: broken", { timeout: 60_000 });
    await expect(theirs.getByText("Latest")).toHaveCount(0);
    await expect(theirs.getByRole("button", { name: "Undo withdrawal" })).toHaveCount(0);
    // Other notes leave it withdrawn.
    await mine.getByRole("button", { name: "Edit" }).click();
    await ada.getByRole("dialog", { name: "Edit 0.1" }).getByLabel("What's new").fill("early, explained");
    await ada.getByRole("dialog", { name: "Edit 0.1" }).getByRole("button", { name: "Save" }).click();
    await expect(theirs).toContainText("early, explained", { timeout: 60_000 });
    await expect(theirs).toContainText("Withdrawn: broken");
    await mine.getByRole("button", { name: "Undo withdrawal" }).click();
    await expect(theirs).not.toContainText("Withdrawn", { timeout: 60_000 });
    await expect(theirs.getByText("Latest")).toBeVisible();
    // It downloads with no warning now.
    await downloads(erin, theirs, "draft.bin");
  });

  test("a member reports a version and an item, and the moderator deals with both from the report", async ({ browser }) => {
    const plugin = chosen("plugin.bin", 100);
    await openLibrary(erin);
    await newItem(erin, "Releases", "Plugins");
    await release(erin, [plugin], "5.0", "does something odd");
    await expect(versionOf(erin, "5.0").getByRole("button", { name: "Report…" })).toHaveCount(0);
    const { page: rob } = await person(browser);
    await enters(rob, invite, "Rob");
    await openItem(rob, "Plugins");

    const report = async (button: Locator, title: string, quoted: string) => {
      await button.click({ timeout: 60_000 });
      const dialog = rob.getByRole("dialog", { name: title });
      await expect(dialog.getByRole("blockquote")).toContainText(quoted);
      await dialog.getByLabel("Anything moderators should know (optional)").fill("it wipes the disk");
      await dialog.getByRole("button", { name: "Send report" }).click();
      await expect(dialog).toHaveCount(0, { timeout: 30_000 });
    };
    await report(versionOf(rob, "5.0").getByRole("button", { name: "Report…" }), "Report version 5.0", "does something odd");

    const reports = ada.getByRole("dialog", { name: "Reports" });
    const open = () => ada.getByRole("button", { name: "Reports (1)" }).click({ timeout: 60_000 });
    /// Closes the dialog and reads the reports anew, until none is open.
    const gone = async () => {
      await ada.getByRole("button", { name: /^Reports/ }).click();
      await expect(reports.getByText("No open reports.")).toBeVisible({ timeout: 60_000 });
      await reports.getByRole("button", { name: "Close", exact: true }).click();
    };
    await open();
    for (const said of ["Release 5.0", "does something odd", "plugin.bin", createHash("sha256").update(plugin.buffer).digest("hex"), "it wipes the disk"]) {
      await expect(reports).toContainText(said, { timeout: 60_000 });
    }
    await reports.getByRole("button", { name: "Open item" }).click();
    await expect(ada.getByRole("heading", { name: "Plugins", level: 1 })).toBeVisible({ timeout: 30_000 });
    await expect(versionOf(ada, "5.0")).toBeVisible({ timeout: 60_000 });
    await open();
    await reports.getByRole("button", { name: "Close report" }).click();
    await expect(reports.getByText("No open reports.")).toBeVisible({ timeout: 60_000 });
    await reports.getByRole("button", { name: "Close", exact: true }).click();

    // The notes are changed: a report shows them as they are now.
    await versionOf(erin, "5.0").getByRole("button", { name: "Edit" }).click();
    await erin.getByRole("dialog", { name: "Edit 5.0" }).getByLabel("What's new").fill("now much worse");
    await erin.getByRole("dialog", { name: "Edit 5.0" }).getByRole("button", { name: "Save" }).click();
    await expect(versionOf(rob, "5.0")).toContainText("now much worse", { timeout: 60_000 });
    await report(versionOf(rob, "5.0").getByRole("button", { name: "Report…" }), "Report version 5.0", "now much worse");
    await open();
    await expect(reports).toContainText("now much worse", { timeout: 60_000 });
    await expect(reports).toContainText("Changed since it was published");
    await expect(reports.getByRole("list", { name: "Reported files" })).toHaveCount(0);
    await reports.getByRole("button", { name: "Open item" }).click();
    await expect(ada.getByRole("heading", { name: "Plugins", level: 1 })).toBeVisible({ timeout: 30_000 });
    await expect(versionOf(ada, "5.0")).toContainText("now much worse", { timeout: 60_000 });
    await open();
    await reports.getByRole("button", { name: "Delete version" }).click();
    await agree(ada);
    await expect(versionOf(erin, "5.0")).toHaveCount(0, { timeout: 60_000 });
    await reports.getByRole("button", { name: "Close", exact: true }).click();
    await gone();

    // A renamed item is reported by its new name.
    await erin.locator(".library-tools").getByRole("button", { name: "Edit" }).click();
    await erin.getByRole("dialog", { name: "Edit item" }).getByLabel("Name", { exact: true }).fill("Rude name");
    await erin.getByRole("dialog", { name: "Edit item" }).getByRole("button", { name: "Save" }).click();
    await expect(rob.getByRole("heading", { name: "Rude name", level: 1 })).toBeVisible({ timeout: 60_000 });
    await report(rob.locator(".library-tools").getByRole("button", { name: "Report…" }), "Report item", "Rude name");
    await open();
    await expect(reports).toContainText("Rude name", { timeout: 60_000 });
    await expect(reports).toContainText("Changed since it was published");
    await expect(reports).toContainText("An item with versions can't be deleted.");
    await expect(reports.getByRole("button", { name: /^Delete/ })).toHaveCount(0);
    await reports.getByRole("button", { name: "Open item" }).click();
    await ada.getByRole("button", { name: "Delete item" }).click({ timeout: 60_000 });
    await agree(ada);
    await expect(ada.getByRole("button", { name: "Delete item" })).toHaveCount(0, { timeout: 60_000 });
    await gone();
    await rob.context().close();
  });

  test("a library works by keyboard and at 360 px", async () => {
    await ada.setViewportSize({ width: 360, height: 700 });
    /// Comes to `to` by the Tab key, and presses Enter.
    const press = async (to: Locator) => {
      await expect(to).toBeVisible({ timeout: 30_000 });
      await expect(to).toBeEnabled();
      for (let i = 0; i < 150 && !(await to.evaluate((e) => e === document.activeElement)); i++) await ada.keyboard.press("Tab");
      await expect(to).toBeFocused();
      await ada.keyboard.press("Enter");
    };
    /// Nothing is wider than the window, and no button is out of it.
    const fits = async () => {
      expect(await ada.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
      const out = await ada.locator(".library, dialog[open]").evaluateAll((boxes) =>
        boxes.flatMap((box) => [
          ...(box.scrollWidth > box.clientWidth ? [box.className] : []),
          ...[...box.querySelectorAll("button")].filter((b) => b.getBoundingClientRect().right > innerWidth).map((b) => b.textContent),
        ]),
      );
      expect(out).toEqual([]);
    };

    await ada.reload();
    const back = ada.getByRole("button", { name: "Channels" });
    await expect(back.or(channelButton(ada, "downloads")).first()).toBeVisible({ timeout: 30_000 });
    if (await back.isVisible()) await press(back);
    await press(channelButton(ada, "downloads"));
    await expect(library(ada)).toBeVisible();
    await fits();
    await press(ada.getByRole("button", { name: "New item" }));
    await ada.keyboard.type("Keys with a rather long name that has to wrap somewhere");
    await ada.keyboard.press("Enter");
    await expect(ada.getByRole("heading", { level: 1, name: /^Keys with/ })).toBeVisible({ timeout: 30_000 });

    await press(ada.getByRole("button", { name: "New release" }));
    const file = chosen(`${"a-very-long-file-name-".repeat(5)}.txt`);
    const dialog = publishing(ada, "New release");
    const chooser = ada.waitForEvent("filechooser");
    await press(dialog.getByRole("button", { name: "Choose files" }));
    await (await chooser).setFiles(file);
    await fits();
    const name = dialog.getByLabel("Version name");
    await name.focus();
    await ada.keyboard.type("1.0");
    await press(dialog.getByRole("button", { name: "Publish" }));
    await expect(dialog).toHaveCount(0, { timeout: 60_000 });
    const version = versionOf(ada, "1.0");
    await press(version.getByText("Details"));
    await expect(version.getByText(createHash("sha256").update(file.buffer).digest("hex"))).toBeVisible();
    await fits();
    const saved = ada.waitForEvent("download");
    // A long name is shown by its start and its end.
    await press(version.getByRole("button", { name: /^Download a-very-long-.*….*-\.txt$/ }));
    expect(readFileSync((await (await saved).path())!).equals(file.buffer)).toBe(true);
    await ada.setViewportSize({ width: 1280, height: 720 });
  });
});
