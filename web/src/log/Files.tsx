// The files a message carries, in its row. Each has its whole room from the
// start: nothing that happens to a file changes the height of its row.

import { useEffect, useMemo, useRef, useState, useSyncExternalStore, type SyntheticEvent } from "react";
import { CloseIcon, DownloadIcon, FileIcon, PlayIcon } from "../icons/index";
import { fileName } from "../shared/clean";
import { NotPainted, useRoomToPaint, type Painted } from "../paint";
import { UNKNOWN } from "../pictures";
import { SOUND_TYPES, VIDEO_TYPES, shownInline, type FileInfo } from "../shared/protocol";
import { fetchFile, openedNow, saveFile, sizeText, takeOpened, type FileRef } from "./opened";
import { NoCopies, isPublished, saveLarge } from "./save";
import { say, wordsOf } from "../ui/Notice";

/// Over this a file goes to the disk a little at a time, as one of a library
/// of any size does.
const LARGE = 50_000_000;

/// How long a picture stays near the screen before it is fetched: one that
/// is only scrolled past costs nothing.
const SETTLED = 120;

/// Points of a video's picture: those of the largest screens. They are known
/// once the video has begun to open, and may change while it plays.
const VIDEO = 8192 * 4320;

export function Attached({
  file: sent,
  from,
  at,
  onOpen,
}: {
  /// Who sent it.
  from: string;
  file: FileInfo;
  /// Unset for a file on its way.
  at: FileRef | null;
  /// Opens a picture over the whole window.
  onOpen: (at: FileRef) => void;
}) {
  const file = useMemo(() => ({ ...sent, name: fileName(sent.name) }), [sent]);
  if (shownInline(file.type, file.size)) return <Picture file={file} from={from} at={at} onOpen={onOpen} />;
  if (at && (SOUND_TYPES.includes(file.type) || VIDEO_TYPES.includes(file.type))) return <Playable file={file} at={at} />;
  return <FileCard file={sent} at={at} />;
}

/// The picture at `at` once it is fetched, or what went wrong. `again` tries
/// once more, where that can help.
export function useOpened(at: FileRef | null, wait = 0): { painted: Painted | null; problem: string | null; again: (() => void) | null } {
  const [painted, setPainted] = useState(() => (at ? openedNow(at) : null));
  const [problem, setProblem] = useState<Error | null>(null);
  const [tries, setTries] = useState(0);
  useEffect(() => {
    if (!at) return;
    let live = true;
    let release = () => {};
    const take = () => {
      const picture = takeOpened(at);
      release = picture.release;
      picture.painted.then(
        (p) => live && setPainted(p),
        (e: unknown) => live && setProblem(e instanceof Error ? e : new Error(String(e))),
      );
    };
    setPainted(openedNow(at));
    setProblem(null);
    const timer = openedNow(at) || wait === 0 ? (take(), 0) : setTimeout(take, wait);
    return () => {
      live = false;
      clearTimeout(timer);
      release();
    };
  }, [at?.where, at?.channel, at?.message, at?.index, wait, tries]);
  return { painted, problem: problem && problem.message, again: problem instanceof NotPainted ? null : () => setTries((n) => n + 1) };
}

