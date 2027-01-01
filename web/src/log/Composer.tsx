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
import { fileName } from "../shared/clean";
import { ANSWERS_ANOTHER, answered, backTo, draftKey, keepDraft, keptDraft, onDraftSent, sentDraft } from "../drafts";
import { named } from "../emoji";
import { ChartColumnIcon, CloseIcon, FileIcon, PaperclipIcon, SendIcon, SmileIcon } from "../icons/index";
import { useMentions } from "../mentions";
import { EmojiPicker } from "../EmojiPicker";
import { useEmojiLibrary } from "../MessageParts";
import { largeUrl } from "../paint";
import { sizeOf } from "../pictures";
import { useLinkPreviews } from "../previews";
import {
  IMAGE_TYPES,
  MAX_FILES,
  MAX_TITLE,
  type CustomEmoji,
  type Draft,
  type LinkPreview,
  type Poll,
  type TakenBack,
  type UploadChip,
} from "../shared/protocol";
import type { Shown } from "../shared/rich";
import { client } from "../session";
import { useHint } from "../ui/hint";
import { Notice, orSay, say, wordsOf } from "../ui/Notice";
import { MentionPicker } from "./MentionPicker";
import type { Adding } from "./own";
import { tagsShown, type ForumTag } from "../shared/tags";
import { MakePoll, pollWords, type MadePoll } from "./MakePoll";
import { TagPicker } from "./PostTags";
import { tooLong, TooLong } from "./TooLong";
import { useMentionOptions } from "./writing";

/// The message a draft answers.
export type Answered = NonNullable<Draft["replyTo"]>;

export interface Written {
  /// The key of the draft it was (drafts.ts); a poll ends none.
  draft?: string;
  /// With its mentions as the text carries them.
  text: string;
  title: string;
  /// A post's tags, by id.
  tags: number[];
  files: Pick<UploadChip, "id" | "name" | "type" | "size" | "room">[];
  /// Whether their hidden data is taken out.
  clean: boolean;
  /// Those of them the worker hasn't yet (own.ts).
  adding: Adding[];
  emoji: CustomEmoji[];
  previews: LinkPreview[];
  replyTo: Answered | null;
  poll?: Poll;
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
  /// Puts back what was written, after what is in the field, and with `back`
  /// the files it had.
  write(words: Draft, back?: TakenBack & { adding?: Adding[] }): void;
  /// Whether hidden data is taken out of the files here.
  cleans(): boolean;
  /// Opens the poll dialog with `poll` in it, to send it again.
  poll(poll: MadePoll): void;
  /// The same, where the person is somewhere else and stays there.
  keep(text: string): void;
}

/// Small pictures of the files being sent, by upload, for this page's life.
const pictures = new Map<string, File>();
/// At most so many are kept: an upload may end while its channel isn't shown.
const MAX_PICTURES = 100;

