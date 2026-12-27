// Where the focus goes when what had it goes: a notice answered, a button
// that is done with. Left to the browser it is nowhere, and whoever uses the
// keyboard or a screen reader starts again from the top of the page. What
// knows better places it itself, first (a dialog, the log, the members).

const FOCUSABLE = 'button:not(:disabled), a[href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), summary, [tabindex="0"]';
/// Lists that find the next of theirs themselves.
const OWN = ".messages, [data-member]";
/// What a page is made of: past these nothing is beside what went.
const PAGE = ".conversation, .sidebar, .members, .rail, .app, .shell, main, body";
/// For those that know better to go first.
const AFTER_MS = 50;

/// What had the focus, and which child of which it was, up to the page.
let last: { at: HTMLElement; way: [parent: Element, index: number][] } | null = null;
let byKey = false;
let planned = false;

const nowhere = () => !document.activeElement || document.activeElement === document.body;
const off = (e: HTMLElement) => e.matches(":disabled");

function remember(e: FocusEvent) {
  const at = e.target;
  if (!(at instanceof HTMLElement) || at === document.body) return;
  const way: [Element, number][] = [];
  for (let child: Element = at, parent = at.parentElement; parent; child = parent, parent = parent.parentElement) {
    way.push([parent, [...parent.children].indexOf(child)]);
  }
  last = { at, way };
}

const seen = (e: HTMLElement) => e.checkVisibility();
const firstIn = (e: Element | undefined) =>
  e && ([...(e.matches(FOCUSABLE) ? [e as HTMLElement] : []), ...e.querySelectorAll<HTMLElement>(FOCUSABLE)].find(seen) ?? null);

/// What stands nearest to where `way` led.
function nearest(way: [Element, number][]): HTMLElement | null {
  const from = way.findIndex(([parent]) => parent.isConnected);
  if (from < 0) return null;
  const message = way[from][0].closest<HTMLElement>(".message[tabindex]");
  if (message) return message;
  // Gone with its row, or its whole list.
  if (way[from][0].closest(OWN) || way.slice(0, from).some(([parent]) => parent.matches(OWN))) return null;
  for (const [parent, index] of way.slice(from)) {
    if (parent.matches(PAGE)) break;
    const there = firstIn(parent.children[index]) ?? firstIn(parent.children[index - 1]);
    if (there) return there;
    if (parent instanceof HTMLDialogElement) return parent;
  }
  const field = document.querySelector<HTMLElement>(".conversation .composer textarea:not(:disabled)");
  // A press there would have the phone's keyboard come up unasked.
  return field && seen(field) && (byKey || !matchMedia("(pointer: coarse)").matches) ? field : null;
}

function check() {
  if (!last || !nowhere()) return;
  if (last.at.isConnected) {
    // It was off while it was at work.
    if (!off(last.at) && seen(last.at)) last.at.focus({ preventScroll: true });
    return;
  }
  if (planned) return;
  planned = true;
  setTimeout(() => {
    planned = false;
    if (!last || !nowhere() || last.at.isConnected) return;
    const next = nearest(last.way);
    last = null;
    next?.focus({ preventScroll: !byKey });
  }, AFTER_MS);
}

export function watchFocus() {
  addEventListener("focusin", remember, true);
  addEventListener(
    "focusout",
    ({ target, relatedTarget }: FocusEvent) => {
      if (relatedTarget) return;
      // Left by a press beside it, not by going away.
      setTimeout(() => {
        if (last && last.at === target && last.at.isConnected && !off(last.at) && document.hasFocus() && nowhere()) last = null;
      });
    },
    true,
  );
  addEventListener("keydown", () => (byKey = true), true);
  addEventListener("pointerdown", () => (byKey = false), true);
  new MutationObserver(check).observe(document.body, { subtree: true, childList: true, attributeFilter: ["disabled"] });
}
