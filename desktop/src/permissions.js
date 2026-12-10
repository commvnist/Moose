// @ts-check
// Which browser permissions the app's pages get: copying to the clipboard
// (invite links, the recovery key) anywhere, and the microphone and camera
// for calls only on the app's own pages, the ones it shows from its own
// files (main.js `appOrigins`). Everything else is refused, the screen
// included until the app shares screens.

/** @typedef {"audio" | "video" | "unknown"} MediaType */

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
  if (permission !== "media") return false;
  const origin = originOf(details.securityOrigin ?? details.requestingUrl);
  return origin !== null && appOrigins.has(origin) && onlyCallDevices(details.mediaTypes);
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
  if (permission !== "media") return false;
  const origin = originOf(details.securityOrigin ?? requestingOrigin);
  return origin !== null && appOrigins.has(origin) && onlyCallDevices(details.mediaType ? [details.mediaType] : undefined);
}