/// What to know of `f`'s hidden data before it is sent; `clean`: the box that
/// says to take it out is ticked.
function hiddenNote(f: UploadChip, clean: boolean): string | null {
  if (f.hidden === "stuck") return "Hidden data can't be removed";
  if (f.asIs) return "Goes as it is, with its hidden data";
  if (f.cleaned && !clean) return "Its hidden data is already removed";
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
    let live = true;
    let made: string | null = null;
    largeUrl(file).then(
      ({ url }) => {
        if (!live) return URL.revokeObjectURL(url);
        made = url;
        setUrl(url);
      },
      // One too large to paint goes with the message all the same.
      () => {},
    );
    return () => {
      live = false;
      setUrl(null);
      if (made) URL.revokeObjectURL(made);
    };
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
  tags: offered,
  files,
  commands,
  maySend,
  mayAttach,
  wait,
  placeholder,
  label,
  nameOf,
  onSend,
  onPoll,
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
  /// The tags a post of this forum may have.
  tags: ForumTag[] | undefined;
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
  /// Unset where no poll can be written.
  onPoll?: (poll: MadePoll) => void;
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
  const [tags, setTags] = useState(() => keptDraft(keptAt)?.tags ?? []);
  const [replying, setReplying] = useState<Answered | null>(() => keptDraft(keptAt)?.replyTo ?? null);
  const [picking, setPicking] = useState(false);
  const [polling, setPolling] = useState<{ initial?: MadePoll } | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  /// Whether hidden data is taken out of this message's files: for each
  /// message anew, unless the person says otherwise. One that goes as it is
  /// decides nothing for the others.
  const [clean, setClean] = useState(() => files.every((f) => f.clean || f.asIs));
  /// Files chosen and not yet among `files`: a message sent meanwhile has them.
  const [adding, setAdding] = useState<Adding[]>([]);
  /// Those the worker hasn't answered for.
  const asked = useRef(new Set<Adding>());
  const box = useRef<HTMLTextAreaElement>(null);
  const hint = useHint(box, placeholder);
  const emojiButton = useRef<HTMLButtonElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const mentions = useMentions(draft, setDraft, options);
  const previewsFor = useLinkPreviews(maySend ? draft : "");
  const stuck = clean ? files.find((f) => f.hidden === "stuck") : undefined;
  const coming = adding.filter((f) => !files.some((has) => has.id === f.id));
  const chosen = files.length + coming.length;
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
      ...(tags.length ? { tags } : {}),
      ...(replying ? { replyTo: replying } : {}),
      ...(chosen || gone ? { files: chosen || gone } : {}),
    });
  }, [keptAt, draft, title, tags, replying, chosen, gone]);

  // A file is added once it was among `files`, also when removed since.
  const added = useRef(new Set<string>());
  useEffect(() => {
    for (const f of files) added.current.add(f.id);
    if (adding.some((f) => added.current.has(f.id))) setAdding(adding.filter((f) => !added.current.has(f.id)));
  }, [files, adding]);

  const typed = draft.startsWith("/") ? draft.slice(1).split(/\s/, 1)[0].toLowerCase() : null;
  const hints = typed === null || draft.includes(" ") ? [] : commands.filter((c) => c.name.startsWith(typed));
  const nothing = (!draft.trim() && chosen === 0) || (forum && !title.trim());
  const over = tooLong(draft);

  // Another tab had the same words in its field, and sent them.
  const cleared = useRef<(text: string) => void>(null!);
  cleared.current = (text) => {
    if (chosen > 0 || mentions.sent(draft.trim()) !== text) return;
    setDraft("");
    mentions.reset();
    setTitle("");
    setTags([]);
    setReplying(null);
  };
  useEffect(() => onDraftSent((sent) => sent.key === keptAt && cleared.current(sent.text)), [keptAt]);

  /// Hands over all that is in the field as it is now. What it has to wait for,
  /// it waits for among the messages (worker.ts `waitsFor`).
  function send() {
    if (!maySend || nothing || over > 0) return;
    if (chosen > MAX_FILES) {
      setProblem(`A message carries up to ${MAX_FILES} files. Remove ${chosen - MAX_FILES} of these.`);
      return;
    }
    if (stuck) {
      setProblem(`Hidden data can't be removed from ${stuck.name}. Send it as it is, or remove it from the message.`);
      return;
    }
    const text = draft.trim();
    // "/name args" for a bot here goes to that bot alone, sealed.
    const slash =
      chosen === 0 && !forum && root === null && !replying && /^\/([a-z0-9_-]{1,32})(?:\s+([\s\S]*))?$/i.exec(text);
    const command = slash && commands.find((c) => c.name === slash[1].toLowerCase());
    if (slash && command && wait > 0) {
      setProblem(`Slow mode: you can use this command in ${wait} second${wait === 1 ? "" : "s"}.`);
      return;
    }
    const sent = mentions.sent(text);
    setGone(0);
    setProblem(null);
    setDraft("");
    mentions.reset();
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
    sentDraft(keptAt, sent);
    // As the box says now, also where that wasn't heard of one of them yet.
    // One taken back may be clean though the box isn't ticked: it stays so.
    const other = clean ? files.filter((f) => !f.asIs && !f.clean).map((f) => f.id) : [];
    if (other.length > 0) orSay(client.request({ op: "cleanUploads", ids: other, clean }));
    for (const f of asked.current) f.clean = clean;
    onSend({
      draft: keptAt,
      text: sent,
      title: forum ? title.trim() : "",
      tags: forum ? tagsShown(tags, offered).map((tag) => tag.id) : [],
      files: [...files, ...coming],
      clean,
      adding: [...asked.current],
      emoji: named(text, custom),
      previews: previewsFor(text),
      replyTo: replying,
    });
    setAdding([]);
    setClean(true);
    setReplying(null);
    setTitle("");
    setTags([]);
  }

  // As it is when a file is added, which can be after its size was read.
  const cleaning = useRef(clean);
  cleaning.current = clean;

  function attach(list: Iterable<File>) {
    const given = [...list];
    if (given.length === 0) return;
    if (!mayAttach) {
      setProblem("You can't attach files here.");
      return;
    }
    const taken = given.slice(0, Math.max(0, MAX_FILES - chosen));
    if (taken.length === given.length) setProblem(null);
    else if (taken.length === 0) setProblem(`A message carries up to ${MAX_FILES} files.`);
    else {
      const some = taken.length === 1 ? "file was" : `${taken.length} files were`;
      setProblem(`Only the first ${some} added: a message carries up to ${MAX_FILES}.`);
    }
    box.current?.focus();
    const sizes = Promise.all(taken.map(sizeOf));
    const batch = crypto.randomUUID();
    const pieces = taken.map((file, i) => {
      const piece: Adding = { id: crypto.randomUUID(), name: file.name || "file", type: file.type, size: file.size, taken: Promise.resolve() };
      const wanted = () => piece.clean ?? cleaning.current;
      if (IMAGE_TYPES.includes(file.type)) keepPicture(piece.id, file);
      piece.taken = (async () => {
        const size = (await sizes)[i];
        const was = wanted();
        await client.request({ op: "attach", id: piece.id, channel, ...(root !== null ? { root } : {}), community: conversation ? undefined : where, conversation, file, clean: was, batch, ...(size ? { size } : {}) });
        if (wanted() !== was) await client.request({ op: "cleanUploads", ids: [piece.id], clean: wanted() });
      })();
      return piece;
    });
    follow(pieces);
  }

  /// Has `pieces` in the field until the worker has them, or refuses them.
  function follow(pieces: Adding[]) {
    for (const piece of pieces) {
      asked.current.add(piece);
      piece.taken.finally(() => asked.current.delete(piece)).catch((e: unknown) => {
        pictures.delete(piece.id);
        setAdding((now) => now.filter((f) => f !== piece));
        // One that is sent says it there.
        if (piece.clean === undefined) setProblem(wordsOf(e));
      });
    }
    setAdding((now) => [...now, ...pieces.filter((f) => !now.includes(f))]);
  }

  function takeOut(f: UploadChip) {
    setProblem(null);
    const remove = () => orSay(client.request({ op: "unattach", id: f.id }));
    const piece = coming.find((c) => c.id === f.id);
    if (piece) {
      asked.current.delete(piece);
      setAdding((now) => now.filter((c) => c !== piece));
      piece.taken.then(remove, () => {});
    } else remove();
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
    attach,
    keep: (text) => add(text),
    // One more than the dialog holds stays as words.
    poll: (initial) => (polling ? add(pollWords(initial.question, initial.options)) : setPolling({ initial })),
    cleans: () => cleaning.current,
    write(words, back) {
      const { draft: now, lost } = backTo({ text: draft && mentions.sent(draft), title, tags, ...(replying ? { replyTo: replying } : {}), files: gone }, words);
      setDraft(mentions.restore(now.text));
      if (back?.files.length) {
        // They go clean where the field says so, however they were to go, and
        // never get back what was taken out of them, for another file's sake.
        const [late, there] = [back.adding ?? [], back.files.filter((id) => !back.adding?.some((f) => f.id === id))];
        if (clean && there.length > 0) orSay(client.request({ op: "cleanUploads", ids: there, clean }));
        for (const f of late) {
          if (clean || !f.clean) delete f.clean;
          f.taken.then(() => cleaning.current && orSay(client.request({ op: "cleanUploads", ids: [f.id], clean: true })), () => {});
        }
        follow(late);
      }
      if (words.files) setGone(now.files ?? 0);
      if (now.title) setTitle(now.title);
      if (now.tags) setTags(now.tags);
      if (now.replyTo) setReplying(now.replyTo);
      if (lost) say(ANSWERS_ANOTHER);
      box.current?.focus();
    },
  }));

  function onPaste(event: ClipboardEvent<HTMLTextAreaElement>) {
    if (event.clipboardData.files.length === 0) return;
    event.preventDefault();
    attach(event.clipboardData.files);
  }

  function onKey(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (mentions.onKey(event)) return;
    if (event.key === "Enter" && !event.shiftKey) {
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
      <TooLong by={over} />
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
      {chosen > 0 && (
        <ul className="uploads" aria-label="Files to send">
          {[...files, ...coming.map((f) => ({ ...f, channel, sent: 0, total: f.size, ready: false, clean }))].map((f: UploadChip) => {
            const picture = pictures.get(f.id);
            return (
              <li key={f.id} className="upload">
                <span className="upload-picture">{picture ? <Thumb file={picture} /> : <FileIcon size={20} />}</span>
                <span className="file-name" title={fileName(f.name)} dir="auto">
                  <span className="file-start">{fileName(f.name)}</span>
                  {hiddenNote(f, clean) && <small className="muted">{hiddenNote(f, clean)}</small>}
                </span>
                {!f.ready && f.hidden !== "stuck" && <progress value={f.sent} max={f.total} aria-label={`Uploading ${fileName(f.name)}`} />}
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
                    <button type="button" aria-label={`Remove ${fileName(f.name)}`} onClick={() => takeOut(f)}>
                      Remove
                    </button>
                  </span>
                ) : (
                  <button type="button" className="icon-button small" aria-label={`Remove ${fileName(f.name)}`} title="Remove" onClick={() => takeOut(f)}>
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
        data-kept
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
        {forum && maySend && !!offered?.length && <TagPicker of={offered} chosen={tags} onChange={setTags} />}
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
                attach(e.target.files ?? []);
                e.target.value = "";
              }}
            />
          </>
        )}
        {maySend && onPoll && (
          <button type="button" className="icon-button" aria-label="Add a poll" title="Add a poll" disabled={wait > 0} onClick={() => setPolling({})}>
            <ChartColumnIcon size={20} />
          </button>
        )}
        {polling && onPoll && (
          <MakePoll
            initial={polling.initial}
            onSend={(poll) => {
              setPolling(null);
              onPoll(poll);
            }}
            onClose={() => {
              setPolling(null);
              // One taken back isn't lost.
              if (polling.initial) add(pollWords(polling.initial.question, polling.initial.options));
            }}
          />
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
          aria-invalid={over > 0 || undefined}
        />
        <button
          className="primary send icon-only"
          type="submit"
          disabled={!maySend || nothing || over > 0}
          title="Send (Enter)"
          // The field keeps focus, and a phone its keyboard. Not by the
          // pointer's event: without that, WebKit makes no click of a tap.
          onMouseDown={(e) => e.preventDefault()}
        >
          <SendIcon size={20} />
          <span className="visually-hidden">Send</span>
        </button>
      </form>
    </>
  );
}
