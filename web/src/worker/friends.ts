// Friends and the inbox: this account's calls to its own server and how long
// they may take, who an address names and whether a sender's home confirms them,
// and what is kept of a friend.

import { Problem } from "../problem";
import { inbox_item_is_by, mark_entry } from "../wasm/moose_wasm.js";
import { personName } from "../shared/clean";
import { domainOf, serverName } from "../shared/links";
import type { FriendEntry } from "../shared/store";
import { b64 } from "../shared/bytes";
import { present } from "../shared/standing";
import { atHome, infoOf } from "./account";
import { allSpaces, conn, here, saved } from "./state";
import { ASK_AGAIN_MS, type Found } from "./people";
import { refusalOf } from "../shared/refusal";
import { hub } from "./hub";

/// Calls this account's own server's account API.
export async function account(method: string, path: string, body?: unknown): Promise<Response> {
  const token = saved?.token;
  if (!token) throw new Problem("Sign in again on this device to use friends.");
  return hub.authed(token, method, path, body);
}

/// A home's answer to a lookup that names nobody, as against none.
export class Unknown extends Problem {}

/// Who the steps of `account` are of.
export function personOf(account: string): Found {
  const { id, hex, loginName, displayName, ahead } = infoOf(account);
  if (ahead) throw new Problem("Your server gave an account dated ahead of this device's clock. Check the clock, then try again.");
  return { identity: id, hex, address: `${loginName}@${location.hostname}`, name: personName(displayName) };
}

/// Who an address of this server's names.
export async function lookUp(address: string): Promise<Found> {
  const text = address.trim().toLowerCase();
  const found = await answerOf(text);
  if (found.address !== text) throw new Unknown(`${domainOf(text)} gave a different person for ${text}.`);
  return found;
}

export async function answerOf(address: string, fresh = false): Promise<Found> {
  const text = address.trim().toLowerCase();
  const at = text.lastIndexOf("@");
  const domain = domainOf(text);
  const name = text.slice(0, at);
  if (at <= 0 || !domain) throw new Problem("Enter an address such as ada@chat.example.");
  if (domain !== serverName(here())) throw new Unknown("That person is on another server. Make an account there to write to them.");
  let response: Response;
  try {
    response = await hub.published("id", name, fresh);
  } catch {
    throw new Problem("Can't reach your server. Check your connection and try again.", "UNREACHABLE");
  }
  if (response.status === 404) throw new Unknown(`No one has the address ${text}.`);
  if (!response.ok) {
    const said = await refusalOf(response, domain);
    throw response.status === 429 || response.status >= 500 ? new Problem(said, undefined, response.status) : new Unknown(said);
  }
  return personOf(b64(new Uint8Array(await response.arrayBuffer())));
}

/// Stops an adding of an account that isn't the one this device knows by that
/// address, a friend's or that of a member somewhere, unless the person goes on
/// `anyway`. Nothing is sent before.
export function nobodyElse(who: Found, anyway: boolean) {
  const friend = present(saved!.friends).find((f) => f.address === who.address && f.identity !== who.identity);
  const views = conn ? [conn, ...allSpaces()].map((k) => k.screen.view) : [];
  const other = friend ?? views.flatMap((view) => view?.community?.members ?? []).find((m) => m.address === who.address && m.id !== who.hex);
  if (!other || anyway) return;
  const problem = new Problem(
    `Your server gives another account for ${who.address} than the one you know as ${personName(other.name)}. Someone may be posing as them. Ask them another way before you go on.`,
    "OTHER_ACCOUNT",
  );
  problem.identity = who.hex;
  throw problem;
}

/// Who sent the inbox item `item`, which says to be by the account `sender`:
/// by the steps of that account as a place shared with them has them, or as
/// its home does. Null where the device that signed it isn't one of its, and
/// "away" where nobody says.
export async function sentBy(item: string, sender: string, hex: string): Promise<Found | null | "away"> {
  const isBy = (account: string) => inbox_item_is_by(item, account, Date.now());
  for (const k of conn ? [conn, ...allSpaces()] : []) {
    const account = k.session?.account_of(hex);
    if (account && isBy(account)) return personOf(account);
  }
  const there = await atHome(sender);
  if (there.is === "away") return "away";
  return there.is === "here" && isBy(there.account) ? personOf(there.account) : null;
}

