// The Android app's window for an account that moves (MoveWindow.java): its
// WebView opens none unless the app was told for which address. The two
// pages then talk as in a browser. Null on the website, in the desktop app,
// and in an Android app whose WebView is too old for it.

interface MooseMove {
  postMessage(message: string): void;
  onmessage: ((event: { data: string }) => void) | null;
}

const bridge = (globalThis as { mooseMove?: MooseMove }).mooseMove;

/// The app answers at once. A tap opens a window for 5 seconds after it.
const WAIT_MS = 4_000;

function over(to: MooseMove) {
  return {
    /// Opens the window at `url`, or returns null. `ended` runs once it is
    /// gone again without the account having moved in it.
    async open(url: string, ended: () => void): Promise<Window | null> {
      const ready = await new Promise<boolean>((resolve) => {
        const timer = setTimeout(resolve, WAIT_MS, false);
        to.onmessage = ({ data }) => {
          clearTimeout(timer);
          resolve(data === "ready");
          if (data === "ended") {
            isOpen = false;
            ended();
          }
        };
        to.postMessage(`open ${url}`);
      });
      const opened = ready ? window.open(url, `move:${crypto.randomUUID()}`) : null;
      isOpen = opened !== null;
      return opened;
    },
    /// This page did what it does after a move: the app goes on to the new
    /// home, and says so where the old one doesn't know yet.
    done: (told: boolean) => to.postMessage(told ? "done" : "untold"),
  };
}

/// In that window: tells the app that the account is being made here from now
/// on, as the app lets nobody end that halfway; or that it couldn't be; or
/// that no answer came, so that it may have been. `name` is the one it is
/// being made under, or may have been.
export function sayMaking(how: "making" | "failed" | "unsure", name?: string) {
  (globalThis as { mooseMoving?: { postMessage(message: string): void } }).mooseMoving?.postMessage(name ? `${how} ${name}` : how);
}

/// Whether the window is open, for all this page knows.
let isOpen = false;
export const moveIsOpen = () => isOpen;

export const phoneMove = bridge ? over(bridge) : null;
