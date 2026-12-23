// The one way to place a panel beside what opened it: above everything
// else, on the side with room, never past the window's edge.

import { useEffect, useLayoutEffect, useRef, type ReactNode, type RefObject } from "react";
import { useBack } from "./back";

/// Between the panel and what it belongs to, and the window's edge.
const GAP = 4;
const EDGE = 8;

/// Puts `panel` above or below `anchor`: on `side` if it fits there, else
/// where there is more room, no taller than that room, and pushed in from
/// the window's edges.
export function place(anchor: DOMRect, panel: HTMLElement, side: "above" | "below", align: "start" | "end") {
  panel.style.maxHeight = "";
  const { width, height } = panel.getBoundingClientRect();
  const above = anchor.top - GAP - EDGE;
  const below = innerHeight - anchor.bottom - GAP - EDGE;
  const wanted = side === "above" ? above : below;
  const other = side === "above" ? below : above;
  const up = (side === "above") === (height <= wanted || wanted >= other);
  const room = Math.max(up ? above : below, 0);
  const tall = Math.min(height, room);
  const left = align === "start" ? anchor.left : anchor.right - width;
  panel.style.maxHeight = `${room}px`;
  panel.style.left = `${Math.max(EDGE, Math.min(left, innerWidth - width - EDGE))}px`;
  panel.style.top = `${up ? anchor.top - GAP - tall : anchor.bottom + GAP}px`;
}

/// Whether `at` is in the browser's top layer. One from before popovers has
/// none, and throws at the selector: there it stands where its CSS puts it.
export const isPoppedUp = (at: HTMLElement) => "showPopover" in at && at.matches(":popover-open");

/// A panel beside `anchor`, over everything. It takes focus, and gives it
/// back to the anchor; Escape, a press elsewhere and the system's back
/// close it.
export function Popover({
  anchor,
  label,
  onClose,
  side = "below",
  align = "start",
  className,
  id,
  children,
}: {
  anchor: RefObject<HTMLElement | null>;
  label: string;
  onClose: () => void;
  side?: "above" | "below";
  align?: "start" | "end";
  className?: string;
  id?: string;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  useBack(true, onClose);
  useLayoutEffect(() => {
    const panel = ref.current!;
    const from = anchor.current;
    if (!isPoppedUp(panel)) panel.showPopover?.();
    const put = () => {
      if (!from) return;
      const at = from.getBoundingClientRect();
      // Scrolled away from what it belongs to, it says nothing any more.
      if (at.bottom < 0 || at.top > innerHeight) close.current();
      else place(at, panel, side, align);
    };
    put();
    (panel.querySelector<HTMLElement>("[data-autofocus]") ?? panel.querySelector<HTMLElement>("button, input, select") ?? panel).focus({
      preventScroll: true,
    });
    // It follows what it belongs to, at most once a frame.
    let frame = 0;
    const moved = (e: Event) => {
      if (e.target instanceof Node && panel.contains(e.target)) return;
      frame ||= requestAnimationFrame(() => {
        frame = 0;
        put();
      });
    };
    const away = (e: PointerEvent) => {
      const at = e.target as Node;
      if (!panel.contains(at) && !from?.contains(at)) close.current();
    };
    const size = new ResizeObserver(moved as unknown as ResizeObserverCallback);
    size.observe(panel);
    addEventListener("resize", moved);
    addEventListener("scroll", moved, true);
    addEventListener("pointerdown", away, true);
    return () => {
      cancelAnimationFrame(frame);
      size.disconnect();
      removeEventListener("resize", moved);
      removeEventListener("scroll", moved, true);
      removeEventListener("pointerdown", away, true);
    };
  }, [anchor, side, align]);
  // Once it is gone, unless a press elsewhere has already moved focus.
  useEffect(() => {
    const from = anchor.current;
    return () => {
      if (!document.activeElement || document.activeElement === document.body) from?.focus({ preventScroll: true });
    };
  }, [anchor]);
  return (
    <div
      ref={ref}
      id={id}
      popover="manual"
      role="dialog"
      aria-label={label}
      tabIndex={-1}
      className={className ? `popover ${className}` : "popover"}
      onKeyDown={(e) => {
        if (e.key !== "Escape") return;
        // Only this, not the dialog it may stand in.
        e.stopPropagation();
        e.preventDefault();
        onClose();
      }}
    >
      {children}
    </div>
  );
}
