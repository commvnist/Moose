// Polls and their votes. The server sees neither, so each device counts for
// itself from the votes it has: the newest of each person's counts.

import type { ChatMessage } from "./protocol";
import { numberOf } from "./sorted";

export interface Tally {
  /// Who chose each option, by its place among them.
  voters: string[][];
  /// The options `me` chose.
  mine: number[];
  ended: boolean;
}

/// Counts `votes`, oldest first, on `poll`, for `me` at `now` (server time,
/// seconds). Only those naming it in its channel count. One its server took
/// after the end is none; one with no choices, with more than the poll takes
/// or with a choice it doesn't have leaves its sender none.
export function countVotes(poll: ChatMessage, votes: readonly ChatMessage[], me: string | undefined, now: number): Tally {
  const { options, several, endsAt } = poll.poll!;
  const newest = new Map<string, number[]>();
  for (const m of votes) {
    const { vote, sender } = m;
    if (!vote || m.deleted || m.channel !== poll.channel || vote.target !== numberOf(poll) || poll.ref === undefined || m.targetRef !== poll.ref) continue;
    if (endsAt !== null && m.serverTime > endsAt) continue;
    const chosen = [...new Set(vote.choices)];
    const counts = chosen.every((c) => c < options.length) && (several || chosen.length <= 1);
    // Whoever votes again comes last.
    newest.delete(sender);
    if (counts && chosen.length > 0) newest.set(sender, chosen);
  }
  const voters: string[][] = options.map(() => []);
  for (const [sender, chosen] of newest) for (const c of chosen) voters[c].push(sender);
  return { voters, mine: (me !== undefined && newest.get(me)) || [], ended: endsAt !== null && now >= endsAt };
}
