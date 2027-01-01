// What one load of the page leaves for the next, after something went wrong.

import { PRESSED, STAYS } from "../shared/storageNames";

/// Whether this page was loaded as the person pressed "Reload" on one that
/// said something was wrong: then the same again is no answer.
export const triedAgain = (() => {
  try {
    const was = sessionStorage.getItem(PRESSED) !== null;
    sessionStorage.removeItem(PRESSED);
    return was;
  } catch {
    return false;
  }
})();
export function noteReload() {
  try {
    sessionStorage.setItem(PRESSED, "1");
  } catch {
    // It only says less.
  }
}

/// Whether the person said just before this start that they didn't sign out.
export function saidStays(): boolean {
  try {
    const said = sessionStorage.getItem(STAYS) !== null;
    sessionStorage.removeItem(STAYS);
    return said;
  } catch {
    return false;
  }
}
export function sayStays() {
  try {
    sessionStorage.setItem(STAYS, "1");
  } catch {
    // The next start asks again.
  }
}
