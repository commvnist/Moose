// The two panes, of which a narrow screen shows one.

import { useEffect, useRef } from "react";
import { headingIn } from "./focus";
import { ChevronLeftIcon } from "../icons/index";

/// Which pane shows where the screen has room for one: the list of
/// channels or conversations, or what is open.
export type Pane = "list" | "main";

/// Keeps focus in view as one pane replaces the other (on a phone): the
/// control that switched them is hidden with its pane, so focus moves to
/// the heading of what opened, or to the current item of the list. Returns
/// the ref for the `.app` element.
export function usePaneFocus(pane: Pane) {
  const app = useRef<HTMLDivElement>(null);
  const shown = useRef(pane);
  useEffect(() => {
    if (shown.current === pane) return;
    shown.current = pane;
    const focused = document.activeElement as HTMLElement | null;
    if (focused && focused !== document.body && focused.offsetParent !== null) return;
    const target =
      pane === "main"
        ? app.current && headingIn(app.current)
        : (app.current?.querySelector<HTMLElement>('.sidebar [aria-current="page"]') ??
          app.current?.querySelector<HTMLElement>(".sidebar button"));
    if (!target) return;
    if (/^H\d$/.test(target.tagName)) target.tabIndex = -1;
    target.focus();
  }, [pane]);
  return app;
}

/// Goes back to the list, where the screen has room for one pane only.
export function BackButton({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <button type="button" className="icon-button back one-pane-only" onClick={onClick} aria-label={label} title={label}>
      <ChevronLeftIcon size={20} />
    </button>
  );
}
