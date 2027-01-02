// What a member is called, and one who has left.

import { shownName } from "./shared/names";
import type { Former, Member } from "./shared/protocol";

export function label(m: Member | undefined): string {
  return m ? shownName(m) : "Someone";
}

/// Someone who was here, by what this device last knew.
export function former(id: string, p: Partial<Former> & { name: string }): Member {
  return {
    id,
    name: p.name,
    address: p.address ?? "",
    nickname: p.nickname ?? "",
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
