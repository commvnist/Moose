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
