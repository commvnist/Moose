// The field a message is written in. What is typed stays in here: writing
// draws nothing else again.

import {
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  type ClipboardEvent,
  type KeyboardEvent,
  type Ref,
} from "react";
import { answered, draftKey, keepDraft, keptDraft, sentDraft } from "../drafts";
import { named } from "../emoji";
import { CloseIcon, FileIcon, PaperclipIcon, SendIcon, SmileIcon } from "../icons";
import { useMentions } from "../mentions";
import { EmojiPicker } from "../EmojiPicker";
import { useEmojiLibrary } from "../MessageParts";
import { sizeOf } from "../pictures";
import { useLinkPreviews } from "../previews";
import {
  IMAGE_TYPES,
  MAX_FILES,
  MAX_TITLE,
  type CustomEmoji,
  type Draft,
  type LinkPreview,
  type UploadChip,
} from "../protocol";
import type { Shown } from "../rich";
import { client } from "../session";
import { useHint } from "../ui/hint";
import { Notice, orSay, say } from "../ui/Notice";
import { MentionPicker } from "./MentionPicker";
import { useMentionOptions } from "./writing";

/// The message a draft answers.
export type Answered = NonNullable<Draft["replyTo"]>;

export interface Written {
  /// The key of the draft it was (drafts.ts).
  draft: string;
  /// With its mentions as the text carries them.
  text: string;
  title: string;
  files: UploadChip[];
  emoji: CustomEmoji[];
  previews: LinkPreview[];
  replyTo: Answered | null;
}

export interface Command {
  name: string;
  description: string;
  /// The bot that takes it, by id and by name.
  bot: string;
  botName: string;
}

export interface ComposerHandle {
  focus(): void;
  reply(m: Shown): void;
  attach(files: Iterable<File>): void;
  /// Puts back what was written, after what is in the field.
  write(words: Draft): void;
  /// The same, where the person is somewhere else and stays there.
  keep(text: string): void;
}

/// Small pictures of the files being sent, by upload, for this page's life.
const pictures = new Map<string, File>();
/// At most so many are kept: an upload may end while its channel isn't shown.
const MAX_PICTURES = 100;

/// What to know of `f`'s hidden data before it is sent.
function hiddenNote(f: UploadChip): string | null {
  if (f.hidden === "stuck") return "Hidden data can't be removed";
  if (f.asIs) return "Goes as it is, with its hidden data";
  if (f.song) return "Keeps its file name, title, artist and the like";
  if (f.hidden === "stays-author") return "May name its author";
  if (f.hidden === "stays-camera") return "Hidden data stays: it may say where it was made";
  return null;
}

function keepPicture(id: string, file: File) {
  pictures.set(id, file);
  for (const oldest of pictures.keys()) if (pictures.size > MAX_PICTURES) pictures.delete(oldest);
}

/// A chosen picture, small; its address lasts for as long as it shows.
function Thumb({ file }: { file: File }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    const made = URL.createObjectURL(file);
    setUrl(made);
    return () => URL.revokeObjectURL(made);
  }, [file]);
  return url && <img src={url} alt="" />;
}

