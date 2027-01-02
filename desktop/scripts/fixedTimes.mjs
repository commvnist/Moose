// The AppImage is a squashfs image behind a small program. mksquashfs, in the
// version electron-builder brings, writes when it ran and when each file was
// copied, and can't be told otherwise. So where SOURCE_DATE_EPOCH names a time
// (scripts/release-apps.sh), electron-builder is given a stand-in for it that
// sets the times first and mends the image's own after: the same source then
// makes the same file.
import { execFileSync } from "node:child_process";
import { closeSync, chmodSync, lutimesSync, mkdirSync, mkdtempSync, openSync, readdirSync, readSync, rmSync, symlinkSync, writeFileSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

/**
 * electron-builder calls this once the app's files are together (`afterPack`).
 * @param {import("app-builder-lib").AfterPackContext} context
 */
export default async function fixedTimes({ electronPlatformName, arch }) {
  if (!process.env.SOURCE_DATE_EPOCH || electronPlatformName !== "linux" || process.env.APPIMAGE_TOOLS_PATH) return;
  const { getAppImageTools } = await import("app-builder-lib/out/toolsets/linux.js");
  const { mksquashfs } = await getAppImageTools("0.0.0", arch);
  // As the tools lie there: <tools>/linux-x64/mksquashfs.
  const host = path.dirname(mksquashfs);
  const tools = path.dirname(host);
  const own = mkdtempSync(path.join(tmpdir(), "moose-appimage-"));
  process.on("exit", () => rmSync(own, { recursive: true, force: true }));
  for (const name of readdirSync(tools)) if (name !== path.basename(host)) symlinkSync(path.join(tools, name), path.join(own, name));
  const ownHost = path.join(own, path.basename(host));
  mkdirSync(ownHost);
  for (const name of readdirSync(host)) if (name !== "mksquashfs") symlinkSync(path.join(host, name), path.join(ownHost, name));
  const words = [process.execPath, fileURLToPath(import.meta.url), mksquashfs].map((word) => `'${word.replaceAll("'", "'\\''")}'`);
  writeFileSync(path.join(ownHost, "mksquashfs"), `#!/bin/sh\nexec ${words.join(" ")} "$@"\n`);
  chmodSync(path.join(ownHost, "mksquashfs"), 0o755);
  process.env.APPIMAGE_TOOLS_PATH = own;
}

/**
 * Runs mksquashfs as it was called, `<folder> <image> -offset <where it starts> …`.
 * @param {string} mksquashfs
 * @param {string[]} args
 */
function squash(mksquashfs, args) {
  const [folder, image] = args;
  const offset = Number(args[args.indexOf("-offset") + 1]);
  const time = Number(process.env.SOURCE_DATE_EPOCH);
  const settle = (/** @type {string} */ at) => {
    for (const entry of readdirSync(at, { withFileTypes: true })) {
      if (entry.isDirectory()) settle(path.join(at, entry.name));
      else lutimesSync(path.join(at, entry.name), time, time);
    }
    lutimesSync(at, time, time);
  };
  settle(folder);
  execFileSync(mksquashfs, args, { stdio: "inherit" });
  // Its first block: "hsqs", how many files, and when it was made.
  const file = openSync(image, "r+");
  const start = Buffer.alloc(12);
  readSync(file, start, 0, 12, offset);
  if (start.toString("latin1", 0, 4) !== "hsqs") throw new Error(`${image} holds no squashfs at ${offset}`);
  start.writeUInt32LE(time, 8);
  writeSync(file, start, 0, 12, offset);
  closeSync(file);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) squash(process.argv[2], process.argv.slice(3));
