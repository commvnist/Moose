// The files a message carries, in its row. Each has its whole room from the
// start: nothing that happens to a file changes the height of its row.

import { useEffect, useState } from "react";
import { DownloadIcon, FileIcon, PlayIcon } from "../icons";
import { fileName } from "../clean";
import { UNKNOWN } from "../pictures";
import { SOUND_TYPES, VIDEO_TYPES, shownInline, type FileInfo } from "../protocol";
import { fetchFile, openedNow, saveFile, sizeText, takeOpened, type FileRef } from "./opened";

/// How long a picture stays near the screen before it is fetched: one that
/// is only scrolled past costs nothing.
const SETTLED = 120;

export function Attached({
  file,
  at,
  onOpen,
}: {
  file: FileInfo;
  /// Unset for a file on its way.
  at: FileRef | null;
  /// Opens a picture over the whole window.
  onOpen: (at: FileRef) => void;
}) {
  if (shownInline(file.type, file.size)) return <Picture file={file} at={at} onOpen={onOpen} />;
  if (at && (SOUND_TYPES.includes(file.type) || VIDEO_TYPES.includes(file.type))) return <Playable file={file} at={at} />;
  return <FileCard file={file} at={at} />;
}

/// The picture at `at` once it is fetched, or what went wrong.
export function useOpened(at: FileRef | null, wait = 0): { url: string | null; problem: string | null; again: () => void } {
  const [url, setUrl] = useState(() => (at ? openedNow(at) : null));
  const [problem, setProblem] = useState<string | null>(null);
  const [tries, setTries] = useState(0);
  useEffect(() => {
    if (!at) return;
    let live = true;
    let release = () => {};
    const take = () => {
      const picture = takeOpened(at);
      release = picture.release;
      picture.url.then(
        (u) => live && setUrl(u),
        (e: unknown) => live && setProblem(e instanceof Error ? e.message : String(e)),
      );
    };
    setUrl(openedNow(at));
    setProblem(null);
    const timer = openedNow(at) || wait === 0 ? (take(), 0) : setTimeout(take, wait);
    return () => {
      live = false;
      clearTimeout(timer);
      release();
    };
  }, [at?.where, at?.channel, at?.message, at?.index, wait, tries]);
  return { url, problem, again: () => setTries((n) => n + 1) };
}

function Picture({ file, at, onOpen }: { file: FileInfo; at: FileRef | null; onOpen: (at: FileRef) => void }) {
  const { url, problem, again } = useOpened(at, SETTLED);
  const [broken, setBroken] = useState(false);
  const room = file.room ?? UNKNOWN;
  return (
    <figure className="attachment picture" style={{ width: room.width, aspectRatio: `${room.width} / ${room.height}` }}>
      {url && !broken ? (
        <button type="button" tabIndex={-1} className="picture-open" aria-label={`Open ${file.name}`} onClick={() => at && onOpen(at)}>
          <img src={url} alt="" draggable={false} decoding="async" onError={() => setBroken(true)} />
        </button>
      ) : problem || broken ? (
        <figcaption className="picture-failed">
          <span className="muted">{broken ? "This picture can't be shown." : problem}</span>
          <span className="row">
            {problem && (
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

function useDownload(file: FileInfo, at: FileRef) {
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const download = async () => {
    setBusy(true);
    setFailed(null);
    try {
      await saveFile(await fetchFile(at), fileName(file.name));
    } catch (e) {
      setFailed(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  return { busy, failed, download: () => void download() };
}

function Download({ file, at }: { file: FileInfo; at: FileRef }) {
  const { busy, failed, download } = useDownload(file, at);
  return (
    <button type="button" tabIndex={-1} onClick={download} disabled={busy}>
      {failed ? "Try again" : busy ? "Downloading…" : "Download"}
    </button>
  );
}

export function FileCard({ file, at }: { file: FileInfo; at: FileRef | null }) {
  const { busy, failed, download } = useDownload(file, at ?? { where: "", channel: 0, message: 0, index: 0 });
  return (
    <div className="attachment file">
      <FileIcon size={20} className="file-icon" />
      <div className="file-text">
        <FileName name={fileName(file.name)} />
        <small className={failed ? "error" : "muted"}>{failed ?? (busy ? "Downloading…" : sizeText(file.size))}</small>
      </div>
      {at && (
        <button
          type="button"
          tabIndex={-1}
          className="icon-button"
          onClick={download}
          disabled={busy}
          aria-label={`Download ${file.name}`}
          title={failed ? "Try again" : "Download"}
        >
          <DownloadIcon size={20} />
        </button>
      )}
    </div>
  );
}

/// A sound or video. Nothing of it is fetched until it is asked to play.
function Playable({ file, at }: { file: FileInfo; at: FileRef }) {
  const video = VIDEO_TYPES.includes(file.type);
  const [asked, setAsked] = useState(false);
  const { url, problem, again } = useOpened(asked ? at : null);
  const [broken, setBroken] = useState(false);
  if (!video) {
    return (
      <div className="playable">
        <FileCard file={file} at={at} />
        {asked && url && !broken ? (
          <audio className="sound" src={url} controls autoPlay tabIndex={-1} onError={() => setBroken(true)} aria-label={file.name} />
        ) : (
          <button type="button" tabIndex={-1} className="sound-play" onClick={() => (problem ? again() : setAsked(true))} disabled={(asked && !problem) || broken}>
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
        {asked && url && !broken ? (
          <video src={url} controls autoPlay playsInline tabIndex={-1} onError={() => setBroken(true)} aria-label={file.name} />
        ) : (
          <button
            type="button"
            tabIndex={-1}
            className="video-play"
            onClick={() => (problem ? again() : setAsked(true))}
            disabled={(asked && !problem) || broken}
            aria-label={`Play ${file.name}`}
          >
            <PlayIcon size={20} />
            <span>{broken ? "Can't be played here" : problem ? "Try again" : asked ? "Fetching…" : `Play, ${sizeText(file.size)}`}</span>
          </button>
        )}
      </div>
      <FileCard file={file} at={at} />
    </div>
  );
}
