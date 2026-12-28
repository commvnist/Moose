// Copying text to the clipboard from a button, the same way everywhere.

import { useEffect, useState, type ReactNode } from "react";
import { Notice } from "./Notice";

export type Copying = { copied: boolean; copy: () => Promise<void>; failure: ReactNode };

/// Copies `text`. The button says "Copied" only once the browser has taken
/// it; a browser that doesn't allow copying (no clipboard on a page that
/// isn't HTTPS, or a refusal) leaves the button as it was, and `failure`
/// says to copy the `what` shown above by hand.
export function useCopy(text: string, what: string): Copying {
  const [state, setState] = useState<"ready" | "copied" | "failed">("ready");
  useEffect(() => setState("ready"), [text]);
  const copy = async () => {
    try {
      if (!navigator.clipboard) throw new Error("this page has no clipboard");
      await navigator.clipboard.writeText(text);
      setState("copied");
    } catch {
      setState("failed");
    }
  };
  const failure =
    state === "failed" ? <Notice kind="error">The browser didn't allow copying. Select the {what} above and copy it.</Notice> : null;
  return { copied: state === "copied", copy, failure };
}

/// The button of a `useCopy`, which names it `label` until it has copied.
export function CopyButton({
  copying,
  label = "Copy",
  icon,
  className,
  ariaLabel,
  tabIndex,
  disabled,
}: {
  copying: Copying;
  label?: string;
  icon?: ReactNode;
  className?: string;
  ariaLabel?: string;
  tabIndex?: number;
  disabled?: boolean;
}) {
  return (
    <button type="button" className={className} aria-label={ariaLabel} tabIndex={tabIndex} disabled={disabled} onClick={() => void copying.copy()}>
      {icon}
      {copying.copied ? "Copied" : label}
    </button>
  );
}