function Picture({ file, from, at, onOpen }: { file: FileInfo; from: string; at: FileRef | null; onOpen: (at: FileRef) => void }) {
  const { painted, problem, again } = useOpened(at, SETTLED);
  const [broken, setBroken] = useState(false);
  const here = painted?.small ?? painted;
  const box = useRef<HTMLElement>(null);
  const hasRoom = useRoomToPaint(from, here && !broken ? here.points : null, box);
  const room = file.room ?? UNKNOWN;
  return (
    <figure ref={box} className="attachment picture" style={{ width: room.width, aspectRatio: `${room.width} / ${room.height}` }}>
      {painted && !broken && hasRoom ? (
        <button type="button" tabIndex={-1} className="picture-open" aria-label={`Open ${file.name}`} onClick={() => at && onOpen(at)}>
          <img src={here!.url} alt="" draggable={false} decoding="async" onError={() => setBroken(true)} />
        </button>
      ) : painted && !broken ? (
        <figcaption className="picture-failed">
          <span className="muted">Not shown yet: the pictures around it are very large.</span>
          <span className="row">
            <button type="button" tabIndex={-1} aria-label={`Open ${file.name}`} onClick={() => at && onOpen(at)}>
              Open
            </button>
            {at && <Download file={file} at={at} />}
          </span>
        </figcaption>
      ) : problem || broken ? (
        <figcaption className="picture-failed">
          <span className="muted">{broken ? "This picture can't be shown." : problem}</span>
          {!again && <span className="file-name" title={file.name} dir="auto">{file.name}</span>}
          <span className="row">
            {problem && again && (
              <button type="button" tabIndex={-1} onClick={again}>
                Try again
              </button>
            )}
            {at && <Download file={file} at={at} />}
          </span>
        </figcaption>
      ) : (
        <span className="visually-hidden">Picture: {file.name}</span>
      )}
    </figure>
  );
}

/// A file's name, its end kept where it is too long: that is where names
/// differ, and where the kind of file is told.
function FileName({ name }: { name: string }) {
  const cut = Math.max(name.length - 12, Math.ceil(name.length / 2));
  return (
    <span className="file-name" title={name} dir="auto">
      <span className="file-start">{name.slice(0, cut)}</span>
      <span className="file-end">{name.slice(cut)}</span>
    </span>
  );
}

interface Saving {
  busy: boolean;
  failed: string | null;
  /// Bytes written, of a large file, and what ends it.
  done: number;
  stop: AbortController | null;
}

const IDLE: Saving = { busy: false, failed: null, done: 0, stop: null };
/// The downloads under way or failed, by their file: a row that is scrolled
/// away and back shows its own still.
const saving = new Map<string, Saving>();
const watching = new Set<() => void>();
const savingIs = (key: string, is: Saving | null) => {
  if (is) saving.set(key, is);
  else saving.delete(key);
  for (const changed of watching) changed();
};
const watch = (changed: () => void) => {
  watching.add(changed);
  return () => void watching.delete(changed);
};

/// Saves the file at `at`, and says how far it is. With `expect`, its SHA-256,
/// it goes to the disk a little at a time where it can, and is kept only if it
/// is the one published.
export function useDownload(file: Pick<FileInfo, "name" | "size">, at: FileRef, expect?: string) {
  const key = `${at.where}|${at.channel}|${at.message}|${at.index}`;
  const { busy, failed, done, stop } = useSyncExternalStore(watch, () => saving.get(key) ?? IDLE);
  const download = async () => {
    const stop = expect !== undefined || file.size > LARGE ? new AbortController() : null;
    let now: Saving = { busy: true, failed: null, done: 0, stop };
    savingIs(key, now);
    try {
      // The picker opens only in the click: nothing is awaited before.
      if (stop) {
        try {
          await saveLarge(at, file.name, { expect, signal: stop.signal, progress: (done) => savingIs(key, (now = { ...now, done })) });
        } catch (e) {
          if (!(e instanceof NoCopies)) throw e;
          // Held in memory then, as smaller ones are.
          savingIs(key, (now = { ...now, stop: null }));
          const held = await fetchFile(at);
          if (expect !== undefined) await isPublished(held, expect);
          await saveFile(held, file.name);
        }
      } else await saveFile(await fetchFile(at), file.name);
      savingIs(key, null);
    } catch (e) {
      const ended = e instanceof DOMException && e.name === "AbortError";
      if (stop?.signal.aborted) say("Download cancelled");
      else if (stop && !ended) say(wordsOf(e));
      savingIs(key, ended ? null : { ...IDLE, failed: wordsOf(e) });
    }
  };
  return { busy, failed, done, cancel: stop && (() => stop.abort()), download: () => void download() };
}

