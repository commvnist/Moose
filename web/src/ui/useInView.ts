// Moving what has just been drawn into view.

import { useEffect, useRef } from "react";

/// For a question that comes below what fits on a small screen: once `asked`,
/// it has the focus, and is in view with its buttons.
export function useInView(asked: boolean) {
  const asks = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (!asked) return;
    asks.current?.focus({ preventScroll: true });
    [...(asks.current?.parentElement?.children ?? [])].findLast((e) => !e.matches(".visually-hidden"))?.scrollIntoView({ block: "nearest" });
  }, [asked]);
  return asks;
}
