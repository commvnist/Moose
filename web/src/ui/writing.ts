// Which composer the person writes in, for what makes room for it: a notice
// goes over the open keyboard, and a call's pictures on a phone (styles.css,
// calls.css go by `data-writing` on the composer).
//
// `:focus` alone won't do. A press beside the composer takes the focus from
// it before the press is over: what comes back then moves everything down,
// the release lands on something else, and what was pressed gets no click.
// So this changes only while nothing is pressed.

/// A phone's screen above its keyboard.
const LOW = matchMedia("(max-width: 37.5em) and (max-height: 31.25em)");

/// The pointer pressed now; -1 for a mouse button alone.
let pressed: number | null = null;
let marked: Element | null = null;

function settle() {
  if (pressed !== null) return;
  // Past the last button the Tab key goes on to the browser's own, in
  // Firefox at least, and the page's keeps the focus in name.
  const now = (document.hasFocus() && document.activeElement?.closest(".composer")) || null;
  if (marked !== now) marked?.removeAttribute("data-writing");
  marked = now;
  now?.setAttribute("data-writing", LOW.matches ? "low" : "");
}

const begins = (e: Event) => (pressed = (e as PointerEvent).pointerId ?? pressed ?? -1);
/// The click comes right after the release, before any timer.
const ends = () =>
  setTimeout(() => {
    pressed = null;
    settle();
  });

export function watchWriting() {
  const on = (types: string[], act: (event: Event) => void) => {
    for (const type of types) addEventListener(type, act, { capture: true, passive: true });
  };
  // A finger's press takes the focus with the mouse events after its release.
  on(["pointerdown", "mousedown"], begins);
  on(["pointerup", "mouseup", "click", "pointercancel", "dragend"], ends);
  // A release no page hears of: over the system's menu, or another window.
  on(["contextmenu"], (e) => (e as PointerEvent).pointerType !== "touch" && ends());
  on(["pointermove"], (e) => {
    const { pointerId, buttons } = e as PointerEvent;
    if (pointerId === pressed && buttons === 0) ends();
  });
  addEventListener("blur", ends);
  addEventListener("focus", () => setTimeout(settle));
  on(["focusin"], settle);
  // Focus has no place yet while it moves.
  on(["focusout"], () => setTimeout(settle));
  LOW.addEventListener("change", settle);
}
