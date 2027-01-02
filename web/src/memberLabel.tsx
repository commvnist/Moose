// What a member is called, and one who has left.

import type { Former, Member } from "./shared/protocol";

export function label(m: Member | undefined): string {
  return m ? m.name : "Someone";
}

/// Someone who was here, by what this device last knew.
export function former(id: string, p: Former): Member {
  return {
    id,
    name: p.name,
    named: true,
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
