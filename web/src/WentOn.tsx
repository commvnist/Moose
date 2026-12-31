// A server that was put back to an older state and went on from there, without
// changes this device knows. Following it could bring back whoever was removed,
// and a server can go back whenever it likes, so the person decides.

import { type ReactNode, useEffect, useState } from "react";
import { dayOf } from "./shared/dates";
import type { MissingChange, View } from "./shared/protocol";
import { client } from "./session";
import { ask } from "./ui/ask";
import { orSay, say } from "./ui/Notice";
import { STANDS_MS } from "./ui/presses";

type State = NonNullable<View["wentOn"]>;

/// What was put off, until the app is started again or something else is
/// missing: a server that goes back again is told of again.
const putOff = new Set<string>();

/// Over the conversation `where` (a server or a conversation).
export function WentOn({ where, view }: { where: string; view?: View | null }) {
  const [, look] = useState(0);
  const [busy, setBusy] = useState(false);
  const [stood, setStood] = useState("");
  const state = view?.wentOn;
  const id = state?.id ?? "";
  // It comes by itself, where a press may be on its way to something else.
  useEffect(() => {
    if (!id) return;
    const timer = setTimeout(() => setStood(id), STANDS_MS);
    return () => clearTimeout(timer);
  }, [id]);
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
  const { id: _, ...says } = state;
  const what = `${where} ${JSON.stringify(says)}`;
  const later = putOff.has(what);
  const off = busy || stood !== id;
  const goOn = async () => {
    if (off) return;
    setBusy(true);
    try {
      if (state.missing.some((m) => m.isIn || m.undue) && !(await ask(asks(state.missing)))) return;
      const went = client.request<boolean>({ op: "goOn", where, id });
      orSay(went);
      if ((await went.catch(() => true)) === false) say("What is missing there has changed meanwhile. Look at it again.");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Region kind={state.missing.length ? "warning" : "info"}>
      <div className="says">{later ? "This server is missing changes. Until you go on with its state, nothing you write here is sent." : <Says state={state} />}</div>
      {state.readable && (
        <span className="row">
          <button type="button" aria-disabled={off} onClick={() => void goOn()}>
            Go on with the server's state
          </button>
          {!later && state.missing.length > 0 && (
            <button
              type="button"
              aria-disabled={off}
              onClick={() => {
                if (off) return;
                putOff.add(what);
                look((n) => n + 1);
              }}
            >
              Not now
            </button>
          )}
        </span>
      )}
    </Region>
  );
}

function Region({ kind, label = "The server went back to an older state", children }: { kind: "warning" | "info"; label?: string; children: ReactNode }) {
  return (
    <section className="left-open" aria-label={label}>
      <div className={`notice ${kind}`} role="status">
        {children}
      </div>
    </section>
  );
}

const READS = "Whoever is in there because of this can read what is written there until they are removed.";

function asks(missing: MissingChange[]) {
  const back = missing.filter((m) => m.isIn && !m.undue);
  const undue = missing.filter((m) => m.undue);
  const said = (all: MissingChange[]) => all.map((m) => `${m.text}.`).join(" ");
  const about = [
    back.length && `${said(back)} ${back.length > 1 ? "None of this counts" : "That doesn't count"} there.`,
    undue.length && `${said(undue)} ${undue.length > 1 ? "All of this counts" : "That counts"} there.`,
    missing.some((m) => m.isIn) && READS,
    doneAgain([...back, ...undue]),
  ];
  return { title: "Go on with the server's state?", about: about.filter(Boolean).join(" "), act: "Go on" };
}

/// Who sees to all of `missing`, or none where that differs.
function doneAgain(missing: MissingChange[]): string {
  const [first] = missing;
  const same = missing.every((m) => m.undue === first.undue && m.again === first.again && m.who.join() === first.who.join());
  return same ? again(first, missing.length > 1) : "Not all of it is put right by itself.";
}

function again({ again, who, undue }: MissingChange, more = false): string {
  const it = more ? "these" : "this";
  const does = undue ? `undoes ${it}` : `does ${it} again`;
  switch (again) {
    case "here":
      return `This app ${does} once you go on.`;
    case "theirs":
      return `The app of ${who[0]} ${does}, once it has gone on too.`;
    case "you":
      return `Look at ${it} yourself after you go on.`;
    case "ask":
      return `Ask ${inOne(who, "or")} to see to ${it}.`;
    default:
      return undue ? `Nobody there can undo ${it}.` : `Nobody there may do ${it} again.`;
  }
}

function Says({ state: { missing, others, also, othersDone, looking, readable } }: { state: State }) {
  const back = "This server was put back to an older state.";
  if (looking) return <>{back} This app is finding out what is missing there. Until then, what you write waits here.</>;
  if (!readable) {
    return (
      <>
        {back} What it holds now doesn't fit what this device knows, and it can't be read here. You can still read what this device has. Ask whoever runs the
        server. To go on without it, remove it from this app and join again with a new invite.
      </>
    );
  }
  const more = [...also, ...(others > also.length ? [`${others - also.length} other${others - also.length === 1 ? "" : "s"}`] : [])];
  if (!missing.length)
    return (
      <>
        {back} {also.length ? `Missing there: ${inOne(more, "and")}.` : `${others === 1 ? "A change is" : `${others} changes are`} missing there.`} What you write
        is sent once you go on.
      </>
    );
  const undue = missing.filter((m) => m.undue);
  const lacks = missing.filter((m) => !m.undue);
  return (
    <>
      {back}
      {lacks.length > 0 && (
        <>
          {" "}
          Missing there:
          <Changes all={lacks} />
        </>
      )}
      {more.length > 0 && `${lacks.length ? "And also" : " Missing there"}: ${inOne(more, "and")}. `}
      {undue.length > 0 && (
        <>
          {" "}
          Done there since, though by what this device knows it may not be:
          <Changes all={undue} />
          {othersDone > 0 && `And ${othersDone} other thing${othersDone === 1 ? "" : "s"}. `}
        </>
      )}
      {missing.some((m) => m.isIn) && `${READS} `}
      Until you go on, you can read what this device has, and what you write waits here.
    </>
  );
}

function Changes({ all }: { all: MissingChange[] }) {
  const one = all.every((m) => again(m) === again(all[0]));
  return (
    <>
      <ul>
        {all.map((m) => (
          <li key={`${m.text} ${m.at}`}>
            {m.text}
            {m.at > 0 && ` (${dayOf(m.at)})`}
            {one ? "" : `. ${again(m)}`}
          </li>
        ))}
      </ul>
      {one && `${again(all[0], all.length > 1)} `}
    </>
  );
}

const inOne = (names: string[], word: string) => (names.length > 1 ? `${names.slice(0, -1).join(", ")} ${word} ${names.at(-1)}` : (names[0] ?? ""));
