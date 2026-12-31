// The parts of a message beyond its text and files: the emoji picker,
// reactions, the message replied to, link previews, and this device's
// custom emoji.

import {
  Fragment,
  useMemo,
  useState,
  useSyncExternalStore,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { linkHost, visible, webLink } from "./shared/clean";
import { DISAPPEARED } from "./Disappearing";
import { useFolded } from "./foldText";
import { parse, plain, type Inline } from "./shared/markdown";
import type { CustomEmoji, LinkPreview } from "./shared/protocol";
import type { Reacted } from "./shared/rich";
import { emojiUrl, forget, keep, library, previewUrl, shrink, validName } from "./emoji";
import { CloseIcon } from "./icons/index";
import { MentionsIn } from "./mentions";
import { Add } from "./ui/Add";
import { FormEnd } from "./ui/FormEnd";
import { Notice, say } from "./ui/Notice";

let kept = library();
const subscribe = (changed: () => void) => {
  const on = () => {
    kept = library();
    changed();
  };
  window.addEventListener("moose-emoji", on);
  window.addEventListener("storage", on);
  return () => {
    window.removeEventListener("moose-emoji", on);
    window.removeEventListener("storage", on);
  };
};

/// No mentions to show.
const NO_MENTIONS = new Map<string, string>();

/// `text` formatted (markdown.ts), its custom emoji drawn and its mentions
/// shown by name (web/src/mentions.tsx `mentionsShown`). A long one is folded:
/// `message` is what it is remembered by, and `onTurn` hears that more of it
/// is about to show, or less. `after` follows its last line.
export function Markdown({
  text,
  emoji,
  mentions = NO_MENTIONS,
  message,
  onTurn,
  after,
}: {
  text: string;
  emoji: Map<string, string>;
  mentions?: Map<string, string>;
  message: string;
  onTurn?: (more: boolean) => void;
  after?: ReactNode;
}) {
  const all = useMemo(() => parse(text), [text]);
  const { blocks, more, turn } = useFolded(message, all);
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
            return <p key={i} dir="auto">{lines(b.lines)}</p>;
          case "quote":
            return <blockquote key={i} dir="auto">{lines(b.lines)}</blockquote>;
          case "pre":
            return (
              <pre key={i} className="code-block" tabIndex={-1} aria-label="Code" dir="ltr">
                <code>{b.text}</code>
              </pre>
            );
          case "h": {
            const Tag = (["h3", "h4", "h5"] as const)[b.level - 1];
            return (
              <Tag key={i} className="message-heading" dir="auto">
                {inline(b.c, emoji, mentions)}
              </Tag>
            );
          }
          case "ul":
            return (
              <ul key={i} dir="auto">
                {b.items.map((item, j) => (
                  <li key={j}>{inline(item, emoji, mentions)}</li>
                ))}
              </ul>
            );
          case "ol":
            return (
              <ol key={i} start={b.start} dir="auto">
                {b.items.map((item, j) => (
                  <li key={j}>{inline(item, emoji, mentions)}</li>
                ))}
              </ol>
            );
        }
      })}
      {after}
      {turn && (
        <button
          type="button"
          tabIndex={-1}
          className="link show-more"
          aria-expanded={!more}
          onClick={() => {
            onTurn?.(more);
            turn();
          }}
        >
          {more ? "Show more" : "Show less"}
        </button>
      )}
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
          <a key={i} tabIndex={-1} dir="ltr" href={n.href} target="_blank" rel="noopener noreferrer">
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
      tabIndex={-1}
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

/// The image addresses of `emoji`, by name; one that isn't painted isn't
/// there, and stays as written.
export function emojiMap(emoji: CustomEmoji[]): Map<string, string> {
  return new Map(
    emoji.flatMap((e) => {
      const url = emojiUrl(e);
      return url ? [[e.name, url] as const] : [];
    }),
  );
}

/// Kinds of reactions shown under a message at first, and at each press more:
/// one person can leave thousands.
const KINDS = 20;
const MORE_KINDS = 100;

/// A custom emoji as its picture, or by name where that isn't painted.
function EmojiPicture({ of, name }: { of: CustomEmoji; name: string }) {
  const url = useMemo(() => emojiUrl(of), [of.image]);
  return url ? <img className="emoji" src={url} alt={name} /> : <span>{name}</span>;
}

