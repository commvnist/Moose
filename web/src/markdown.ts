// Message text as formatted: a small Markdown dialect, parsed to a tree
// that the app renders as React elements (MessageParts.tsx `Markdown`),
// so no text a sender writes is ever parsed as HTML.
//
// Blocks: ``` code blocks, "> " quotes, "# " to "### " headings, "- " or
// "* " and "1. " list items; other lines are paragraphs. Inline: `code`,
// **bold**, __underline__, *italic* or _italic_, ~~strike~~, ||spoiler||,
// http(s) links, and `:name:` for a custom emoji the message carries. A
// backslash shows the character after it as written. Links show where
// they lead (clean.ts): "[text](url)" stays as written, so no text can
// hide a link.

import { webLink } from "./clean";

export type Inline =
  | string
  | { t: "code"; text: string }
  | { t: "strong" | "u" | "s" | "em" | "spoiler"; c: Inline[] }
  | { t: "link"; href: string; text: string }
  | { t: "emoji"; name: string };

export type Block =
  | { t: "p"; lines: Inline[][] }
  | { t: "quote"; lines: Inline[][] }
  | { t: "pre"; text: string }
  | { t: "h"; level: 1 | 2 | 3; c: Inline[] }
  | { t: "ul"; items: Inline[][] }
  | { t: "ol"; start: number; items: Inline[][] };

/// How deep marks may nest; deeper text is kept as written.
const MAX_DEPTH = 6;

const INLINE = new RegExp(
  [
    /(`+)([^`][\s\S]*?)\1(?!`)/u.source, // 1, 2: code
    /\*\*(?=\S)([\s\S]*?\S)\*\*/u.source, // 3: bold
    /__(?=\S)([\s\S]*?\S)__/u.source, // 4: underline
    /~~(?=\S)([\s\S]*?\S)~~/u.source, // 5: strike
    /\|\|(?=\S)([\s\S]*?\S)\|\|/u.source, // 6: spoiler
    /\*(?=[^\s*])([\s\S]*?[^\s*])\*/u.source, // 7: italic
    /(?<![\p{L}\p{N}_])_(?=[^\s_])([\s\S]*?[^\s_])_(?![\p{L}\p{N}_])/u.source, // 8: italic
    /(https?:\/\/[^\s<>]*[^\s<>.,:;"'!?)\]}])/u.source, // 9: link
    /:([A-Za-z0-9_]{2,32}):/u.source, // 10: custom emoji
    /\\([\\`*_~|:#>\-[\]()])/u.source, // 11: escaped character
  ].join("|"),
  "u",
);

const EMOJI = /:([A-Za-z0-9_]{2,32}):/g;

/// The longest text formatted: the composer's limit. Parsing takes time
/// that grows faster than the text, so a longer one, which only a
/// modified app sends, is shown as written.
export const MAX_FORMATTED = 4000;

/// Whether `text` is nothing but custom emoji `known` holds, and spaces
/// (at most 27), so they are shown large.
export function onlyEmoji(text: string, known: Map<string, string>): boolean {
  const names = [...text.matchAll(EMOJI)];
  const count = names.length + (text.match(UNICODE)?.length ?? 0);
  if (count === 0 || count > 27) return false;
  return text.replace(EMOJI, "").replace(UNICODE, "").trim() === "" && names.every((n) => known.has(n[1]));
}

/// One emoji as drawn: a flag, or a picture with its skin tone and those
/// joined to it. Signs that are text unless asked otherwise (©, 1) count
/// only where they ask.
const UNICODE =
  /\p{Regional_Indicator}{2}|(?:\p{Emoji_Presentation}\ufe0f?|\p{Extended_Pictographic}\ufe0f)[\u{1f3fb}-\u{1f3ff}\u{e0020}-\u{e007f}]*(?:\u200d\p{Extended_Pictographic}\ufe0f?[\u{1f3fb}-\u{1f3ff}]?)*|\p{Emoji_Modifier_Base}[\u{1f3fb}-\u{1f3ff}]/gu;

