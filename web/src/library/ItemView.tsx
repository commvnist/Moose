// An item's page: what it is, and its versions with their files.

import { useEffect, useRef, useState } from "react";
import { act } from "../community";
import { useDownload } from "../log/Files";
import { sizeText } from "../shared/bytes";
import { Markdown } from "../MessageParts";
import { fileName, visible } from "../shared/clean";
import { time } from "../shared/dates";
import type { Item, LibraryFile, Version } from "../shared/library";
import { CopyButton, useCopy } from "../ui/Copy";
import { Notice, orSay } from "../ui/Notice";
import { ask } from "../ui/ask";
import { EditItem } from "./EditItem";
import { EditVersion } from "./EditVersion";
import { HIDDEN, versionName, type LibraryPlace } from "./place";
import { Publish, Underway } from "./Publish";

const NO_EMOJI = new Map<string, string>();

interface Opened {
  version?: Version;
  dropped?: File[];
}

export function ItemView({
  place,
  where,
  item,
  mayPublish,
  moderates,
  loading,
  more,
  unseen,
  focus,
  first,
  onMore,
  onDelete,
  onReport,
}: {
  place: LibraryPlace;
  /// The server's host: where files live.
  where: string;
  item: Item;
  mayPublish: boolean;
  moderates: boolean;
  /// Its versions may not all be here yet.
  loading: boolean;
  /// Its thread has more than is listed.
  more: boolean;
  /// Versions may be here or at the server that aren't listed.
  unseen: boolean;
  /// A version to bring into view: a search's match.
  focus?: number;
  /// This member hasn't published in the library yet.
  first: boolean;
  onMore: () => void;
  /// Deletes the item, asked first; for one with no versions.
  onDelete: () => void;
  /// Reports the message of the item or of a version (`what`, in words), which
  /// someone else sent; unset where nothing is reported.
  onReport?: (message: number, what: string) => void;
}) {
  const { client, channel, me, online, ready } = place;
  const document = item.kind === "document";
  const [publishing, setPublishing] = useState<Opened | null>(null);
  const [editing, setEditing] = useState<{ message: number; withdraws: boolean } | null>(null);
  const edited = editing && item.versions.find((v) => v.message === editing.message);
  const [renaming, setRenaming] = useState(false);
  const may = mayPublish && ready;

  const page = useRef<HTMLDivElement>(null);
  const shown = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (focus === undefined || shown.current === focus) return;
    const at = page.current!.querySelector<HTMLElement>(`[data-version="${focus}"]`);
    if (!at) return;
    shown.current = focus;
    at.scrollIntoView({ block: "nearest" });
    at.focus();
  }, [focus, item]);

  // A file dropped on a document's page is its next version.
  useEffect(() => {
    if (!may || !document) return;
    const none = (e: DragEvent) => !e.dataTransfer?.types.includes("Files") || !!window.document.querySelector("dialog[open]");
    const over = (e: DragEvent) => {
      if (!none(e)) e.preventDefault();
    };
    const drop = (e: DragEvent) => {
      if (none(e)) return;
      e.preventDefault();
      setPublishing({ dropped: [...e.dataTransfer!.files] });
    };
    addEventListener("dragover", over);
    addEventListener("drop", drop);
    return () => {
      removeEventListener("dragover", over);
      removeEventListener("drop", drop);
    };
  }, [may, document]);

  async function remove(v: Version) {
    const n = v.files.length;
    const about = n > 0 ? `${n} file${n === 1 ? " goes" : "s go"} with it, for good.` : "Its files go with it, for good.";
    if (await ask({ title: `Delete ${versionName(item, v)}?`, about: `${about} You can't undo this.`, act: "Delete" })) {
      // Someone else's is taken off by a moderator, which the log records.
      if (v.by === me) orSay(client.request({ op: "deleteVersion", channel, item: item.root, version: v.message }));
      else await act(client, { kind: "deleteMessage", channel, id: v.message, ref: v.ref });
    }
  }

  return (
    <div className="library" ref={page}>
      <div className="library-about">
        {item.held && !moderates ? (
          <p className="muted">{HIDDEN(item.held)}</p>
        ) : (
          item.about && <Markdown text={item.about} emoji={NO_EMOJI} message={`${where}|${channel}|${item.root}`} />
        )}
      </div>
      <div className="library-tools">
        {may && (
          <button type="button" className="primary" onClick={() => setPublishing({})} disabled={!online}>
            {document ? "Upload new version" : "New release"}
          </button>
        )}
        {ready && item.by === me && (
          <button type="button" onClick={() => setRenaming(true)} disabled={!online}>
            Edit
          </button>
        )}
        {ready && onReport && item.by !== me && (
          <button type="button" onClick={() => onReport(item.root, "item")} disabled={!online}>
            Report…
          </button>
        )}
        {ready && !loading && !more && !unseen && item.versions.length === 0 && (item.by === me || moderates) && (
          <button type="button" onClick={onDelete} disabled={!online}>
            Delete item
          </button>
        )}
      </div>
      <Underway place={place} items={[item]} only={item.root} />
      {loading && (
        <p className="muted" role="status">
          {online ? "Loading…" : "Versions show once you're connected."}
        </p>
      )}
      {!loading && item.versions.length === 0 && <p className="muted">No versions yet.</p>}
      <h2 className="visually-hidden">Versions</h2>
      <ul className="library-versions">
        {item.versions.map((v) => (
          <li key={v.message} data-version={v.message} tabIndex={-1} aria-label={versionName(item, v)}>
            <VersionBlock
              place={place}
              where={where}
              item={item}
              v={v}
              moderates={moderates}
              mayPublish={may}
              onAdd={() => setPublishing({ version: v })}
              onEdit={(withdraws) => setEditing({ message: v.message, withdraws })}
              onDelete={() => void remove(v)}
              onReport={onReport && v.by !== me ? () => onReport(v.message, document ? `version ${v.number}` : `version ${v.name || "Unnamed"}`) : undefined}
            />
          </li>
        ))}
      </ul>
      {more && (
        <p className="library-more">
          <button type="button" onClick={onMore} disabled={!online}>
            Show more versions
          </button>
        </p>
      )}
      {renaming && <EditItem place={place} item={item} onClose={() => setRenaming(false)} />}
      {publishing && <Publish place={place} item={item} version={publishing.version} dropped={publishing.dropped} first={first} onClose={() => setPublishing(null)} />}
      {editing && edited && <EditVersion place={place} item={item} version={edited} withdraws={editing.withdraws} onClose={() => setEditing(null)} />}
    </div>
  );
}

