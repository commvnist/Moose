import { useEffect, useState } from "react";
import { STANDS_MS } from "./presses";

/// For buttons that come by themselves, where a press may be on its way to what
/// stood there before: since when (`performance.now()`) those of `what` take
/// presses, once it has stood drawn for `ms`, or null. They go by it with
/// `data-seen`: a press that began earlier isn't for them (presses.ts). `was` is
/// what this answered for the same `what`, shown elsewhere before.
export function useSeen(what: unknown, ms = STANDS_MS, was: number | null = null): number | null {
  const [seen, setSeen] = useState({ what, at: was });
  useEffect(() => {
    const forget = () => setSeen({ what, at: null });
    if (seen.at !== null && seen.what === what) {
      // Taken away and back before it was drawn: the last "forget" doesn't count.
      setSeen(seen);
      return forget;
    }
    let timer = 0;
    const frame = requestAnimationFrame(() => {
      const at = performance.now() + ms;
      timer = window.setTimeout(() => setSeen({ what, at }), ms);
    });
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(timer);
      forget();
    };
  }, [what]);
  return seen.what === what ? seen.at : null;
}
