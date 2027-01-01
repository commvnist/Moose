// The dialog that writes a poll: a question and its options.

import { useState, type FormEvent } from "react";

import { CloseIcon } from "../icons/index";
import { Dialog } from "../ui/Dialog";

const MIN = 2;
const MAX = 10;
const MAX_CHARS = 100;

const ENDS: [name: string, seconds: number][] = [
  ["Never", 0],
  ["In an hour", 3600],
  ["In a day", 86400],
  ["In a week", 7 * 86400],
];

export interface MadePoll {
  question: string;
  options: string[];
  several: boolean;
  /// Seconds from when it is sent to its end; 0: it has none.
  lasts: number;
}

/// A poll as words, for a field: its options as lines under the question.
export const pollWords = (question: string, options: string[]) => [question, ...options].join("\n");

/// `onSend` closes it too.
export function MakePoll({ initial, onSend, onClose }: { initial?: MadePoll; onSend: (poll: MadePoll) => void; onClose: () => void }) {
  const [question, setQuestion] = useState(initial?.question ?? "");
  const [options, setOptions] = useState(initial?.options ?? ["", ""]);
  const [several, setSeveral] = useState(initial?.several ?? false);
  // The nearest of those offered.
  const [lasts, setLasts] = useState(() => ENDS.find(([, seconds]) => Math.abs(seconds - (initial?.lasts ?? 0)) < 60)?.[1] ?? 0);
  // Empty ones are left out.
  const given = options.map((o) => o.trim()).filter(Boolean);
  const ready = !!question.trim() && given.length >= MIN;

  function send(e: FormEvent) {
    e.preventDefault();
    if (!ready) return;
    onSend({ question: question.trim(), options: given, several, lasts });
  }

  return (
    <Dialog title="New poll" onClose={onClose}>
      <form onSubmit={send}>
        <label>
          Question
          <input value={question} onChange={(e) => setQuestion(e.target.value)} dir="auto" />
        </label>
        {options.map((option, i) => (
          <div key={i} className="poll-field">
            <input
              value={option}
              onChange={(e) => setOptions(options.map((o, j) => (j === i ? e.target.value : o)))}
              aria-label={`Option ${i + 1}`}
              placeholder={`Option ${i + 1}`}
              maxLength={MAX_CHARS}
              dir="auto"
            />
            {options.length > MIN && (
              <button type="button" className="icon-button small" aria-label={`Remove option ${i + 1}`} title="Remove" onClick={() => setOptions(options.filter((_, j) => j !== i))}>
                <CloseIcon size={16} />
              </button>
            )}
          </div>
        ))}
        {options.length < MAX && (
          <button type="button" onClick={() => setOptions([...options, ""])}>
            Add option
          </button>
        )}
        <label className="check">
          <input type="checkbox" checked={several} onChange={(e) => setSeveral(e.target.checked)} />
          Allow several choices
        </label>
        <label>
          Ends
          <select value={lasts} onChange={(e) => setLasts(Number(e.target.value))}>
            {ENDS.map(([name, seconds]) => (
              <option key={seconds} value={seconds}>
                {name}
              </option>
            ))}
          </select>
        </label>
        <div className="actions">
          <button type="submit" className="primary" disabled={!ready}>
            Send poll
          </button>
        </div>
      </form>
    </Dialog>
  );
}
