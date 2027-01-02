// Friends and the inbox: this account's calls to its own server and how long
// they may take, whether who sent an item is who it says, and what is kept of a
// friend.

import { Problem } from "../problem";
import { inbox_item_is_by, mark_entry } from "../wasm/moose_wasm.js";
import type { FriendEntry } from "../shared/store";
import { hexOf } from "../shared/bytes";
import { atHome, infoOf, offered, type AtHome } from "./account";
import { allSpaces, conn, saved } from "./state";
import { refusalOf } from "../shared/refusal";
import { hub } from "./hub";

/// Calls this account's own server's account API.
export async function account(method: string, path: string, body?: unknown): Promise<Response> {
  const token = saved?.token;
  if (!token) throw new Problem("Sign in again on this device to use friends.");
  return hub.authed(token, method, path, body);
}

/// Whether the inbox item `item`, which says to be by the account `sender`, is:
/// by the steps of that account as a place shared with them has them, or as
/// its home does. Only then a device of that account signed it. "away" where
/// nobody says.
export async function isBySender(item: string, sender: string, hex: string): Promise<boolean | "away"> {
  const isBy = (account: string) => inbox_item_is_by(item, account, Date.now());
  for (const k of conn ? [conn, ...allSpaces()] : []) {
    const account = k.session?.account_of(hex);
    if (account && isBy(account)) return true;
  }
  const there = await atHome(sender);
  if (there.is === "away") return "away";
  return there.is === "here" && isBy(there.account);
}

/// The account `id` as anything here knows it at its newest, for what is sealed
/// to its person or asked of them. The home may give older steps than a place
/// shared with them has, or those of another account, which count for nothing.
export async function newestOf(id: string): Promise<AtHome> {
  const there = await atHome(id);
  if (there.is !== "here") return there;
  if (infoOf(there.account).id !== id) {
    console.warn("moose: the server gave another account than the one asked for");
    return { is: "away" };
  }
  let { account } = there;
  for (const k of conn ? [conn, ...allSpaces()] : []) {
    const held = k.session?.account_of(hexOf(id));
    if (held) ({ account } = offered(held, account));
  }
  return { ...there, account };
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
