import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";

/// How near the end of a message log, in pixels, still counts as reading
/// the newest: a reader there follows new messages.
const NEAR_END = 64;
/// How near the top, in pixels, asks for earlier messages.
const NEAR_TOP = 200;

export interface LogScroll {
  /// Scrolled up from the newest messages.
  away: boolean;
  /// Messages added below while away.
  unseen: number;
  /// Scrolls to the newest message.
  toPresent: () => void;
  /// The next rows added are this person's own: they are scrolled to.
  sent: () => void;
}

/// Keeps a message log's scroll where a reader expects it as rows come and
/// go: at the newest while the reader is there or has just sent, and on the
/// same rows when older ones are added above or newer ones below. `first`
/// is the id of the oldest row shown and `count` the rows shown; `onTop`,
/// when set, is asked for earlier rows as the reader nears the top.
export function useLogScroll(
  log: RefObject<HTMLElement | null>,
  first: number | undefined,
  count: number,
  onTop: (() => void) | null,
): LogScroll {
  const [away, setAway] = useState(false);
  const [unseen, setUnseen] = useState(0);
  /// Whether the reader is at the newest rows, so follows new ones.
  const following = useRef(true);
  const mine = useRef(false);
  /// The rows and scroll as last laid out or scrolled.
  const seen = useRef<{ first: number | undefined; count: number; height: number; top: number } | null>(null);
  const top = useRef(onTop);
  top.current = onTop;

  useLayoutEffect(() => {
    const el = log.current;
    if (!el) return;
    const before = seen.current;
    const prepended = before?.first !== undefined && first !== undefined && first < before.first;
    if (following.current || mine.current) {
      el.scrollTop = el.scrollHeight;
      following.current = true;
    } else if (prepended) {
      // The rows read stay where they were: the log grew above them.
      el.scrollTop = before.top + (el.scrollHeight - before.height);
    } else if (before && count > before.count) {
      setUnseen((n) => n + (count - before.count));
    }
    mine.current = false;
    seen.current = { first, count, height: el.scrollHeight, top: el.scrollTop };
  }, [log, first, count]);

  useEffect(() => {
    const el = log.current;
    if (!el) return;
    const onScroll = () => {
      const near = el.scrollHeight - el.scrollTop - el.clientHeight < NEAR_END;
      following.current = near;
      setAway(!near);
      if (near) setUnseen(0);
      if (seen.current) {
        seen.current.height = el.scrollHeight;
        seen.current.top = el.scrollTop;
      }
      if (el.scrollTop < NEAR_TOP && !near) top.current?.();
    };
    // The log shrinking (a keyboard opening, the composer growing) keeps
    // a reader at the newest there.
    const resized = new ResizeObserver(() => {
      if (following.current) el.scrollTop = el.scrollHeight;
    });
    el.addEventListener("scroll", onScroll, { passive: true });
    resized.observe(el);
    return () => {
      el.removeEventListener("scroll", onScroll);
      resized.disconnect();
    };
  }, [log]);

  const toPresent = useCallback(() => {
    const el = log.current;
    following.current = true;
    setAway(false);
    setUnseen(0);
    if (el) el.scrollTop = el.scrollHeight;
  }, [log]);
  const sent = useCallback(() => {
    mine.current = true;
  }, []);
  return { away, unseen, toPresent, sent };
}
