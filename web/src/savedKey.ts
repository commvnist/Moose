// What someone does with the recovery key they are shown: a file, a sheet of
// paper, and showing that they have it. And when the app asks again for a key
// that nobody saved.

import { APP } from "./shared/name";
import type { Screen } from "./shared/protocol";

const DAY_MS = 24 * 60 * 60 * 1000;
/// How long before this device drops the recovery key it is asked for again,
/// whatever "Later" said; "Later" then puts it off for a day.
const LAST_MS = 7 * DAY_MS;

/// Whether this device drops the recovery key within days.
export const goesSoon = (screen: Screen) => screen.recoveryState === "plain" && screen.recoveryUntil - Date.now() <= LAST_MS;

/// How long "Later" puts the card about the key off, the `times`th time:
/// longer each time, and never for good.
export const laterFor = (times: number) => Math.min(7 * 2 ** Math.max(0, times), 90) * DAY_MS;

/// `text` as the key is written: capitals without the dashes, and the letters
/// it never has as the digits they look like (`RecoveryKey::parse`).
const plain = (text: string) =>
  text
    .toUpperCase()
    .replace(/[^0-9A-Z]/g, "")
    .replace(/O/g, "0")
    .replace(/[IL]/g, "1");

/// Whether `typed` ends as `key` does, by the group after its last dash or more.
export function endsAlike(typed: string, key: string): boolean {
  const end = plain(typed);
  return end.length >= key.length - key.lastIndexOf("-") - 1 && plain(key).endsWith(end);
}

/// What the file holds, and the paper: enough to use it years on.
export function keyText(key: string, address: string | null): string {
  return [
    `${APP} recovery key`,
    "",
    ...(address ? [`Account: ${address}`] : []),
    `Key: ${key}`,
    "",
    "It gets you back in if you lose your password and your devices: open your server's page, choose “Use your recovery key”.",
    "Nobody will ever ask you for it. Whoever has it can take your account.",
    "",
  ].join("\n");
}

/// Prints `text` alone, not the page around it.
export function printText(text: string) {
  const sheet = document.createElement("pre");
  sheet.className = "print-sheet";
  sheet.textContent = text;
  document.body.append(sheet);
  document.documentElement.dataset.print = "sheet";
  // Safari goes on while its window for printing is open.
  addEventListener(
    "afterprint",
    () => {
      delete document.documentElement.dataset.print;
      sheet.remove();
    },
    { once: true },
  );
  print();
}
