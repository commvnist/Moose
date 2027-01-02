// What the app says about what just happened or how things stand: one look
// for each meaning, wherever it is shown.

import { useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { REPORT_WAITS, REPORTED } from "../shared/protocol";
import { useClear } from "./clear";
import { isPoppedUp } from "./Popover";

type Kind =
  /// Something didn't work. Say what, and what to do about it.
  | "error"
  /// Something isn't as it should be, and the person decides.
  | "warning"
  /// Something is so, or went well. Not coloured: nothing is asked.
  | "info";

/// `still` is for what was already so when the screen opened: shown, but
/// not read out as news. `action` is the button that answers it.
export function Notice({
  kind,
  still,
  action,
  children,
}: {
  kind: Kind;
  still?: boolean;
  action?: ReactNode;
  children: ReactNode;
}) {
  const role = still ? undefined : kind === "error" ? "alert" : "status";
  if (action) {
    return (
      <div className={`notice answered ${kind}`} role={role}>
        <span>{children}</span>
        {action}
      </div>
    );
  }
  return (
    <p className={`notice ${kind}`} role={role}>
      {children}
    </p>
  );
}

/// The worker's last word on what was asked of it, if any. With `fresh`, as
/// in a dialog, what it said before this was opened isn't repeated, unless
/// it is said again (`failures` grew).
export function Told({ notice, fresh, failures }: { notice: string | null; fresh?: boolean; failures?: number }) {
  const [before, setBefore] = useState(fresh ? { notice, failures } : null);
  const same = before !== null && notice === before.notice && failures === before.failures;
  if (before !== null && !same) setBefore(null);
  if (!notice || same) return null;
  return <Notice kind={notice === REPORT_WAITS || notice.startsWith(REPORTED) ? "info" : "error"}>{notice}</Notice>;
}

let told: { text: string } | null = null;
let timer = 0;
const listeners = new Set<() => void>();
const put = (next: typeof told) => {
  told = next;
  for (const listener of listeners) listener();
};

/// Says `text` at the window's foot, clear of what people type in, for a
/// few seconds: for what is done and needs no answer, where the screen
/// itself doesn't show it.
export function say(text: string) {
  clearTimeout(timer);
  put({ text });
  timer = window.setTimeout(() => put(null), 5000);
}

/// What went wrong, as text to show.
export const wordsOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

/// For what a person asked for, where nothing beside it tells how it went:
/// says why, if `asked` fails.
export function orSay(asked: Promise<unknown>) {
  asked.catch((error: unknown) => say(wordsOf(error)));
}

/// For what the app does by itself: that it failed is of use to nobody but
/// whoever reads the console.
export function quietly(doing: Promise<unknown>) {
  doing.catch((error: unknown) => console.warn("moose: not done:", error));
}

/// Where `say` speaks; once, at the app's root.
export function Sayings() {
  const now = useSyncExternalStore(
    (changed) => {
      listeners.add(changed);
      return () => {
        listeners.delete(changed);
      };
    },
    () => told,
  );
  const ref = useRef<HTMLDivElement>(null);
  // Above whatever opened since the last time.
  useLayoutEffect(() => {
    const region = ref.current!;
    if (isPoppedUp(region)) region.hidePopover?.();
    region.showPopover?.();
  }, [now]);
  useClear(ref);
  // The region is always there: one added with its text may not be read out.
  return (
    <div ref={ref} role="status" className="sayings" popover="manual">
      {now && <p className="toast">{now.text}</p>}
    </div>
  );
}
