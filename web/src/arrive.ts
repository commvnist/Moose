// The door in the address the app was opened at: a private server's secret,
// taken off before anything else reads the address. In a browser it is in the
// path only where the page came from the service worker, as the server sends
// on to the plain address (deploy/Caddyfile); the apps put it at the end of
// the fragment (desktop/src/setup/routes.js).

import { parseHost, splitDoor } from "./links";
import { client } from "./session";

const { url, door } = splitDoor(location.href);

/// The address the app was opened at, without a door.
export const openedAt = new URL(url);

/// The server the door is of: the page's own, except on `/join`.
const host = openedAt.pathname === "/join" ? parseHost(openedAt.searchParams.get("server") ?? "") : location.host;

/// That server's door, where the address had it.
export const arrivedWith = host ? door : null;

// Asked before all else, so that the worker's first request goes through it.
if (host && door) {
  void client.request({ op: "door", host, door }).then(() => {
    // Once it is kept. One in the fragment stays until the link has done its
    // job: without it the apps would take this server as one that is used.
    if (splitDoor(location.href).door && !location.hash.endsWith(`!${door}`)) history.replaceState(history.state, "", url);
  });
}

/// Puts a server's own link (`/#!<door>`) away once there is an account here.
export function forgetDoor() {
  if (location.pathname === "/" && splitDoor(location.href).door) history.replaceState(history.state, "", "/");
}

// Going from a page to the same one with a door loads nothing: what someone
// does whose device was shut out. The page starts again with the new door.
addEventListener("hashchange", () => {
  if (splitDoor(location.href).door) location.reload();
});
