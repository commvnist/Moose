// An item's name and what it is about, changed by whoever made it: an edit of
// its first message, as of a forum post's title. Its kind stays.

import { useState, type FormEvent } from "react";
import type { Item } from "../shared/library";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice, wordsOf } from "../ui/Notice";
import type { LibraryPlace } from "./place";

export function EditItem({ place, item, onClose }: { place: LibraryPlace; item: Item; onClose: () => void }) {
  const [name, setName] = useState(item.name);
  const [about, setAbout] = useState(item.about);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  function submit(e: FormEvent) {
    e.preventDefault();
    if (busy || !name.trim()) return;
    // Saved as it was, it makes no message.
    if (name.trim() === item.name && about.trim() === item.about) return onClose();
    setBusy(true);
    setError(null);
    place.client.request({ op: "editItem", channel: place.channel, item: item.root, name: name.trim(), about }).then(onClose, (cause: unknown) => {
      setError(wordsOf(cause));
      setBusy(false);
    });
  }
  return (
    <Dialog title="Edit item" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <label>
          Name
          <input type="text" dir="auto" maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <label>
          About
          <textarea dir="auto" rows={3} maxLength={4000} value={about} onChange={(e) => setAbout(e.target.value)} />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Save" busy={busy && "Saving…"} disabled={!name.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
