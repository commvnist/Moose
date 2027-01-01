// A message being edited, where it stands.

import { useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Shown } from "../shared/rich";
import { saying } from "../drafts";
import { useMentions } from "../mentions";
import { useLinkPreviews } from "../previews";
import { MAX_TITLE, type LinkPreview } from "../shared/protocol";
import { FormEnd } from "../ui/FormEnd";
import { Notice, say } from "../ui/Notice";
import { useMentionOptions } from "./writing";
import { MentionPicker } from "./MentionPicker";
import { tagsShown } from "../shared/tags";
import { ForumTags, TagPicker } from "./PostTags";
import { tooLong, TooLong } from "./TooLong";

/// Opens with the edit that wasn't taken, where there is one, and why, or with
/// `left`, what was in it when its channel was left. `began`: what the message
/// said as that was begun (drafts.ts `saying`); one that says something else by
/// now shows it, as saving replaces it.
/// `asked`: the person opened it; `onDone`: the edit was taken; `onTyped`: what
/// is in the field, null while that is what the message says. A forum post's
/// title is edited with it: `leftTitle` is what was left of that.
export function EditBox({
  shown,
  asked,
  left,
  leftTitle,
  began,
  onTyped,
  onSave,
  onDone,
  onCancel,
}: {
  shown: Shown;
  asked: boolean;
  left: string | undefined;
  leftTitle: string | undefined;
  began: number | undefined;
  onTyped: (text: string | null, began: number, title?: string) => void;
  onSave: (text: string, previews: LinkPreview[], title?: string, tags?: number[]) => Promise<void>;
  onDone: () => void;
  onCancel: () => void;
}) {
  const { unsaved } = shown.message;
  const offered = useContext(ForumTags);
  const options = useMentionOptions();
  const [draft, setDraft] = useState("");
  const titled = !!shown.title;
  const [title, setTitle] = useState(() => leftTitle ?? unsaved?.title ?? shown.title);
  const [tags, setTags] = useState(() => unsaved?.tags ?? shown.tags);
  /// Those picked that the forum still has.
  const picked = tagsShown(tags, offered).map((tag) => tag.id);
  /// What the message says, title and all.
  const says = titled ? `${shown.title}\n${shown.text}` : shown.text;
  const [from] = useState(() => (left === undefined ? undefined : began) ?? saying(says));
  const [saving, setSaving] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const mentions = useMentions(draft, setDraft, options);
  const previewsFor = useLinkPreviews(draft);
  const box = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    setDraft(mentions.restore(left ?? unsaved?.text ?? shown.text));
  }, []);
  // One that opens by itself leaves the person where they are.
  useLayoutEffect(() => {
    if (asked) box.current!.focus({ preventScroll: true });
  }, [asked]);
  // Told here too where the editor was open again by then.
  useEffect(() => {
    if (unsaved) setProblem(unsaved.why);
  }, [unsaved?.why]);
  const placed = useRef(false);
  useLayoutEffect(() => {
    if (placed.current || !draft) return;
    placed.current = true;
    box.current?.setSelectionRange(draft.length, draft.length);
  }, [draft]);
  useEffect(() => {
    // Not before the message's words are in it, where it has any.
    if (!placed.current && shown.text) return;
    const text = mentions.sent(draft.trim());
    const named = titled && title.trim() && title.trim() !== shown.title ? title.trim() : undefined;
    onTyped(named || (text && text !== shown.text.trim()) ? text : null, from, named);
  }, [draft, title]);
  const over = tooLong(draft);
  // A post of files alone needs no text.
  const empty = (!draft.trim() && !(titled && shown.message.attachments.length > 0)) || (titled && !title.trim());
  const save = () => {
    const text = draft.trim();
    if (empty || saving || over > 0) return;
    setSaving(true);
    setProblem(null);
    onSave(mentions.sent(text), previewsFor(text), titled ? title.trim() : undefined, titled ? picked : undefined)
      // Closed meanwhile, the person may be anywhere else by now.
      .then(() => {
        if (box.current || document.activeElement === document.body) onDone();
      })
      .catch((e: unknown) => {
        const why = e instanceof Error ? e.message : String(e);
        if (box.current) setProblem(why);
        else say(why);
      })
      .finally(() => setSaving(false));
  };
  const changed = !saving && saying(says) !== from && (shown.text.trim() !== mentions.sent(draft.trim()) || (titled && shown.title !== title.trim()));
  return (
    <form
      className="edit-box"
      data-kept
      onSubmit={(e) => {
        e.preventDefault();
        save();
      }}
    >
      {titled && (
        <input
          className="edit-title"
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              onCancel();
            }
          }}
          aria-label="Post title"
          maxLength={MAX_TITLE}
          dir="auto"
        />
      )}
      {titled && !!offered?.length && <TagPicker of={offered} chosen={tags} onChange={setTags} />}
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
          if (e.key === "Enter" && !e.shiftKey) {
            e.preventDefault();
            save();
          } else if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            onCancel();
          }
        }}
        rows={1}
        aria-invalid={over > 0 || undefined}
        aria-label="Edit your message"
        aria-autocomplete="list"
        aria-controls={mentions.open ? "edit-mentions" : undefined}
        aria-activedescendant={mentions.open ? `edit-mention-${mentions.index}` : undefined}
      />
      {changed && (
        <Notice kind="warning">
          This message was changed since you began. Saving replaces what it says now:{" "}
          <span className="says-now" dir="auto">{titled && <strong>{shown.title} </strong>}{mentions.named(shown.text)}</span>
        </Notice>
      )}
      <TooLong by={over} />
      {problem && <Notice kind="error">{problem}</Notice>}
      <div className="row-end">
        <span className="muted edit-keys">Enter saves, Esc cancels</span>
        <FormEnd action="Save" disabled={empty || saving || over > 0} onCancel={onCancel} />
      </div>
    </form>
  );
}