export function Composer({
  ref,
  channel,
  where,
  conversation,
  root,
  forum,
  files,
  commands,
  maySend,
  mayAttach,
  wait,
  placeholder,
  label,
  nameOf,
  onSend,
  onCommand,
  onEditLast,
}: {
  ref: Ref<ComposerHandle>;
  channel: number;
  where: string;
  conversation?: string;
  /// The thread written in, by its root.
  root: number | null;
  forum: boolean;
  files: UploadChip[];
  commands: Command[];
  maySend: boolean;
  mayAttach: boolean;
  /// Seconds until slow mode lets the next message go.
  wait: number;
  placeholder: string;
  label: string;
  nameOf: (m: Answered) => string;
  onSend: (written: Written) => void;
  /// Rejects where the command didn't go.
  onCommand: (command: Command, args: string) => Promise<unknown>;
  /// Edits the newest of one's own; false where there is none.
  onEditLast: () => boolean;
}) {
  const keptAt = draftKey(where, channel, root);
  const options = useMentionOptions();
  const custom = useEmojiLibrary();
  const [draft, setDraft] = useState("");
  const [title, setTitle] = useState(() => keptDraft(keptAt)?.title ?? "");
  const [replying, setReplying] = useState<Answered | null>(() => keptDraft(keptAt)?.replyTo ?? null);
  const [picking, setPicking] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  /// Sent once its files finish uploading.
  const [waiting, setWaiting] = useState(false);
  /// Whether hidden data is taken out of this message's files: for each
  /// message anew, unless the person says otherwise. One that goes as it is
  /// decides nothing for the others.
  const [clean, setClean] = useState(() => files.every((f) => f.clean || f.asIs));
  /// Files chosen and not yet among `files`, each by a name of its own
  /// until the worker gives its id: a message sent meanwhile waits for them.
  const [adding, setAdding] = useState<string[]>([]);
  const [, setThumbs] = useState(0);
  const box = useRef<HTMLTextAreaElement>(null);
  const hint = useHint(box, placeholder);
  const emojiButton = useRef<HTMLButtonElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const mentions = useMentions(draft, setDraft, options);
  const previewsFor = useLinkPreviews(maySend ? draft : "");
  // One not yet as the person last chose isn't ready either.
  const uploading = adding.length > 0 || files.some((f) => !f.ready || (!f.asIs && f.clean !== clean));

  const stuck = clean ? files.find((f) => f.hidden === "stuck") : undefined;
  const chosen = files.length + adding.length;
  if (chosen === 0 && !clean) setClean(true);
  /// How many files were here when the app closed, which went with it: said
  /// until others are chosen, the message goes, or the person has read it.
  const [gone, setGone] = useState(() => (files.length === 0 && keptDraft(keptAt)?.files) || 0);
  if (gone && chosen) setGone(0);

  // The draft stays with its channel or thread while another is shown, and
  // while the app is closed.
  const restored = useRef(false);
  useLayoutEffect(() => {
    const kept = keptDraft(keptAt)?.text;
    if (kept) setDraft(mentions.restore(kept));
  }, []);
  useEffect(() => {
    // The first time, what was kept is not in the field yet.
    if (!restored.current) {
      restored.current = true;
      return;
    }
    keepDraft(keptAt, {
      text: draft ? mentions.sent(draft) : "",
      ...(title ? { title } : {}),
      ...(replying ? { replyTo: replying } : {}),
      ...(chosen || gone ? { files: chosen || gone } : {}),
    });
  }, [keptAt, draft, title, replying, chosen, gone]);

  // A file is added once it was among `files`, also when removed since.
  const added = useRef(new Set<string>());
  useEffect(() => {
    for (const f of files) added.current.add(f.id);
    if (adding.some((id) => added.current.has(id))) setAdding(adding.filter((id) => !added.current.has(id)));
  }, [files, adding]);

  const typed = draft.startsWith("/") ? draft.slice(1).split(/\s/, 1)[0].toLowerCase() : null;
  const hints = typed === null || draft.includes(" ") ? [] : commands.filter((c) => c.name.startsWith(typed));
  const nothing = (!draft.trim() && chosen === 0) || (forum && !title.trim());

  function send() {
    if (wait > 0 || !maySend) return;
    if (nothing) {
      setWaiting(false);
      return;
    }
    if (stuck) {
      setWaiting(false);
      setProblem(`Hidden data can't be removed from ${stuck.name}. Send it as it is, or remove it from the message.`);
      return;
    }
    if (uploading) {
      setWaiting(true);
      return;
    }
    setWaiting(false);
    setGone(0);
    const text = draft.trim();
    setProblem(null);
    setDraft("");
    mentions.reset();
    // "/name args" for a bot here goes to that bot alone, sealed.
    const slash =
      files.length === 0 && !forum && root === null && !replying && /^\/([a-z0-9_-]{1,32})(?:\s+([\s\S]*))?$/i.exec(text);
    const command = slash && commands.find((c) => c.name === slash[1].toLowerCase());
    if (slash && command) {
      onCommand(command, (slash[2] ?? "").trim()).catch((e: unknown) => {
        const why = e instanceof Error ? e.message : String(e);
        // Back in the field, before what was typed since; or in the draft,
        // where another channel is shown by now.
        const before = (now: string | undefined) => [text, now].filter(Boolean).join("\n");
        if (box.current) {
          setDraft(before);
          setProblem(why);
        } else {
          keepDraft(keptAt, { ...keptDraft(keptAt), text: before(keptDraft(keptAt)?.text) });
          say(why);
        }
      });
      return;
    }
    sentDraft(keptAt);
    onSend({
      draft: keptAt,
      text: mentions.sent(text),
      title: forum ? title.trim() : "",
      files,
      emoji: named(text, custom),
      previews: previewsFor(text),
      replyTo: replying,
    });
    for (const f of files) pictures.delete(f.id);
    setClean(true);
    setReplying(null);
    setTitle("");
  }

  // Sends a waiting message once its files are up; a file that failed
  // meanwhile leaves it unsent, the draft kept, so the reason is read
  // before anything goes.
  const count = useRef(files.length);
  // As it is when a file is added, which can be after its size was read.
  const cleaning = useRef(clean);
  cleaning.current = clean;
  useEffect(() => {
    const lost = files.length < count.current;
    count.current = files.length;
    if (!waiting) return;
    if (lost) setWaiting(false);
    else if (stuck || !uploading) send();
  }, [waiting, uploading, stuck?.id, files.length]);

  async function attach(list: Iterable<File>) {
    const chosen = [...list];
    if (chosen.length === 0) return;
    if (!mayAttach) {
      setProblem("You can't attach files here.");
      return;
    }
    const taken = chosen.slice(0, Math.max(0, MAX_FILES - files.length - adding.length));
    if (taken.length === chosen.length) setProblem(null);
    else if (taken.length === 0) setProblem(`A message carries up to ${MAX_FILES} files.`);
    else {
      const some = taken.length === 1 ? "file was" : `${taken.length} files were`;
      setProblem(`Only the first ${some} added: a message carries up to ${MAX_FILES}.`);
    }
    box.current?.focus();
    const names = taken.map(() => crypto.randomUUID());
    setAdding((now) => [...now, ...names]);
    const sizes = await Promise.all(taken.map(sizeOf));
    const batch = crypto.randomUUID();
    taken.forEach((file, i) => {
      const size = sizes[i];
      const asked = cleaning.current;
      client.request<string>({ op: "attach", channel, ...(root !== null ? { root } : {}), community: conversation ? undefined : where, conversation, file, clean: asked, batch, ...(size ? { size } : {}) }).then(
        (id) => {
          if (cleaning.current !== asked) orSay(client.request({ op: "cleanUploads", ids: [id], clean: cleaning.current }));
          if (IMAGE_TYPES.includes(file.type)) keepPicture(id, file);
          setThumbs((n) => n + 1);
          setAdding((now) => now.map((x) => (x === names[i] ? id : x)));
        },
        (e: unknown) => {
          setProblem(e instanceof Error ? e.message : String(e));
          // The words stay: a message goes with all that was chosen for it.
          setWaiting(false);
          setAdding((now) => now.filter((x) => x !== names[i]));
        },
      );
    });
  }

  function takeOut(f: UploadChip) {
    setProblem(null);
    orSay(client.request({ op: "unattach", id: f.id }));
    pictures.delete(f.id);
    box.current?.focus();
  }

  function insert(text: string) {
    const at = box.current?.selectionStart ?? draft.length;
    const end = box.current?.selectionEnd ?? draft.length;
    setDraft(draft.slice(0, at) + text + draft.slice(end));
    setPicking(false);
    requestAnimationFrame(() => {
      box.current?.focus();
      box.current?.setSelectionRange(at + text.length, at + text.length);
    });
  }

  const add = (text: string) => setDraft(mentions.restore([draft && mentions.sent(draft), text].filter(Boolean).join("\n")));

  useImperativeHandle(ref, () => ({
    focus: () => box.current?.focus(),
    reply(m) {
      setReplying(answered(m.message));
      box.current?.focus();
    },
    attach: (list) => void attach(list),
    keep: (text) => add(text),
    write(words) {
      add(words.text);
      if (words.title) setTitle(words.title);
      if (words.replyTo) setReplying(words.replyTo);
      box.current?.focus();
    },
  }));

  function onPaste(event: ClipboardEvent<HTMLTextAreaElement>) {
    if (event.clipboardData.files.length === 0) return;
    event.preventDefault();
    void attach(event.clipboardData.files);
  }

  function onKey(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (mentions.onKey(event)) return;
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      send();
    } else if (event.key === "Escape" && replying) {
      event.preventDefault();
      setReplying(null);
    } else if (event.key === "ArrowUp" && !draft && maySend) {
      // As in most chat apps: the up arrow edits the newest of one's own.
      if (onEditLast()) event.preventDefault();
    }
  }

  const id = `composer-${root ?? channel}`;
  const previews = previewsFor(draft);
  return (
    <>
      {problem && <Notice kind="error">{problem}</Notice>}
      {gone > 0 && (
        <Notice
          kind="warning"
          action={
            <button type="button" onClick={() => setGone(0)}>
              Got it
            </button>
          }
        >
          {gone === 1 ? "The file you added here has to be chosen again." : "The files you added here have to be chosen again."}
        </Notice>
      )}
      {files.length > 0 && (
        <ul className="uploads" aria-label="Files to send">
          {files.map((f) => {
            const picture = pictures.get(f.id);
            return (
              <li key={f.id} className="upload">
                <span className="upload-picture">{picture ? <Thumb file={picture} /> : <FileIcon size={20} />}</span>
                <span className="file-name" title={f.name} dir="auto">
                  <span className="file-start">{f.name}</span>
                  {hiddenNote(f) && <small className="muted">{hiddenNote(f)}</small>}
                </span>
                {!f.ready && f.hidden !== "stuck" && <progress value={f.sent} max={f.total} aria-label={`Uploading ${f.name}`} />}
                {clean && f.hidden === "stuck" ? (
                  <span className="upload-ways">
                    <button
                      type="button"
                      onClick={() => {
                        setProblem(null);
                        orSay(client.request({ op: "uploadAsIs", id: f.id }));
                        box.current?.focus();
                      }}
                    >
                      Send as it is
                    </button>
                    <button type="button" aria-label={`Remove ${f.name}`} onClick={() => takeOut(f)}>
                      Remove
                    </button>
                  </span>
                ) : (
                  <button type="button" className="icon-button small" aria-label={`Remove ${f.name}`} title="Remove" onClick={() => takeOut(f)}>
                    <CloseIcon size={16} />
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {files.some((f) => !f.asIs && (f.hidden === "goes" || f.hidden === "stuck" || f.hidden === "stays-camera")) && (
        <label className="upload-clean">
          <input
            type="checkbox"
            checked={clean}
            onChange={(e) => {
              setClean(e.target.checked);
              setProblem(null);
              orSay(client.request({ op: "cleanUploads", ids: files.map((f) => f.id), clean: e.target.checked }));
            }}
          />
          <span>
            Remove hidden data
            <small className="muted">Place, time, device and file name of photos, videos and recordings.</small>
          </span>
        </label>
      )}
      {previews.length > 0 && (
        <p className="composing-previews muted" aria-label="Link previews to send">
          {previews.map((p) => (
            <span key={p.url}>Preview: {p.title || p.site}</span>
          ))}
        </p>
      )}
      {replying && (
        <div className="composing" role="status">
          <span>
            Replying to <strong dir="auto">{nameOf(replying)}</strong>
          </span>
          <button
            type="button"
            className="icon-button small"
            aria-label="Stop replying"
            title="Cancel (Esc)"
            onClick={() => {
              setReplying(null);
              box.current?.focus();
            }}
          >
            <CloseIcon size={16} />
          </button>
        </div>
      )}
      {hints.length > 0 && (
        <ul className="command-hints" aria-label="Bot commands">
          {hints.map((c) => (
            <li key={`${c.bot}/${c.name}`}>
              <button
                type="button"
                onClick={() => {
                  setDraft(`/${c.name} `);
                  box.current?.focus();
                }}
              >
                <strong>/{c.name}</strong>
                <span className="muted">
                  {c.description ? `${c.description} · ` : ""}
                  {c.botName}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      <form
        className={forum && maySend ? "composer forum" : "composer"}
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
      >
        {/* A post's title first, on a line of its own above the rest. */}
        {forum && maySend && (
          <input
            className="post-title"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder="Post title"
            aria-label="Post title"
            maxLength={MAX_TITLE}
            dir="auto"
          />
        )}
        {mayAttach && (
          <>
            <button
              type="button"
              className="icon-button attach"
              aria-label="Attach files"
              title="Attach files"
              onClick={() => picker.current?.click()}
            >
              <PaperclipIcon size={20} />
            </button>
            <input
              ref={picker}
              type="file"
              multiple
              hidden
              onChange={(e) => {
                void attach(e.target.files ?? []);
                e.target.value = "";
              }}
            />
          </>
        )}
        <MentionPicker mentions={mentions} id={id} input={box} />
        {maySend && (
          <>
            <button
              ref={emojiButton}
              type="button"
              className="icon-button"
              aria-label="Add emoji"
              aria-expanded={picking}
              title="Emoji"
              onClick={() => setPicking(!picking)}
            >
              <SmileIcon size={20} />
            </button>
            {picking && (
              <EmojiPicker anchor={emojiButton} label="Emoji" onPick={(e) => insert(e)} onClose={() => setPicking(false)} />
            )}
          </>
        )}
        <textarea
          ref={box}
          value={draft}
          dir="auto"
          onChange={(e) => {
            setDraft(e.target.value);
            mentions.track(e.target);
          }}
          onSelect={(e) => mentions.track(e.currentTarget)}
          aria-autocomplete="list"
          aria-controls={mentions.open ? `${id}-mentions` : undefined}
          aria-activedescendant={mentions.open ? `${id}-mention-${mentions.index}` : undefined}
          onKeyDown={onKey}
          onPaste={onPaste}
          placeholder={hint}
          title={hint === placeholder ? undefined : placeholder}
          disabled={!maySend}
          rows={1}
          aria-label={label}
          maxLength={4000}
        />
        <button
          className={waiting ? "primary send" : "primary send icon-only"}
          type="submit"
          disabled={!maySend || waiting || wait > 0 || nothing}
          title={waiting ? undefined : "Send (Enter)"}
          // The field keeps focus, and a phone its keyboard. Not by the
          // pointer's event: without that, WebKit makes no click of a tap.
          onMouseDown={(e) => e.preventDefault()}
        >
          {waiting ? (
            "Sending after upload…"
          ) : (
            <>
              <SendIcon size={20} />
              <span className="visually-hidden">Send</span>
            </>
          )}
        </button>
      </form>
    </>
  );
}
