// A poll under its question. Selecting an option votes for it, and selecting
// it again takes that back.

import { useEffect, useState } from "react";

import { countVotes } from "../shared/polls";
import type { ChatMessage } from "../shared/protocol";
import { full } from "../shared/dates";

/// A wait longer than a timer holds is taken in steps.
const LONGEST_MS = 2 ** 31 - 1;

const same = (a: number[], b: number[]) => a.length === b.length && a.every((c) => b.includes(c));

/// The server's time, in seconds, renewed when `until` is reached.
function useTimeTill(until: number | null, ahead: number): number {
  const [, setTurn] = useState(0);
  const now = Date.now() / 1000 + ahead;
  useEffect(() => {
    const left = until === null ? 0 : (until - Date.now() / 1000 - ahead) * 1000;
    if (left <= 0) return;
    const timer = window.setTimeout(() => setTurn((n) => n + 1), Math.min(left, LONGEST_MS));
    return () => clearTimeout(timer);
  });
  return now;
}

export function Poll({
  message,
  votes,
  names,
  me,
  ahead,
  partial,
  onVote,
}: {
  message: ChatMessage;
  votes: readonly ChatMessage[];
  /// Who chose each option, as one text.
  names: string[];
  me: string | undefined;
  /// Seconds the server's clock is ahead of this one.
  ahead: number;
  /// Messages after it aren't all here.
  partial: boolean;
  /// Answers whether the vote was taken to be sent; unset where one can't
  /// vote.
  onVote?: (choices: number[]) => Promise<boolean>;
}) {
  const poll = message.poll!;
  const now = useTimeTill(poll.endsAt, ahead);
  const { voters, mine, ended } = countVotes(message, votes, me, now);
  // What was chosen here and hasn't come back yet.
  const [sent, setSent] = useState<number[] | null>(null);
  if (sent && same(sent, mine)) setSent(null);
  const chosen = sent ?? mine;
  const total = new Set(voters.flat()).size;

  function choose(option: number) {
    const next = chosen.includes(option) ? chosen.filter((c) => c !== option) : poll.several ? [...chosen, option].sort((a, b) => a - b) : [option];
    setSent(next);
    void onVote!(next).then((taken) => taken || setSent(null));
  }

  return (
    <div className="poll" role="group" aria-label="Poll">
      {chosen.length === 0 && !ended && <p className="muted">Everyone here can see who voted for what.</p>}
      <ul>
        {poll.options.map((option, i) => {
          const count = voters[i].length;
          return (
            <li key={i}>
              <button type="button" tabIndex={-1} className="poll-option" aria-pressed={chosen.includes(i)} disabled={!onVote || ended} onClick={() => choose(i)}>
                <span dir="auto">{option}</span>
                <span className="tally">
                  {count} <span className="visually-hidden">{count === 1 ? "vote" : "votes"}</span>
                </span>
                <span className="poll-bar" aria-hidden="true">
                  <span style={{ width: total ? `${(count / total) * 100}%` : 0 }} />
                </span>
              </button>
              {count > 0 && <small className="muted poll-voters">{names[i]}</small>}
            </li>
          );
        })}
      </ul>
      <p className="muted">
        {poll.several ? "Choose any number." : "Choose one."}
        {poll.endsAt !== null && (ended ? " Poll ended." : ` Ends ${full(poll.endsAt)}.`)}
        {partial && " Some votes may not be loaded yet."}
      </p>
    </div>
  );
}
