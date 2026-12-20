// A message being edited, where it stands.

import { useLayoutEffect, useRef, useState } from "react";
import type { Shown } from "../rich";
import { useMentions } from "../mentions";
import { useLinkPreviews } from "../previews";
import type { LinkPreview } from "../protocol";
import { useMentionOptions } from "./writing";
import { MentionPicker } from "./MentionPicker";

export function EditBox({ shown, onSave, onCancel }: { shown: Shown; onSave: (text: string, previews: LinkPreview[]) => void; onCancel: () => void }) {
  const options = useMentionOptions();
  const [draft, setDraft] = useState("");
  const mentions = useMentions(draft, setDraft, options);
  const previewsFor = useLinkPreviews(draft);
  const box = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    setDraft(mentions.restore(shown.text));
    const field = box.current!;
    field.focus({ preventScroll: true });
  }, []);
  const placed = useRef(false);
  useLayoutEffect(() => {
    if (placed.current || !draft) return;
    placed.current = true;
    box.current?.setSelectionRange(draft.length, draft.length);
  }, [draft]);
  const save = () => {
    const text = draft.trim();
    if (text) onSave(mentions.sent(text), previewsFor(text));
  };
  return (
    <form
      className="edit-box"
      onSubmit={(e) => {
        e.preventDefault();
        save();
      }}
    >
      <MentionPicker mentions={mentions} id="edit" input={box} />
      <textarea
        ref={box}
        dir="auto"
        value={draft}
        onChange={(e) => {
          setDraft(e.target.value);
          mentions.track(e.target);
        }}
        onSelect={(e) => mentions.track(e.currentTarget)}
        onKeyDown={(e) => {
          if (mentions.onKey(e)) return;
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            save();
          } else if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            onCancel();
          }
        }}
        rows={1}
        maxLength={4000}
        aria-label="Edit your message"
        aria-autocomplete="list"
        aria-controls={mentions.open ? "edit-mentions" : undefined}
        aria-activedescendant={mentions.open ? `edit-mention-${mentions.index}` : undefined}
      />
      <span className="edit-end">
        <button type="button" className="link" onClick={onCancel}>
          Cancel
        </button>
        <button type="submit" className="link" disabled={!draft.trim()}>
          Save
        </button>
        <span className="muted edit-keys">Enter saves, Esc cancels</span>
      </span>
    </form>
  );
}
