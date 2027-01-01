// Muting a place and choosing what it notifies of: one small panel for a
// community, a channel, a thread and a conversation, opened from its row (a
// right click, a long press, the keyboard's menu key) or the bell over it.
// The worker keeps the choices with the account (worker.ts, `choosePlace`).

import { useId, useRef, useState, useSyncExternalStore, type MouseEvent, type PointerEvent } from "react";
import { askSignedSending, SignedDialog } from "./conversation/SignedSending";
import { time } from "./shared/dates";
import { BellIcon, BellOffIcon } from "./icons/index";
import { channelPlace, FOR_GOOD, threadPlace } from "./shared/levels";
import type { Screen, WakeLevel } from "./shared/protocol";
import { client } from "./session";
import { sliceOf } from "./slice";
import { openSettings } from "./settingsState";
import { platform } from "./platform";
import { say } from "./ui/Notice";
import { Popover } from "./ui/Popover";

/// A place whose panel can be opened.
export type Target =
  | { kind: "community" | "direct" | "group"; where: string; name: string }
  | { kind: "channel"; where: string; channel: number; name: string; community: string }
  /// `follows`: as it is where nothing was chosen. `library`: the thread is a
  /// library's item, whose replies are its new versions.
  | { kind: "thread"; where: string; channel: number; root: number; follows: boolean; library?: boolean };

const placeOf = (t: Target) =>
  t.kind === "channel" ? channelPlace(t.where, t.channel) : t.kind === "thread" ? threadPlace(t.where, t.channel, t.root) : t.where;

let open: { target: Target; from: HTMLElement } | null = null;
const listeners = new Set<() => void>();
const put = (next: typeof open) => {
  open = next;
  for (const listener of listeners) listener();
};
const subscribe = (changed: () => void) => {
  listeners.add(changed);
  return () => void listeners.delete(changed);
};

/// How long a finger rests on a row to open its panel, and how far it may
/// slip, in browsers that have no long press of their own.
const PRESS_MS = 500;
const SLIP = 8;
let press: { timer: ReturnType<typeof setTimeout>; x: number; y: number } | null = null;
const endPress = () => {
  if (press) clearTimeout(press.timer);
  press = null;
};

/// What a place's row takes to open its panel by right click, long press
/// and the keyboard's menu key (or Shift F10).
export function placeRow(target: Target) {
  const show = (from: HTMLElement) => {
    endPress();
    put({ target, from });
  };
  return {
    onContextMenu: (e: MouseEvent<HTMLElement>) => {
      e.preventDefault();
      show(e.currentTarget);
    },
    onPointerDown: (e: PointerEvent<HTMLElement>) => {
      endPress();
      if (e.pointerType !== "touch") return;
      const from = e.currentTarget;
      const timer = setTimeout(() => {
        // Lifting the finger isn't a press of the row any more.
        const stop = (click: Event) => {
          click.preventDefault();
          click.stopPropagation();
        };
        from.addEventListener("click", stop, { capture: true, once: true });
        addEventListener("pointerup", () => setTimeout(() => from.removeEventListener("click", stop, true), 50), { once: true });
        show(from);
      }, PRESS_MS);
      press = { timer, x: e.clientX, y: e.clientY };
    },
    onPointerMove: (e: PointerEvent<HTMLElement>) => {
      if (press && Math.hypot(e.clientX - press.x, e.clientY - press.y) > SLIP) endPress();
    },
    onPointerUp: endPress,
    onPointerCancel: endPress,
  };
}

const NONE: Screen["places"] = {};
const places = () => client.screen()?.places ?? NONE;
const usePlaces = sliceOf(places);

/// Whether `channel` of `where` notifies of nothing, so nothing sounds.
export function isQuiet(where: string, channel: number): boolean {
  const [own, whole] = [places()[channelPlace(where, channel)], places()[where]];
  return !!own && own.muted !== null || !!whole && whole.muted !== null || (own?.level ?? whole?.level) === "none";
}

/// The bell in a place's header.
export function PlaceBell({ target }: { target: Target }) {
  const own = usePlaces()[placeOf(target)];
  const shown = useSyncExternalStore(subscribe, () => open);
  const button = useRef<HTMLButtonElement>(null);
  const off = target.kind === "thread" ? !(own?.level ? own.level !== "none" : target.follows) : own != null && own.muted !== null;
  const item = target.kind === "thread" && !!target.library;
  const name = item ? (off ? "Not followed" : "Followed") : target.kind === "thread" ? (off ? "Replies here don't notify you" : "Replies here notify you") : off ? "Muted" : "Notifications";
  return (
    <button
      ref={button}
      type="button"
      className="icon-button"
      aria-label={item ? "Follow this item" : target.kind === "thread" ? "Notifications of this thread" : `Notifications${off ? ", muted" : ""}`}
      title={name}
      aria-haspopup="dialog"
      aria-expanded={shown?.from === button.current && shown !== null}
      onClick={() => put(shown?.from === button.current ? null : { target, from: button.current! })}
    >
      {off ? <BellOffIcon size={20} /> : <BellIcon size={20} />}
    </button>
  );
}

/// On the row of a muted place; its words are in the row's label.
export const MutedMark = () => (
  <span className="muted-mark" aria-hidden="true">
    <BellOffIcon size={16} />
  </span>
);

const LEVELS: { level: WakeLevel; name: string }[] = [
  { level: "all", name: "All messages" },
  { level: "mentions", name: "Only mentions" },
  { level: "none", name: "Nothing" },
];
const named = (level: WakeLevel) => LEVELS.find((l) => l.level === level)!.name;

const HOUR = 3_600_000;