/// The reactions under a message; selecting one adds or takes back this
/// member's own.
export function Reactions({
  reactions,
  names,
  onToggle,
}: {
  reactions: Reacted[];
  /// Who reacted with each, as one text.
  names: string[];
  onToggle?: (r: Reacted) => void;
}) {
  const [most, setMost] = useState(KINDS);
  if (reactions.length === 0) return null;
  // One's own is always there, to take back.
  const shown = reactions.map((r, i) => ({ r, i })).filter(({ r, i }) => i < most || r.mine);
  const rest = reactions.length - shown.length;
  return (
    <div className="reactions">
      {shown.map(({ r, i }) => {
        const who = names[i] ?? "";
        return (
          <button
            key={r.key}
            type="button"
            tabIndex={-1}
            className={r.mine ? "reaction mine" : "reaction"}
            aria-pressed={r.mine}
            aria-label={`${r.emoji}, ${r.who.length} ${r.who.length === 1 ? "reaction" : "reactions"} from ${who}`}
            title={who}
            disabled={!onToggle}
            onClick={() => onToggle?.(r)}
          >
            {r.custom ? <EmojiPicture of={r.custom} name={r.emoji} /> : <span>{r.emoji}</span>}
            <span className="tally">{r.who.length}</span>
          </button>
        );
      })}
      {rest > 0 && (
        <button type="button" tabIndex={-1} className="reaction" aria-label={`${rest} more kinds of reactions`} title="Show more" onClick={() => setMost(most + MORE_KINDS)}>
          +{rest}
        </button>
      )}
    </div>
  );
}

/// The message a reply answers, in one line; selecting it shows that
/// message.
export function RepliedTo({
  replied,
  name,
  onGo,
}: {
  replied: { message: { id: number; commandFor?: string | null }; text: string } | "deleted" | "disappeared" | null;
  /// Who it shows under.
  name: string;
  onGo: (id: number) => void;
}) {
  const text = replied && typeof replied === "object" ? replied.text : "";
  const snippet = useMemo(() => {
    const words = plain(text.slice(0, 1000));
    return words.length > 120 || text.length > 1000 ? `${words.slice(0, 120).trimEnd()}…` : words;
  }, [text]);
  if (replied === "disappeared") return <div className="replied muted">{DISAPPEARED}</div>;
  if (replied === "deleted") return <div className="replied muted">Message deleted</div>;
  if (!replied) return <div className="replied muted">Replying to a message that isn't loaded</div>;
  return (
    <button type="button" tabIndex={-1} className="replied" onClick={() => onGo(replied.message.id)}>
      <span dir="auto">{name}</span>{" "}
      <span className="muted" dir="auto">
        {snippet || (replied.message.commandFor ? "a command" : "a file")}
      </span>
    </button>
  );
}

function PreviewPicture({ image }: { image: string }) {
  const url = useMemo(() => previewUrl(image), [image]);
  return url && <img src={url} alt="" />;
}

/// Link previews its sender's device made: nothing here is fetched.
export function Previews({ previews }: { previews: LinkPreview[] }) {
  return (
    <>
      {previews.map((p, i) => (
        <a key={i} tabIndex={-1} className="link-preview" href={webLink(p.url)?.href} target="_blank" rel="noopener noreferrer">
          {p.image && <PreviewPicture image={p.image} />}
          <span>
            {/* The site it opens, not the one its sender says it is. */}
            <small className="muted">{linkHost(p.url)}</small>
            {p.title && <strong dir="auto">{visible(p.title)}</strong>}
            {p.description && <small dir="auto">{visible(p.description)}</small>}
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

  async function add(event: FormEvent, close: () => void) {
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
      close();
    } catch (e) {
      setProblem(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <p className="fine">
        Write <code>:name:</code> to use one. It travels inside each message that uses it, encrypted, so everyone sees it. Kept on this device.
      </p>
      {custom.length > 0 && (
        <ul className="emoji-list" aria-label="Your custom emoji">
          {custom.map((e) => (
            <li key={e.name}>
              <img className="emoji" src={emojiUrl(e) ?? undefined} alt="" />
              <code>:{e.name}:</code>
              <button
                type="button"
                className="icon-button small"
                aria-label={`Remove :${e.name}:`}
                title="Remove"
                onClick={() => {
                  try {
                    forget(e.name);
                  } catch (failed) {
                    say((failed as Error).message);
                  }
                }}
              >
                <CloseIcon size={16} />
              </button>
            </li>
          ))}
        </ul>
      )}
      <Add what="Add emoji…" empty={custom.length === 0 && "None yet."}>
        {(close) => (
          <form className="stack emoji-add" onSubmit={(e) => void add(e, close)}>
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
                  type="file"
                  accept="image/png,image/jpeg,image/gif,image/webp"
                  className="visually-hidden"
                  aria-label="Emoji image"
                  onChange={(e) => setFile(e.target.files?.[0] ?? null)}
                />
              </label>
            </div>
            {problem && <Notice kind="error">{problem}</Notice>}
            <FormEnd
              action="Add emoji"
              busy={busy && "Adding…"}
              onCancel={() => {
                setProblem(null);
                close();
              }}
            />
          </form>
        )}
      </Add>
    </>
  );
}
