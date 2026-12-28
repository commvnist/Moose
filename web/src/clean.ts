// Names, links and file names as others chose them, made safe to show.
//
// Anyone can put characters into a name that nobody sees, or that turn the
// text around them, and letters that look like others. Nothing stored is
// refused for it (a log must replay the same everywhere): it is cleaned
// where it is read.

import type { View } from "./protocol";

/// The longest name of a person shown, and of anything else named.
const PERSON = 64;
const THING = 100;

// Joiners shape real words and emoji: kept after an emoji, and between
// letters of the scripts that use them.
const JOINER_AFTER = /[\p{Extended_Pictographic}\p{Emoji_Modifier}\uFE0F]|(?![\p{Script=Latin}\p{Script=Greek}\p{Script=Cyrillic}\p{Script=Inherited}])\p{L}|[\p{Mn}\p{Mc}]/u;
const UNSEEN = /[\p{Cc}\p{Cf}\p{Co}\p{Cn}\p{Default_Ignorable_Code_Point}\u2800]/u;

/// `text` on one line, without characters that are unseen, reverse the
/// text around them, or pile up marks over other lines.
export function visible(text: string): string {
  // What goes can leave a letter and its accent to become one, and then what
  // stood behind them has to go as well.
  for (let before = text; ; before = text) {
    text = cleanedOnce(before);
    if (text === before) return text;
  }
}

function cleanedOnce(text: string): string {
  let out = "";
  let last = "";
  for (const c of text.normalize("NFC").replace(/[\s\u2028\u2029]+/gu, " ")) {
    if (UNSEEN.test(c)) {
      const kept = (c === "\uFE0F" && /\p{Emoji}/u.test(last)) || ((c === "\u200D" || c === "\u200C") && JOINER_AFTER.test(last));
      if (!kept) continue;
    }
    out += c;
    last = c;
  }
  // Joiners between marks don't part them: they pile up all the same.
  return out.replace(/((?:\p{M}[\u200C\u200D]*){4})(?:\p{M}[\u200C\u200D]*)+/gu, "$1").replace(/ {2,}/g, " ").trim();
}

/// `text`, of at most so many letters.
export function cut(text: string, most: number): string {
  const all = [...text];
  return all.length > most ? `${all.slice(0, most - 1).join("").trimEnd()}…` : text;
}

/// A person's name as shown.
export function personName(name: string): string {
  return cut(visible(name), PERSON) || "No name";
}

/// The name of a community, channel, category or role as shown.
export function thingName(name: string): string {
  return cut(visible(name), THING) || "No name";
}

// Small letters of other scripts, and digits, that pass for a Latin one.
const LIKE = new Map(
  Object.entries({
    a: "аαɑ", b: "ьβ", c: "сϲ", d: "ԁ", e: "еєε", g: "ɡ", h: "һհ", i: "іιı1l|!ӏ", j: "јϳ", k: "кκ", m: "м", n: "пηո",
    o: "оοօσ0", p: "рρ", q: "ԛ", r: "гᴦ", s: "ѕꜱ$5", t: "тτ", u: "υսц", v: "ѵν", w: "ԝωш", x: "хχ", y: "уγүყ", z: "ᴢ",
  }).flatMap(([as, from]) => [...from].map((c) => [c, as] as const)),
);

// Capitals whose small letters look like another Latin one, or like none.
const LIKE_CAPITAL = new Map(
  Object.entries({ b: "ВΒ", h: "НΗ", m: "Μ", n: "Ν", y: "Υ", z: "Ζ" }).flatMap(([as, from]) =>
    [...from].map((c) => [c, as] as const),
  ),
);

const likeness = new Map<string, string[]>();

/// What a reader could take `name` for, without case, marks, spaces and
/// punctuation, each look-alike letter as one: two names that share any
/// look alike. Both as it is written and in small letters, as a capital
/// and its small letter can look like different ones.
export function looks(name: string): string[] {
  let found = likeness.get(name);
  if (found === undefined) {
    const letters = [...name.normalize("NFKD")];
    const as = (small: (c: string) => string) =>
      letters
        .map((c) => LIKE.get(small(c)) ?? small(c))
        .join("")
        .replace(/[^\p{L}\p{N}\p{Extended_Pictographic}$|!]+/gu, "")
        .replace(/rn/g, "m")
        .replace(/vv/g, "w") || name;
    found = [...new Set([as((c) => LIKE_CAPITAL.get(c) ?? c.toLowerCase()), as((c) => c.toLowerCase())])];
    // The names of the communities open now; started over, not weeded.
    if (likeness.size > 20_000) likeness.clear();
    likeness.set(name, found);
  }
  return found;
}

/// `view` with every name in it as shown, and its members marked whose
/// names another member's could be taken for.
export function cleaned(view: View): View {
  const c = view.community;
  if (!c) return view;
  c.name = thingName(c.name);
  for (const named of [...c.channels, ...c.categories, ...c.roles]) named.name = thingName(named.name);
  for (const channel of c.channels) channel.topic = visible(channel.topic);
  for (const hook of c.webhooks) hook.name = personName(hook.name);
  for (const ban of c.bans) if (ban.name) ban.name = personName(ban.name);
  const holders = new Map<string, number>();
  for (const m of c.members) {
    m.name = personName(m.name);
    if (m.nickname) m.nickname = visible(m.nickname);
    // Told apart by the mark of their key.
    if (m.unnamed && !m.nickname) continue;
    for (const look of looks(m.nickname || m.name)) holders.set(look, (holders.get(look) ?? 0) + 1);
  }
  for (const m of c.members) if ((m.nickname || !m.unnamed) && looks(m.nickname || m.name).some((look) => holders.get(look)! > 1)) m.alike = true;
  return view;
}

