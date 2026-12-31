// A long message shows its beginning, and the rest when asked for: a text of
// tens of thousands of line breaks would push all others out of reach.

import { useMemo, useState } from "react";
import type { Block, Inline } from "./shared/markdown";

/// Lines shown at first, and how many there may be before any are held back:
/// nobody presses for two more.
const FIRST = 40;
const MOST = 60;
/// Each press shows so many times as many.
const TIMES = 10;
/// Letters taken to fill a line, and signs as wide as more of them: those of
/// East Asia, and a tab.
const WIDE = 80;
const DOUBLE = /[\u1100-\u115F\u2E80-\uA4CF\uAC00-\uD7A3\uF900-\uFAFF\uFE30-\uFE6F\uFF00-\uFF60]/g;
const widthOf = (text: string) => text.length + (text.match(DOUBLE)?.length ?? 0) + 7 * (text.match(/\t/g)?.length ?? 0);

function width(line: Inline[]): number {
  let sum = 0;
  for (const n of line) sum += typeof n === "string" ? widthOf(n) : "text" in n ? widthOf(n.text) : "c" in n ? width(n.c) : 2;
  return sum;
}
const height = (line: Inline[]) => Math.max(1, Math.ceil(width(line) / WIDE));

/// The first `most` lines of `blocks`, or a little more: what is formatted is
/// never cut within a line, as a spoiler would lose its end. Null where all of
/// them are no more.
export function foldedTo(blocks: Block[], most: number): Block[] | null {
  let left = most;
  let cut = false;
  const taken = (lines: Inline[][]) => {
    const out: Inline[][] = [];
    for (const line of lines) {
      if (left <= 0) {
        cut = true;
        break;
      }
      const tall = height(line);
      const [only] = line;
      if (tall > left && line.length === 1 && typeof only === "string") {
        // Not between the two halves of one character.
        const end = Math.floor((only.length * left) / tall);
        out.push([only.slice(0, /[\uD800-\uDBFF]/.test(only[end - 1]) ? end - 1 : end)]);
        cut = true;
      } else out.push(line);
      left -= tall;
    }
    return out;
  };
  const out: Block[] = [];
  for (const b of blocks) {
    if (left <= 0) return out;
    if (b.t === "p" || b.t === "quote") out.push({ ...b, lines: taken(b.lines) });
    else if (b.t === "ul" || b.t === "ol") out.push({ ...b, items: taken(b.items) });
    else if (b.t === "h") {
      out.push(b);
      left -= height(b.c);
    } else {
      // A line of code is one, however long: it scrolls by itself.
      const lines = b.text.split("\n");
      cut ||= lines.length > left;
      out.push(lines.length > left ? { ...b, text: lines.slice(0, left).join("\n") } : b);
      left -= lines.length;
    }
  }
  return cut ? out : null;
}

/// How much of which messages was asked for: a row that was out of view shows
/// as it did.
const asked = new Map<string, number>();
const KEPT = 200;

/// What to show of the message `key`, and to show more of it, or less once
/// that is all; null where it isn't long.
export function useFolded(key: string, blocks: Block[]): { blocks: Block[]; more: boolean; turn: (() => void) | null } {
  const [, again] = useState(0);
  const lines = asked.get(key) ?? FIRST;
  const long = useMemo(() => foldedTo(blocks, MOST) !== null, [blocks]);
  const part = useMemo(() => (long ? foldedTo(blocks, lines) : null), [blocks, long, lines]);
  if (!long) return { blocks, more: false, turn: null };
  return {
    blocks: part ?? blocks,
    more: part !== null,
    turn: () => {
      asked.delete(key);
      if (part) asked.set(key, lines * TIMES);
      for (const old of asked.keys()) if (asked.size > KEPT) asked.delete(old);
      again((n) => n + 1);
    },
  };
}
