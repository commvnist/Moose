// A server that was put back to an older state and went on from there, without
// changes this device knows. Following it could bring back whoever was removed,
// and a server can go back whenever it likes. So whoever owns the community
// decides once for everybody, and the others are told that it waits for them.

import { type ReactNode, useEffect, useId, useState } from "react";
import { dayOf } from "./shared/dates";
import type { MissingChange, View, WentOnState } from "./shared/protocol";
import { client } from "./session";
import { ask } from "./ui/ask";
import { orSay, say } from "./ui/Notice";
import { STANDS_MS } from "./ui/presses";

/// Over the conversation `where` (a server or a conversation).
export function WentOn({ where, view, group = false }: { where: string; view?: View | null; group?: boolean }) {
  const state = view?.wentOn;
  if (view?.joinLost || view?.keysLost || view?.keysReplaced) {
    return (
      <Region kind="warning" label={view.keysReplaced ? "Your keys were changed on this server" : undefined}>
        <span className="says">
          {view.keysReplaced
            ? "Your keys were changed on this server with a recovery key. If that was you, sign in on this device again. If it wasn't, somebody has your recovery key, or one that you replaced before the server was put back to an older state, and is there in your place: tell the others, and ask somebody who manages the members to remove them and to invite you again."
            : view.keysLost
            ? "This server was put back to an older state, from before you changed your keys. This app tells it of the change again. You're let in by itself after that, which can take a few minutes. If it takes longer, ask for a new invite."
            : "This server was put back to an older state, from before you joined. You're let in again by itself once the app of somebody who saw you join has connected. If that takes longer than a few minutes, ask for a new invite."}{" "}
          What this device has stays here.
        </span>
      </Region>
    );
  }
  if (!state) return null;
  if (state.decides === "you" && state.readable && !state.starting) return <Decide where={where} state={state} />;
  return (
    <Region kind="info">
      <span className="says">{says(state, group)}</span>
      {group && state.readable && state.decides === "nobody" && <StartAnew where={where} />}
    </Region>
  );
}

function Region({ kind, label = "The server went back to an older state", children }: { kind: "warning" | "info"; label?: string; children: ReactNode }) {
  return (
    <section className="went-on" aria-label={label}>
      <div className={`notice ${kind}`} role="status">
        {children}
      </div>
    </section>
  );
}

const BACK = "This server was put back to an older state.";
const WAIT = "you can read what this device has, and what you write waits here.";
const WAITS = `Until then ${WAIT}`;

/// What is so for somebody who has nothing to decide.
function says({ decides, owner, looking, readable, starting, knewLess, notTheOwner }: WentOnState, group: boolean): string {
  const what = group ? "group" : "community";
  if (looking) return `${BACK} This app is finding out what is missing there. Until then, what you write waits here.`;
  if (!readable)
    return `${BACK} What it holds now doesn't fit what this device knows, and it can't be read here. You can still read what this device has. Ask whoever runs the server. To go on without it, remove it from this app and join again with a new invite.`;
  if (starting) return `${BACK} You started over from there. This app is putting right what you chose: keep it open until this message is gone.`;
  const denied = notTheOwner ? ` ${notTheOwner} started over from there, but by what this device knows they don't own the ${what}, or did it on a device they removed since, so this app doesn't follow.` : "";
  if (decides === "nobody")
    return group
      ? `${BACK}${denied} Whoever owns this group isn't in it there, so nobody can say how it goes on. You can still read what this device has. To go on writing, start a new group with the same people.`
      : `${BACK}${denied} Whoever owns this community isn't in it there, so nobody can say how it goes on. You can still read what this device has. Ask whoever runs the server.`;
  if (knewLess) return `${BACK} ${owner} started over from there, but didn't know all that this device does. This app told theirs of it. It goes on here once ${owner} has looked at it. ${WAITS}`;
  return `${BACK}${denied} ${owner}, who owns this ${what}, has to say how it goes on. ${WAITS}`;
}

/// A group that nobody can bring to an end: another one with the same people.
function StartAnew({ where }: { where: string }) {
  const [busy, setBusy] = useState(false);
  return (
    <span className="row">
      <button
        type="button"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          const starts = client.request({ op: "restartGroup", key: where });
          orSay(starts);
          void starts.catch(() => {}).finally(() => setBusy(false));
        }}
      >
        Start a new group
      </button>
    </span>
  );
}

const READS = "Whoever is in there because of this can read what is written there until they are removed.";

