// @ts-check
// Which browser permissions the app's pages get: copying to the clipboard
// (invite links, the recovery key) anywhere, and the microphone, camera
// and screen for calls, notifications, full screen (a shared screen) and
// writing a file the person picked (a large download),
// only on the app's own pages, the ones it shows from its own files
// (main.js `appOrigins`). Everything else
// is refused. Which screen is shared is the person's pick (main.js `pickScreen`).
// And which pages reach the system's key store (keys.js).

import { isAppPage, isMovePage } from "./setup/routes.js";

/** @typedef {"audio" | "video" | "unknown"} MediaType */

/// What the app's own pages may have; "media" only for the microphone and camera.
const APP_PAGE_PERMISSIONS = new Set(["media", "display-capture", "notifications", "fullscreen", "fileSystem"]);

/// Whether `mediaTypes` names only the microphone and the camera, and at
/// least one of them.
function onlyCallDevices(/** @type {readonly string[] | undefined} */ mediaTypes) {
  return !!mediaTypes && mediaTypes.length > 0 && mediaTypes.every((t) => t === "audio" || t === "video");
}

/// The origin of `url`, or null when it has none (a bad or opaque URL).
function originOf(/** @type {string | undefined} */ url) {
  try {
    const origin = url ? new URL(url).origin : "null";
    return origin === "null" ? null : origin;
  } catch {
    return null;
  }
}

/// A page asks for `permission` (Electron's setPermissionRequestHandler).
export function mayRequest(
  /** @type {string} */ permission,
  /** @type {{ requestingUrl?: string, securityOrigin?: string, mediaTypes?: readonly string[] }} */ details,
  /** @type {ReadonlySet<string>} */ appOrigins,
) {
  if (permission === "clipboard-sanitized-write") return true;
  if (!APP_PAGE_PERMISSIONS.has(permission)) return false;
  const origin = originOf(details.securityOrigin ?? details.requestingUrl);
  if (origin === null || !appOrigins.has(origin)) return false;
  return permission !== "media" || onlyCallDevices(details.mediaTypes);
}

/// A page checks whether it holds `permission` (Electron's
/// setPermissionCheckHandler).
export function mayCheck(
  /** @type {string} */ permission,
  /** @type {string} */ requestingOrigin,
  /** @type {{ securityOrigin?: string, mediaType?: MediaType }} */ details,
  /** @type {ReadonlySet<string>} */ appOrigins,
) {
  if (permission === "clipboard-sanitized-write") return true;
  if (!APP_PAGE_PERMISSIONS.has(permission)) return false;
  const origin = originOf(details.securityOrigin ?? requestingOrigin);
  if (origin === null || !appOrigins.has(origin)) return false;
  return permission !== "media" || onlyCallDevices(details.mediaType ? [details.mediaType] : undefined);
}

/// The page at `securityOrigin` asks to capture a screen
/// (Electron's setDisplayMediaRequestHandler): only the app's own pages may.
export function mayCaptureScreen(/** @type {string} */ securityOrigin, /** @type {ReadonlySet<string>} */ appOrigins) {
  const origin = originOf(securityOrigin);
  return origin !== null && appOrigins.has(origin);
}

/// The origin of the app's own page in `frame`, or null: for a frame within
/// the page, and for a page that isn't the app's or isn't one of those it
/// shows from its own files.
/** @returns {string | null} */
export function pageOrigin(
  /** @type {{ origin: string, url: string } | null} */ frame,
  /** @type {object} */ mainFrame,
  /** @type {ReadonlySet<string>} */ appOrigins,
) {
  if (!frame || frame !== mainFrame) return null;
  const origin = originOf(frame.url);
  if (origin === null || origin !== frame.origin || !appOrigins.has(origin)) return null;
  const url = new URL(frame.url);
  return isAppPage(url) || isMovePage(url) ? origin : null;
}

/// The Electron accelerator for a mute key as the page stores it
/// (web/src/voice.ts `parseHotkey`, the same rule: "Ctrl+Shift+KeyM", "F13"), or null for
/// anything else: a page is never trusted to name a shortcut that could
/// take what the person types.
export function accelerator(/** @type {unknown} */ hotkey) {
  if (typeof hotkey !== "string") return null;
  const match = /^((?:Ctrl\+)?(?:Alt\+)?(?:Shift\+)?(?:Meta\+)?)(Key[A-Z]|Digit[0-9]|F(?:[1-9]|1[0-9]|2[0-4]))$/.exec(hotkey);
  if (!match) return null;
  const modifiers = match[1].split("+").filter(Boolean);
  const key = match[2].replace(/^Key|^Digit/, "");
  // A letter or digit types alone, with Shift, with Option on macOS, and
  // with Ctrl+Alt, which is how Windows reports AltGr.
  const has = (/** @type {string} */ m) => modifiers.includes(m);
  const types = !has("Meta") && (!has("Ctrl") || has("Alt"));
  if (/^(Key|Digit)/.test(match[2]) && types) return null;
  const names = { Ctrl: "Control", Alt: "Alt", Shift: "Shift", Meta: "Super" };
  return [...modifiers.map((m) => names[/** @type {keyof typeof names} */ (m)]), key].join("+");
}
