// A row of a dialog or settings page: what it is at the left, and what can
// be done about it, one or two buttons, at the right. Part of the UI kit.

import type { ReactNode } from "react";

export function Setting({
  name,
  about,
  mark,
  children,
}: {
  name: string;
  about?: string;
  /// How it stands, as a mark after its name.
  mark?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="setting">
      <span>
        <strong>
          {name}
          {mark}
        </strong>
        {about && <small className="muted">{about}</small>}
      </span>
      {children}
    </div>
  );
}
