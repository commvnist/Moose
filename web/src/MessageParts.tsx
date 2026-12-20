// The parts of a message beyond its text and files: the emoji picker,
// reactions, the message replied to, link previews, and this device's
// custom emoji.

import {
  Fragment,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { parse, plain, type Inline } from "./markdown";
import type { CustomEmoji, LinkPreview } from "./protocol";
import type { Reacted } from "./rich";
import { COMMON, emojiUrl, forget, keep, library, shrink, validName } from "./emoji";
import { CloseIcon } from "./icons";
import { MentionsIn } from "./mentions";

let kept = library();
const subscribe = (changed: () => void) => {
  const on = () => {
    kept = library();
    changed();
  };
  window.addEventListener("comvoip-emoji", on);
  window.addEventListener("storage", on);
  return () => {
    window.removeEventListener("comvoip-emoji", on);
    window.removeEventListener("storage", on);
  };
};

/// Message text as formatted (markdown.ts); `emoji` gives the image URL
/// of each custom emoji the message carries, by name.
/// No mentions to show.
const NO_MENTIONS = new Map<string, string>();

/// `text` formatted, its custom emoji drawn and its mentions shown by name
/// (web/src/mentions.tsx `mentionsShown`).
export function Markdown({
  text,
  emoji,
  mentions = NO_MENTIONS,
}: {
  text: string;
  emoji: Map<string, string>;
  mentions?: Map<string, string>;
}) {
  const blocks = useMemo(() => parse(text), [text]);
  const lines = (list: Inline[][]) =>
    list.map((line, i) => (
      <Fragment key={i}>
        {i > 0 && <br />}
        {inline(line, emoji, mentions)}
      </Fragment>
    ));
  return (
    <>
      {blocks.map((b, i) => {
        switch (b.t) {
          case "p":
            return <p key={i}>{lines(b.lines)}</p>;
          case "quote":
            return <blockquote key={i}>{lines(b.lines)}</blockquote>;
          case "pre":
            return (
              <pre key={i} className="code-block">
                <code>{b.text}</code>
              </pre>
            );
          case "h": {
            const Tag = (["h3", "h4", "h5"] as const)[b.level - 1];
            return (
              <Tag key={i} className="message-heading">
                {inline(b.c, emoji, mentions)}
              </Tag>
            );
          }
          case "ul":
            return (
              <ul key={i}>
                {b.items.map((item, j) => (
                  <li key={j}>{inline(item, emoji, mentions)}</li>
                ))}
              </ul>
            );
          case "ol":
            return (
              <ol key={i} start={b.start}>
                {b.items.map((item, j) => (
                  <li key={j}>{inline(item, emoji, mentions)}</li>
                ))}
              </ol>
            );
        }
      })}
    </>
  );
}

function inline(nodes: Inline[], emoji: Map<string, string>, mentions: Map<string, string>): ReactNode[] {
  return nodes.map((n, i) => {
    if (typeof n === "string") return mentions.size ? <MentionsIn key={i} text={n} mentions={mentions} /> : n;
    switch (n.t) {
      case "code":
        return <code key={i}>{n.text}</code>;
      case "strong":
        return <strong key={i}>{inline(n.c, emoji, mentions)}</strong>;
      case "u":
        return <u key={i}>{inline(n.c, emoji, mentions)}</u>;
      case "s":
        return <s key={i}>{inline(n.c, emoji, mentions)}</s>;
      case "em":
        return <em key={i}>{inline(n.c, emoji, mentions)}</em>;
      case "spoiler":
        return <Spoiler key={i}>{inline(n.c, emoji, mentions)}</Spoiler>;
      case "link":
        return (
          <a key={i} href={n.href} target="_blank" rel="noopener noreferrer">
            {n.text}
          </a>
        );
      case "emoji": {
        const url = emoji.get(n.name);
        return url ? (
          <img key={i} className="emoji" src={url} alt={`:${n.name}:`} title={`:${n.name}:`} />
        ) : (
          `:${n.name}:`
        );
      }
    }
  });
}

/// Text hidden until selected.
function Spoiler({ children }: { children: ReactNode }) {
  const [shown, setShown] = useState(false);
  if (shown) return <span className="spoiler shown">{children}</span>;
  const show = () => setShown(true);
  return (
    <span
      className="spoiler"
      role="button"
      tabIndex={0}
      aria-label="Spoiler, select to show"
      onClick={show}
      onKeyDown={(e: KeyboardEvent) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          show();
        }
      }}
    >
      <span aria-hidden="true">{children}</span>
    </span>
  );
}

/// This device's custom emoji, kept up to date.
export function useEmojiLibrary(): CustomEmoji[] {
  return useSyncExternalStore(subscribe, () => kept);
}

/// The image URLs of `emoji`, by name.
export function emojiMap(emoji: CustomEmoji[]): Map<string, string> {
  return new Map(emoji.map((e) => [e.name, emojiUrl(e)]));
}

/// A popover of emoji to pick from: the common ones, then this device's
/// custom ones. Closes on Escape or a click outside.
export function EmojiPicker({
  label,
  onPick,
  onClose,
}: {
  label: string;
  onPick: (emoji: string, custom?: CustomEmoji) => void;
  onClose: () => void;
}) {
  const custom = useEmojiLibrary();
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    box.current?.querySelector("button")?.focus();
    const away = (e: MouseEvent) => {
      if (box.current && !box.current.contains(e.target as Node)) onClose();
    };
    document.addEventListener("mousedown", away);
    return () => document.removeEventListener("mousedown", away);
  }, [onClose]);
  return (
    <div
      ref={box}
      className="emoji-picker"
      role="dialog"
      aria-label={label}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="emoji-grid">
        {COMMON.map((e) => (
          <button key={e} type="button" className="emoji-choice" aria-label={e} onClick={() => onPick(e)}>
            {e}
          </button>
        ))}
        {custom.map((e) => (
          <button
            key={e.name}
            type="button"
            className="emoji-choice"
            aria-label={`:${e.name}:`}
            title={`:${e.name}:`}
            onClick={() => onPick(`:${e.name}:`, e)}
          >
            <img className="emoji" src={emojiUrl(e)} alt="" />
          </button>
        ))}
      </div>
      {custom.length === 0 && <p className="fine">Add your own emoji in Settings.</p>}
    </div>
  );
}

