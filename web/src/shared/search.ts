// How text is split into the words message search matches, shared by the
// worker that keeps the search index and the page that marks matches.
//
// A word is a segment `Intl.Segmenter` takes to be word-like, folded so
// that letter case and accents don't matter. A search's words must each
// begin some word of a message for the message to match.

/// The longest word kept: a longer one keeps its first this many
/// characters, so a pasted blob of text can't swell the index.
const WORD_MAX = 48;
/// The longest search, in characters; the rest is ignored.
export const QUERY_MAX = 200;

const segmenter = new Intl.Segmenter(undefined, { granularity: "word" });

/// `word` without letter case or accents: "Éclair" and "eclair" fold alike.
export function fold(word: string): string {
  return word.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase().slice(0, WORD_MAX);
}

/// `text` cut into its segments, each word-like one with its folded form.
export function segments(text: string): { text: string; word: string | null }[] {
  return [...segmenter.segment(text)].map((s) => ({
    text: s.segment,
    word: s.isWordLike ? fold(s.segment) : null,
  }));
}

/// How much of a match is shown, before the word found and in all, and how
/// much is cut into words to find it: a match can be as long as a message
/// gets, and hundreds are listed.
const BEFORE = 80;
const SHOWN = 500;
const LOOKED_AT = 8000;

/// About where in `text` a word begins with one of `terms`; its start where
/// that can't be told without cutting all of it into words.
function near(text: string, terms: string[]): number {
  const low = text.toLowerCase();
  let first = Infinity;
  for (const t of terms) {
    let at = low.indexOf(t);
    while (at > 0 && /[\p{L}\p{N}]/u.test(low[at - 1])) at = low.indexOf(t, at + t.length);
    if (at >= 0) first = Math.min(first, at);
  }
  // Small letters can be longer, so this may be past the end.
  return first < Infinity && first > LOOKED_AT / 2 ? Math.min(first - LOOKED_AT / 4, text.length - LOOKED_AT) : 0;
}

/// The part of `text` around the first word that one of `terms` begins, in
/// segments, each `marked` where one does; its beginning where none is found.
export function excerpt(text: string, terms: string[]): { text: string; marked: boolean }[] {
  const start = text.length > LOOKED_AT ? near(text, terms.filter(Boolean)) : 0;
  const all = segments(text.slice(start, start + LOOKED_AT)).map((s) => ({ text: s.text, marked: s.word !== null && terms.some((t) => s.word!.startsWith(t)) }));
  const first = Math.max(0, all.findIndex((s) => s.marked));
  let from = first;
  for (let before = 0; from > 0 && before < BEFORE; from--) before += all[from - 1].text.length;
  // From the start, where that is as near.
  if (all.slice(0, from).reduce((sum, s) => sum + s.text.length, 0) < BEFORE) from = 0;
  const out = start + from > 0 ? [{ text: "…", marked: false }] : [];
  let left = SHOWN;
  let to = from;
  // A word without end is cut as well.
  for (; to < all.length && left > 0; left -= all[to++].text.length) out.push({ ...all[to], text: all[to].text.slice(0, left) });
  if (left < 0 || to < all.length || start + LOOKED_AT < text.length) out.push({ text: "…", marked: false });
  return out;
}

/// The distinct folded words of `text`.
export function words(text: string): string[] {
  const found = new Set<string>();
  for (const s of segments(text)) if (s.word) found.add(s.word);
  return [...found];
}

/// The words of a search, at most `QUERY_MAX` characters of it.
export function terms(query: string): string[] {
  return words(query.slice(0, QUERY_MAX));
}

/// Whether every one of `terms` begins one of `words`.
export function matches(terms: string[], words: Iterable<string>): boolean {
  const list = [...words];
  return terms.every((t) => list.some((w) => w.startsWith(t)));
}
