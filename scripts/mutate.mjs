// Texts made by changing others at random, for the tests of what reads a
// stranger's text (web/tests/fuzz.spec.ts, desktop/tests/preview.test.js).
// The same seed makes the same texts: a test that fails names its seed, and
// MOOSE_FUZZ_SEED runs it with that one again.

/// Numbers that follow from `seed` (mulberry32).
export function numbers(/** @type {number} */ seed) {
  let state = seed >>> 0;
  return (/** @type {number} */ below) => {
    state = (state + 0x6d2b79f5) >>> 0;
    let n = Math.imul(state ^ (state >>> 15), state | 1);
    n ^= n + Math.imul(n ^ (n >>> 7), n | 61);
    return ((n ^ (n >>> 14)) >>> 0) % below;
  };
}

const ODD = [
  "", " ", "\n", "\t", "\0", "\\", "/", "\"", "'", "<", ">", "&", "=", ":", "@", "#", "%00", "%", ".", "[", "]",
  "\u200b", "\u200d", "\u202e", "\u0301", "\ufe0f", "\u3164", "\ufeff", "\u2028", "\u00df", "\u0130",
  "\u043e", "\u6f22", "\u{1f469}", "\u{1f1e9}", "0", "-1", "65536", "999999999999",
];

/// One of `texts` changed in one to eight places, `most` characters at most.
/** @returns {string} */
export function mutated(/** @type {(below: number) => number} */ next, /** @type {readonly string[]} */ texts, /** @type {number} */ most) {
  let text = texts[next(texts.length)];
  for (let changes = 1 + next(8); changes > 0; changes--) {
    const at = next(text.length + 1);
    const end = Math.min(text.length, at + 1 + next(next(4) === 0 ? 200 : 8));
    const [before, part, after] = [text.slice(0, at), text.slice(at, end), text.slice(end)];
    const other = texts[next(texts.length)];
    const from = next(other.length + 1);
    switch (next(6)) {
      case 0:
        text = before + after;
        break;
      case 1:
        text = before + ODD[next(ODD.length)] + part + after;
        break;
      case 2:
        text = before + ODD[next(ODD.length)] + after;
        break;
      case 3:
        text = before + String.fromCodePoint(next(4) === 0 ? next(0x110000) : next(0x3000)) + after;
        break;
      case 4:
        text = before + other.slice(from, from + 1 + next(60)) + part + after;
        break;
      default:
        // What is slow is slow for many of the same.
        text = before + (part || " ").repeat(1 + next(next(3) === 0 ? most : 20)).slice(0, most) + after;
    }
    text = text.slice(0, most);
  }
  // It came as UTF-8, which holds no half of a character.
  return text.replace(/\p{Surrogate}/gu, "\ufffd");
}

/// Hands `check` 2,000 texts, and says which seed they came from where one
/// fails, except in CI.
export function fuzz(/** @type {(next: (below: number) => number) => void} */ check) {
  const seed = Number(process.env.MOOSE_FUZZ_SEED) || 1 + Math.floor(Math.random() * 0xffffffff);
  const next = numbers(seed);
  for (let n = 0; n < 2000; n++) {
    try {
      check(next);
    } catch (error) {
      // Where others read the output, it doesn't say how to do it again.
      if (process.env.CI) throw new Error("a changed text fails: run this test on your own machine");
      const what = error instanceof Error ? error.message : error;
      throw new Error(`text ${n} of MOOSE_FUZZ_SEED=${seed} fails: ${what}`);
    }
  }
}

/// How long `run` takes at best, in milliseconds: a second and a third try
/// tell a slow text from a busy machine.
export function quickest(/** @type {(attempt: number) => void} */ run, /** @type {number} */ most) {
  let best = Infinity;
  for (let attempt = 0; attempt < 3 && best >= most; attempt++) {
    const started = performance.now();
    run(attempt);
    best = Math.min(best, performance.now() - started);
  }
  return best;
}
