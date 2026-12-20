// The way to add to a list: a button at its end that gives way to the form,
// so no list begins with an empty field and a button that can't be pressed.

import { useEffect, useRef, useState, type ReactNode } from "react";

export function Add({
  what,
  empty,
  children,
}: {
  /// The button, named for what it does: "New role…".
  what: string;
  /// Said beside it while the list has nothing in it.
  empty?: string | false;
  /// The form. `close` puts the button back, once it is sent or cancelled.
  children: (close: () => void) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const was = useRef(open);
  // The one takes the place of the other, so focus goes along.
  useEffect(() => {
    if (was.current === open) return;
    was.current = open;
    box.current?.querySelector<HTMLElement>(open ? "input:not([type=file], [type=radio]), textarea, select" : "button")?.focus();
  }, [open]);
  return (
    <div className="add" ref={box}>
      {open ? (
        children(() => setOpen(false))
      ) : (
        <div className="row spread">
          <span className="muted">{empty}</span>
          <button type="button" onClick={() => setOpen(true)}>
            {what}
          </button>
        </div>
      )}
    </div>
  );
}
