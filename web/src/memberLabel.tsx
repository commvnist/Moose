// What a member is called, and one who has left.

import { nameOf } from "./unnamed";
import type { Former, Member } from "./shared/protocol";

export function label(m: Member | undefined): string {
  return m ? nameOf(m) : "Someone";
}

/// Someone who was here, by what this device last knew.
export function former(id: string, p: Partial<Former> & { name: string }): Member {
  return {
    id,
    identity: p.identity ?? id,
    memberKey: false,
    name: p.name,
    address: p.address ?? "",
    nickname: p.nickname ?? "",
    // Leaving, or getting a new key, doesn't settle who wrote with the old one.
    keysChanged: p.keysChanged ?? null,
    owner: false,
    roles: [],
    timeoutUntil: 0,
    online: false,
    joinedAt: 0,
    unverified: false,
    former: true,
    bot: null,
  };
}