function Download({ file, at }: { file: FileInfo; at: FileRef }) {
  const { busy, failed, download } = useDownload(file, at);
  return (
    <button type="button" tabIndex={-1} onClick={download} disabled={busy}>
      {failed ? "Try again" : busy ? "Downloading…" : "Download"}
    </button>
  );
}

export function FileCard({ file: sent, at }: { file: FileInfo; at: FileRef | null }) {
  const file = { ...sent, name: fileName(sent.name) };
  const { busy, failed, done, cancel, download } = useDownload(file, at ?? { where: "", channel: 0, message: 0, index: 0 });
  return (
    <div className="attachment file">
      <FileIcon size={20} className="file-icon" />
      <div className="file-text">
        <FileName name={file.name} />
        {/* Not read out as it counts: its start and end are said. */}
        <small className={failed ? "error" : "muted"} aria-live="off">
          {failed ?? (busy ? (cancel ? `${sizeText(done)} of ${sizeText(file.size)}` : "Downloading…") : sizeText(file.size))}
        </small>
      </div>
      {at && (
        <button
          type="button"
          tabIndex={-1}
          className="icon-button"
          onClick={cancel ?? download}
          disabled={busy && !cancel}
          aria-label={cancel ? `Cancel download of ${file.name}` : `Download ${file.name}`}
          title={cancel ? "Cancel" : failed ? "Try again" : "Download"}
        >
          {cancel ? <CloseIcon size={20} /> : <DownloadIcon size={20} />}
        </button>
      )}
    </div>
  );
}

/// A sound or video. Nothing of it is fetched until it is asked to play.
function Playable({ file, at }: { file: FileInfo; at: FileRef }) {
  const video = VIDEO_TYPES.includes(file.type);
  const [asked, setAsked] = useState(false);
  const { painted, problem, again } = useOpened(asked ? at : null);
  const [broken, setBroken] = useState(false);
  const [tooLarge, setTooLarge] = useState(false);
  const measure = ({ currentTarget: v }: SyntheticEvent<HTMLVideoElement>) => {
    if (v.videoWidth * v.videoHeight <= VIDEO) return;
    // Nothing more of it is read.
    v.removeAttribute("src");
    v.load();
    setTooLarge(true);
    setBroken(true);
  };
  if (!video) {
    return (
      <div className="playable">
        <FileCard file={file} at={at} />
        {asked && painted && !broken ? (
          <audio className="sound" src={painted.url} controls autoPlay tabIndex={-1} onError={() => setBroken(true)} aria-label={file.name} />
        ) : (
          <button type="button" tabIndex={-1} className="sound-play" onClick={() => (problem ? again?.() : setAsked(true))} disabled={(asked && !problem) || broken}>
            <PlayIcon size={16} />
            {broken ? "This sound can't be played here" : problem ? "Try again" : asked ? "Fetching…" : "Play"}
          </button>
        )}
      </div>
    );
  }
  const room = file.room ?? UNKNOWN;
  return (
    <div className="playable">
      <div className="attachment picture" style={{ width: room.width, aspectRatio: `${room.width} / ${room.height}` }}>
        {asked && painted && !broken ? (
          <video src={painted.url} onLoadedMetadata={measure} onResize={measure} controls autoPlay playsInline tabIndex={-1} onError={() => setBroken(true)} aria-label={file.name} />
        ) : (
          <button
            type="button"
            tabIndex={-1}
            className="video-play"
            onClick={() => (problem ? again?.() : setAsked(true))}
            disabled={(asked && !problem) || broken}
            aria-label={`Play ${file.name}`}
          >
            <PlayIcon size={20} />
            <span>{tooLarge ? "Its picture is too large to play here" : broken ? "Can't be played here" : problem ? "Try again" : asked ? "Fetching…" : `Play, ${sizeText(file.size)}`}</span>
          </button>
        )}
      </div>
      <FileCard file={file} at={at} />
    </div>
  );
}
