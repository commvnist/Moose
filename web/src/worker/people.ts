// What this account's own lists say of people and conversations: who is
// blocked, which friends are shown, and what a conversation is called.

import { blockedKeys } from "../blocked";
import { hexOf } from "../shared/bytes";
import { personName, visible } from "../shared/clean";
import { unnamedGroup } from "../shared/names";
import type { ChatMessage, ConversationScreen, Former, View } from "../shared/protocol";
import { present } from "../shared/standing";
import type { HeldKey } from "../shared/keyChecks";
import { isStrict, type StrictChoice } from "../shared/strict";
import type { BlockedEntry, ConversationEntry, FriendEntry } from "../shared/store";
import type { Keeper, Space } from "./conn";
import { info, keysOf } from "./document";
import { findSpace, me, saved, sessionIn } from "./state";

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

/// The title of conversation `where`, as `title` has it; null where it is not
/// among this account's.
export function conversationTitle(where: string): string | null {
  const entry = saved?.conversations.find((e) => e.conversation === where);
  return entry ? title(entry, findSpace(where)) : null;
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

/// Who `id` was in `k`, as last known, where they aren't a member now.
export function formerOf(k: Keeper, id: string): Former | undefined {
  const session = sessionIn(k);
  if (!session) return undefined;
  return (JSON.parse(session.former(JSON.stringify([id]))) as Record<string, Former>)[id];
}

/// Someone who left, or is here, with their name as it may be shown.
export const formerly = <T extends Former>(who: T): T => ({ ...who, name: personName(who.name), nickname: visible(who.nickname) });

/// The webhook whose post `m` is, by the name it is shown under; null for its
/// sender's own words.
export function relayedAs(view: View | null, m: Pick<ChatMessage, "webhook" | "webhookGone">): string | null {
  if (m.webhook == null && !m.webhookGone) return null;
  return view?.community?.webhooks.find((w) => w.id === m.webhook)?.name ?? "A webhook that was removed";
}

/// Names for whoever wrote in conversation `key`, as this device knows them
/// now: those it keeps, every friend of this account by their name, in it
/// or not, and this account. So it doesn't tell who was in it.
export function peopleOf(key: string): ConversationScreen["people"] {
  const own = info(keysOf(saved!).document);
  return {
    ...saved!.spaces[key]?.people,
    ...Object.fromEntries(present(saved!.friends).map((f) => [hexOf(f.identity), { name: f.name, address: f.address }])),
    ...(me ? { [me.hex]: { name: own.displayName, address: own.address } } : {}),
  };
}
