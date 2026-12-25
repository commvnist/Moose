// Messages that disappear, as people see them: how long they stay, who sets
// it, and the marks on what will go or went.

import { useEffect, useId, useState, type ReactNode } from "react";
import type { Client } from "./client";
import { full, sentence, when } from "./dates";
import { dueAt, type Timed } from "./expiry";
import { HourglassIcon } from "./icons";
import type { ConversationScreen, TimerSet, View } from "./protocol";
import { Dialog } from "./ui/Dialog";
import { Notice, Told } from "./ui/Notice";

/// How long messages may stay; the log takes any time from a day to a year.
const TIMERS: [string, number][] = [
  ["Off", 0],
  ["1 day", 86_400],
  ["7 days", 7 * 86_400],
  ["30 days", 30 * 86_400],
  ["90 days", 90 * 86_400],
  ["1 year", 365 * 86_400],
];

/// A message timer in words.
export function timerText(seconds: number): string {
  const listed = TIMERS.find(([, s]) => s === seconds);
  if (listed) return listed[0];
  const days = Math.round((seconds / 86_400) * 10) / 10;
  return `${days} days`;
}

export const DISAPPEARED = "This message disappeared.";

type Place = { view: View | null; connection: string };

/// Whether the server is known to keep messages that disappear: one from
/// before 0.10. While it can't be reached it hasn't said.
const keepsThem = ({ view, connection }: Place) => connection === "online" && !!view && !view.reading && !view.hubClears;

/// Above the message box, while messages written there disappear.
export function TimerLine({ place }: { place: Place }) {
  const seconds = place.view?.community?.messageTimer ?? 0;
  // There while off too, so that turning it on is read aloud.
  return (
    <div role="status">
      {seconds > 0 && (
        <p className="timer-line muted">
          <HourglassIcon size={16} aria-hidden="true" />
          <span>
            {keepsThem(place)
              ? `Messages disappear from up-to-date apps after ${timerText(seconds)}. This server runs an older version and keeps them.`
              : `Messages disappear ${timerText(seconds)} after they are sent.`}
          </span>
        </p>
      )}
    </div>
  );
}

/// On a message that will go: when, for whoever points at it or has it read.
export function TimerMark({ message }: { message: Timed }) {
  const due = dueAt(message);
  if (due === null) return null;
  const says = `Disappears ${full(due)}`;
  return (
    <span className="timer-mark muted" role="img" aria-label={says} title={says}>
      <HourglassIcon size={16} />
    </span>
  );
}

/// The choice of how long messages stay, with what it does and what it
/// can't. `value` is what is chosen and `now` what is set; `why`: this
/// person can't change it, and the reason.
export function TimerChoice({
  value,
  now,
  why,
  community,
  onChange,
  children,
}: {
  value: number;
  now: number;
  why: string | null;
  /// It is a community's, where messages can be reported.
  community?: boolean;
  onChange: (seconds: number) => void;
  children?: ReactNode;
}) {
  const about = useId();
  const listed = TIMERS.some(([, s]) => s === now) ? TIMERS : [...TIMERS, [timerText(now), now] as [string, number]].sort((a, b) => a[1] - b[1]);
  return (
    <div className="stack">
      <div className="field-row">
        <label>
          <span>Disappearing messages</span>
          <select value={value} disabled={why !== null} aria-describedby={about} onChange={(e) => onChange(Number(e.target.value))}>
            {listed.map(([text, seconds]) => (
              <option key={seconds} value={seconds}>
                {text}
              </option>
            ))}
          </select>
        </label>
        {children}
      </div>
      <div className="stack fine" id={about}>
        {why && <p>{why}</p>}
        <p>
          Messages sent from now on are deleted this long after they are sent, from the server and from everyone's devices. Messages
          already here stay. A device that is off deletes them when Moose is next opened.
        </p>
        <p>
          This can't stop anyone from keeping a message: with a screenshot, a saved file or a changed app. Backups, and servers and apps
          older than 0.10, can keep them longer too.{community && " The server keeps a reported message until the report is closed."} While
          it is on, and until the last message sent under it is gone, people with an app older than 0.10 can read here, but have to
          update to write.
        </p>
      </div>
    </div>
  );
}

const OLD_SERVER = "This server needs Moose 0.10 or later for this.";

/// Why the person can't set it in a community, or null.
export function noTimerHere(place: Place): string | null {
  if (!place.view?.community?.mayChangeTimer) return "Only people who may manage this community can change this.";
  return keepsThem(place) ? OLD_SERVER : null;
}

/// The same in a conversation.
function noTimerIn(c: ConversationScreen): string | null {
  const community = c.view?.community;
  if (!community || !c.view!.member || c.gone || c.replaced || c.joining || c.blocked || c.reading !== null) return "This can't be changed right now.";
  if (keepsThem(c)) return OLD_SERVER;
  if (community.mayChangeTimer) return null;
  if (c.kind === "group") return "Only the group's owner can change this.";
  return `${c.name} has to open Moose 0.10 or later before either of you can change this.`;
}

/// How long messages stay in a conversation: chosen, then saved, as it holds
/// for everyone there.
export function ConversationTimer({ client, conversation }: { client: Client; conversation: ConversationScreen }) {
  const now = conversation.view?.community?.messageTimer ?? 0;
  const [draft, setDraft] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [set, setSet] = useState<TimerSet | null>(null);
  const value = draft ?? now;
  const { key } = conversation;
  // Asked again once it changes.
  useEffect(() => {
    let current = true;
    client.request<TimerSet | null>({ op: "timerSet", key }).then(
      (s) => current && setSet(s),
      () => current && setSet(null),
    );
    return () => {
      current = false;
    };
  }, [client, key, now]);
  return (
    <form
      className="stack"
      onSubmit={(e) => {
        e.preventDefault();
        setBusy(true);
        setError(null);
        client
          .request({ op: "setMessageTimer", key, seconds: value })
          .then(
            () => setDraft(null),
            (e: Error) => setError(e.message),
          )
          .finally(() => setBusy(false));
      }}
    >
      <TimerChoice value={value} now={now} why={noTimerIn(conversation)} onChange={setDraft}>
        <button type="submit" disabled={busy || value === now || noTimerIn(conversation) !== null}>
          Save
        </button>
      </TimerChoice>
      {set && <p className="fine">{sentence(`${set.mine ? "You" : set.name} last changed this ${when(set.time)}`)}</p>}
      {error ? <Notice kind="error">{error}</Notice> : <Told fresh notice={conversation.notice} />}
    </form>
  );
}

/// The details of a direct conversation: how long its messages stay, and
/// `children` below that.
export function TimerDialog({ client, conversation, onClose, children }: { client: Client; conversation: ConversationScreen; onClose: () => void; children?: ReactNode }) {
  return (
    <Dialog title={`Messages with ${conversation.name}`} onClose={onClose}>
      <ConversationTimer client={client} conversation={conversation} />
      {children}
    </Dialog>
  );
}
