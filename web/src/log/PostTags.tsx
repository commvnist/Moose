// A forum's tags: on a post, as they are picked for one, as the list is
// filtered by one, and as the forum's settings keep them.

import { createContext, useState, type FormEvent } from "react";
import { MAX_FORUM_TAGS, MAX_POST_TAGS, MAX_TAG_NAME, newTagId, tagsShown, type ForumTag } from "../shared/tags";

/// The tags of the forum shown, for the editor of a post among its rows.
export const ForumTags = createContext<ForumTag[] | undefined>(undefined);

/// The tags of a post, in words.
export function TagChips({ ids, of }: { ids: readonly number[]; of: ForumTag[] | undefined }) {
  return tagsShown(ids, of).map((tag) => (
    <span key={tag.id} className="post-tag">
      <bdi>{tag.name}</bdi>
    </span>
  ));
}

/// Which of the forum's tags a post has, up to five.
export function TagPicker({ of, chosen, onChange }: { of: ForumTag[]; chosen: readonly number[]; onChange: (ids: number[]) => void }) {
  // One removed since counts no more.
  const kept = tagsShown(chosen, of).map((tag) => tag.id);
  return (
    <fieldset className="tag-picker">
      <legend className="muted">Tags, up to {MAX_POST_TAGS}</legend>
      {of.map((tag) => (
        <label key={tag.id}>
          <input
            type="checkbox"
            checked={kept.includes(tag.id)}
            disabled={kept.length >= MAX_POST_TAGS && !kept.includes(tag.id)}
            onChange={(e) => onChange(e.target.checked ? [...kept, tag.id] : kept.filter((id) => id !== tag.id))}
          />
          <bdi>{tag.name}</bdi>
        </label>
      ))}
    </fieldset>
  );
}

export function TagFilter({ of, tag, onChange }: { of: ForumTag[]; tag: number | null; onChange: (tag: number | null) => void }) {
  return (
    <label>
      Tag
      <select value={tag ?? ""} onChange={(e) => onChange(e.target.value ? Number(e.target.value) : null)}>
        <option value="">All</option>
        {of.map((t) => (
          <option key={t.id} value={t.id}>
            {t.name}
          </option>
        ))}
      </select>
    </label>
  );
}

/// Makes, renames and removes a forum's tags. `onSave` takes the whole list,
/// and says whether it was taken. `unread`: some name can't be read, and
/// would be written over.
export function TagSettings({ tags, unread, onSave }: { tags: ForumTag[]; unread: boolean; onSave: (tags: ForumTag[]) => Promise<boolean> }) {
  /// The names being changed here, by id.
  const [draft, setDraft] = useState<Record<number, string>>({});
  const [added, setAdded] = useState("");
  async function add(e: FormEvent) {
    e.preventDefault();
    const name = added.trim();
    if (name && (await onSave([...tags, { id: newTagId(tags), name }]))) setAdded("");
  }
  async function rename(e: FormEvent, { id, name }: ForumTag) {
    e.preventDefault();
    const now = (draft[id] ?? name).trim();
    if (!now || now === name) return;
    if (await onSave(tags.map((t) => (t.id === id ? { id, name: now } : t)))) setDraft(({ [id]: _, ...others }) => others);
  }
  return (
    <section className="stack apart" aria-label="Tags">
      <h3>Tags</h3>
      {unread && <p className="muted">Some tag names can't be read on this device yet.</p>}
      {tags.map((tag) => (
        <form key={tag.id} className="tag-row" onSubmit={(e) => void rename(e, tag)}>
          <input
            aria-label={`Name of tag ${tag.name}`}
            value={draft[tag.id] ?? tag.name}
            onChange={(e) => setDraft({ ...draft, [tag.id]: e.target.value })}
            maxLength={MAX_TAG_NAME}
            disabled={unread}
            dir="auto"
          />
          <button type="submit" disabled={unread}>
            Rename
          </button>
          <button type="button" className="danger" aria-label={`Remove tag ${tag.name}`} disabled={unread} onClick={() => void onSave(tags.filter((t) => t.id !== tag.id))}>
            Remove
          </button>
        </form>
      ))}
      {tags.length < MAX_FORUM_TAGS && (
        <form className="tag-row" onSubmit={(e) => void add(e)}>
          <input aria-label="New tag" placeholder="New tag" value={added} onChange={(e) => setAdded(e.target.value)} maxLength={MAX_TAG_NAME} disabled={unread} dir="auto" />
          <button type="submit" disabled={unread || !added.trim()}>
            Add tag
          </button>
        </form>
      )}
    </section>
  );
}
