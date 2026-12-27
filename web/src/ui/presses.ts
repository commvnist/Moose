// A second press at the same place, as of a double click, where the first made
// something else come under the pointer: the next row's button, once a row is
// answered and goes. Nobody meant that one, so it is not pressed until it has
// stood there long enough to be seen.

const ACTS = 'button, a[href], select, summary, label, input:not([type="text"], [type="search"], [type="password"]), [role="button"], [role^="menuitem"], [role="option"], [role="switch"], [role="tab"]';
const ROW = 'li, [role="listitem"], .message, .left-open';
/// How long that is: the longest a system takes two clicks for a double one.
const STANDS_MS = 500;
/// How long after a press its place is looked at, for an answer that takes a while.
const LOOKS_MS = 2_000;
const EVERY_MS = 50;
/// How far apart two presses are at the same place: a mouse stays where it is, a finger doesn't.
const NEAR = { mouse: 8, touch: 24 };

/// Whether it is the one pressed first, or that one drawn anew ("Try again",
/// where it failed again): in a list the next row's says the same.
const isSame = (now: Element, first: { button: Element; says: string; inRow: boolean }) =>
  now === first.button || (!first.inRow && !now.closest(ROW) && now.textContent === first.says);

let press: { x: number; y: number; at: number; first: { button: Element; says: string; inRow: boolean }; under: Element | null; since: number } | null = null;
let timer = 0;

const actsAt = (x: number, y: number) => document.elementFromPoint(x, y)?.closest(ACTS) ?? null;

function look() {
  if (!press) return;
  const now = performance.now();
  const under = actsAt(press.x, press.y);
  if (under !== press.under) [press.under, press.since] = [under, now];
}

function forget() {
  press = null;
  clearInterval(timer);
}

export function watchPresses() {
  addEventListener(
    "click",
    (e: MouseEvent) => {
      // By a key, or by the app itself.
      if (e.detail === 0 || !e.isTrusted) return;
      // Not the event's own target: a label's press comes once more, from its field.
      const target = actsAt(e.clientX, e.clientY);
      const near = NEAR[(e as PointerEvent).pointerType === "touch" ? "touch" : "mouse"];
      if (press && target && Math.hypot(e.clientX - press.x, e.clientY - press.y) <= near) {
        look();
        if (!isSame(target, press.first) && target === press.under && performance.now() - press.since < STANDS_MS) {
          e.preventDefault();
          e.stopImmediatePropagation();
          return;
        }
      }
      forget();
      if (!target) return;
      press = { x: e.clientX, y: e.clientY, at: performance.now(), first: { button: target, says: target.textContent ?? "", inRow: !!target.closest(ROW) }, under: target, since: 0 };
      timer = window.setInterval(() => (press && performance.now() - press.at < LOOKS_MS ? look() : forget()), EVERY_MS);
    },
    true,
  );
  // What the person moves there themselves, they look for.
  for (const name of ["wheel", "touchmove"]) addEventListener(name, forget, { capture: true, passive: true });
}
