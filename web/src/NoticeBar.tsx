// The one notice shown over the app, and how a notice looks and is answered,
// there and on the Privacy and security page.

import { useEffect, useRef, useState, type ReactNode } from "react";
import { canWait, notices, useShownNotice, useStandingNotices, type NoticeAction, type NoticeItem } from "./notices";
import { say } from "./ui/Notice";

/// The buttons of `item`, and the dialog one of them opened. `over`: over the
/// app, where it can be put off.
export function NoticeAnswers({ item, over }: { item: NoticeItem; over?: boolean }) {
  const press = (action: NoticeAction) => {
    if ("dialog" in action) return openDialog(action.dialog);
    void Promise.resolve()
      .then(action.run)
      .catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));
  };
  const hides = over && (item.later || (item.level === "tip" && item.actions.length === 0));
  if (item.actions.length === 0 && !hides) return null;
  return (
    <div className="row">
      {hides && (
        <button type="button" onClick={() => notices.hide(item.id)}>
          {item.later ? "Later" : "OK"}
        </button>
      )}
      {item.actions.map((action) => (
        <button key={action.label} type="button" onClick={() => press(action)}>
          {action.label}
        </button>
      ))}
    </div>
  );
}

let openDialog: (dialog: (close: () => void) => ReactNode) => void = () => {};

/// Where notices' dialogs open; once, beside the app's pages, as the notice
/// may be gone before its dialog is.
export function NoticeDialogs() {
  const [open, setOpen] = useState<{ dialog: (close: () => void) => ReactNode } | null>(null);
  openDialog = (dialog) => setOpen({ dialog });
  return open?.dialog(() => setOpen(null)) ?? null;
}

/// What the first of the notices that can't wait says in short, for where the
/// open keyboard leaves no room for it (styles.css shows it only there).
export function NoticeWhileWriting() {
  const short = useStandingNotices().find((item) => item.short)?.short;
  return short ? (
    <p className="while-writing" role="status">
      {short}
    </p>
  ) : null;
}

export function NoticeBar() {
  const item = useShownNotice();
  const text = typeof item?.text === "string" ? item.text : null;
  const bar = useRef<HTMLDivElement>(null);
  // Some are said only once, so one counts as shown only when nothing hides
  // it, such as a dialog that fills a phone. Said anew where its words changed.
  useEffect(() => {
    const shown = item?.onShown;
    if (!shown) return;
    const look = () => {
      const at = bar.current?.getBoundingClientRect();
      if (!at || document.visibilityState !== "visible") return;
      if (!bar.current!.contains(document.elementFromPoint(at.left + at.width / 2, at.top + at.height / 2))) return;
      clearInterval(timer);
      shown();
    };
    const timer = setInterval(look, 500);
    look();
    return () => clearInterval(timer);
  }, [item?.id, text]);
  if (!item) return null;
  return (
    <div ref={bar} className="banner" data-waits={canWait(item) || undefined} role="region" aria-label={item.name}>
      <p role={item.level === "act" ? "alert" : "status"}>{item.text}</p>
      <NoticeAnswers key={item.id} item={item} over />
    </div>
  );
}
