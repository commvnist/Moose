// Publishing a version, or files added to one, and what is begun and not
// finished. The worker does the work (worker/publishing.ts); a try that
// failed goes on from what is up, and never starts anew by itself.

import { useEffect, useRef, useState, type ChangeEvent, type DragEvent, type FormEvent } from "react";
import type { Client } from "../client";
import { sizeText } from "../shared/bytes";
import { fileName } from "../shared/clean";
import { MOST_FILES, type Item, type Publication, type Unfinished, type Version } from "../shared/library";
import type { LibraryRequest } from "../shared/protocol/library";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice, orSay, say, wordsOf } from "../ui/Notice";
import { ask } from "../ui/ask";
import { versionName, type LibraryPlace } from "./place";

const GONE = "It was published already, or cleared by the server.";

const unfinished = (client: Client, channel: number) => client.request<Unfinished[]>({ op: "unfinished", channel });

/// How far the files of `p` are, as each says.
function Progress({ p }: { p: Publication }) {
  return (
    <ul className="library-progress">
      {p.files.map((f) => (
        <li key={f.name}>
          <span dir="auto">{fileName(f.name)}</span>
          <progress max={f.total || 1} value={f.sent} aria-label={`${fileName(f.name)} going up`} />
          <span className="muted">
            {sizeText(f.sent)} of {sizeText(f.total)}
          </span>
        </li>
      ))}
    </ul>
  );
}

/// What the server deletes with an unfinished publication.
const asksToDrop = (title: string, act: string, keep?: string) =>
  ask({ title, about: "What is up already is deleted. You can't undo this.", act, keep });

/// What is going up from this tab, and what was begun and not finished: of
/// the item `only`, else of the whole library.
export function Underway({ place, items, only }: { place: LibraryPlace; items: Item[]; only?: number }) {
  // What the server holds is asked for without the channel's key.
  const { client, channel, online, running } = place;
  const [list, setList] = useState<Unfinished[]>([]);
  const [asked, setAsked] = useState(0);
  const sets = running.map((p) => p.set).join();
  useEffect(() => {
    if (!online) return;
    let late = false;
    unfinished(client, channel).then(
      (found) => {
        if (!late) setList(found);
      },
      (e: unknown) => console.warn("moose: unfinished publications weren't read:", e),
    );
    return () => void (late = true);
  }, [channel, online, sets, asked]);
  const ofThis = (item: number) => only === undefined || item === only;
  const named = (item: number) => items.find((i) => i.root === item)?.name || "An item";
  /// `going`: it is on its way, so this stops it.
  const drop = async (set: string, going: boolean) => {
    if (!(await (going ? asksToDrop("Stop publishing?", "Stop", "Keep going") : asksToDrop("Delete this unfinished publication?", "Delete")))) return;
    orSay(client.request({ op: "dropUnfinished", channel, set }).then(() => setAsked((n) => n + 1)));
  };
  return (
    <>
      {running
        .filter((p) => ofThis(p.item))
        .map((p) => (
          <section key={p.set} className="library-underway" aria-label={`Publishing to ${named(p.item)}`}>
            <p>
              Publishing to <span dir="auto">{named(p.item)}</span>
            </p>
            <Progress p={p} />
            <button type="button" onClick={() => void drop(p.set, true)}>
              Stop
            </button>
          </section>
        ))}
      {list
        .filter((u) => ofThis(u.item) && !running.some((p) => p.set === u.set))
        .map((u) => (
          <Left key={u.set} place={place} u={u} name={named(u.item)} onDrop={() => void drop(u.set, false)} onDone={() => setAsked((n) => n + 1)} />
        ))}
    </>
  );
}

