// @ts-check
// Opening the app at login on Linux, which Electron's setLoginItemSettings
// doesn't cover: an XDG autostart entry
// (https://specifications.freedesktop.org/autostart-spec/latest/).

import { APP } from "./name.js";

/// The argument the app is started with at login: it opens in the tray.
export const LOGIN_ARG = "--hidden";

/**
 * A kept autostart entry brought up to date: an update can move the program
 * (another version's AppImage, another folder). What the person or their
 * desktop set in it, such as switching it off, stays.
 * @param {string} kept
 * @param {string} program
 * @returns {string | null}
 */
export function refreshedEntry(kept, program) {
  const now = autostartEntry(program);
  if (!now) return null;
  const line = (/** @type {string} */ key) => now.split("\n").find((l) => l.startsWith(key)) ?? "";
  return kept.replace(/^Name=.*$/m, () => line("Name=")).replace(/^Exec=.*$/m, () => line("Exec="));
}

/**
 * The autostart entry that runs `program` at login, or null for a path
 * an entry can't hold (a line break). The path is quoted by the Desktop
 * Entry rules: `"`, `` ` ``, `$` and `\` escaped inside double quotes, then
 * every `\` doubled as the file's string escape, and `%` doubled.
 * @param {string} program
 * @returns {string | null}
 */
export function autostartEntry(program) {
  // eslint-disable-next-line no-control-regex
  if (!program || /[\x00-\x1f\x7f]/.test(program)) return null;
  const quoted = program.replace(/["`$\\]/g, (c) => `\\${c}`).replace(/\\/g, "\\\\").replace(/%/g, "%%");
  return [
    "[Desktop Entry]",
    "Type=Application",
    `Name=${APP}`,
    `Exec="${quoted}" ${LOGIN_ARG}`,
    "X-GNOME-Autostart-enabled=true",
    "",
  ].join("\n");
}
