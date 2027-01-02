// Friends and the inbox: this account's calls to its own server and how long
// they may take, who an address names and whether a sender's home confirms them,
// and what is kept of a friend.

import { Problem } from "../problem";
import { identity_of, mark_entry } from "../wasm/moose_wasm.js";
import { personName } from "../shared/clean";
import { domainOf } from "../shared/links";
import type { HeldKey } from "../shared/keyChecks";
import type { FriendEntry } from "../shared/store";
import { saved } from "./state";
import { keyChecks } from "./keyDoubts";
import { ASK_AGAIN_MS, homeAway, noteHomeAway, type Found } from "./people";
import { movedTo } from "./document";
import { refusalOf } from "../shared/refusal";
import { hub } from "./hub";

/// Calls this account's own server's account API.
export async function account(method: string, path: string, body?: unknown): Promise<Response> {
  const token = saved?.token;
  if (!token) throw new Problem("Sign in again on this device to use friends.");
  // The old home of an account that moved keeps nothing new of it.
  const moved = movedTo();
  if (moved && method !== "GET") {
    throw new Problem(`Your account moved to ${moved.address}. Sign in there to keep using it on this device.`);
  }
  return hub.authed(token, method, path, body);
}

/// A home's answer to a lookup that names nobody, as against none.
export class Unknown extends Problem {}

/// The identity an address names, read from its home server; `fresh`, past
/// every cache.
export async function lookUp(address: string, fresh = false): Promise<Found> {
  const text = address.trim().toLowerCase();
  const found = await documentAt(text, fresh);
  if (found.address !== text) throw new Unknown(`${domainOf(text)} gave a different person for ${text}.`);
  return found;
}

/// The identity document the server `address` names keeps under its name,
/// which names another address once the person moved home.
export async function documentAt(address: string, fresh = false): Promise<Found> {
  const found = await answerOf(address, fresh);
  // Every answer is held against what this account knows already.
  void keyChecks.look(address.trim().toLowerCase(), found.held, { kind: "home" });
  return found;
}

export async function answerOf(address: string, fresh = false): Promise<Found> {
  const text = address.trim().toLowerCase();
  const at = text.lastIndexOf("@");
  const domain = domainOf(text);
  const name = text.slice(0, at);
  if (at <= 0 || !domain) throw new Problem("Enter an address such as ada@chat.example.");
  const away = () =>
    new Problem(
      `${domain} can't be reached right now. Check the address, or try again later. If it's a private server, ask them to add you, or paste its link under "Add a server" first.`,
      "UNREACHABLE",
    );
  let response: Response | null;
  try {
    response = await hub.published(domain, "id", name, fresh);
  } catch {
    throw away();
  }
  if (!response) throw away();
  if (response.status === 404) throw new Unknown(`No one has the address ${text}.`);
  if (!response.ok) {
    const said = await refusalOf(response, domain);
    throw response.status === 429 || response.status >= 500 ? new Problem(said, undefined, response.status) : new Unknown(said);
  }
  const found = JSON.parse(identity_of(new Uint8Array(await response.arrayBuffer()))) as Found;
  heldBy.set(found.identity, found.held);
  return { ...found, name: personName(found.name) };
}

/// What the answers read since the app started named with each key.
const heldBy = new Map<string, HeldKey>();
export const knownHeld = (identity: string): Pick<FriendEntry, "held"> => (heldBy.has(identity) ? { held: heldBy.get(identity) } : {});

/// Senders whose homes confirmed them, as `identity address`, and those
/// whose homes didn't, with when to ask again.
export const confirmed = new Set<string>();
/// The document version each confirmation saw, by the same key.
const confirmedVersions = new Map<string, number>();
export const unconfirmed = new Map<string, number>();
/// Those of `unconfirmed` whose home gave no answer about them.
export const unanswered = new Map<string, number>();

export function confirmedNow(address: string, identity: string): boolean {
  return confirmed.has(`${identity} ${address}`);
}

/// Whether `address`'s home names `identity` for it: an item's sender is
/// only trusted once it does. A home that can't be reached, or answers
/// otherwise, confirms nothing, and is asked again only after a while, so
/// the item waits for a later look.
export function verified(address: string, identity: string): Promise<boolean> {
  const key = `${identity} ${address}`;
  // One question at a time, however many wait for its answer.
  const asking = askingHomes.get(key) ?? askHome(key, address, identity).finally(() => askingHomes.delete(key));
  askingHomes.set(key, asking);
  return asking;
}
const askingHomes = new Map<string, Promise<boolean>>();

async function askHome(key: string, address: string, identity: string): Promise<boolean> {
  return confirmed.has(key) || (await asked(key, address, identity, false)) !== null;
}

/// What `address`'s home keeps of `identity`, or null where it doesn't
/// confirm them, or may not be asked yet.
async function asked(key: string, address: string, identity: string, fresh: boolean): Promise<Found | null> {
  // A home that couldn't be reached is asked about no one for a while.
  const domain = domainOf(address) ?? "";
  if ((unconfirmed.get(key) ?? 0) > Date.now() || homeAway(domain)) return null;
  try {
    const found = await lookUp(address, fresh);
    if (found.identity === identity) {
      confirmedVersions.set(key, found.version);
      confirmed.add(key);
      return found;
    }
  } catch (e) {
    // Unreachable or unknown: not confirmed.
    if (!(e instanceof Unknown)) unanswered.set(key, Date.now() + ASK_AGAIN_MS);
    if (e instanceof Problem && e.code === "UNREACHABLE") noteHomeAway(domain);
  }
  unconfirmed.set(key, Date.now() + ASK_AGAIN_MS);
  return null;
}

/// Whether `address`'s home lists `device`, which signed an item, among
/// `identity`'s: a device taken off the account sends nothing more. Asked
/// anew for each item; null where the home doesn't say, and the item waits.
export async function sentByTheirs(address: string, identity: string, device: string): Promise<boolean | null> {
  const found = await asked(`${identity} ${address}`, address, identity, true);
  return found && found.devices.includes(device);
}

/// The document version whose home confirmed `who`'s address, so a
/// friend's address is never later taken from an older one.
export function confirmedVersion(who: { identity: string; address: string }): number | undefined {
  return confirmedVersions.get(`${who.identity} ${who.address}`);
}

/// How long a home is given to answer a lookup or take an item.
export const HOME_TIMEOUT_MS = 10_000;
/// How often the home before this one is asked whether the account is back.
export const LOOK_BACK_MS = 3_600_000;
/// How long a request of the account's may take, its answer included.
export const ACCOUNT_TIMEOUT_MS = 30_000;
/// Those that can carry megabytes: the vault, read or sent with a renewal or a
/// new account, which a move fills, and an inbox. They take as long as the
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
