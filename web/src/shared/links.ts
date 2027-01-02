// Servers and the links that name them. A server is named by its host:
// its domain, with a port only where one is needed. Other servers are
// reached with the scheme this app came over.

/// `text` as a host (lowercase domain, a port only where one was given),
/// or null when it is anything more or less than one.
export function parseHost(text: string): string | null {
  if (!/^[a-z0-9.-]+(:\d{1,5})?$/i.test(text)) return null;
  try {
    const url = new URL(`${location.protocol}//${text}`);
    return url.host === text.toLowerCase() ? url.host : null;
  } catch {
    return null;
  }
}

/// The origin of the server `host` names; a community key
/// (`communityKey`) names its hub's.
export function originOf(host: string): string {
  return `${location.protocol}//${host.split("!")[0]}`;
}

/// The server's name, which identity documents and sign-in challenges
/// carry: its host without a port (of a community key, its hub's).
export function serverName(host: string): string {
  return new URL(originOf(host)).hostname;
}

/// The first of `hosts` that names server `domain` itself (at a port,
/// perhaps), or undefined: never a community key, which names a community
/// hosted there.
export function hostNaming(hosts: Iterable<string>, domain: string): string | undefined {
  for (const h of hosts) if (!h.includes("!") && serverName(h) === domain) return h;
  return undefined;
}

/// The key the app keeps a community under:the host of the server that
/// founded it (space 0 there), or, for one first joined at a hub it moved
/// to, that hub's host and the community's space there, `{host}!{space}`.
export function communityKey(host: string, space: string | null): string {
  return space === null || space === "0" ? host : `${host}!${space}`;
}

/// The server and space a community key names, or null when `key` is
/// none.
export function parseCommunityKey(key: string): { host: string; space: string } | null {
  const [host, space, ...rest] = key.split("!");
  if (rest.length > 0 || parseHost(host) !== host) return null;
  if (space === undefined) return { host, space: "0" };
  return /^[1-9]\d{0,18}$/.test(space) ? { host, space } : null;
}

/// A private server's door, a secret its addresses have as the first part of
/// their path in links people send (`https://name/<door>/invite#…`), and at
/// the end of the fragment inside the app (`https://name/invite#…!<door>`),
/// which no request carries. desktop/src/setup/routes.js reads the same.
const DOOR = "[0-9a-f]{32}";
const DOOR_FIRST = new RegExp(`^/(${DOOR})(?:/(.*))?$`);
const DOOR_LAST = new RegExp(`!(${DOOR})$`);

export const isDoor = (text: string): boolean => new RegExp(`^${DOOR}$`).test(text);

/// `link` without the door it holds, and the door; the link as it is where it
/// holds none, or two.
export function splitDoor(link: string): { url: string; door: string | null } {
  const url = new URL(link);
  const first = DOOR_FIRST.exec(url.pathname);
  const last = DOOR_LAST.exec(url.hash);
  if (!first === !last) return { url: link, door: null };
  if (first) url.pathname = `/${first[2] ?? ""}`;
  else url.hash = url.hash.slice(1).replace(DOOR_LAST, "");
  return { url: url.toString(), door: (first ?? last)![1] };
}

/// Whether `text` is a link that holds a door.
export function hasDoor(link: string): boolean {
  try {
    return splitDoor(link).door !== null;
  } catch {
    return false;
  }
}

/// `url`, one of a server's own addresses without a door, through `door`.
export function behindDoor(url: string, door: string): string {
  const through = new URL(url, location.origin);
  through.pathname = `/${door}${through.pathname}`;
  return through.toString();
}

/// The name an invite's fragment suggests for a new account at its server,
/// which no request carries. Neither a code nor a door has a "&" in it.
const SUGGESTS = /&name=([^&!]*)/;
const NAME_MOST = 64;

/// `invite`, which suggests `name` to whoever opens it.
export function suggesting(invite: string, name: string): string {
  const url = new URL(invite);
  let written: string;
  try {
    // A "!" in it would read as a door's.
    written = encodeURIComponent(name.trim()).replace(/!/g, "%21");
  } catch {
    return invite;
  }
  if (written) url.hash = `${url.hash.slice(1)}&name=${written}`;
  return url.toString();
}

/// `fragment` without the name it suggests, and that name, "" where there is
/// none. Anybody can write one into a link, so it only fills in a field.
export function splitSuggested(fragment: string): { rest: string; name: string } {
  const found = SUGGESTS.exec(fragment);
  if (!found) return { rest: fragment, name: "" };
  const rest = fragment.replace(SUGGESTS, "");
  try {
    const name = decodeURIComponent(found[1]).replace(/[\p{Cc}\u202a-\u202e\u2066-\u2069]/gu, "").trim();
    return { rest, name: name.slice(0, NAME_MOST).replace(/[\ud800-\udbff]$/, "") };
  } catch {
    return { rest, name: "" };
  }
}

