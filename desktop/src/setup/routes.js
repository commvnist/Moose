// @ts-check
// Which addresses the desktop app opens as its own pages. Shared by the
// main process and the setup page (of the Android app too, whose native
// side has a Java twin: android/native/.../Routes.java; change both).

/// The paths the web app answers itself (App.tsx `route()`).
const APP_PATHS = new Set(["/", "/invite", "/claim", "/join"]);

/**
 * Whether `url` is on a server the app may run its pages for: any server
 * over HTTPS, and over plain HTTP only this machine (for development).
 * @param {URL} url
 */
export function isAppOrigin(url) {
  if (url.username || url.password) return false;
  if (url.protocol === "https:") return true;
  if (url.protocol !== "http:") return false;
  const host = url.hostname;
  return host === "localhost" || host.endsWith(".localhost") || host === "127.0.0.1" || host === "[::1]";
}

/**
 * Whether `url` is one of the app's pages, which the app shows from its
 * own files instead of loading them from the server.
 * @param {URL} url
 */
export function isAppPage(url) {
  return isAppOrigin(url) && APP_PATHS.has(url.pathname);
}

/**
 * The page to open for a link someone pasted: an invite or setup link
 * (`https://chat.example/invite#…`, `…/claim#…`), else null.
 * @param {string} text
 * @returns {URL | null}
 */
export function linkToOpen(text) {
  let url;
  try {
    url = new URL(text.trim());
  } catch {
    return null;
  }
  const opens = url.pathname === "/invite" || url.pathname === "/claim";
  return opens && url.hash.length > 1 && isAppOrigin(url) ? url : null;
}

/**
 * The invite or setup link a `hemstow://` link stands for, the scheme the
 * app is registered for: `hemstow://chat.example/invite#…` is
 * `https://chat.example/invite#…`. Links written with `comvoip://`, the
 * scheme before it, stay good. Null for anything else.
 * @param {string} text
 * @returns {URL | null}
 */
export function linkFromAppLink(text) {
  let url;
  try {
    url = new URL(text);
  } catch {
    return null;
  }
  if (!["hemstow:", "comvoip:"].includes(url.protocol) || url.username || url.password || url.search || !url.host) return null;
  // Parsed again as HTTPS, which checks the host as a web address does.
  return linkToOpen(`https://${url.host}${url.pathname}${url.hash}`);
}

/**
 * Whether a page at `from` may move the window to `to`. The setup page
 * opens only invite and setup links; an app page opens other app pages,
 * and another server's root only as part of a link (never a bare
 * address, which is an ordinary web link to open in the browser).
 * @param {URL} from
 * @param {URL} to
 */
export function mayNavigate(from, to) {
  if (from.protocol === "comvoip:") return linkToOpen(to.href) !== null;
  if (!isAppPage(from) || !isAppPage(to)) return false;
  return to.pathname !== "/" || to.origin === from.origin;
}