/// One publication that broke off.
function Left({ place, u, name, onDrop, onDone }: { place: LibraryPlace; u: Unfinished; name: string; onDrop: () => void; onDone: () => void }) {
  const { client, channel, online } = place;
  const picker = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const missing = u.files.filter((f) => !f.complete);
  const goOn = (files: File[]) => {
    setBusy(true);
    setError(null);
    // All but the set and the files is as this device kept it.
    const request: LibraryRequest = { op: "publishVersion", channel, item: u.item, name: "", number: 0, notes: "", preRelease: false, madeFrom: null, files, goOn: u.set };
    client.request(request).then(
      () => {
        say("Published");
        onDone();
      },
      (cause: unknown) => {
        setError(wordsOf(cause));
        setBusy(false);
        onDone();
      },
    );
  };
  const chosen = (e: ChangeEvent<HTMLInputElement>) => {
    const files = [...(e.target.files ?? [])];
    e.target.value = "";
    if (files.length > 0) goOn(files);
  };
  return (
    <section className="library-underway" aria-label={`Unfinished: ${name}`}>
      <p>
        <strong>
          Unfinished: <span dir="auto">{name}</span>
        </strong>{" "}
        {u.files.length - missing.length} of {u.files.length} file{u.files.length === 1 ? "" : "s"} up.
      </p>
      {u.here ? (
        missing.length > 0 && (
          <p className="muted">
            To continue, choose again: <span dir="auto">{missing.map((f) => fileName(f.name ?? "")).join(", ")}</span>
          </p>
        )
      ) : (
        <p className="muted">It was begun on another device: it can only be deleted here.</p>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      <div className="library-buttons">
        {u.here && (
          <button type="button" disabled={busy || !online} onClick={() => (missing.length > 0 ? picker.current!.click() : goOn([]))}>
            {busy ? "Publishing…" : "Continue"}
          </button>
        )}
        {u.here && <input ref={picker} type="file" multiple hidden aria-label="Files to continue with" onChange={chosen} />}
        <button type="button" onClick={onDrop} disabled={!online}>
          Delete
        </button>
      </div>
    </section>
  );
}

/// The form of a new version of `item`, or (`version`) of files added to one.
export function Publish({
  place,
  item,
  version,
  dropped,
  first,
  onClose,
}: {
  place: LibraryPlace;
  item: Item;
  version?: Version;
  /// Files dropped on the item's page.
  dropped?: File[];
  /// This member hasn't published here yet.
  first: boolean;
  onClose: () => void;
}) {
  const { client, channel, online, running } = place;
  const view = client.screen()?.view;
  const document = item.kind === "document";
  // A document's next number, and what it was made from, as they are at the start.
  const [next] = useState(() => (document ? Math.max(0, ...item.versions.map((v) => v.number)) + 1 : 0));
  const [madeFrom] = useState(() => (document ? (item.versions[0]?.ref ?? null) : null));
  const most = Math.min(view?.maxReleaseFiles ?? MOST_FILES, MOST_FILES);
  const size = view?.maxLibraryFile;
  const already = version?.files.length ?? 0;
  const [files, setFiles] = useState<File[]>([]);
  const [refused, setRefused] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [notes, setNotes] = useState("");
  const [preRelease, setPreRelease] = useState(false);
  const [busy, setBusy] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /// The set of a try that broke off: the next one goes on with it.
  const [set, setSet] = useState<string | null>(null);
  const picker = useRef<HTMLInputElement>(null);
  /// What ran before this one was sent off.
  const others = useRef(new Set<string>());
  const begun = useRef(false);
  const mine = busy ? running.find((p) => p.item === item.root && (set ? p.set === set : !others.current.has(p.set))) : undefined;
  if (mine) begun.current = true;

  const add = (more: readonly File[]) => {
    let why: string | null = null;
    const names = new Set((version?.files ?? []).map((f) => f.name.toLowerCase()));
    const taken = document ? [] : [...files];
    for (const f of taken) names.add(f.name.toLowerCase());
    for (const f of document ? more.slice(0, 1) : more) {
      if (size && f.size > size) why = `${fileName(f.name)} is too large. Files here can be up to ${Math.floor(size / 1_000_000)} MB.`;
      else if (names.has(f.name.toLowerCase())) why = `There already is a file called ${fileName(f.name)}. Each needs a name of its own.`;
      else if (already + taken.length >= most) why = `This server allows ${most.toLocaleString("en")} files in a release.`;
      else {
        taken.push(f);
        names.add(f.name.toLowerCase());
      }
    }
    setRefused(why);
    setFiles(taken);
  };
  useEffect(() => {
    if (dropped) add(dropped);
  }, [dropped]);
  const drop = (e: DragEvent) => {
    e.preventDefault();
    if (!busy && !set) add([...e.dataTransfer.files]);
  };

  /// The set this member has here of just these files.
  const find = async () =>
    (await unfinished(client, channel)).find(
      (u) => u.here && u.item === item.root && u.addsTo === (version?.message ?? null) && u.files.length === files.length && files.every((f) => u.files.some((x) => x.name === f.name && x.size === f.size)),
    )?.set ?? null;

  async function send() {
    let goOn = set;
    if (!goOn && begun.current) {
      goOn = await find();
      if (!goOn) throw new Error(GONE);
      setSet(goOn);
    }
    const resumed = goOn ? { goOn } : {};
    const request: LibraryRequest = version
      ? { op: "addFiles", channel, item: item.root, version: version.message, files, ...resumed }
      : { op: "publishVersion", channel, item: item.root, name: document ? "" : name.trim(), number: next, notes, preRelease, madeFrom, files, ...resumed };
    await client.request(request);
  }
  function submit(e: FormEvent) {
    e.preventDefault();
    if (busy || !ready) return;
    others.current = new Set(running.map((p) => p.set));
    setBusy(true);
    setError(null);
    send().then(
      () => {
        say("Published");
        onClose();
      },
      (cause: unknown) => {
        setError(wordsOf(cause));
        setBusy(false);
        find().then(
          (found) => {
            if (found) setSet(found);
          },
          (e: unknown) => console.warn("moose: unfinished publications weren't read:", e),
        );
      },
    );
  }

  const ready = online && files.length > 0 && (document || !!version || !!name.trim());
  // Closed, it would go on unseen: closing asks, and stops it.
  const close = async () => {
    if (!busy) return onClose();
    if (await asksToDrop("Stop publishing?", "Stop", "Keep going")) setStopping(true);
  };
  useEffect(() => {
    if (!stopping) return;
    // Given up before it began, or failed since: nothing is left to stop.
    if (!busy) return onClose();
    if (!mine) return;
    orSay(client.request({ op: "dropUnfinished", channel, set: mine.set }));
    onClose();
  }, [stopping, busy, mine?.set]);

  const title = version ? `Add files to ${versionName(item, version)}` : document ? "Upload new version" : "New release";
  const locked = busy || !!set;
  return (
    <Dialog title={title} onClose={() => void close()}>
      <form className="stack" onSubmit={submit} onDragOver={(e) => e.preventDefault()} onDrop={drop}>
        <div className="library-drop">
          <button type="button" onClick={() => picker.current!.click()} disabled={locked}>
            {document ? "Choose a file" : "Choose files"}
          </button>
          <span className="muted">or drop {document ? "it" : "them"} here</span>
          <input
            ref={picker}
            type="file"
            multiple={!document}
            hidden
            aria-label={document ? "File to publish" : "Files to publish"}
            onChange={(e) => {
              add([...(e.target.files ?? [])]);
              e.target.value = "";
            }}
          />
        </div>
        {files.length > 0 && (
          <ul className="library-chosen" aria-label="Chosen files">
            {files.map((f) => (
              <li key={f.name}>
                <span dir="auto">{fileName(f.name)}</span>
                <span className="muted">{sizeText(f.size)}</span>
                <button type="button" aria-label={`Remove ${fileName(f.name)}`} disabled={locked} onClick={() => setFiles(files.filter((x) => x !== f))}>
                  Remove
                </button>
              </li>
            ))}
          </ul>
        )}
        {!document && (
          <p className="fine" role="status">
            {already + files.length} of {most.toLocaleString("en")} files
          </p>
        )}
        {refused && <Notice kind="error">{refused}</Notice>}
        <p className="fine">Files go as they are: what a photo or document hides, such as where it was made, stays in it.</p>
        {!version && (
          <>
            {!document && (
              <label>
                Version name
                <input type="text" dir="auto" maxLength={100} value={name} disabled={locked} onChange={(e) => setName(e.target.value)} />
              </label>
            )}
            <label>
              {document ? "What changed" : "What's new"}
              <textarea dir="auto" rows={3} maxLength={4000} value={notes} disabled={locked} onChange={(e) => setNotes(e.target.value)} />
            </label>
            <label className="toggle">
              <input type="checkbox" checked={preRelease} disabled={locked} onChange={(e) => setPreRelease(e.target.checked)} />
              Pre-release
            </label>
          </>
        )}
        {first && <p className="fine">The server can tell that you published here, but not what.</p>}
        {mine && <Progress p={mine} />}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action={set ? "Try again" : "Publish"} busy={busy && "Publishing…"} disabled={!ready} onCancel={() => void close()} stops />
      </form>
    </Dialog>
  );
}