/// The one panel open, once beside the app's pages.
export function PlaceMenu({ screen }: { screen: Screen }) {
  const shown = useSyncExternalStore(subscribe, () => open);
  return (
    <>
      {shown && <Panel key={placeOf(shown.target)} {...shown} screen={screen} />}
      <SignedDialog view={screen.view} />
    </>
  );
}

function Panel({ target, from, screen }: { target: Target; from: HTMLElement; screen: Screen }) {
  const anchor = useRef<HTMLElement | null>(from);
  const id = useId();
  const place = placeOf(target);
  const own = screen.places[place];
  // Shown as chosen at once, while the worker saves it.
  const [chosen, setChosen] = useState<WakeLevel | null | undefined>(undefined);
  const level = chosen === undefined ? (own?.level ?? null) : chosen;
  const close = () => put(null);
  const choose = (change: { level?: WakeLevel | null; until?: number | null }) =>
    client.request({ op: "place", place, ...change }).catch((e: Error) => {
      setChosen(undefined);
      say(e.message);
    });
  const mute = (until: number | null) => {
    void choose({ until });
    close();
  };
  const whole = screen.places[target.where]?.level ?? screen.notify?.levels[target.where] ?? "mentions";
  const otherwise = target.kind === "community" ? (screen.notify?.levels[target.where] ?? "mentions") : "all";
  const muted = own?.muted ?? null;
  const item = target.kind === "thread" && !!target.library;
  const name = item ? "This item" : target.kind === "thread" ? "This thread" : target.kind === "channel" ? `#${target.name}` : target.name;
  // Of a channel of the community shown, where signed sending can be asked for.
  // A library's server knows who publishes anyway.
  const channel =
    target.kind === "channel" && target.where === screen.host ? screen.view?.community?.channels.find((c) => c.id === target.channel) : undefined;
  const maySign = channel?.canManageMessages && channel.kind === "text" && !channel.library && (channel.signedUntil ?? 0) <= Date.now() / 1000 + (screen.view?.serverAhead ?? 0);
  const pick = (next: WakeLevel | null) => {
    setChosen(next);
    void choose({ level: next });
  };
  return (
    <Popover anchor={anchor} label={`Notifications of ${name}`} onClose={close} align={from.matches(".icon-button") ? "end" : "start"} className="place-menu">
      <h3>{name}</h3>
      {target.kind === "thread" ? (
        <>
          <label className="toggle">
            <input
              type="checkbox"
              checked={level ? level !== "none" : target.follows}
              onChange={(e) => pick(e.target.checked ? (target.follows ? null : "all") : "none")}
            />
            <span>
              <strong>{item ? "Follow" : "Notify me of replies"}</strong>
              <small className="muted">{item ? "You're told of new versions. On by itself for items you made or published in." : "On by itself in threads you start or write in."}</small>
            </span>
          </label>
          {/* Followed by itself, the server isn't told: it would learn who wrote here. In a library it knows. */}
          {!item && target.follows && level !== "none" && screen.notify?.on && screen.notify.push?.on && (
            <label className="toggle">
              <input type="checkbox" checked={level !== null} onChange={(e) => pick(e.target.checked ? "all" : null)} />
              <span>
                <strong>Also while the app is closed</strong>
                <small className="muted">The server is then told that you follow this thread, and may guess that you wrote in it.</small>
              </span>
            </label>
          )}
        </>
      ) : (
        <>
          {muted !== null ? (
            <div className="setting">
              <span>
                <strong>Muted</strong>
                <small className="muted">{muted === FOR_GOOD ? "Until you unmute it." : `Until ${time(muted / 1000)}.`}</small>
              </span>
              <button type="button" onClick={() => mute(null)}>
                Unmute
              </button>
            </div>
          ) : (
            <div role="group" aria-labelledby={`${id}-mute`} className="mute-for">
              <strong id={`${id}-mute`}>Mute</strong>
              <button type="button" onClick={() => mute(Date.now() + HOUR)}>
                1 hour
              </button>
              <button type="button" onClick={() => mute(Date.now() + 8 * HOUR)}>
                8 hours
              </button>
              <button type="button" onClick={() => mute(FOR_GOOD)}>
                Until I unmute it
              </button>
            </div>
          )}
          {target.kind !== "direct" && (
            <fieldset disabled={muted !== null}>
              <legend>Notify me of</legend>
              {target.kind === "channel" && (
                <label>
                  <input type="radio" name={id} checked={level === null} onChange={() => pick(null)} />
                  <span>
                    As in {target.community}
                    <small className="muted">{named(whole)}</small>
                  </span>
                </label>
              )}
              {LEVELS.map((l) => (
                <label key={l.level}>
                  <input
                    type="radio"
                    name={id}
                    checked={level === l.level || (level === null && target.kind !== "channel" && l.level === otherwise)}
                    onChange={() => pick(l.level)}
                  />
                  <span>{l.name}</span>
                </label>
              ))}
            </fieldset>
          )}
          <p className="fine">
            Devices whose app is closed take this up when it is next opened.
            {target.kind === "channel"
              ? " A channel muted for a time stays quiet while the app is closed, also after that, until you open the app."
              : !platform.inPhoneApp && " Until a timed mute ends, what arrives while the app is closed is listed without a sound."}
          </p>
        </>
      )}
      {maySign && (
        <button
          type="button"
          onClick={() => {
            close();
            askSignedSending(channel.id);
          }}
        >
          Require signed sending…
        </button>
      )}
      {!screen.notify?.on && (
        <p className="fine">
          This device shows no notifications.{" "}
          <button
            type="button"
            className="link"
            onClick={() => {
              close();
              openSettings("notifications");
            }}
          >
            Turn them on…
          </button>
        </p>
      )}
    </Popover>
  );
}
