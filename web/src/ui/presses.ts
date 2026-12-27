// A second press at the same place, as of a double click, where the first
// answered a row and it went: the next row's button has come under the pointer,
// and would block, refuse or delete whom nobody meant. It is not pressed until
// it has stood there long enough to be seen.
//
// Only that: elsewhere a quick press is meant, such as "Hang up" where "Call"
// was, an entry of a menu that opens under the finger, or "Next" again.

//
// A file taken out of a message not yet sent can be chosen again, and several
// are taken out one after the other: those rows don't count.

const ROW = 'li:not(.upload), [role="listitem"], .message';
const ACTS = 'button, a[href], select, summary, label, input, [role="button"]';
/// How long that is: the longest a system takes two clicks for a double one.
const STANDS_MS = 500;
/// How long after a press its place is looked at, for an answer that takes a while.
const LOOKS_MS = 2_000;
const EVERY_MS = 50;
/// How far apart two presses are at the same place: a mouse stays where it is, a finger doesn't.
const NEAR = { mouse: 8, touch: 24 };

let press: { x: number; y: number; at: number; row: Element; under: Element | null; since: number } | null = null;
let timer = 0;
/// What presses: WebKit calls the click after a finger a mouse's.
let pointer = "mouse";

/// The row `e` belongs to. A menu or dialog is none, though it stands in one.
const rowOf = (e: Element | null) => {
  const found = e?.closest(`${ROW}, [popover], dialog`);
  return found?.matches(ROW) ? found : null;
};
const rowAt = (x: number, y: number) => rowOf(document.elementFromPoint(x, y));

function look() {
  if (!press) return;
  const under = rowAt(press.x, press.y);
  if (under !== press.under) [press.under, press.since] = [under, performance.now()];
}

function forget() {
  press = null;
  clearInterval(timer);
}

export function watchPresses() {
  addEventListener("pointerdown", (e: PointerEvent) => void (pointer = e.pointerType), true);
  addEventListener(
    "click",
    (e: MouseEvent) => {
      // By a key or by the app itself; a screen reader's may come like that too, or with a place that isn't its button's.
      if (e.detail === 0 || !(e.target instanceof Element)) return;
      const row = e.target.closest(ACTS) && rowOf(e.target);
      if (row && row !== rowAt(e.clientX, e.clientY)) return;
      const near = NEAR[pointer === "mouse" ? "mouse" : "touch"];
      if (press && row && !press.row.isConnected && Math.hypot(e.clientX - press.x, e.clientY - press.y) <= near) {
        look();
        if (performance.now() - press.since < STANDS_MS) {
          e.preventDefault();
          e.stopImmediatePropagation();
          return;
        }
      }
      forget();
      if (!row) return;
      press = { x: e.clientX, y: e.clientY, at: performance.now(), row, under: row, since: 0 };
      timer = window.setInterval(() => (press && performance.now() - press.at < LOOKS_MS ? look() : forget()), EVERY_MS);
    },
    true,
  );
  // What the person moves there themselves, they look for.
  for (const name of ["wheel", "touchmove"]) addEventListener(name, forget, { capture: true, passive: true });
}
