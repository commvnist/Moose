// A large file is saved as it is fetched (log/save.ts, worker/downloads.ts),
// and nothing that looks like it is left where it can't be saved whole.

import { test, expect, type Page } from "@playwright/test";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import type { ViteDevServer } from "vite";
import { watchConsole } from "./console";
import { WEBKIT } from "./engine";
import { serveSave } from "./saveHarness";

watchConsole();

const MB = 1_000_000;
/// The plain bytes of a chunk, as the page makes them.
const CHUNK = 65_536;
const SEALED = 65_552;

function bytesOf(size: number) {
  const bytes = Buffer.alloc(size);
  for (let i = 0; i * CHUNK < size; i++) {
    const chunk = bytes.subarray(i * CHUNK, (i + 1) * CHUNK);
    chunk.fill(i % 251);
    chunk.writeUInt32BE(i);
  }
  return bytes;
}

let server: ViteDevServer;
test.beforeAll(async () => {
  server = await serveSave();
});
test.afterAll(() => server?.close());

test.beforeEach(async ({ page }) => {
  await page.goto(server.resolvedUrls!.local[0]);
  await page.evaluate(async () => {
    const path = "/src/session.ts";
    await import(path);
  });
});

interface Asked {
  set?: Record<string, unknown>;
  expect?: string;
  /// Cancelled once something was written.
  cancel?: boolean;
}

/// Saves a file of `size` bytes: what it failed with, if it did.
const save = (page: Page, size: number, asked: Asked = {}) =>
  page.evaluate(
    async ([size, asked]) => {
      const path = "/src/log/save.ts";
      const { saveLarge } = await import(path);
      Object.assign((window as any).t, { size }, asked.set);
      const stop = new AbortController();
      const progress: number[] = [];
      try {
        await saveLarge({ where: "w", channel: 1, message: 1, index: 0 }, "big.bin", {
          expect: asked.expect,
          signal: stop.signal,
          progress: (done: number) => {
            progress.push(done);
            if (asked.cancel) stop.abort();
          },
        });
        return { failed: null, name: null, progress };
      } catch (e) {
        return { failed: (e as Error).message, name: (e as Error).name, progress };
      }
    },
    [size, asked] as const,
  );

const counted = (page: Page) => page.evaluate(() => (window as any).t);

/// Nothing was kept: the sink was given up, and the empty file removed.
async function nothingLeft(page: Page) {
  const t = await counted(page);
  expect([t.closed, t.aborted, t.removed]).toEqual([0, 1, 1]);
}

test("a large file is saved without being held in memory", async ({ page }) => {
  const size = 200 * MB;
  const done = await save(page, size);
  expect(done.failed).toBeNull();
  expect(done.progress.at(-1)).toBe(size);
  const t = await counted(page);
  expect([t.written, t.closed, t.aborted]).toEqual([size, 1, 0]);
  expect(t.ahead).toBeLessThanOrEqual(8 * MB);
});

test("the file its publisher named is kept", async ({ page }) => {
  const size = 3 * MB;
  const sha256 = createHash("sha256").update(bytesOf(size)).digest("hex");
  expect((await save(page, size, { expect: sha256 })).failed).toBeNull();
  expect((await counted(page)).closed).toBe(1);
});

test("a file that isn't what its publisher named is not kept", async ({ page }) => {
  const done = await save(page, 3 * MB, { expect: "0".repeat(64) });
  expect(done.failed).toBe("This file isn't the one that was published, so it wasn't saved.");
  await nothingLeft(page);
});

test("a chunk altered on the way leaves no file", async ({ page }) => {
  const done = await save(page, 3 * MB, { set: { alter: 20 } });
  expect(done.failed).toBe("This file couldn't be opened.");
  await nothingLeft(page);
});

test("a file cut short leaves no file", async ({ page }) => {
  const done = await save(page, 3 * MB, { set: { cut: 20 * SEALED } });
  expect(done.failed).toBe("This file couldn't be opened.");
  // It was asked for again from where it stopped, until it was given up.
  expect((await counted(page)).ranges).toEqual([0, ...Array(5).fill(20 * SEALED)]);
  await nothingLeft(page);
});

test("a full disk at the last chunk leaves no file and says so", async ({ page }) => {
  const done = await save(page, 3 * MB, { set: { fullAtEnd: true } });
  expect(done.failed).toBe("There isn't room for this file on the disk.");
  expect((await counted(page)).written).toBeGreaterThan(0);
  await nothingLeft(page);
});

test("a file that was there before is not removed with what failed", async ({ page }) => {
  await save(page, 3 * MB, { set: { alter: 20, before: true } });
  const t = await counted(page);
  expect([t.aborted, t.removed]).toEqual([1, 0]);
});

test("a download goes on after the connection was lost", async ({ page }) => {
  const size = 3 * MB;
  const sha256 = createHash("sha256").update(bytesOf(size)).digest("hex");
  expect((await save(page, size, { expect: sha256, set: { drop: 20 } })).failed).toBeNull();
  expect((await counted(page)).ranges).toEqual([0, 20 * SEALED]);
});

