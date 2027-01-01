// What a version says of itself, changed by whoever published it: its name,
// notes and whether it is a pre-release, or that it is withdrawn. An edit
// says all of it anew.

import { useState, type FormEvent } from "react";
import type { Item, Version } from "../shared/library";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice, wordsOf } from "../ui/Notice";
import { versionName, type LibraryPlace } from "./place";

export function EditVersion({
  place,
  item,
  version: v,
  withdraws,
  onClose,
}: {
  place: LibraryPlace;
  item: Item;
  version: Version;
  /// Asks for the reason alone, and withdraws it.
  withdraws: boolean;
  onClose: () => void;
}) {
  const document = item.kind === "document";
  const [name, setName] = useState(v.name);
  const [notes, setNotes] = useState(v.notes);
  const [preRelease, setPreRelease] = useState(v.preRelease);
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const named = document || !!name.trim();
  function submit(e: FormEvent) {
    e.preventDefault();
    if (busy || !named) return;
    setBusy(true);
    setError(null);
    place.client
      .request({ op: "editVersion", channel: place.channel, item: item.root, version: v.message, name: name.trim(), notes: notes.trim(), preRelease, withdrawn: withdraws ? reason.trim() : v.withdrawn })
      .then(onClose, (cause: unknown) => {
        setError(wordsOf(cause));
        setBusy(false);
      });
  }
  return (
    <Dialog title={`${withdraws ? "Withdraw" : "Edit"} ${versionName(item, v)}`} onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        {withdraws ? (
          <>
            <p>It stays listed, and its files download only after a warning.</p>
            <label>
              Reason
              <input type="text" dir="auto" maxLength={300} value={reason} onChange={(e) => setReason(e.target.value)} />
            </label>
          </>
        ) : (
          <>
            {!document && (
              <label>
                Version name
                <input type="text" dir="auto" maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />
              </label>
            )}
            <label>
              {document ? "What changed" : "What's new"}
              <textarea dir="auto" rows={3} maxLength={4000} value={notes} onChange={(e) => setNotes(e.target.value)} />
            </label>
            <label className="toggle">
              <input type="checkbox" checked={preRelease} onChange={(e) => setPreRelease(e.target.checked)} />
              Pre-release
            </label>
          </>
        )}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action={withdraws ? "Withdraw" : "Save"} busy={busy && (withdraws ? "Withdrawing…" : "Saving…")} disabled={!named} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
