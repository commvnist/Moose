import { useEffect, useState } from "react";
import { STANDS_MS } from "./presses";

/// For buttons that come by themselves, where a press may be on its way to what
/// stood there before: since when (`performance.now()`) those of `what` take
/// presses, once it has stood drawn for `STANDS_MS`, or null. They go by it with
/// `data-seen`: a press that began earlier isn't for them (presses.ts).
export function useSeen(what: unknown): number | null {
  const [seen, setSeen] = useState<{ what: unknown; at: number | null }>({ what, at: null });
  useEffect(() => {
    const forget = () => setSeen({ what, at: null });
    if (seen.at !== null && seen.what === what) {
      // Taken away and back before it was drawn: the last "forget" doesn't count.
      setSeen(seen);
      return forget;
    }
    let timer = 0;
    const frame = requestAnimationFrame(() => {
      const at = performance.now() + STANDS_MS;
      timer = window.setTimeout(() => setSeen({ what, at }), STANDS_MS);
    });
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(timer);
      forget();
    };
  }, [what]);
  return seen.what === what ? seen.at : null;
}