/// An invite link's server and secret code, with the server's door where it
/// has one, or null when `text` isn't one this app can open (over HTTPS, an
/// invite on a plain-HTTP server can't be).
export function parseInvite(text: string): { host: string; code: string; door: string | null } | null {
  const link = parseLink(text);
  const code = link && splitSuggested(link.url.hash.slice(1)).rest;
  if (!link || link.url.pathname !== "/invite" || !code || DOOR_LAST.test(link.url.hash)) return null;
  return { host: link.host, code, door: link.door };
}

/// Whom a friend link names: the account `name` at `host`, by the identity
/// key it had when the link was made, and that server's door, where it has one.
export interface FriendLink {
  host: string;
  name: string;
  key: string;
  door: string | null;
}

/// A link to add somebody by. It holds their key, so a server that answered
/// with a key of its own is found out by whoever got the link another way. In
/// the fragment, it is in no request.
export function friendLink(host: string, name: string, key: string): string {
  return `${originOf(host)}/friend#${name}.${key}`;
}

/// What the friend link `text` holds, or null when it is none.
export function parseFriendLink(text: string): FriendLink | null {
  const link = parseLink(text);
  // A name may have dots of its own.
  const [, name, key] = /^#([a-z0-9._-]+)\.([\w-]{43})$/i.exec(link?.url.hash ?? "") ?? [];
  if (!link || link.url.pathname !== "/friend" || !name) return null;
  return { host: link.host, name: name.toLowerCase(), key, door: link.door };
}

/// The server and door of a private server's own link
/// (`https://name/<door>/`), or null when `text` is none.
export function parseServerLink(text: string): { host: string; door: string } | null {
  const link = parseLink(text);
  if (!link?.door || link.url.pathname !== "/" || link.url.hash || link.url.search) return null;
  return { host: link.host, door: link.door };
}

/// What someone typed or pasted as a link, with the `https://` they left out
/// or wrote as `http://`.
export function typedUrl(text: string): string {
  const typed = text.trim();
  const own = typed.replace(/^http:\/\//i, `${location.protocol}//`);
  return /^[a-z][a-z0-9+.-]*:\/\//i.test(own) ? own : `${location.protocol}//${own}`;
}

/// The host of the server that someone typed the bare address of
/// (`chat.example`, `https://chat.example/`), or null.
export function parseServer(text: string): string | null {
  const link = parseLink(typedUrl(text));
  if (!link || link.door || link.url.pathname !== "/" || link.url.hash || link.url.search) return null;
  return link.url.hostname.includes(".") || link.url.hostname === "localhost" ? link.host : null;
}

function parseLink(text: string): { url: URL; host: string; door: string | null } | null {
  let url: URL;
  let door: string | null;
  try {
    const split = splitDoor(text.trim());
    url = new URL(split.url);
    door = split.door;
  } catch {
    return null;
  }
  if (url.protocol !== location.protocol || url.username || url.password) return null;
  const host = parseHost(url.host);
  return host ? { url, host, door } : null;
}

/// The key the app keeps the community under that the invite `code` of the
/// server at `host` is for.
export function invitedTo(host: string, code: string): string {
  const space = code.split(".")[2];
  return communityKey(host, space !== undefined && /^[1-9]\d{0,18}$/.test(space) ? space : null);
}

/// Where an account homed on `domain` joins `host` with `code`: its own
/// app, which holds its keys. `door` is `host`'s, which `domain` never sees.
export function joinLink(domain: string, host: string, code: string, door: string | null = null): string {
  const url = new URL(`${location.protocol}//${domain}/join`);
  url.searchParams.set("server", host);
  url.hash = door ? `${code}!${door}` : code;
  return url.toString();
}

/// How long a server may take to say that it is one.
const ANSWERS_WITHIN_MS = 10_000;

/// Whether a Moose server answers at `domain`, as the apps' first page asks
/// too (desktop/src/setup/setup.js). One in private mode doesn't say that it
/// is one. "away": something there is busy or at fault, or this device has no
/// network, so nothing is known of it.
export async function isServer(domain: string): Promise<"yes" | "no" | "away"> {
  if (!navigator.onLine) return "away";
  try {
    const card = await fetch(`${originOf(domain)}/.well-known/moose/server`, {
      credentials: "omit",
      cache: "no-store",
      signal: AbortSignal.timeout(ANSWERS_WITHIN_MS),
    });
    if (card.status === 429 || card.status >= 500) return "away";
    return card.ok && card.headers.get("content-type") === "application/x-protobuf" ? "yes" : "no";
  } catch {
    return "no";
  }
}

/// The domain of an address such as `ada@chat.example`, or of a bare
/// domain; null when `text` is neither.
export function domainOf(text: string): string | null {
  const t = text.trim().toLowerCase();
  const at = t.lastIndexOf("@");
  const domain = at >= 0 ? t.slice(at + 1) : t;
  if (!domain.includes(".") && domain !== "localhost") return null;
  const host = parseHost(domain);
  return host && !host.includes(":") ? host : null;
}