function VersionBlock({
  place,
  where,
  item,
  v,
  moderates,
  mayPublish,
  onAdd,
  onEdit,
  onDelete,
  onReport,
}: {
  place: LibraryPlace;
  where: string;
  item: Item;
  v: Version;
  moderates: boolean;
  mayPublish: boolean;
  onAdd: () => void;
  onEdit: (withdraws: boolean) => void;
  onDelete: () => void;
  onReport?: () => void;
}) {
  const { client, channel, me, online, nameOf } = place;
  const mine = v.by === me;
  // A list of its own is read, and what opens its files is ready, before
  // anything of the version is downloaded.
  const [opened, setOpened] = useState(false);
  const open = () => {
    client.request({ op: "versionFiles", channel, version: v.message }).then(
      () => setOpened(true),
      (e: unknown) => console.warn("moose: a version's files weren't read:", e),
    );
  };
  useEffect(open, [v.message, v.sources, online]);
  const hidden = v.held !== null && !moderates;
  // All else as it stands. Nothing is lost by it, so nothing is asked.
  const unwithdraw = () =>
    orSay(client.request({ op: "editVersion", channel, item: item.root, version: v.message, name: v.name, notes: v.notes, preRelease: v.preRelease, withdrawn: null }));
  const beside = v.beside.length > 0;
  return (
    <>
      <h3>
        <span dir="auto">{versionName(item, v)}</span>
        {item.latest === v && <span className="badge">Latest</span>}
        {v.preRelease && <span className="badge">Pre-release</span>}
      </h3>
      <p className="muted">
        {nameOf(v.by)} · {time(v.at)}
        {!v.mayPublishNow && " · can't publish here now"}
      </p>
      {beside && <Notice kind="info" still>{`Two people made version ${v.number}. Both are kept.`}</Notice>}
      {v.withdrawn !== null && (
        <Notice kind="warning" still>
          Withdrawn{visible(v.withdrawn) ? `: ${visible(v.withdrawn)}` : ""}
        </Notice>
      )}
      {v.held !== null && <p className="muted">{HIDDEN(v.held)}</p>}
      {!hidden && (
        <>
          {v.notes && <Markdown text={v.notes} emoji={NO_EMOJI} message={`${where}|${channel}|${v.message}`} />}
          {v.unopened && (
            <Notice
              kind="error"
              still
              action={
                <button type="button" onClick={open} disabled={!online}>
                  Try again
                </button>
              }
            >
              This version's list of files couldn't be opened.
            </Notice>
          )}
          <ul className="library-files" aria-label={`Files of ${versionName(item, v)}`}>
            {v.files.map((f) => (
              <FileRow key={f.name} where={where} channel={channel} file={f} ready={opened} withdrawn={v.withdrawn} />
            ))}
          </ul>
        </>
      )}
      <div className="library-buttons">
        {mine && mayPublish && item.kind === "releases" && (
          <button type="button" onClick={onAdd} disabled={!online}>
            Add files
          </button>
        )}
        {mine && (
          <button type="button" onClick={() => onEdit(false)} disabled={!online}>
            Edit
          </button>
        )}
        {mine && v.withdrawn === null && (
          <button type="button" onClick={() => onEdit(true)} disabled={!online}>
            Withdraw
          </button>
        )}
        {mine && v.withdrawn !== null && (
          <button type="button" onClick={unwithdraw} disabled={!online}>
            Undo withdrawal
          </button>
        )}
        {(mine || moderates) && (
          <button type="button" onClick={onDelete} disabled={!online}>
            Delete
          </button>
        )}
        {onReport && (
          <button type="button" onClick={onReport} disabled={!online}>
            Report…
          </button>
        )}
      </div>
    </>
  );
}

