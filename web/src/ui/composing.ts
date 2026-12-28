// A key pressed while an input method is at work, as for Japanese or Chinese,
// belongs to that: Enter takes the word it offers, the arrows go through its
// list, and Escape gives it up. Safari says of the Enter that ends it that
// nothing is being composed any more, and only its number, 229, tells.
//
// On Android nearly every word is composed while it is written, and a key of a
// keyboard on the desk goes to the input method first: one that comes here with
// its own number is one that it left, as the Enter on the screen is.
//
// So the app never hears such a key pressed, wherever it listens.

const FIELDS = "input, textarea, [contenteditable]";

/// What acts on text, menus and dialogs. All others go on: the keys of a call
/// (callHotkeys.ts) work while somebody writes, and an Android keyboard gives
/// every letter that number. So does every key let go, or one that is held to
/// talk would never end.
const ACTS = new Set(["Enter", "Tab", "Escape", " ", "Delete", "Backspace", "Home", "End", "PageUp", "PageDown", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"]);

const LEFT_BY_IT = /Android/.test(navigator.userAgent);

function keepFromApp(e: KeyboardEvent) {
  if (!ACTS.has(e.key) || !(e.keyCode === 229 || (e.isComposing && !LEFT_BY_IT))) return;
  if (e.target instanceof Element && e.target.matches(FIELDS)) e.stopImmediatePropagation();
}

/// Before anything else listens for keys.
export function watchComposing() {
  addEventListener("keydown", keepFromApp, true);
}