const SCRIPTS = ["Latin", "Cyrillic", "Greek", "Armenian", "Hebrew", "Arabic", "Thai", "Devanagari", "Georgian"].map(
  (s) => new RegExp(`\\p{Script=${s}}`, "u"),
);
const ARABIC = SCRIPTS[5];
// Written together in one word, so one script here.
const EAST = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}\u30FC]/u;
// The mark that makes a Japanese vowel long, where it follows none: a dash.
const DASH = /(?<![\p{Script=Hiragana}\p{Script=Katakana}\u30FC])\u30FC/u;

// Latin letters that a reader takes for another one, or doesn't see are others:
// dotless i, kra, l with a dot beside it, n after an apostrophe, long s, and t
// and h with a stroke.
const LATIN_LIKE = /[\u0131\u0138\u013F\u0140\u0149\u017F\u0166\u0167\u0126\u0127]/u;
// The letters of the languages of Europe, whose marks are seen at a glance.
const LATIN = /^[\x21-\x7e\u00DF-\u00F6\u00F8-\u017E\u0218-\u021B]*$/u;
// And letters that only pass where their language is at home, by the ending: a
// dot below is lost in a link's underline.
const AT_HOME: Record<string, RegExp> = {
  az: /[\u0131\u0259]/gu,
  mt: /\u0127/gu,
  tr: /\u0131/gu,
  vn: /[\u01A1\u01B0\u1EA0-\u1EF9]/gu,
};
// Letters of other scripts that pass for Latin ones, as Chromium takes them,
// beyond those that names are compared by.
const PASSING = [/^[ագզէլհյոսւօցկպ]+$/u, /^[იოყძხჽჿ]+$/u, /^[דוחיןסװײ]+$/u, /^[ทนบพรหเแ]+$/u];

/// Whether part of a host reads as what it is: letters of one script, and
/// not all of them passing for Latin ones, as browsers judge it. They also
/// know the names of the largest sites and what looks like them; this is
/// stricter with Latin letters instead.
function plainLabel(label: string, ending: string): boolean {
  if (/^[\x21-\x7e]*$/.test(label)) return true;
  if (/[^\p{L}\p{M}\p{N}-]/u.test(label)) return false;
  const letters = [...label].filter((c) => /\p{L}/u.test(c));
  const script = [...SCRIPTS, EAST].find((s) => letters.every((c) => s.test(c)));
  if (!script) return false;
  if (script === SCRIPTS[0]) {
    const others = Object.hasOwn(AT_HOME, ending) ? label.replace(AT_HOME[ending], "") : label;
    return LATIN.test(others) && !LATIN_LIKE.test(others);
  }
  if (DASH.test(label)) return false;
  // Digits of its own, or everybody's: a zero of another script is an "o".
  for (const c of label) if (/\p{N}/u.test(c) && !/[0-9]/.test(c) && !script.test(c) && !(script === ARABIC && /[\u0660-\u0669]/u.test(c))) return false;
  if (PASSING.some((p) => p.test(letters.join("")))) return false;
  return !looks(label).some((look) => /^[\x21-\x7e]*$/.test(look));
}

/// A web address as it opens and as shown, or null for what isn't one. The
/// host shown is the one opened: a name and password before it are left
/// out of both, and a host of mixed or look-alike letters shows as the
/// `xn--` form its site is registered under.
export function webLink(written: string): { href: string; text: string } | null {
  let url: URL;
  try {
    url = new URL(written);
  } catch {
    return null;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  url.username = "";
  url.password = "";
  const [, authority, rest] = /^https?:[\\/]*([^\\/?#]*)(.*)$/isu.exec(written) ?? [undefined, "", ""];
  const host = visible(authority.slice(authority.lastIndexOf("@") + 1)).toLowerCase();
  let same = false;
  try {
    same = new URL(`${url.protocol}//${host}`).host === url.host;
  } catch {
    // Shown as its site is registered.
  }
  const labels = host.replace(/:\d+$/, "").split(".");
  const shown = same && labels.every((label) => plainLabel(label, labels.at(-1)!)) ? host : url.host;
  return { href: url.href, text: `${url.protocol}//${shown}${visible(rest)}` };
}

/// The host a link opens, as shown.
export function linkHost(written: string): string {
  return webLink(written)?.text.replace(/^https?:\/\//, "").split(/[\\/?#]/)[0] ?? "";
}

/// A file's name as shown and saved: what it ends in, which decides what
/// opening it does, always in sight.
export function fileName(name: string): string {
  const all = [...visible(name).replace(/[\\/]/g, "_")];
  if (all.length === 0) return "file";
  return all.length > 80 ? `${all.slice(0, 50).join("").trimEnd()}…${all.slice(-29).join("")}` : all.join("");
}
