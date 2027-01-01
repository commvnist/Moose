// What this account's own lists say of people and conversations: who is
// blocked, which friends are shown, and what a conversation is called.

import { blockedKeys } from "../blocked";
import { hexOf } from "../shared/bytes";
import { unnamedGroup } from "../shared/names";
import { present } from "../shared/standing";
import type { HeldKey } from "../shared/keyChecks";
import { isStrict, type StrictChoice } from "../shared/strict";
import type { BlockedEntry, ConversationEntry, FriendEntry } from "../shared/store";
import type { Space } from "./conn";
import { me, saved } from "./state";

/// Who an address or a friend link names.
export type Found = { identity: string; hex: string; address: string; name: string; version: number; held: HeldKey };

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

/// How long a key change heard of is checked with the friend's home.
export const FOLLOW_FOR_MS = 30 * 24 * 60 * 60 * 1000;

/// Whether the person chose this under "Make this stricter" (strict.ts).
export const strict = (choice: StrictChoice) => isStrict(saved?.strict, choice);

/// How long a home that gave no answer isn't asked again.
export const ASK_AGAIN_MS = 5 * 60 * 1000;
const unreachable = new Map<string, number>();

/// Whether `domain`'s home gave no answer of late, and isn't to be asked yet.
export const homeAway = (domain: string) => (unreachable.get(domain) ?? 0) > Date.now();

export function noteHomeAway(domain: string) {
  unreachable.set(domain, Date.now() + ASK_AGAIN_MS);
}

export function forgetHomeAway(domain: string) {
  unreachable.delete(domain);
}