export function parse(written: string): Block[] {
  // Characters that turn all text after them around would turn links too.
  const text = written.replace(/[\u202D\u202E]/g, "");
  if (text.length > MAX_FORMATTED) return [{ t: "p", lines: text.split("\n").map((l) => [l]) }];
  const lines = text.split("\n");
  const out: Block[] = [];
  let paragraph: string[] = [];
  const flush = () => {
    if (paragraph.length > 0) out.push({ t: "p", lines: paragraph.map((l) => inline(l, 0)) });
    paragraph = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^```[\w+-]{0,20}\s*$/.test(line)) {
      const end = lines.findIndex((l, j) => j > i && l.trimEnd() === "```");
      if (end > i) {
        flush();
        out.push({ t: "pre", text: lines.slice(i + 1, end).join("\n") });
        i = end;
        continue;
      }
    }
    if (/^> ?/.test(line)) {
      flush();
      const quoted: string[] = [];
      while (i < lines.length && /^> ?/.test(lines[i])) quoted.push(lines[i++].replace(/^> ?/, ""));
      i--;
      out.push({ t: "quote", lines: quoted.map((q) => inline(q, 0)) });
      continue;
    }
    const heading = /^(#{1,3}) (.+)$/.exec(line);
    if (heading) {
      flush();
      out.push({ t: "h", level: heading[1].length as 1 | 2 | 3, c: inline(heading[2], 0) });
      continue;
    }
    const item = /^(?:[-*]|(\d{1,9})\.) (.+)$/.exec(line);
    if (item) {
      flush();
      const ordered = item[1] !== undefined;
      const same = ordered ? /^\d{1,9}\. (.+)$/ : /^[-*] (.+)$/;
      const items: Inline[][] = [];
      while (i < lines.length && same.test(lines[i])) items.push(inline(same.exec(lines[i++])![1], 0));
      i--;
      out.push(ordered ? { t: "ol", start: Number(item[1]), items } : { t: "ul", items });
      continue;
    }
    paragraph.push(line);
  }
  flush();
  return out;
}

function inline(text: string, depth: number): Inline[] {
  const out: Inline[] = [];
  let rest = text;
  while (rest) {
    const m = depth < MAX_DEPTH ? INLINE.exec(rest) : null;
    if (!m) {
      out.push(rest);
      break;
    }
    if (m.index > 0) out.push(rest.slice(0, m.index));
    const inner = (s: string) => inline(s, depth + 1);
    if (m[2] !== undefined) out.push({ t: "code", text: m[2] });
    else if (m[3] !== undefined) out.push({ t: "strong", c: inner(m[3]) });
    else if (m[4] !== undefined) out.push({ t: "u", c: inner(m[4]) });
    else if (m[5] !== undefined) out.push({ t: "s", c: inner(m[5]) });
    else if (m[6] !== undefined) out.push({ t: "spoiler", c: inner(m[6]) });
    else if (m[7] !== undefined) out.push({ t: "em", c: inner(m[7]) });
    else if (m[8] !== undefined) out.push({ t: "em", c: inner(m[8]) });
    else if (m[9] !== undefined) out.push(link(m[9]));
    else if (m[10] !== undefined) out.push({ t: "emoji", name: m[10] });
    else out.push(m[11]);
    rest = rest.slice(m.index + m[0].length);
  }
  return out;
}

/// A web address as a link showing the site it opens; anything else as
/// text.
function link(text: string): Inline {
  const to = webLink(text);
  return to ? { t: "link", ...to } : text;
}

/// `text` as it reads with its marks taken away, on one line: for a
/// reply's quote of the message it answers, or search. Where it is shown
/// beyond the conversation (a notification), `hide` puts "(spoiler)" in
/// place of each spoiler.
export function plain(text: string, hide = false): string {
  const flat = (nodes: Inline[]): string =>
    nodes
      .map((n) => {
        if (typeof n === "string") return n;
        if (n.t === "code") return n.text;
        if (n.t === "link") return n.text;
        if (n.t === "emoji") return `:${n.name}:`;
        if (n.t === "spoiler" && hide) return "(spoiler)";
        return flat(n.c);
      })
      .join("");
  return parse(text)
    .map((b) => {
      switch (b.t) {
        case "p":
        case "quote":
          return b.lines.map(flat).join(" ");
        case "pre":
          return b.text;
        case "h":
          return flat(b.c);
        case "ul":
        case "ol":
          return b.items.map(flat).join(" ");
      }
    })
    .join(" ")
    .replace(/\s+/g, " ")
    .trim();
}
