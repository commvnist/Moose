// The door in the address the app was opened at: a private server's secret,
// taken off before anything else reads the address. In a browser it is in the
// path only where the page came from the service worker, as the server sends
// on to the plain address (deploy/Caddyfile); the apps put it at the end of
// the fragment (desktop/src/setup/routes.js).

import { parseHost, splitDoor, splitSuggested } from "./shared/links";
import { client } from "./session";
import { quietly } from "./ui/Notice";

/// The name the invite the app was opened at suggests. It goes from the address
/// at once, so that a copy of that doesn't hold it.
export const suggestedName = (() => {
  if (location.pathname !== "/invite" && !/^\/[0-9a-f]{32}\/invite$/.test(location.pathname)) return "";
  const { rest, name } = splitSuggested(location.hash.slice(1));
  if (rest !== location.hash.slice(1)) history.replaceState(history.state, "", `${location.pathname}${location.search}#${rest}`);
  return name;
})();

const { url, door } = splitDoor(location.href);

/// The address the app was opened at, without a door.
export const openedAt = new URL(url);

/// The server the door is of: the page's own, except on `/join`.
const host = openedAt.pathname === "/join" ? parseHost(openedAt.searchParams.get("server") ?? "") : location.host;

/// That server's door, where the address had it.
export const arrivedWith = host ? door : null;

/// The door this browser last came to this server through, as the cookie
/// says that the server left with it then (deploy/Caddyfile): the visitor's
/// own way in, for an invite they pass on to their app. Null where that is
/// from before the page could read it.
export function cameThrough(): string | null {
  return /(?:^|;\s*)__Host-way=([0-9a-f]{32})(?:;|$)/.exec(document.cookie)?.[1] ?? null;
}

// Asked before all else, so that the worker's first request goes through it.
if (host && door) {
  quietly(
    client.request({ op: "door", host, door }).then(() => {
      // Once it is kept. One in the fragment stays until the link has done its
      // job: the Android app opens the page again by its address.
      if (splitDoor(location.href).door && !location.hash.endsWith(`!${door}`)) history.replaceState(history.state, "", url);
    }),
  );
}

/// Puts a server's own link (`/#!<door>`) away once there is an account here.
export function forgetDoor() {
  if (location.pathname === "/" && splitDoor(location.href).door) history.replaceState(history.state, "", "/");
}

// Going from a page to the same one with something else in the fragment loads
// nothing: what someone does whose device was shut out, or who opens another
// link (entry/route.tsx, `route`) over an earlier one. The page starts again with it.
addEventListener("hashchange", () => {
  if (splitDoor(location.href).door || location.pathname !== "/") location.reload();
});
