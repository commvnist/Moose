// A picture over the whole window: the others of the conversation a step
// away, closer with a pinch, the wheel or a double press, and saved or
// copied from here.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { time } from "../shared/dates";
import { fileName } from "../shared/clean";
import { ChevronLeftIcon, ChevronRightIcon, CloseIcon, CopyIcon, DownloadIcon } from "../icons/index";
import { shownInline, type ChatMessage, type FileInfo } from "../shared/protocol";
import type { Shown } from "../shared/rich";
import { client } from "../session";
import { useBack } from "../ui/back";
import { say } from "../ui/Notice";
import { useOpened } from "./Files";
import { fetchFile, saveFile, type FileRef } from "./opened";

/// How close a picture can be brought.
const CLOSEST = 8;
/// A drag this far, in pixels, at its own size goes to the next picture or
/// puts it away.
const SWIPE = 60;

interface Item {
  at: FileRef;
  file: FileInfo;
  message: ChatMessage;
}

export function Viewer({
  at,
  opened,
  messages,
  nameOf,
  where,
  onClose,
}: {
  at: FileRef;
  /// The message it was opened from, which need not be one of `messages` (a
  /// pin from long ago) nor one shown without asking.
  opened: Shown | undefined;
  messages: Shown[];
  nameOf: (m: ChatMessage) => string;
  where: string;
  onClose: () => void;
}) {
  // One from elsewhere has no place among the others, so is by itself.
  const among = !opened || messages.some((m) => m.message.id === at.message);
  const items = useMemo<Item[]>(
    () =>
      (among ? messages : [opened]).flatMap(({ message, held }) =>
        held && message.id !== at.message
          ? []
          : message.attachments.flatMap((file, index) =>
              shownInline(file.type, file.size)
                ? [{ at: { where, channel: message.channel, message: message.id, index }, file, message }]
                : [],
            ),
      ),
    [messages, opened, among, at.message, where],
  );
  const [shown, setShown] = useState(at);
  const i = items.findIndex((x) => x.at.message === shown.message && x.at.index === shown.index);
  const item = items[i] as Item | undefined;
  const dialog = useRef<HTMLDialogElement>(null);
  const stage = useRef<HTMLDivElement>(null);
  const picture = useRef<HTMLImageElement>(null);
  const { painted, problem, again } = useOpened(shown);
  const [broken, setBroken] = useState(false);
  const [busy, setBusy] = useState(false);
  const opener = useRef(document.activeElement);
  useBack(true, onClose);
  // Its message was deleted, or disappeared.
  useEffect(
    () => client.onNotice((n) => n.type === "unnotify" && n.place === shown.where && n.message === shown.message && onClose()),
    [shown, onClose],
  );

  useLayoutEffect(() => {
    dialog.current!.showModal();
    dialog.current!.focus();
    return () => {
      const from = opener.current;
      requestAnimationFrame(() => {
        if (from instanceof HTMLElement && from.isConnected && document.activeElement === document.body) {
          from.focus({ preventScroll: true });
        }
      });
    };
  }, []);

  // -- Closer and back ------------------------------------------------------------

  const view = useRef({ scale: 1, x: 0, y: 0 });
  const fingers = useRef(new Map<number, { x: number; y: number }>());
  const drag = useRef({ x: 0, y: 0, moved: false, pinched: false });
  const put = () => {
    const v = view.current;
    const el = picture.current;
    const on = stage.current;
    if (!on) return;
    on.classList.toggle("closer", v.scale > 1);
    if (!el) return;
    if (v.scale > 1) {
      // Never past its own edge.
      const spare = (inner: number, outer: number) => Math.max(0, (inner * v.scale - outer) / 2);
      const sx = spare(el.offsetWidth, on.clientWidth);
      const sy = spare(el.offsetHeight, on.clientHeight);
      v.x = Math.max(-sx, Math.min(sx, v.x));
      v.y = Math.max(-sy, Math.min(sy, v.y));
    }
    el.style.transform = `translate(${v.x}px, ${v.y}px) scale(${v.scale})`;
  };
  const reset = () => {
    view.current = { scale: 1, x: 0, y: 0 };
    put();
  };
  /// Brings it `by` times closer, what is at (cx, cy) staying there.
  const closer = (by: number, cx: number, cy: number) => {
    const v = view.current;
    const room = stage.current!.getBoundingClientRect();
    const scale = Math.max(1, Math.min(CLOSEST, v.scale * by));
    const k = scale / v.scale;
    const px = cx - room.left - room.width / 2;
    const py = cy - room.top - room.height / 2;
    view.current = scale === 1 ? { scale, x: 0, y: 0 } : { scale, x: px - (px - v.x) * k, y: py - (py - v.y) * k };
    put();
  };
  useLayoutEffect(() => {
    setBroken(false);
    reset();
  }, [shown]);
  useEffect(() => {
    const el = stage.current!;
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      closer(Math.exp(-e.deltaY / (e.ctrlKey ? 100 : 400)), e.clientX, e.clientY);
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, []);

  const step = (by: number) => {
    const next = items[i + by];
    if (i >= 0 && next) setShown(next.at);
  };
  const onDown = (e: PointerEvent<HTMLDivElement>) => {
    e.currentTarget.setPointerCapture(e.pointerId);
    fingers.current.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (fingers.current.size === 1) drag.current = { x: e.clientX, y: e.clientY, moved: false, pinched: false };
  };
  const onMove = (e: PointerEvent<HTMLDivElement>) => {
    const was = fingers.current.get(e.pointerId);
    if (!was) return;
    const now = { x: e.clientX, y: e.clientY };
    const other = [...fingers.current].find(([id]) => id !== e.pointerId)?.[1];
    if (other) {
      drag.current.pinched = true;
      const far = (a: typeof now) => Math.hypot(a.x - other.x, a.y - other.y);
      closer(far(now) / Math.max(far(was), 1), (now.x + other.x) / 2, (now.y + other.y) / 2);
    } else {
      view.current.x += now.x - was.x;
      view.current.y += now.y - was.y;
      if (Math.hypot(now.x - drag.current.x, now.y - drag.current.y) > 8) drag.current.moved = true;
      put();
    }
    fingers.current.set(e.pointerId, now);
  };
  const onUp = (e: PointerEvent<HTMLDivElement>) => {
    if (!fingers.current.delete(e.pointerId) || fingers.current.size > 0 || view.current.scale > 1) return;
    const dx = e.clientX - drag.current.x;
    const dy = e.clientY - drag.current.y;
    reset();
    if (drag.current.pinched || e.type === "pointercancel") return;
    if (Math.abs(dx) > SWIPE && Math.abs(dx) > Math.abs(dy)) step(dx < 0 ? 1 : -1);
    else if (Math.abs(dy) > SWIPE && e.pointerType !== "mouse") onClose();
    else if (!drag.current.moved && !document.elementsFromPoint(e.clientX, e.clientY).includes(picture.current!)) onClose();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const room = stage.current!.getBoundingClientRect();
    const zoom = (by: number) => closer(by, room.left + room.width / 2, room.top + room.height / 2);
    if (e.key === "ArrowRight") step(1);
    else if (e.key === "ArrowLeft") step(-1);
    else if (e.key === "+" || e.key === "=") zoom(1.5);
    else if (e.key === "-") zoom(1 / 1.5);
    else if (e.key === "0") reset();
    else return;
    e.preventDefault();
  };

  const name = item ? fileName(item.file.name) : "Picture";
  const save = async () => {
    if (!item) return;
    setBusy(true);
    try {
      await saveFile(await fetchFile(item.at), name);
    } catch (e) {
      say(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  const copy = async () => {
    try {
      const el = picture.current!;
      const canvas = document.createElement("canvas");
      canvas.width = el.naturalWidth;
      canvas.height = el.naturalHeight;
      canvas.getContext("2d")!.drawImage(el, 0, 0);
      const png = new Promise<Blob>((done, failed) =>
        canvas.toBlob((b) => (b ? done(b) : failed(new Error("no picture"))), "image/png"),
      );
      await navigator.clipboard.write([new ClipboardItem({ "image/png": png })]);
      say("Picture copied");
    } catch {
      say("This browser didn't let the picture be copied.");
    }
  };

  return (
    <dialog
      ref={dialog}
      className="viewer"
      tabIndex={-1}
      aria-label={name}
      onKeyDown={onKeyDown}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
    >
      <header>
        <div className="viewer-of">
          <strong dir="auto">{name}</strong>
          {item && (
            <small>
              <span dir="auto">{nameOf(item.message)}</span>, {time(item.message.serverTime)}
              {items.length > 1 && ` · ${i + 1} of ${items.length}`}
            </small>
          )}
        </div>
        {typeof ClipboardItem !== "undefined" && (
          <button
            type="button"
            className="icon-button"
            onClick={() => void copy()}
            disabled={!painted || broken}
            aria-label="Copy picture"
            title="Copy picture"
          >
            <CopyIcon size={20} />
          </button>
        )}
        <button
          type="button"
          className="icon-button"
          onClick={() => void save()}
          disabled={busy || !item}
          aria-label="Download"
          title="Download"
        >
          <DownloadIcon size={20} />
        </button>
        <button type="button" className="icon-button" onClick={onClose} aria-label="Close" title="Close (Esc)">
          <CloseIcon size={20} />
        </button>
      </header>
      <div
        ref={stage}
        className="stage"
        onPointerDown={onDown}
        onPointerMove={onMove}
        onPointerUp={onUp}
        onPointerCancel={onUp}
        onDoubleClick={(e) => (view.current.scale > 1 ? reset() : closer(2.5, e.clientX, e.clientY))}
      >
        {painted && !broken ? (
          <img ref={picture} src={painted.url} alt={name} draggable={false} onError={() => setBroken(true)} onLoad={put} />
        ) : (
          <p role="status">{broken ? "This picture can't be shown. You can still download it." : problem ? `${problem}${again ? "" : " You can still download it."}` : "Fetching…"}</p>
        )}
      </div>
      {problem && again && (
        <button type="button" className="viewer-again" onClick={again}>
          Try again
        </button>
      )}
      {i > 0 && (
        <button type="button" className="icon-button step back" onClick={() => step(-1)} aria-label="Previous picture" title="Previous (←)">
          <ChevronLeftIcon size={20} />
        </button>
      )}
      {i >= 0 && i < items.length - 1 && (
        <button type="button" className="icon-button step on" onClick={() => step(1)} aria-label="Next picture" title="Next (→)">
          <ChevronRightIcon size={20} />
        </button>
      )}
    </dialog>
  );
}
