// @ts-check
// Which addresses the desktop app opens as its own pages. Shared by the
// main process and the setup page (of the Android app too, whose native
// side has a Java twin: android/native/.../Routes.java; change both).

/// The paths the web app answers itself (entry/route.tsx `route()`).
const APP_PATHS = new Set(["/", "/invite", "/claim", "/join", "/friend"]);

/// A private server's door: the first part of the path in a link people
/// send (`https://chat.example/<door>/invite#…`), the end of the fragment in
/// the page's own address (`https://chat.example/invite#…!<door>`), which no
/// request carries.
const DOOR = "[0-9a-f]{32}";
const DOOR_FIRST = new RegExp(`^/(${DOOR})(/.*)?$`);
const DOOR_LAST = new RegExp(`!(${DOOR})$`);
/// The pages whose address can hold the door of the server they are on.
const LETS_IN = ["/", "/invite", "/claim", "/friend"];

/**
 * The page's own address for `url`, where that is a page behind a door;
 * any other `url` as it is.
 * @param {URL} url
 */
export function pageOf(url) {
  const [, door, page = "/"] = DOOR_FIRST.exec(url.pathname) ?? [];
  if (!door || !LETS_IN.includes(page) || DOOR_LAST.test(url.hash)) return url;
  if (page === "/" ? url.hash.length > 1 || url.search : url.hash.length <= 1) return url;
  const its = new URL(url);
  its.pathname = page;
  its.hash = `${url.hash.slice(1)}!${door}`;
  return its;
}

/**
 * The door of `url`'s own server, where the link has it, or null. The door at
 * the end of `/join`'s fragment is the other server's.
 * @param {URL} url
 */
export function doorOf(url) {
  const last = LETS_IN.includes(url.pathname) ? DOOR_LAST.exec(url.hash)?.[1] : undefined;
  return DOOR_FIRST.exec(url.pathname)?.[1] ?? last ?? null;
}

/**
 * Whether `url` is the app's root on its server, where a link has done its
 * job: not yet while the address holds a door.
 * @param {URL} url
 */
export function isAppRoot(url) {
  return isAppOrigin(url) && url.pathname === "/" && !DOOR_LAST.test(url.hash);
}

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
 * Whether `url` is the page that takes in an account that moves to its server
 * (entry/Onboarding.tsx `MoveHere`). Only a window of its own shows it (`mayMove`).
 * @param {URL} url
 */
export function isMovePage(url) {
  return isAppOrigin(url) && url.pathname === "/move" && !url.search && url.hash.replace(DOOR_LAST, "").length <= 1;
}

/**
 * Whether the page at `from` may open the window at `to` that an account
 * moves in, once its person said where to (Settings.tsx `startMove`).
 * @param {URL} from
 * @param {URL} to
 */
export function mayMove(from, to) {
  return isAppRoot(from) && isMovePage(to) && to.origin !== from.origin;
}

/**
 * What to type for the server a new device's link
 * (`https://chat.example/link#…`) is of, its own link where it is private, or
 * null: it is for a device that is signed in, not for the first page.
 * @param {string} text
 * @returns {string | null}
 */
export function linkingAt(text) {
  const typed = text.trim();
  let url;
  try {
    url = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(typed) ? typed : `https://${typed}`);
  } catch {
    return null;
  }
  const [, first, page = url.pathname] = DOOR_FIRST.exec(url.pathname) ?? [];
  const door = first ?? DOOR_LAST.exec(url.hash)?.[1];
  if (!isAppOrigin(url) || page !== "/link" || url.hash.length <= 1) return null;
  return door ? `${url.origin}/${door}/` : url.host;
}

/**
 * The page to open for a link someone pasted: an invite or setup link
 * (`https://chat.example/invite#…`, `…/claim#…`), or a private server's own
 * (`https://chat.example/<door>/`), else null.
 * @param {string} text
 * @returns {URL | null}
 */
export function linkToOpen(text) {
  let url;
  try {
    url = pageOf(new URL(text.trim()));
  } catch {
    return null;
  }
  if (!isAppOrigin(url)) return null;
  const secret = url.hash.slice(1).replace(DOOR_LAST, "");
  const link = (url.pathname === "/invite" || url.pathname === "/claim") && secret !== "";
  const server = url.pathname === "/" && secret === "" && DOOR_LAST.test(url.hash) && !url.search;
  return link || server ? url : null;
}

/**
 * The page a page of the app may have opened at a server by its list: an
 * invite there, or the server's front page, whose address holds nothing else.
 * Null for anything else, a setup link too.
 * @param {string} text
 * @returns {URL | null}
 */
export function serverToOpen(text) {
  let url;
  try {
    url = pageOf(new URL(text.trim()));
  } catch {
    return null;
  }
  if (!isAppOrigin(url) || url.search) return null;
  if (url.pathname === "/invite") return linkToOpen(url.href);
  return url.pathname === "/" && !url.hash ? url : null;
}

/**
 * The page to open for what someone typed: a link, with or without the
 * `https://`.
 * @param {string} text
 * @returns {URL | null}
 */
export function typedLink(text) {
  const typed = text.trim();
  return linkToOpen(/^[a-z][a-z0-9+.-]*:\/\//i.test(typed) ? typed : `https://${typed}`);
}

/**
 * The front page of the server someone named by its domain, or by an account
 * on it (`ada@chat.example`): where people who have an account there sign in.
 * `"number"` for an IP address, which no server goes by, as its certificate
 * and its accounts name its domain. Null for anything else.
 * @param {string} text
 * @returns {URL | "number" | null}
 */
export function typedServer(text) {
  const typed = text.trim().replace(/^@/, "");
  const named = /^[^\s@/:?#]+@([^@]+)$/.exec(typed)?.[1] ?? typed;
  let url;
  try {
    url = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(named) ? named : `https://${named}`);
  } catch {
    return null;
  }
  const local = isAppOrigin(url) && url.protocol === "http:";
  if (!local && /^(\d+(\.\d+){3}|\[.*\])$/.test(url.hostname)) return "number";
  // The website's own address, however it was copied.
  if (url.protocol === "http:" && !local && !url.port) url.protocol = "https:";
  if (url.hostname.endsWith(".")) url.hostname = url.hostname.slice(0, -1);
  if (!isAppOrigin(url) || !(local || url.hostname.includes(".")) || !isAppRoot(url) || url.search || url.hash) return null;
  return url;
}

/**
 * The link of those a `moose://` link stands for, the scheme the
 * app is registered for: `moose://chat.example/invite#…` is
 * `https://chat.example/invite#…`. Null for anything else.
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
  if (url.protocol !== "moose:" || url.username || url.password || url.search || !url.host) return null;
  // Parsed again as HTTPS, which checks the host as a web address does.
  return linkToOpen(`https://${url.host}${url.pathname}${url.hash}`);
}

/**
 * Whether a page at `from` may move the window to `to`. The setup page
 * opens links (`linkToOpen`) and servers' front pages; an app page opens other app pages, and
 * another server's root only with its door (never a bare address, which is
 * an ordinary web link to open in the browser). A page behind a door is
 * asked about as `pageOf` gives it.
 * @param {URL} from
 * @param {URL} to
 */
export function mayNavigate(from, to) {
  if (from.protocol === "moose-app:") return linkToOpen(to.href) !== null || isAppRoot(to);
  // The window an account moves in, loading its page again.
  if (isMovePage(from)) return to.href === from.href;
  if (!isAppPage(from) || !isAppPage(to)) return false;
  return to.pathname !== "/" || to.origin === from.origin || linkToOpen(to.href) !== null;
}
