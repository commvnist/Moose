// What this account's own lists say of people and conversations: who is
// blocked, which friends are shown, and what a conversation is called.

import { blockedKeys } from "../blocked";
import { hexOf } from "../shared/bytes";
import { personName, visible } from "../shared/clean";
import { unnamedGroup } from "../shared/names";
import type { ConversationScreen, Former } from "../shared/protocol";
import { present } from "../shared/standing";
import { isStrict, type StrictChoice } from "../shared/strict";
import type { BlockedEntry, ConversationEntry, FriendEntry } from "../shared/store";
import type { Session } from "../wasm/moose_wasm.js";
import type { Keeper, Space } from "./conn";
import { addressOf, ownInfo } from "./account";
import { findSpace, me, saved } from "./state";

/// A person as their account's steps have them: its id, base64url and hex,
/// which never changes, their address, and the name they go by.
export type Found = { identity: string; hex: string; address: string; name: string };

let blockedNow: { list: BlockedEntry[] | undefined; keys: Set<string> } = { list: undefined, keys: new Set() };

/// Every key blocked, hex.
export function blocked(): Set<string> {
  const list = saved?.blocked;
  if (blockedNow.list !== list) blockedNow = { list, keys: blockedKeys(present(list ?? [])) };
  return blockedNow.keys;
}

/// The friends shown: none blocked, who stay friends behind it.
export function shownFriends(): FriendEntry[] {
  const friends = present(saved?.friends ?? []);
  return blocked().size === 0 ? friends : friends.filter((f) => !blocked().has(hexOf(f.identity)));
}

/// The title a conversation is shown by: the friend's name for a direct
/// one, else its name or its members'.
export function title(entry: ConversationEntry, s: Space | null): string {
  if (entry.kind === "direct") {
    const friend = present(saved!.friends).find((f) => f.dm === entry.conversation);
    if (friend) return friend.name;
  }
  const others = (s?.screen.view?.community?.members ?? []).filter((m) => m.id !== me?.hex).map((m) => m.name);
  // With someone no longer a friend: still by their name.
  if (entry.kind === "direct" && others.length > 0) return others.join(", ");
  if (entry.name) return entry.name;
  return entry.kind === "group" ? unnamedGroup(others) : "Conversation";
}

/// The title of conversation `where`, as `title` has it; null where it is not
/// among this account's.
export function conversationTitle(where: string): string | null {
  const entry = saved?.conversations.find((e) => e.conversation === where);
  return entry ? title(entry, findSpace(where)) : null;
}

/// Whether the person chose this under "Make this stricter" (strict.ts).
export const strict = (choice: StrictChoice) => isStrict(saved?.strict, choice);

/// How long until a home that didn't confirm a sender is asked about them again.
export const ASK_AGAIN_MS = 5 * 60 * 1000;

/// Who `ids` were in the log of `session`, as last known, by their id.
export function formersOf(session: Session, ids: string[]): Record<string, Former> {
  const known = JSON.parse(session.former(JSON.stringify(ids))) as Record<string, Omit<Former, "address"> & { loginName: string }>;
  return Object.fromEntries(Object.entries(known).map(([id, { loginName, name, nickname }]) => [id, { address: `${loginName}@${location.hostname}`, name, nickname }]));
}

/// Who `id` was in `k`, as last known, where they aren't a member now.
export const formerOf = (k: Keeper, id: string): Former | undefined => (k.session ? formersOf(k.session, [id])[id] : undefined);

/// Someone who left, or is here, with their name as it may be shown.
export const formerly = <T extends Former>(who: T): T => ({ ...who, name: personName(who.name), nickname: visible(who.nickname) });

/// Names for whoever wrote in conversation `key`, as this device knows them
/// now: those it keeps, every friend of this account by their name, in it
/// or not, and this account. So it doesn't tell who was in it.
export function peopleOf(key: string): ConversationScreen["people"] {
  return {
    ...saved!.spaces[key]?.people,
    ...Object.fromEntries(present(saved!.friends).map((f) => [hexOf(f.identity), { name: f.name, address: f.address }])),
    ...(me ? { [me.hex]: { name: ownInfo(saved!).displayName, address: addressOf(saved!) } } : {}),
  };
}
