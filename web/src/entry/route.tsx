// Which page the address the app was opened at asks for.

import { openedLink } from "../KeyDoubts";
import { arrivedWith, openedAt } from "../arrive";
import { behindDoor, parseFriendLink, parseHost, serverName } from "../shared/links";

export type Route =
  | { page: "claim"; token: string }
  | { page: "invite"; code: string }
  | { page: "join"; host: string; code: string }
  | { page: "link"; link: string }
  | { page: "move" }
  /// A friend link of somebody at home here.
  | { page: "friend"; link: string; address: string }
  | { page: "home" };

export function route(): Route {
  const { pathname, hash, searchParams, href } = openedAt;
  const fragment = hash.slice(1);
  if (pathname === "/claim" && fragment) return { page: "claim", token: fragment };
  if (pathname === "/invite" && fragment) return { page: "invite", code: fragment };
  const host = parseHost(searchParams.get("server") ?? "");
  if (pathname === "/join" && fragment && host) return { page: "join", host, code: fragment };
  if (pathname === "/link" && fragment) return { page: "link", link: href };
  if (pathname === "/move") return { page: "move" };
  const friend = pathname === "/friend" ? parseFriendLink(href) : null;
  if (friend) {
    const link = arrivedWith ? behindDoor(href, arrivedWith) : href;
    openedLink.text = link;
    return { page: "friend", link, address: `${friend.name}@${serverName(friend.host)}` };
  }
  return { page: "home" };
}

/// Leaves a link's secret out of the address bar and history once it has
/// done its job.
export function forgetLink() {
  history.replaceState(history.state, "", "/");
}
