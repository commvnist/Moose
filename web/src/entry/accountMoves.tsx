// Where an account that isn't here went, as far as this browser saw.

import { useEffect, useState } from "react";
import { client } from "../session";
import type { MoveTry } from "../shared/moveTries";

/// What this device keeps of tries to move an account here that got no clear
/// answer (moveTries.ts), the last one first, or null until that is read, and
/// what reads it again. Not `wanted`: none.
/// `has`: the server just said that the account is here, asked for that name.
export function useMoveTries(wanted: boolean): [MoveTry[] | null, (has?: string) => Promise<MoveTry[]>] {
  const [tries, setTries] = useState<MoveTry[] | null>(null);
  async function look(has?: string) {
    const now = wanted ? ((await client.request<MoveTry[] | null>({ op: "moveTries", has }).catch(() => null)) ?? []) : [];
    setTries(now);
    return now;
  }
  useEffect(() => void look(), [wanted]);
  return [tries, look];
}

/// Whether the server said that the account is here, and all this device knows.
export const isUnknown = (tries: MoveTry[]) => tries.every((t) => t.by === "unknown");

/// How to get in to the account that one of `tries` may have made here. A
/// server that has the account refuses to start on another one. So the last
/// try is the likeliest, and an earlier one made it only if its request was
/// still on its way as the next one started.
export function signInAs(tries: MoveTry[]): string {
  // It may be from an earlier move or an earlier home, with a name of its own.
  if (isUnknown(tries)) {
    const { name } = tries[0];
    return `sign in at ${location.hostname}. If you had an account here before, use the name and password it had. If you tried this move before, its name is ${name}, or ${name} with a number after it.`;
  }
  const ways = new Map<string, MoveTry[]>();
  for (const t of tries.filter((t) => t.by !== "unknown")) ways.set(`${t.by} ${t.name}`, [...(ways.get(`${t.by} ${t.name}`) ?? []), t]);
  const [last, ...earlier] = [...ways.values()].map((same) => {
    const by = same[0].by === "passkey" ? "the passkey you made" : same.length > 1 ? "one of the passwords you chose" : "the password you chose";
    // Newest first, as `tries` are.
    const codes = same.flatMap((t) => (t.code ? [t.code] : []));
    const code = codes.length === 0 ? "" : ` and ${codes.length > 1 ? "its account code, one of" : "account code"} ${codes.join(" or ")}`;
    return `as ${same[0].name}, with ${by} when no answer came${code}`;
  });
  return `sign in at ${location.hostname} ${last}.${earlier.length > 0 ? ` If that isn't accepted, sign in ${earlier.join(", or ")}.` : ""}`;
}

export const SAY_MOVED = "If you're asked whether you moved your account, say that you did.";
