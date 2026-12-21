import { useLayoutEffect, type RefObject } from "react";

/// Whether `e` takes room on the page: not hidden, nor laid over it as what
/// is only read out is.
function stands(e: Element) {
  return e.getBoundingClientRect().height > 0 && !["absolute", "fixed"].includes(getComputedStyle(e).position);
}

/// What stands below `log` in its conversation.
function belowOf(log: Element) {
  for (let e: Element | null = log; e && !e.matches(".conversation"); e = e.parentElement)
    for (let next = e.nextElementSibling; next; next = next.nextElementSibling) if (stands(next)) return next;
}

/// Keeps what floats at the window's foot above what people press there:
/// what stands below a log (the composer, with what is attached or replied
/// to) and a call's controls. Only it moves, by the `--clear` its `bottom`
/// adds. A `data-low` marks one too high to stand above them, which may
/// then leave out what it can spare. Call it after the effect that shows
/// `floating`, since what isn't shown has no size.
export function useClear(floating: RefObject<HTMLElement | null>) {
  useLayoutEffect(() => {
    const at = floating.current;
    if (!at || at.getBoundingClientRect().height === 0) return;
    const all = (selector: string) => [...document.querySelectorAll(selector)];
    const place = () => {
      at.removeAttribute("data-low");
      at.style.setProperty("--clear", "0px");
      const gap = parseFloat(getComputedStyle(at).bottom);
      let own = at.getBoundingClientRect();
      let top = innerHeight;
      const clear = (e: Element | undefined) => {
        const r = e?.getBoundingClientRect();
        if (r && r.height > 0 && r.left < own.right && r.right > own.left) top = Math.min(top, r.top);
      };
      for (const log of all(".messages")) clear(belowOf(log));
      all(".stage-foot").forEach(clear);
      if (own.height + 2 * gap > top) {
        at.setAttribute("data-low", "");
        own = at.getBoundingClientRect();
      }
      // On a screen still too low for both, the whole of it shows.
      const room = innerHeight - own.height - 2 * gap;
      at.style.setProperty("--clear", `${Math.max(0, Math.min(innerHeight - top, room))}px`);
    };
    // A log gives way to whatever grows below it.
    const size = new ResizeObserver(place);
    const watch = () => {
      size.disconnect();
      for (const e of all(".messages, .stage-foot")) size.observe(e);
    };
    place();
    watch();
    // Another page may open while it shows.
    const pages = new MutationObserver(() => {
      place();
      watch();
    });
    pages.observe(document.body, { childList: true, subtree: true });
    addEventListener("resize", place);
    return () => {
      size.disconnect();
      pages.disconnect();
      removeEventListener("resize", place);
    };
  });
}
