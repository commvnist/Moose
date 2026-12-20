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
  return out.replace(/(\p{M}{4})\p{M}+/gu, "$1").replace(/ {2,}/g, " ").trim();
}

function cut(text: string, most: number): string {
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

const likeness = new Map<string, string>();

/// The same for two names a reader could take for one another: without
/// case, marks, spaces and punctuation, each look-alike letter as one.
export function alike(name: string): string {
  let found = likeness.get(name);
  if (found === undefined) {
    const letters = [...name.normalize("NFKD").toLowerCase()].map((c) => LIKE.get(c) ?? c).join("");
    found = letters.replace(/[^\p{L}\p{N}\p{Extended_Pictographic}$|!]+/gu, "").replace(/rn/g, "m").replace(/vv/g, "w") || name;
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
    const key = alike(m.nickname || m.name);
    holders.set(key, (holders.get(key) ?? 0) + 1);
  }
  for (const m of c.members) if (holders.get(alike(m.nickname || m.name))! > 1) m.alike = true;
  return view;
}

const SCRIPTS = ["Latin", "Cyrillic", "Greek", "Armenian", "Hebrew", "Arabic", "Thai", "Devanagari", "Georgian"].map(
  (s) => new RegExp(`\\p{Script=${s}}`, "u"),
);
// Written together in one word, so one script here.
const EAST = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}]/u;

/// Whether part of a host reads as what it is: letters of one script, and
/// not all of them passing for Latin ones.
function plainLabel(label: string): boolean {
  if (/^[\x21-\x7e]*$/.test(label)) return true;
  if (/[^\p{L}\p{M}\p{N}-]/u.test(label)) return false;
  const letters = [...label].filter((c) => /\p{L}/u.test(c));
  const script = [...SCRIPTS, EAST].find((s) => letters.every((c) => s.test(c)));
  return !!script && !(script !== SCRIPTS[0] && /^[\x21-\x7e]*$/.test(alike(label)));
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
  const shown = same && host.replace(/:\d+$/, "").split(".").every(plainLabel) ? host : url.host;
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