/// The reactions under a message; selecting one adds or takes back this
/// member's own.
export function Reactions({
  reactions,
  names,
  onToggle,
}: {
  reactions: Reacted[];
  names: (identity: string) => string;
  onToggle?: (r: Reacted) => void;
}) {
  if (reactions.length === 0) return null;
  return (
    <div className="reactions">
      {reactions.map((r) => {
        const who = r.who.map(names).join(", ");
        return (
          <button
            key={r.key}
            type="button"
            className={r.mine ? "reaction mine" : "reaction"}
            aria-pressed={r.mine}
            aria-label={`${r.emoji}, ${r.who.length} ${r.who.length === 1 ? "reaction" : "reactions"} from ${who}`}
            title={who}
            disabled={!onToggle}
            onClick={() => onToggle?.(r)}
          >
            {r.custom ? <img className="emoji" src={emojiUrl(r.custom)} alt={r.emoji} /> : <span>{r.emoji}</span>}
            <span className="tally">{r.who.length}</span>
          </button>
        );
      })}
    </div>
  );
}

/// The message a reply answers, in one line; selecting it shows that
/// message.
export function RepliedTo({
  replied,
  names,
  as,
}: {
  replied: { message: { id: number; sender: string; commandFor?: string | null }; text: string } | null;
  names: (identity: string) => string;
  /// The name it shows under, where not its sender's (a webhook's post).
  as?: string;
}) {
  const text = replied?.text ?? "";
  const snippet = useMemo(() => plain(text.slice(0, 1000)).slice(0, 120), [text]);
  if (!replied) return <div className="replied muted">Replying to a message that isn't loaded</div>;
  return (
    <button
      type="button"
      className="replied"
      onClick={() =>
        document.getElementById(`message-${replied.message.id}`)?.scrollIntoView({ block: "center", behavior: "smooth" })
      }
    >
      <strong>{as ?? names(replied.message.sender)}</strong>{" "}
      <span className="muted">{snippet || (replied.message.commandFor ? "a command" : "a file")}</span>
    </button>
  );
}

/// Link previews its sender's device made: nothing here is fetched.
export function Previews({ previews }: { previews: LinkPreview[] }) {
  return (
    <>
      {previews.map((p, i) => (
        <a key={i} className="link-preview" href={p.url} target="_blank" rel="noopener noreferrer">
          {p.image && <img src={emojiUrl({ type: p.imageType, image: p.image })} alt="" />}
          <span>
            {p.site && <small className="muted">{p.site}</small>}
            {p.title && <strong>{p.title}</strong>}
            {p.description && <small>{p.description}</small>}
          </span>
        </a>
      ))}
    </>
  );
}

/// Settings: this device's custom emoji, to add and remove.
export function CustomEmojiSettings() {
  const custom = useEmojiLibrary();
  const [name, setName] = useState("");
  const [file, setFile] = useState<File | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const picker = useRef<HTMLInputElement>(null);

  async function add(event: FormEvent) {
    event.preventDefault();
    if (!validName(name)) {
      setProblem("A name is 2 to 32 letters, digits or underscores.");
      return;
    }
    if (!file) {
      setProblem("Choose an image.");
      return;
    }
    setBusy(true);
    setProblem(null);
    try {
      keep({ name, ...(await shrink(file)) });
      setName("");
      setFile(null);
      if (picker.current) picker.current.value = "";
    } catch (e) {
      setProblem(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <h3 className="dialog-section">Custom emoji</h3>
      <p className="fine">
        Write <code>:name:</code> to use one. It travels inside each message that uses it, encrypted, so everyone sees it.
      </p>
      {custom.length > 0 && (
        <ul className="emoji-list" aria-label="Your custom emoji">
          {custom.map((e) => (
            <li key={e.name}>
              <img className="emoji" src={emojiUrl(e)} alt="" />
              <code>:{e.name}:</code>
              <button
                type="button"
                className="icon-button small"
                aria-label={`Remove :${e.name}:`}
                title="Remove"
                onClick={() => forget(e.name)}
              >
                <CloseIcon size={16} />
              </button>
            </li>
          ))}
        </ul>
      )}
      <form className="stack emoji-add" onSubmit={(e) => void add(e)}>
        <div className="field-row">
          <label>
            <span>Emoji name</span>
            <input
              value={name}
              onChange={(e) => setName(e.target.value.replace(/[^A-Za-z0-9_]/g, ""))}
              placeholder="party_parrot"
              maxLength={32}
            />
          </label>
          <label className="button-like">
            <span>{file ? file.name : "Image…"}</span>
            <input
              ref={picker}
              type="file"
              accept="image/png,image/jpeg,image/gif,image/webp"
              className="visually-hidden"
              aria-label="Emoji image"
              onChange={(e) => setFile(e.target.files?.[0] ?? null)}
            />
          </label>
        </div>
        <div className="actions">
          <button type="submit" disabled={busy}>
            Add emoji
          </button>
        </div>
      </form>
      {problem && (
        <p className="error" role="alert">
          {problem}
        </p>
      )}
    </>
  );
}