function FileRow({ where, channel, file, ready, withdrawn }: { where: string; channel: number; file: LibraryFile; ready: boolean; withdrawn: string | null }) {
  const name = fileName(file.name);
  const { busy, failed, done, cancel, download } = useDownload({ name, size: file.size }, { where, channel, message: file.message, index: file.index }, file.sha256);
  const copying = useCopy(file.sha256, "SHA-256");
  const press = async () => {
    const reason = visible(withdrawn ?? "");
    const about = reason ? `Withdrawn: ${reason}.` : "This version was withdrawn.";
    if (withdrawn !== null && !(await ask({ title: "Download anyway?", about, act: "Download anyway" }))) return;
    download();
  };
  return (
    <li>
      <span className="library-name" dir="auto">
        {name}
      </span>
      {/* Not read out as it counts. */}
      <span className={failed ? "error" : "muted"} aria-live="off">
        {failed ?? (busy ? `${sizeText(done)} of ${sizeText(file.size)}` : sizeText(file.size))}
      </span>
      <button type="button" aria-label={busy && cancel ? `Cancel download of ${name}` : `Download ${name}`} disabled={!ready || (busy && !cancel)} onClick={busy && cancel ? cancel : () => void press()}>
        {busy ? "Cancel" : failed ? "Try again" : "Download"}
      </button>
      <details>
        <summary aria-label={`Details of ${name}`}>Details</summary>
        <p>
          SHA-256 <code>{file.sha256}</code>
        </p>
        <CopyButton copying={copying} />
        {copying.failure}
      </details>
    </li>
  );
}
