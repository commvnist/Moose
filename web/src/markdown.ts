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

/// What may begin a mark.
const BEGINS = /[`*_~|h:\\]/g;
const LINK = /https?:\/\/[^\s<>]+/uy;
/// What ends a sentence rather than an address.
const NOT_LAST = ".,:;\"'!?)]}";
const NAMED = /:([A-Za-z0-9_]{2,32}):/y;
const ESCAPED = /\\([\\`*_~|:#>\-[\]()])/y;
const SPACE = /\s/;
const LETTER = /[\p{L}\p{N}_]/u;

const EMOJI = /:([A-Za-z0-9_]{2,32}):/g;

/// The longest text formatted: the composer's limit. A longer one, which
/// only a modified app sends, is shown as written.
export const MAX_FORMATTED = 4000;

/// Whether `text` is nothing but custom emoji `known` holds, and spaces
/// (at most 27), so they are shown large.
export function onlyEmoji(text: string, known: Map<string, string>): boolean {
  // No 27 of them are as long.
  if (text.length > MAX_FORMATTED) return false;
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
  /// The first line from the next on that ends a code block.
  let end = -1;
  let paragraph: string[] = [];
  const flush = () => {
    if (paragraph.length > 0) out.push({ t: "p", lines: paragraph.map((l) => inline(l, 0)) });
    paragraph = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^```[\w+-]{0,20}\s*$/.test(line)) {
      if (end <= i) for (end = i + 1; end < lines.length && lines[end].trimEnd() !== "```"; ) end++;
      if (end < lines.length) {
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

/// Finds the first place from `from` on, which only ever grows, that `test`
/// takes, and keeps it: however often it is asked, the text is gone through
/// once. Infinity where there is none.
function finder(text: string, mark: string, test: (at: number) => boolean): (from: number) => number {
  let found = -1;
  return (from) => {
    if (found >= from) return found;
    for (found = text.indexOf(mark, from); found >= 0 && !test(found); ) found = text.indexOf(mark, found + 1);
    if (found < 0) found = Infinity;
    return found;
  };
}

/// Where each run of backticks in `text` begins, by its length.
function backticks(text: string): Map<number, number[]> {
  const runs = new Map<number, number[]>();
  for (const m of text.matchAll(/`+/g)) {
    const same = runs.get(m[0].length);
    if (same) same.push(m.index);
    else runs.set(m[0].length, [m.index]);
  }
  return runs;
}

/// The marks of one line. It goes forward through the text and never back, so
/// the time it takes grows with the text and no faster, whatever is written.
/// A pattern that looks for each mark's end anew can't promise that.
function inline(text: string, depth: number): Inline[] {
  if (!text) return [];
  if (depth >= MAX_DEPTH) return [text];
  const out: Inline[] = [];
  /// Up to here it is in `out`.
  let done = 0;
  const put = (at: number, length: number, node: Inline) => {
    if (at > done) out.push(text.slice(done, at));
    out.push(node);
    done = at + length;
  };
  const inner = (from: number, to: number) => inline(text.slice(from, to), depth + 1);
  const said = (at: number) => at < text.length && !SPACE.test(text[at]);
  const letterAt = (at: number) => LETTER.test(String.fromCodePoint(text.codePointAt(at) ?? 0));
  const letterBefore = (at: number) => at > done && LETTER.test(/[\uDC00-\uDFFF]/.test(text[at - 1]) ? text.slice(at - 2, at) : text[at - 1]);

  // Two of the same sign, around words.
  const twice = (mark: string) => finder(text, mark, (at) => said(at - 1));
  const pairs = { "*": ["strong", twice("**")], _: ["u", twice("__")], "~": ["s", twice("~~")], "|": ["spoiler", twice("||")] } as const;
  const star = finder(text, "*", (at) => said(at - 1) && text[at - 1] !== "*");
  const low = finder(text, "_", (at) => said(at - 1) && text[at - 1] !== "_" && !letterAt(at + 1));
  let runs: Map<number, number[]> | undefined;

  for (let at = 0; ; at = Math.max(done, at + 1)) {
    BEGINS.lastIndex = at;
    const found = BEGINS.exec(text);
    if (!found) break;
    at = found.index;
    const sign = found[0];
    if (sign === "`") {
      let length = 1;
      while (text[at + length] === "`") length++;
      // A run of as many, and no other, ends it.
      const same = (runs ??= backticks(text)).get(length) ?? [];
      while (same.length > 0 && same[0] <= at) same.shift();
      if (same.length > 0) put(at, same[0] + length - at, { t: "code", text: text.slice(at + length, same[0]) });
      else at += length - 1;
    } else if (sign === "h") {
      LINK.lastIndex = at;
      const m = LINK.exec(text);
      if (!m) continue;
      let length = m[0].length;
      while (NOT_LAST.includes(m[0][length - 1])) length--;
      if (length > m[0].indexOf("//") + 2) put(at, length, link(m[0].slice(0, length)));
    } else if (sign === ":" || sign === "\\") {
      const pattern = sign === ":" ? NAMED : ESCAPED;
      pattern.lastIndex = at;
      const m = pattern.exec(text);
      if (m) put(at, m[0].length, sign === ":" ? { t: "emoji", name: m[1] } : m[1]);
    } else {
      const [t, close] = pairs[sign as keyof typeof pairs];
      if (text[at + 1] === sign && said(at + 2)) {
        const to = close(at + 3);
        if (to < Infinity) {
          put(at, to + 2 - at, { t, c: inner(at + 2, to) });
          continue;
        }
      }
      if ((sign !== "*" && sign !== "_") || !said(at + 1) || text[at + 1] === sign || (sign === "_" && letterBefore(at))) continue;
      const to = (sign === "*" ? star : low)(at + 2);
      if (to < Infinity) put(at, to + 1 - at, { t: "em", c: inner(at + 1, to) });
    }
  }
  if (done < text.length) out.push(text.slice(done));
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
