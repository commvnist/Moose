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

/// An invite link's server and secret code, or null when `text` isn't
/// one this app can open (over HTTPS, an invite on a plain-HTTP server
/// can't be).
export function parseInvite(text: string): { host: string; code: string } | null {
  let url: URL;
  try {
    url = new URL(text.trim());
  } catch {
    return null;
  }
  const code = url.hash.slice(1);
  if (url.protocol !== location.protocol || url.pathname !== "/invite" || !code) return null;
  if (url.username || url.password) return null;
  const host = parseHost(url.host);
  return host ? { host, code } : null;
}

/// The key the app keeps the community under that the invite `code` of the
/// server at `host` is for.
export function invitedTo(host: string, code: string): string {
  const space = code.split(".")[2];
  return communityKey(host, space !== undefined && /^[1-9]\d{0,18}$/.test(space) ? space : null);
}

/// Where an account homed on `domain` joins `host` with `code`: its own
/// app, which holds its keys.
export function joinLink(domain: string, host: string, code: string): string {
  const url = new URL(`${location.protocol}//${domain}/join`);
  url.searchParams.set("server", host);
  url.hash = code;
  return url.toString();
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
