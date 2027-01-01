// A library: its items, releases apart from documents, and making one.
// What an item holds is on its own page (ItemView.tsx).

import { useState, type FormEvent } from "react";
import { time } from "../shared/dates";
import type { Item, ItemKind } from "../shared/library";
import type { ForumSpan } from "../shared/protocol";
import { nextBefore } from "../shared/ranges";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice, orSay, wordsOf } from "../ui/Notice";
import { Choice } from "../VoiceSettings";
import { Underway } from "./Publish";
import { versionName, type LibraryPlace } from "./place";

const files = (n: number) => `${n} file${n === 1 ? "" : "s"}`;

/// What the list says of an item beside its name.
function standing(place: LibraryPlace, item: Item, loading: boolean, moderates: boolean): string {
  const v = item.latest ?? item.versions[0];
  if (!v) return loading ? "Loading…" : "No versions yet";
  if (v.held && !moderates) return "Hidden";
  const state = v.withdrawn !== null ? "withdrawn" : v.preRelease ? "pre-release" : item.kind === "releases" ? "latest" : "";
  return [
    item.kind === "document" ? `version ${v.number}` : `${state} ${versionName(item, v)}`,
    item.kind === "document" ? state : "",
    item.kind === "document" ? place.nameOf(v.by) : "",
    time(v.at),
    item.kind === "releases" ? files(v.files.length) : "",
  ]
    .filter(Boolean)
    .join(" · ");
}

export function Library({
  place,
  name,
  items,
  span,
  mayPublish,
  moderates,
  onOpen,
}: {
  place: LibraryPlace;
  name: string;
  items: Item[];
  /// Of the channel's list of items (forum.ts); null until it is read.
  span: ForumSpan | null;
  mayPublish: boolean;
  moderates: boolean;
  onOpen: (root: number) => void;
}) {
  const { client, channel, online, ready } = place;
  const [making, setMaking] = useState(false);
  // Until its server answered, an item may have versions that aren't here.
  const loading = !span?.headlined;
  const more = !span ? null : span.until ? "more" : nextBefore(span.given) === null ? null : (span.asking ?? "more");
  const lists: [ItemKind, string][] = [
    ["releases", "Releases"],
    ["document", "Documents"],
  ];
  return (
    <div className="library" role="region" aria-label={`Library ${name}`}>
      {mayPublish && (
        <div className="library-tools">
          <button type="button" className="primary" onClick={() => setMaking(true)} disabled={!ready || !online}>
            New item
          </button>
        </div>
      )}
      <Underway place={place} items={items} />
      {(loading || !ready) && (
        <p className="muted" role="status">
          {online ? "Loading…" : "Items and versions show once you're connected."}
        </p>
      )}
      {!loading && ready && items.length === 0 && !more && (
        <div className="empty">Nothing is in {name} yet.{mayPublish ? " Start with New item." : ""}</div>
      )}
      {lists.map(([kind, title]) => {
        const its = items.filter((i) => i.kind === kind);
        if (its.length === 0) return null;
        return (
          <section key={kind} aria-label={title}>
            <h2>{title}</h2>
            <ul className="library-items">
              {its.map((item) => (
                <li key={item.root}>
                  <button type="button" className="library-item" onClick={() => onOpen(item.root)}>
                    <strong dir="auto">{item.held && !moderates ? "Hidden item" : item.name || "Unnamed"}</strong>
                    <span className="muted">{standing(place, item, loading, moderates)}</span>
                  </button>
                </li>
              ))}
            </ul>
          </section>
        );
      })}
      {more && (
        <p className="library-more">
          {more === "failed" && <span className="error">Older items didn't come.</span>}
          <button
            type="button"
            disabled={!online || more === "asking"}
            onClick={() => orSay(client.request({ op: "loadItems", channel, before: 1 }))}
          >
            {more === "asking" ? "Loading…" : "Show older items"}
          </button>
        </p>
      )}
      {making && (
        <NewItem
          place={place}
          onClose={() => setMaking(false)}
          onMade={(root) => {
            setMaking(false);
            onOpen(root);
          }}
        />
      )}
    </div>
  );
}

function NewItem({ place, onClose, onMade }: { place: LibraryPlace; onClose: () => void; onMade: (root: number) => void }) {
  const [kind, setKind] = useState<ItemKind>("releases");
  const [name, setName] = useState("");
  const [about, setAbout] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  function submit(e: FormEvent) {
    e.preventDefault();
    if (busy || !name.trim()) return;
    setBusy(true);
    setError(null);
    place.client.request<number>({ op: "createItem", channel: place.channel, kind, name: name.trim(), about }).then(onMade, (cause: unknown) => {
      setError(wordsOf(cause));
      setBusy(false);
    });
  }
  return (
    <Dialog title="New item" onClose={onClose}>
      <form className="stack" onSubmit={submit}>
        <Choice
          label="Kind"
          name="kind"
          value={kind}
          onChange={setKind}
          options={[
            { value: "releases", name: "Releases" },
            { value: "document", name: "Document" },
          ]}
        />
        <label>
          Name
          <input type="text" dir="auto" maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <label>
          About
          <textarea dir="auto" rows={3} maxLength={4000} value={about} onChange={(e) => setAbout(e.target.value)} />
        </label>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Create" busy={busy && "Creating…"} disabled={!name.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
