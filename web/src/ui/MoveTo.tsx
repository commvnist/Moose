// Moving a community or conversation to another server, and what becomes of
// it: that it is under way, that it is done, or why it wasn't made. A move
// takes up to two minutes, so it is kept here, not on the screen it was
// asked on: that one shows it again when opened, and where it isn't open
// the window's foot says how it ended.

import { Fragment, useEffect, useSyncExternalStore, type ReactNode } from "react";
import { WorkerError } from "../client";
import { FormEnd } from "./FormEnd";
import { Notice, say } from "./Notice";

interface Move {
  to: string;
  failed: string | null;
  /// Whether it was made isn't known.
  unsure: boolean;
}
/// The last move asked for of each place, by its key, until it is done.
const moves = new Map<string, Move>();
/// The places whose move is on screen.
const watched = new Map<string, number>();
const listeners = new Set<() => void>();

function put(place: string, move: Move | null) {
  if (move) moves.set(place, move);
  else moves.delete(place);
  for (const listener of listeners) listener();
}

async function move(place: string, name: string, to: string, run: (to: string) => Promise<unknown>) {
  put(place, { to, failed: null, unsure: false });
  try {
    await run(to);
    put(place, null);
    say(`${name} is on ${to} now.`);
  } catch (e) {
    const failed = (e as Error).message;
    put(place, { to, failed, unsure: e instanceof WorkerError && e.code === "UNSURE" });
    if (!watched.has(place)) say(`${name}: ${failed}`);
  }
}

/// The last move of `place` asked for on this page, while it is under way
/// or once it failed.
export function useMove(place: string) {
  return useSyncExternalStore(
    (changed) => {
      listeners.add(changed);
      return () => {
        listeners.delete(changed);
      };
    },
    () => moves.get(place) ?? null,
  );
}

/// A button for each server `place`, named `name`, may move to, and how
/// the last move of it stands, with why it waits (`waits`, by the server it
/// goes to). Given `row`, it makes each server's row around its button,
/// which says only "Move".
export function MoveTo({
  place,
  name,
  what,
  servers,
  disabled,
  waits,
  row,
  run,
}: {
  place: string;
  name: string;
  what: "community" | "conversation";
  servers: string[];
  disabled: boolean;
  waits: Record<string, string>;
  row?: (to: string, button: ReactNode) => ReactNode;
  run: (to: string) => Promise<unknown>;
}) {
  const now = useMove(place);
  useEffect(() => {
    watched.set(place, (watched.get(place) ?? 0) + 1);
    return () => {
      const left = watched.get(place)! - 1;
      if (left > 0) watched.set(place, left);
      else watched.delete(place);
    };
  }, [place]);
  if (now?.failed) {
    return (
      <>
        <Notice kind={now.unsure ? "warning" : "error"}>{now.failed}</Notice>
        <FormEnd
          action="Try again"
          quiet
          disabled={disabled}
          onAction={() => void move(place, name, now.to, run)}
          onCancel={() => put(place, null)}
          cancel="Later"
        />
      </>
    );
  }
  if (now) {
    return (
      <>
        <Notice kind="info">
          Moving {name} to {now.to}… This can take up to two minutes.
        </Notice>
        {waits[now.to] && <Notice kind="info">{waits[now.to]}</Notice>}
      </>
    );
  }
  return servers.map((to) => {
    const words = `Move this ${what} to ${to}`;
    const button = (
      <button type="button" aria-label={words} disabled={disabled} onClick={() => void move(place, name, to, run)}>
        {row ? "Move" : words}
      </button>
    );
    return <Fragment key={to}>{row ? row(to, button) : button}</Fragment>;
  });
}
