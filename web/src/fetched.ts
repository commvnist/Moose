// The parts of the app that are fetched when they are first needed.

import { loadFailed } from "./offline";

/// Said where one that is needed didn't come.
export const NOT_FETCHED = "Part of the app didn't load. Check your connection, then try again.";

/// Fetches the part that `load`, an `import()`, asks for: once, and again at
/// the next call where it failed. Chromium answers for a script that failed
/// with the same failure for as long as the page lives, so it is asked for
/// under another address then.
export function fetched<T>(load: () => Promise<T>): () => Promise<T> {
  let part: Promise<T> | null = null;
  let failedAt: string | null = null;
  return () => {
    part ??= (failedAt ? (import(/* @vite-ignore */ `${failedAt}?${Date.now()}`) as Promise<T>) : load()).catch((e: unknown) => {
      part = null;
      failedAt ??= /\bhttps?:[^\s?]+/.exec(String(e))?.[0] ?? null;
      loadFailed();
      throw e;
    });
    return part;
  };
}

/// How long someone who pressed something waits for a part. One that comes
/// later is there for the next press.
const WAIT_MS = 10_000;

/// `part`, or `NOT_FETCHED` where it failed or takes too long.
export function needed<T>(part: Promise<T>): Promise<T> {
  return new Promise((done, failed) => {
    const no = () => failed(new Error(NOT_FETCHED));
    const timer = setTimeout(no, WAIT_MS);
    part.then(done, no).finally(() => clearTimeout(timer));
  });
}