test("cancelling ends the fetch and leaves no file", async ({ page }) => {
  const done = await save(page, 30 * MB, { cancel: true });
  expect(done.name).toBe("AbortError");
  await nothingLeft(page);
  expect((await counted(page)).given).toBeLessThan(5 * MB);
});

test("closing the picker fetches nothing", async ({ page }) => {
  const done = await save(page, 3 * MB, { set: { dismiss: true } });
  expect(done.name).toBe("AbortError");
  const t = await counted(page);
  expect([t.picked, t.ranges]).toEqual([1, []]);
});

/// The Android app's bridge, noting what it is asked.
const phone = (page: Page) =>
  page.evaluate(() => {
    const told: string[] = [];
    Object.assign(window, {
      told,
      mooseFiles: {
        open: (name: string) => (told.push(`open ${name}`), "1"),
        write: (_: string, base64: string) => (told.push(`write ${atob(base64).length}`), ""),
        finish: () => (told.push("finish"), "Downloads/big.bin"),
        abort: () => void told.push("abort"),
      },
    });
  });
const told = (page: Page) => page.evaluate(() => (window as unknown as { told: string[] }).told);

test("in the Android app it is written into Downloads, and given up where it fails", async ({ page }) => {
  await phone(page);
  expect((await save(page, 3 * MB)).failed).toBeNull();
  const calls = await told(page);
  expect(calls[0]).toBe("open big.bin");
  expect(calls.at(-1)).toBe("finish");
  const written = calls.slice(1, -1).map((call) => Number(call.replace("write ", "")));
  expect(Math.max(...written)).toBeLessThanOrEqual(MB);
  expect(written.reduce((a, b) => a + b, 0)).toBe(3 * MB);
  // The app was asked, not the picker.
  expect((await counted(page)).picked).toBe(0);

  await phone(page);
  await save(page, 3 * MB, { set: { alter: 20 } });
  expect((await told(page)).at(-1)).toBe("abort");
  expect(await told(page)).not.toContain("finish");
});

test.describe("where the browser has no picker", () => {
  test.skip(WEBKIT, "Playwright's WebKit keeps no private files outside a profile");

  test.beforeEach(async ({ page }) => {
    await page.evaluate(() => Object.assign(window, { showSaveFilePicker: undefined }));
  });

  const copies = (page: Page) =>
    page.evaluate(async () => {
      const root = await navigator.storage.getDirectory();
      const dir = await root.getDirectoryHandle("saving", { create: true });
      const names: string[] = [];
      for await (const name of (dir as unknown as { keys(): AsyncIterable<string> }).keys()) names.push(name);
      return names;
    });

  test("a private copy left by a crash goes at the next start, and one just clicked stays", async ({ page }) => {
    // One written long ago, as a closed tab leaves it.
    const leave = () =>
      page.evaluate(async () => {
        const dir = await (await navigator.storage.getDirectory()).getDirectoryHandle("saving", { create: true });
        await dir.getFileHandle("left", { create: true });
        const real = FileSystemFileHandle.prototype.getFile;
        FileSystemFileHandle.prototype.getFile = async function () {
          const file = await real.call(this);
          return this.name === "left" ? new File([file], "left", { lastModified: 0 }) : file;
        };
      });
    const size = 3 * MB;
    await leave();
    const download = page.waitForEvent("download");
    expect((await save(page, size)).failed).toBeNull();
    const saved = await download;
    expect(saved.suggestedFilename()).toBe("big.bin");
    expect(readFileSync((await saved.path())!).equals(bytesOf(size))).toBe(true);
    // The old one went before this download.
    const clicked = await copies(page);
    expect(clicked).toHaveLength(1);
    expect(clicked).not.toContain("left");

    await leave();
    await page.evaluate(async () => {
      const path = "/src/log/save.ts";
      await (await import(path)).sweepCopies();
    });
    expect(await copies(page)).toEqual(clicked);
  });

  test("a copy that fails is removed", async ({ page }) => {
    expect((await save(page, 3 * MB, { set: { alter: 20 } })).failed).toBe("This file couldn't be opened.");
    expect(await copies(page)).toEqual([]);
  });

  test("erasing this device takes the copies too", async ({ page }) => {
    const download = page.waitForEvent("download");
    expect((await save(page, 3 * MB)).failed).toBeNull();
    await (await download).path();
    expect(await copies(page)).toHaveLength(1);
    const forget = () =>
      page.evaluate(async () => {
        const path = "/src/shared/copies.ts";
        await (await import(path)).forgetCopies();
      });
    await forget();
    expect(await copies(page)).toEqual([]);
    // And where there is none.
    await forget();
  });

  test("a browser without room says so and keeps nothing", async ({ page }) => {
    await page.evaluate(() => {
      navigator.storage.estimate = async () => ({ quota: 2_000_000, usage: 0 });
    });
    const done = await save(page, 3 * MB);
    expect(done.failed).toBe("This browser has no room for a file this large. Use the desktop app, or Chrome or Edge.");
    expect((await counted(page)).ranges).toEqual([]);
    expect(await copies(page)).toEqual([]);
  });
});
