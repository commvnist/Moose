// The one dialog. It is drawn at the page's root, whoever opens it, so it
// stays whole when the pane it was opened from is hidden (a phone turned,
// a window narrowed).

import { useEffect, useId, useLayoutEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ErrorBoundary, Part } from "../ErrorBoundary";
import { ChevronLeftIcon, CloseIcon } from "../icons/index";
import { APP } from "../shared/name";
import { useBack } from "./back";

const FIELD =
  "input:not([type=checkbox],[type=radio],[type=color],[type=range],[type=file],[type=hidden],[readonly],:disabled), textarea:not([readonly],:disabled)";

/// Where focus goes when the dialog that took it is gone: kept here from
/// one dialog's end to the next one's start, when one gives way to another.
let opener: Element | null = null;

/// A modal dialog: focus stays inside it, and Escape, the cross, the page
/// behind it and the system's back close it.
///
/// It starts on the element marked `data-autofocus`, else on its first text
/// field, else on the dialog itself; a question starts on "Cancel". With a finger only a marked field
/// counts, since it opens the keyboard. `start="dialog"` is for a dialog
/// read before it is filled in. Closed, it gives focus back to what opened it.
export function Dialog({
  title,
  mark,
  onClose,
  onBack,
  children,
  wide,
  surface,
  start,
  asks,
}: {
  title: string;
  /// A badge beside the title, for what its name alone doesn't say.
  mark?: ReactNode;
  /// None for one that can't be closed: it goes by itself.
  onClose?: () => void;
  /// Shows an arrow before the title, which leads one step back.
  onBack?: () => void;
  children: ReactNode;
  wide?: boolean;
  /// The settings frame (SettingsSurface), which brings its own body.
  surface?: boolean;
  start?: "dialog";
  /// Asks a question: the id of the sentence under it (ui/ask.tsx).
  asks?: string;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  const typed = useRef(false);
  const pressed = useRef(false);
  const from = useRef<Element | null | undefined>(undefined);
  const close = onClose ?? (() => {});
  useBack(true, close);

  useLayoutEffect(() => {
    const dialog = ref.current!;
    const focused = document.activeElement;
    if (from.current === undefined) from.current = focused && focused !== document.body ? focused : opener;
    opener = null;
    if (!dialog.open) dialog.showModal();
    const touch = matchMedia("(pointer: coarse)").matches;
    const field =
      dialog.querySelector<HTMLElement>(asks ? ".actions > button" : "[data-autofocus]") ??
      (touch || start === "dialog" ? null : dialog.querySelector<HTMLElement>(`.dialog-body :is(${FIELD})`));
    (field ?? dialog).focus({ preventScroll: field === null });
    // After what it holds, not before it.
    if ((field instanceof HTMLInputElement && field.type === "text") || field instanceof HTMLTextAreaElement) {
      field.setSelectionRange(field.value.length, field.value.length);
    }
    return () => {
      opener = from.current ?? null;
    };
  }, []);
  // Once it is gone from the page, which holds focus until then.
  useEffect(
    () => () => {
      if (opener instanceof HTMLElement && (!document.activeElement || document.activeElement === document.body)) {
        opener.focus({ preventScroll: true });
      }
    },
    [],
  );

  /// Whether a press at this point is on the page behind the dialog.
  const outside = (e: { target: EventTarget; clientX: number; clientY: number }) => {
    if (e.target !== ref.current) return false;
    const box = ref.current.getBoundingClientRect();
    return e.clientX < box.left || e.clientX > box.right || e.clientY < box.top || e.clientY > box.bottom;
  };
  return createPortal(
    <dialog
      ref={ref}
      tabIndex={-1}
      className={["dialog", wide && "wide", surface && "surface"].filter(Boolean).join(" ")}
      role={asks ? "alertdialog" : undefined}
      aria-labelledby={titleId}
      aria-describedby={asks}
      // Its closing is the app's to do, so it never closes under a form
      // that is still at work. A file picker's cancel comes by here too.
      onCancel={(e) => {
        if (e.target !== ref.current) return;
        e.preventDefault();
        close();
      }}
      onClose={close}
      onPointerDown={(e) => {
        pressed.current = outside(e);
      }}
      // A click beside a form someone has written in doesn't lose it.
      onInput={(e) => {
        if ((e.target as Element).closest("form:not([role=search])")) typed.current = true;
      }}
      onClick={(e) => {
        if (pressed.current && outside(e) && !typed.current) close();
      }}
      // A form here isn't part of one it was opened from.
      onSubmit={(e) => e.stopPropagation()}
    >
      <header className="dialog-header">
        {onBack && (
          <button type="button" className="icon-button dialog-back" onClick={onBack} aria-label="Back" title="Back">
            <ChevronLeftIcon size={20} />
          </button>
        )}
        <h2 id={titleId}>{title}</h2>
        {mark}
        {onClose && (
          <button type="button" className="icon-button close" onClick={onClose} aria-label="Close" title="Close">
            <CloseIcon size={20} />
          </button>
        )}
      </header>
      {surface ? (
        children
      ) : (
        <div className="dialog-body">
          <Part what="a dialog">{children}</Part>
        </div>
      )}
    </dialog>,
    document.body,
  );
}

/// The same for a dialog that can't be opened at all. `reset`: which is open.
export function DialogPart({ reset, onClose, children }: { reset: unknown; onClose: () => void; children: ReactNode }) {
  return (
    <ErrorBoundary
      what="a dialog"
      reset={reset}
      fallback={(retry) => (
        <Dialog title="This can't be shown" onClose={onClose}>
          <p>Something went wrong here. The rest of {APP} still works.</p>
          <div className="actions">
            <button type="button" onClick={() => retry()}>
              Try again
            </button>
          </div>
        </Dialog>
      )}
    >
      {children}
    </ErrorBoundary>
  );
}
