// Where the focus goes when what had it goes: a row answered, a button that is
// done with, the field of a channel that was deleted. Left to the browser it
// is nowhere, and whoever uses the keyboard or a screen reader starts again
// from the top of the page. What knows better places it itself, first (a
// dialog, the log, the members).
//
// It never goes to a field or to anything that acts: whoever types on, or
// presses Enter a second time, did not mean what is there now. So it goes to a
// row, a list, a part of the page or a heading, and one Tab leads on.

/// What the focus may go to, nearest first.
const PLACE = 'li, [role="listitem"], .notice, .message, ul, ol, [role="list"], section, [role="region"], form, dialog';
/// Of these, the row beside what went comes first.
const ROWS = 'ul, ol, [role="list"], .left-open';
/// Lists that find the next of theirs themselves.
const OWN = ".messages, [data-member]";
/// What a page is made of: past these nothing is beside what went.
const PAGE = ".conversation, .sidebar, .members, .rail, .app, .shell, main, body";
/// For those that know better to go first.
const AFTER_MS = 50;

/// The name of what the conversation's part of the page shows.
export const headingIn = (page: ParentNode) => page.querySelector<HTMLElement>(".conversation :is(h1, h2)");

type Way = [parent: Element, index: number][];

/// What had the focus, and which child of which it was, up to the page.
let last: { at: HTMLElement; way: Way } | null = null;
let byKey = false;
let planned = false;

const nowhere = () => !document.activeElement || document.activeElement === document.body;

function remember(e: FocusEvent) {
  const at = e.target;
  if (!(at instanceof HTMLElement) || at === document.body) return;
  const way: Way = [];
  for (let child: Element = at, parent = at.parentElement; parent; child = parent, parent = parent.parentElement) {
    way.push([parent, [...parent.children].indexOf(child)]);
  }
  last = { at, way };
}

const place = (e: Element | null | undefined) => (e instanceof HTMLElement && e.matches(PLACE) && e.checkVisibility() ? e : null);

/// What stands nearest to where `way` led.
function nearest(way: Way): HTMLElement | null {
  const from = way.findIndex(([parent]) => parent.isConnected);
  if (from >= 0) {
    // Gone with its row, or its whole list.
    if (way[from][0].closest(OWN) && !way[from][0].closest(".message")) return null;
    if (way.slice(0, from).some(([parent]) => parent.matches(OWN))) return null;
    for (const [parent, index] of way.slice(from)) {
      if (parent.matches(PAGE)) break;
      const row = parent.matches(ROWS) && (place(parent.children[index]) ?? place(parent.children[index - 1]));
      const at = row || place(parent);
      if (at) return at;
    }
  }
  return headingIn(document);
}

function go(to: HTMLElement | null) {
  if (!to) return;
  if (!to.hasAttribute("tabindex")) {
    to.tabIndex = -1;
    to.addEventListener("blur", () => to.removeAttribute("tabindex"), { once: true });
  }
  to.focus({ preventScroll: !byKey });
}

function check() {
  if (!last || !nowhere() || planned) return;
  // One that is only off, while it is at work, is waited for.
  if (last.at.isConnected && last.at.matches(":disabled")) return;
  planned = true;
  setTimeout(() => {
    planned = false;
    if (!last || !nowhere() || (last.at.isConnected && last.at.matches(":disabled"))) return;
    const { way } = last;
    last = null;
    go(nearest(way));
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
        const at = last?.at;
        if (at && at === target && at.isConnected && !at.matches(":disabled") && document.hasFocus() && nowhere()) last = null;
      });
    },
    true,
  );
  addEventListener("pointerdown", () => (byKey = false), true);
  addEventListener(
    "keydown",
    (e: KeyboardEvent) => {
      byKey = true;
      // Held down, it presses what the focus came to since.
      if (e.repeat && e.key === "Enter" && e.target instanceof Element && e.target.closest("button, a[href], summary")) e.preventDefault();
    },
    true,
  );
  new MutationObserver(check).observe(document.body, { subtree: true, childList: true, attributeFilter: ["disabled"] });
}