/// People whose home confirmed them, as `identity address`, and those whose
/// home didn't, with when to ask again.
const confirmed = new Set<string>();
const unconfirmed = new Map<string, number>();

/// Whether `address`'s home names `identity` for it. One that names another is
/// asked again only after a while, and one that gives no answer as the next
/// look comes.
export function verified(address: string, identity: string): Promise<boolean> {
  const key = `${identity} ${address}`;
  // One question at a time, however many wait for its answer.
  const asking = askingHomes.get(key) ?? askHome(key, address, identity).finally(() => askingHomes.delete(key));
  askingHomes.set(key, asking);
  return asking;
}
const askingHomes = new Map<string, Promise<boolean>>();

async function askHome(key: string, address: string, identity: string): Promise<boolean> {
  if (confirmed.has(key)) return true;
  if ((unconfirmed.get(key) ?? 0) > Date.now()) return false;
  let ok = false;
  try {
    ok = (await lookUp(address)).identity === identity;
  } catch (e) {
    if (!(e instanceof Unknown)) return false;
  }
  if (ok) confirmed.add(key);
  else unconfirmed.set(key, Date.now() + ASK_AGAIN_MS);
  return ok;
}

/// How long a home is given to answer a lookup or take an item.
export const HOME_TIMEOUT_MS = 10_000;
/// How long a request of the account's may take, its answer included.
export const ACCOUNT_TIMEOUT_MS = 30_000;
/// Those that can carry megabytes: the vault, read or sent with a renewal or a
/// new account, and an inbox. They take as long as the
/// connection needs, once the vault has begun to come (`begun`).
const LARGE = /^\/v1\/(inbox$|account\/(vault(\?|$)|renew$|password\/register\/finish$))/;

/// The answer to a request of the account's, which has to begin in time:
/// where one never does, all that waits for the vault would wait with it.
export async function begun(ask: (signal: AbortSignal) => Promise<Response>): Promise<Response> {
  const late = new AbortController();
  const timer = setTimeout(() => late.abort(), ACCOUNT_TIMEOUT_MS);
  try {
    return await ask(late.signal);
  } finally {
    clearTimeout(timer);
  }
}

/// What limits the time a request to `path` takes.
export function limitOf(path: string): { signal?: AbortSignal } {
  return LARGE.test(path) ? {} : { signal: AbortSignal.timeout(ACCOUNT_TIMEOUT_MS) };
}

/// Lets `identity` send this account answers and invites: for good as a
/// friend, else for a while as someone asked.
export async function allow(identity: string, friend: boolean) {
  await refusal(await account("PUT", `/v1/inbox/contacts/${identity}`, { friend }));
}

/// Throws what the server said when it didn't take a change.
export async function refusal(response: Response) {
  if (response.ok) return;
  throw new Problem(await refusalOf(response, "Your server"));
}

/// Stops `identity` sending this account answers and invites; refused
/// changes nothing here, so the person can try again.
export async function forgetContact(identity: string) {
  await refusal(await account("DELETE", `/v1/inbox/contacts/${identity}`));
}

type FriendFields = Partial<Omit<FriendEntry, "identity" | "addedAt" | "removedAt">>;

/// Changes what is kept of a friend, just after its last change: another
/// device that took them off the list meanwhile wins.
export function noteFriend(identity: string, fields: FriendFields) {
  setFriend(identity, fields, 0);
}

export function setFriend(identity: string, fields: FriendFields, at = Date.now()) {
  if (!saved) return;
  // A friend removed and added again keeps the conversation they had.
  const current = saved.friends.find((f) => f.identity === identity);
  const { identity: _, addedAt: _a, removedAt: _r, ...kept } = current ?? ({} as Partial<FriendEntry>);
  saved.friends = JSON.parse(
    mark_entry(JSON.stringify(saved.friends), "identity", identity, true, at, JSON.stringify({ ...kept, ...fields })),
  ) as FriendEntry[];
  void hub.keepChoice();
  void hub.syncVault("friends");
}
