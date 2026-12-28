// Texts made to take long: the same signs over and over, in runs that grow,
// opened and never closed, nested and mixed. The same each time.

/// What the page and the worker look for in a text, and what is next to it.
const PARTS = [
  ..."`*_~|:\\>#-@.!)/ \n\t",
  ..."`` ``` ** __ ~~ || a` `a **a a** __a a__ ~~a ||a *a a* _a a_ :a :ab: http:// https://a http://! http://a.b/) \\` ```\n ```a\n".split(" "),
  ..."<@ <@& <@&1 <@&1> @here @everyone @herea".split(" "),
  "> ", "- a\n", "1. a\n", "# a\n", " _a", "a_ ", "<@" + "a".repeat(63), "<@" + "a".repeat(64) + ">",
  "e\u0301", "\u0301", "\u200d", "\u0301\u200d", "👩\u200d", "👩\u200d👩", "\u{1f1e6}", "👍", "❤\ufe0f", "\ufe0f", "\u202e", "ı", "क्\u200d", "각", "\u1100\u1161", "\ud83d",
];

/// A number from 0 to 1, the next each time.
export function chance(seed: number): () => number {
  let x = seed >>> 0;
  return () => {
    x = (x + 0x6d2b79f5) >>> 0;
    let t = Math.imul(x ^ (x >>> 15), x | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
  };
}

/// `length` characters of some of `parts`, mixed.
export function mixed(next: () => number, length: number, parts = PARTS): string {
  const few = Array.from({ length: 1 + Math.floor(next() * 6) }, () => parts[Math.floor(next() * parts.length)]);
  let out = "";
  while (out.length < length) out += few[Math.floor(next() * few.length)].repeat(next() < 0.2 ? 1 + Math.floor(next() * 40) : 1);
  return out.slice(0, length);
}

/// Each kind of text that a careless pattern takes long over, `length`
/// characters of it.
export function* nasty(length: number): Generator<[name: string, text: string]> {
  const filled = (make: (i: number) => string) => {
    let out = "";
    for (let i = 1; out.length < length; i++) out += make(i);
    return out.slice(0, length);
  };
  for (const part of PARTS) {
    const name = JSON.stringify(part.length > 8 ? `${part.slice(0, 8)}…` : part);
    yield [`${name} again and again`, filled(() => part)];
    yield [`${name} once, then letters`, (part + "a".repeat(length)).slice(0, length)];
    yield [`${name} in runs that grow`, filled((i) => part.repeat(i) + "a")];
    yield [`${name} in runs that shrink`, filled((i) => part.repeat(Math.max(1, Math.ceil(Math.sqrt(length)) - i)) + " ")];
    const half = Math.floor(length / 2 / part.length);
    yield [`${name} in a run and one a little shorter`, `${part.repeat(half)}a${part.repeat(half - 1)}`];
    yield [`${name} in a run and one half as long`, `${part.repeat(Math.floor((half * 4) / 3))}a${part.repeat(Math.floor((half * 2) / 3))}`];
    yield [`${name} in a run, one half as long, and letters`, `${part.repeat(Math.floor(half * 0.8))}a${part.repeat(Math.floor(half * 0.4))}`.padEnd(length, "a")];
    yield [`${name} in three runs, each a little shorter`, [0, 1, 2].map((i) => part.repeat(Math.floor((half * 2) / 3) - i)).join("a")];
    yield [`${name} between words`, filled(() => `a${part}a `)];
  }
  const next = chance(length);
  for (let i = 0; i < 60; i++) yield [`mixed ${i}`, mixed(next, length)];
}