/// What is missing, for whoever decides: what they tick is done again, or
/// undone, before the community counts from here on.
function Decide({ where, state }: { where: string; state: WentOnState }) {
  const { id, missing, others, also, given } = state;
  const [busy, setBusy] = useState(false);
  const [stood, setStood] = useState("");
  /// What they ticked or unticked themselves, by line.
  const [set, setSet] = useState<Record<string, boolean>>({});
  // It comes by itself, where a press may be on its way to something else.
  useEffect(() => {
    const timer = setTimeout(() => setStood(id), STANDS_MS);
    return () => clearTimeout(timer);
  }, [id]);
  const off = busy || stood !== id;
  const ticks = (m: MissingChange) => m.again === "here" && (set[m.id] ?? !m.byRight);
  const lacks = missing.filter((m) => !m.undue);
  const undue = missing.filter((m) => m.undue && !m.byRight);
  const since = missing.filter((m) => m.byRight);
  const start = async () => {
    if (off) return;
    setBusy(true);
    try {
      if (!(await ask(asks(missing, ticks)))) return;
      const starts = client.request<boolean>({ op: "startOver", where, id, done: missing.filter(ticks).map((m) => m.id) });
      orSay(starts);
      if ((await starts.catch(() => true)) === false) say("What is missing there has changed meanwhile. Look at it again.");
    } finally {
      setBusy(false);
    }
  };
  const more = [...also, ...(others > also.length ? [`${others - also.length} other${others - also.length === 1 ? "" : "s"}`] : [])];
  const list = (title: string, all: MissingChange[]) =>
    all.length > 0 && <Changes title={title} all={all} ticks={ticks} off={busy} onTick={(m, on) => setSet((was) => ({ ...was, [m.id]: on }))} />;
  return (
    <Region kind="warning">
      <div className="says">
        {BACK} {given ? "Other members' apps know of changes that are missing there. " : ""}You decide for everybody how it goes on. Choose what this app puts right, then start over
        from here.
        {list("Missing there. Ticked: done again.", lacks)}
        {list("Done there since by somebody who may not. Ticked: undone.", undue)}
        {list("Done there since by people who may. Ticked: undone.", since)}
        {more.length > 0 && <p>Also missing there: {inOne(more)}.</p>}
        {missing.some((m) => m.isIn) && <p>{READS}</p>}
        {!given && <p>Until you start over, {WAIT}</p>}
      </div>
      <span className="row">
        <button type="button" aria-disabled={off} onClick={() => void start()}>
          Start over from here
        </button>
      </span>
    </Region>
  );
}

function asks(missing: MissingChange[], ticks: (m: MissingChange) => boolean) {
  const left = missing.filter((m) => m.again === "here" && !m.byRight && !ticks(m));
  const about = [
    "Everybody's app goes on from the server's state then. What is missing there and isn't done again is lost for good.",
    left.length > 0 && `You leave as it is there: ${left.map((m) => `${m.text}.`).join(" ")}`,
  ];
  return { title: "Start over from here?", about: about.filter(Boolean).join(" "), act: "Start over" };
}

function Changes({ title, all, ticks, off, onTick }: { title: string; all: MissingChange[]; ticks: (m: MissingChange) => boolean; off: boolean; onTick: (m: MissingChange, on: boolean) => void }) {
  const id = useId();
  return (
    <>
      <p id={id}>{title}</p>
      <ul aria-labelledby={id}>
        {all.map((m) => {
          const text = `${m.text}${m.at > 0 ? ` (${dayOf(m.at)})` : ""}`;
          return (
            <li key={m.id}>
              {m.again === "here" ? (
                <label>
                  <input type="checkbox" checked={ticks(m)} disabled={off} onChange={(e) => onTick(m, e.currentTarget.checked)} />
                  <span>{text}</span>
                </label>
              ) : (
                `${text}. ${otherwise(m)}`
              )}
            </li>
          );
        })}
      </ul>
    </>
  );
}

/// Who sees to what this app can't do.
function otherwise({ again, who, undue }: MissingChange): string {
  if (again === "theirs") return `The app of ${who} ${undue ? "undoes this" : "does this again"} by itself.`;
  if (again === "itself") return "This comes with starting over.";
  if (again === "you") return "Look at this yourself after you have started over.";
  return undue ? "This can't be undone." : "This can't be done again.";
}

const inOne = (names: string[]) => (names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : (names[0] ?? ""));
