// The system's back (a phone's button or gesture, the browser's arrow)
// closes what is on top: a dialog, a settings section, the open channel
// on a phone. Each open layer stands for one entry in the page's history.

import { useEffect, useRef } from "react";

const layers: { current: () => void }[] = [];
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

const depth = (): number => (history.state as { layers?: number } | null)?.layers ?? 0;

/// Brings the history to as many entries as there are layers, once the
/// page has settled: a dialog that gives way to another costs nothing.
function plan() {
  if (planned) return;
  planned = true;
  setTimeout(() => {
    planned = false;
    if (going || leaving) return;
    const over = depth() - layers.length;
    if (over > 0) {
      going = true;
      history.go(-over);
    }
    for (let n = depth() + 1; over < 0 && n <= layers.length; n++) history.pushState({ layers: n }, "");
  }, 0);
}

addEventListener("popstate", () => {
  const ours = going;
  going = false;
  if (!ours) for (const layer of layers.slice(depth()).reverse()) layer.current();
  // A layer that chose to stay gets its entry back.
  plan();
});

/// While `open`, going back calls `close`.
export function useBack(open: boolean, close: () => void) {
  const latest = useRef(close);
  latest.current = close;
  useEffect(() => {
    if (!open) return;
    layers.push(latest);
    plan();
    return () => {
      layers.splice(layers.indexOf(latest), 1);
      plan();
    };
  }, [open]);
}
