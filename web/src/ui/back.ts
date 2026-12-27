// The system's back (a phone's button or gesture, the browser's arrow)
// closes what is on top: a dialog, a settings section, a thread, the open
// channel on a phone. With nothing on top it returns to the place shown
// before (steps.ts).
//
// Each open layer stands for one entry in the page's history, over the
// entry of its place. An entry names its place only by a random id: the
// browser writes its history to disk, and where someone was isn't its to
// know.

import { useEffect, useRef } from "react";

interface Entry {
  layers: number;
  step?: string;
}

const layers: { current: () => void }[] = [];
/// The step whose place is shown, once there is one.
let here: string | null = null;
let returnTo: (step: string) => boolean = () => false;
/// Between asking the browser to go back and hearing that it did.
let going = false;
let planned = false;
/// The page is being loaded again or left. Going back now would call that off.
let leaving = false;
addEventListener("beforeunload", () => {
  leaving = true;
  // Still here after a while: it was called off another way.
  setTimeout(() => {
    leaving = false;
    plan();
  }, 5000);
});

const entry = (): Entry => ({ layers: 0, ...(history.state as Partial<Entry> | null) });

function go(by: number) {
  if (history.length <= -by) {
    // A tab copied without what came before it: there is nowhere to go, and
    // no word would come that the browser went.
    history.replaceState({ ...entry(), layers: 0 }, "");
    return plan();
  }
  going = true;
  history.go(by);
}

/// Brings the history to the step shown and as many entries as there are
/// layers, once the page has settled: a dialog that gives way to another
/// costs nothing.
function plan() {
  if (planned) return;
  planned = true;
  setTimeout(() => {
    planned = false;
    if (going || leaving) return;
    const at = entry();
    const step = here ?? undefined;
    if (step && at.step === undefined) {
      history.replaceState({ ...at, step }, "");
    } else if (step && at.step !== step) {
      // A new place takes the entry of the lowest layer that closed for it.
      // Going back to add it would make browsers skip the place before.
      if (at.layers > 1) return go(1 - at.layers);
      if (at.layers === 1) history.replaceState({ layers: 0, step }, "");
      else history.pushState({ layers: 0, step }, "");
    }
    const depth = entry().layers;
    if (depth > layers.length) return go(layers.length - depth);
    for (let n = depth + 1; n <= layers.length; n++) history.pushState({ layers: n, step }, "");
  }, 0);
}

addEventListener("popstate", () => {
  const ours = going;
  going = false;
  if (!ours) {
    const at = entry();
    if (at.step && at.step !== here) {
      for (const layer of [...layers].reverse()) layer.current();
      // A place no longer known: what is shown takes its entry.
      if (returnTo(at.step)) here = at.step;
      else history.replaceState({ ...at, step: here ?? undefined }, "");
    } else {
      for (const layer of layers.slice(at.layers).reverse()) layer.current();
    }
  }
  // A layer that chose to stay gets its entry back.
  plan();
});

/// Puts a layer on top, which going back closes by `current`. Answers how
/// to take it off.
export function layer(current: () => void): () => void {
  return put({ current });
}

function put(one: { current: () => void }) {
  layers.push(one);
  plan();
  return () => {
    const at = layers.indexOf(one);
    if (at >= 0) layers.splice(at, 1);
    plan();
  };
}

/// While `open`, going back calls `close`.
export function useBack(open: boolean, close: () => void) {
  const latest = useRef(close);
  latest.current = close;
  useEffect(() => {
    if (!open) return;
    return put(latest);
  }, [open]);
}

/// The step this page's history entry names, after a reload say.
export const stepAtStart = (): string | undefined => entry().step;

/// The place of `step` is shown.
export function showStep(step: string) {
  here = step;
  plan();
}

/// Calls `open` when going back or forward reaches another step; it answers
/// whether it knows that step's place.
export function onStep(open: (step: string) => boolean) {
  returnTo = open;
}
