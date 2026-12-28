// A second press at the same place, as of a double click, where the first
// answered a row and it went: the next row's button has come under the pointer,
// and would block, refuse or delete whom nobody meant. It is not pressed until
// it has stood there long enough to be seen.
//
// Only that: elsewhere a quick press is meant, such as "Hang up" where "Call"
// was, an entry of a menu that opens under the finger, or "Next" again.
//
// A member's row that is made anew, as they come online or change their keys,
// is still theirs: a press on it opens their card, as the one before did.
//
// A file taken out of a message not yet sent can be chosen again, and several
// are taken out one after the other: those rows don't count.
//
// What came is seen only once it is drawn, and a press is meant for what was
// seen as it began: where the page hangs, neither is when the page hears of it.

const ROW = 'li:not(.upload), [role="listitem"], .message';
const ACTS = 'button, a[href], select, summary, label, input, [role="button"]';
/// How long that is: the longest a system takes two clicks for a double one.
export const STANDS_MS = 500;
/// How long after a press its place is looked at, for an answer that takes a while.
const LOOKS_MS = 2_000;
/// How far apart two presses are at the same place: a mouse stays where it is, a finger doesn't.
const NEAR = { mouse: 8, touch: 24 };

/// The last one that answered in a row, and what row was drawn at its place since when.
let press: { x: number; y: number; at: number; row: Element; member: string | undefined; under: Element | null; since: number } | null = null;
let frame = 0;
/// What presses: WebKit calls the click after a finger a mouse's.
let pointer = "mouse";
/// When the press began that the next click ends, if by a pointer.
let down: number | null = null;

/// The row `e` belongs to. A menu or dialog is none, though it stands in one.
const rowOf = (e: Element | null) => {
  const found = e?.closest(`${ROW}, [popover], dialog`);
  return found?.matches(ROW) ? found : null;
};
/// Whose row it is, in a list of members.
const memberOf = (row: Element) => row.querySelector<HTMLElement>("[data-member]")?.dataset.member;
const rowAt = (x: number, y: number) => rowOf(document.elementFromPoint(x, y));

/// With each picture drawn, so that a row counts from when it can be seen,
/// also where the page hangs.
function look() {
  if (!press) return;
  const now = performance.now();
  const under = rowAt(press.x, press.y);
  if (under !== press.under) [press.under, press.since] = [under, now];
  if (now < Math.max(press.at + LOOKS_MS, press.since + STANDS_MS)) frame = requestAnimationFrame(look);
  else forget();
}

function forget() {
  press = null;
  cancelAnimationFrame(frame);
}

export function watchPresses() {
  addEventListener("pointerdown", (e: PointerEvent) => void ([pointer, down] = [e.pointerType, e.timeStamp]), true);
  addEventListener(
    "click",
    (e: MouseEvent) => {
      const began = (e.detail && down) || e.timeStamp;
      down = null;
      const drop = () => {
        e.preventDefault();
        e.stopImmediatePropagation();
      };
      // What came by itself, after the press began or just before (useSeen.ts).
      const seen = e.target instanceof Element && e.target.closest<HTMLElement>("[data-seen]")?.dataset.seen;
      if (seen && began < Number(seen)) return drop();
      // By a key or by the app itself; a screen reader's may come like that too, or with a place that isn't its button's.
      if (e.detail === 0 || !(e.target instanceof Element)) return;
      const row = e.target.closest(ACTS) && rowOf(e.target);
      if (row && row !== rowAt(e.clientX, e.clientY)) return;
      const near = NEAR[pointer === "mouse" ? "mouse" : "touch"];
      const theirs = press?.member !== undefined && row && memberOf(row) === press.member;
      if (press && row && !theirs && !press.row.isConnected && Math.hypot(e.clientX - press.x, e.clientY - press.y) <= near) {
        if (row !== press.under || began - press.since < STANDS_MS) return drop();
      }
      forget();
      if (!row) return;
      press = { x: e.clientX, y: e.clientY, at: performance.now(), row, member: memberOf(row), under: row, since: 0 };
      frame = requestAnimationFrame(look);
    },
    true,
  );
  // What the person moves there themselves, they look for.
  for (const name of ["wheel", "touchmove"]) addEventListener(name, forget, { capture: true, passive: true });
}
