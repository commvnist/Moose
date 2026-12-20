// Who a typed "@" may name, above the field it is typed in.

import type { RefObject } from "react";
import type { useMentions } from "../mentions";

export function MentionPicker({
  mentions,
  id,
  input,
}: {
  mentions: ReturnType<typeof useMentions>;
  /// Names its parts: `${id}-mentions` and `${id}-mention-${index}`.
  id: string;
  input: RefObject<HTMLTextAreaElement | null>;
}) {
  if (!mentions.open) return null;
  return (
    <ul className="mention-picker" role="listbox" id={`${id}-mentions`} aria-label="Mention someone">
      {mentions.offered.map((o, i) => (
        <li
          key={o.token}
          id={`${id}-mention-${i}`}
          role="option"
          aria-selected={i === mentions.index}
          onMouseDown={(e) => {
            e.preventDefault();
            mentions.pick(o, input.current);
          }}
        >
          <strong dir="auto">{o.shown}</strong> <span className="muted">{o.detail}</span>
        </li>
      ))}
    </ul>
  );
}
