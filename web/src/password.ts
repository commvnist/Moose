import { fetched, needed } from "./fetched";

/// The fewest characters (Unicode code points) a new password may have.
/// The password guards the account's keys against its own server, which
/// can guess at it offline, so it must be long (OWASP ASVS 5.0 6.2.1).
export const MIN_PASSWORD = 12;

let common: Promise<Set<string>> | null = null;

/// The list as it was read, for the worker that is handed it (given.ts).
const commonText = fetched(() => import("./passwords/common.txt?raw"));
export const readCommon = () => commonText().then((m) => m.default);

const listOf = (text: string) => new Set(text.split(/\r?\n/).filter(Boolean));

/// Has this worker use `text`, which it was handed.
export function giveCommon(text: Promise<string>) {
  common = text.then(listOf);
  // Said where it is used.
  common.catch(() => {});
}

/// The 10,000 most common passwords (src/passwords/README.md), loaded once,
/// when first needed.
function commonPasswords(): Promise<Set<string>> {
  common ??= readCommon().then(listOf, (e: unknown) => {
    // The next time tries again.
    common = null;
    throw e;
  });
  return needed(common);
}

function letters(text: string): string {
  return text.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");
}

/// Why `password` can't be a new password, or null when it can. `names`
/// are the account's own names (what it signs in with, and what its person is called), which
/// someone guessing tries first. Passwords chosen before these rules
/// still unlock: only new ones are checked.
export async function passwordProblem(password: string, names: string[]): Promise<string | null> {
  const short = lengthProblem(password);
  if (short) return short;
  const lower = password.toLowerCase();
  const list = await commonPasswords();
  // A common password with digits or symbols added at the end is as easy
  // to guess as the common one. Each shorter stem is tried, since a common
  // password may itself end in digits ("1234567890" with "!!" added).
  let common = list.has(lower);
  for (let end = lower.length - 1; !common && end >= 4 && /[\d\W_]/u.test(lower[end]); end--) {
    common = list.has(lower.slice(0, end));
  }
  if (common) {
    return "That's one of the most common passwords. Choose one nobody would guess, such as a few unrelated words.";
  }
  // A name of 4 letters or more counts anywhere in the password; a shorter
  // one only as a word of its own, since it is part of many words ("max"
  // in "maximum").
  const own = letters(password);
  const words = lower.split(/[^\p{L}]+/u);
  for (const name of names) {
    const n = letters(name);
    if (n.length >= 4 ? own.includes(n) : n.length === 3 && words.includes(n)) return "Don't use your name in your password.";
  }
  return null;
}

/// The length rule alone, which needs no list.
export function lengthProblem(password: string): string | null {
  const n = [...password].length;
  return n < MIN_PASSWORD ? `Use at least ${MIN_PASSWORD} characters (${MIN_PASSWORD - n} more).` : null;
}
