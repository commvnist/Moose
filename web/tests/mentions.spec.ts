// Whom a name typed after "@" notifies: exactly the one the text shows, or
// nobody, in whatever script and however the keyboard spells it.
import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";
import { mentionNames, withTokens, type MentionOption } from "../src/mentions";
import { chance } from "./nasty";

const options = (...names: string[]): MentionOption[] => names.map((n, i) => ({ shown: `@${n}`, token: `<@${(i + 1).toString(16).padStart(64, "0")}>`, detail: "" }));
/// `text` sent, each token shown as `[number of the name]`.
const sent = (text: string, ...names: string[]) => withTokens(text, [], options(...names)).replace(/<@([0-9a-f]{64})>/g, (_, id: string) => `[${parseInt(id, 16)}]`);

test("a name in any script notifies whom it names, and nobody whose name it only begins with", () => {
  const apart = (text: string) => text.normalize("NFD");
  const rows: [text: string, names: string[], out: string][] = [
    // Turkish: a capital whose small letter is longer, before, in and after it.
    ["İyi @Ann İ @bob", ["Ann", "Bob"], "İyi [1] İ [2]"],
    ["@İpek, @ipek", ["İpek"], "[1], @ipek"],
    ["@IŞIL x", ["Işil"], "[1] x"],
    ["@ışıl x", ["Işıl"], "@ışıl x"],
    // Two names are the same in capitals.
    ["@IŞIL x @ışil", ["Işil", "Işıl"], "@IŞIL x @ışil"],
    // An accent in its letter, or behind it.
    ["@José x", ["Jose", "José"], "[2] x"],
    [`@${apart("José")} x`, ["Jose", "José"], "[2] x"],
    [`@${apart("José")} x`, ["Jose"], `@${apart("José")} x`],
    ["@josé x", [apart("José")], "[1] x"],
    ["@Jose x", ["José"], "@Jose x"],
    [`@${apart("Nguyễn Ý")}!`, ["Nguyễn", "Nguyễn Ý"], "[2]!"],
    // Greek: the small s that ends a word, and capitals.
    ["@ΝΙΚΟΣ, @Νίκος", ["Νικος", "Νίκος"], "[1], [2]"],
    // Devanagari: the vowel sign is part of the name.
    ["@रामा x", ["राम"], "@रामा x"],
    ["@राम x @रामा", ["राम", "रामा"], "[1] x [2]"],
    ["@राम। @क्षमा", ["राम", "क्ष", "क्षमा"], "[1]। [3]"],
    // Thai: vowels and tones above.
    ["@น้ำ x @นำ", ["น้ำ", "นำ"], "[1] x [2]"],
    ["@สมชาย x", ["สม"], "@สมชาย x"],
    // Arabic: with its marks and without are two spellings; what turns the
    // line behind a name is no part of it.
    ["@محمد x", ["محمد"], "[1] x"],
    ["@مُحَمَّد x", ["محمد"], "@مُحَمَّد x"],
    ["@محمد\u200f، @محمدي", ["محمد"], "[1]\u200f، @محمدي"],
    // Hebrew, with points.
    ["@שָׁלוֹם x", ["שלום", "שָׁלוֹם"], "[2] x"],
    // Korean: whole syllables, or their parts.
    ["@민준 x", ["민준"], "[1] x"],
    [`@${apart("민준")} x`, ["민", "민준"], "[2] x"],
    [`@${apart("각")}`, ["가"], `@${apart("각")}`],
    ["@민준아", ["민준"], "@민준아"],
    // Japanese: a voiced sound's mark apart.
    [`@${apart("がく")} x`, ["かく", "がく"], "[2] x"],
    // Emoji: a skin tone, a joined family and a flag are one each.
    ["@Ann 👍🏽 @Bo👍🏽", ["Ann", "Bo👍", "Bo👍🏽"], "[1] 👍🏽 [3]"],
    ["@👨‍👩‍👧 x", ["👨", "👨‍👩‍👧"], "[2] x"],
    ["@👨‍👩‍👧 x", ["👨"], "@👨‍👩‍👧 x"],
    ["@🇩🇪 @🇩🇰", ["🇩🇪"], "[1] @🇩🇰"],
    // What can't be seen between two letters doesn't end a name.
    ["@Ann\u200bBob", ["Ann"], "@Ann\u200bBob"],
    ["@Ann\u200dy", ["Ann"], "@Ann\u200dy"],
    // What makes an emoji of a sign, or a key of a digit, stands before a name
    // as any other emoji does. An accent on a letter is a part of a word.
    ["❤️@Ann ➡️@Ann ⚠️@Ann", ["Ann"], "❤️[1] ➡️[1] ⚠️[1]"],
    ["1️⃣@Ann #️⃣@Ann 1@Ann", ["Ann"], "1️⃣[1] #️⃣[1] 1@Ann"],
    ["👍🏽@Ann 👨‍👩‍👧@Ann 🇩🇰@Ann", ["Ann"], "👍🏽[1] 👨‍👩‍👧[1] 🇩🇰[1]"],
    ["रा@Ann น้@Ann مُ@Ann", ["Ann"], "रा@Ann น้@Ann مُ@Ann"],
    // Not a mention at all.
    [`${apart("é")}@Ann`, ["Ann"], `${apart("é")}@Ann`],
    ["`@Ann` @Ann", ["Ann"], "`@Ann` [1]"],
    ["@ann lee, @Ann", ["Ann", "Ann Lee"], "[2], [1]"],
    ["@Sam", ["Sam", "sam"], "@Sam"],
    [`@${apart("José")}`, ["José", apart("josé")], `@${apart("José")}`],
  ];
  for (const [text, names, out] of rows) expect(sent(text, ...names), `${JSON.stringify(text)} among ${names.join(", ")}`).toBe(out);
});

test("someone picked from the list is notified whatever else the text holds", () => {
  const [one] = options("Jose\u0301");
  const pick = { at: 4, shown: one.shown, token: one.token };
  expect(withTokens(`İİİ ${one.shown} İ`, [pick], [one, { ...one, token: "other" }])).toBe(`İİİ ${one.token} İ`);
  expect(withTokens(`İİİ ${one.shown}\u0301`, [pick], [one])).toBe(`İİİ ${one.shown}\u0301`);
});

test("in any text whoever is named after what begins a name, and before what ends it, is notified, and nobody else", () => {
  const begins = [" ", "\n", "(", "“", ".", "/", "-", "❤️", "➡️", "⚠️", "1️⃣", "#️⃣", "👍🏽", "👨‍👩‍👧", "🇩🇰", "。", "「", "👍", "—"];
  const within = ["a", "é", "e\u0301", "e\u0301\u0323", "ß", "7", "_", "रा", "น้", "مُ", "민", "が", "か\u3099"];
  const ends = ["", " ", "\n", ",", ".", "!", ")", "”", "'", "-", "👍", "❤️", "。", "\u200f ", "@"];
  const goes = ["s", "é", "\u0301", "2", "_", "ा", "้", "ُ", "민"];
  const names = ["Ann", "José", "İpek", "Işil", "Νίκος", "राम", "น้ำ", "محمد", "민준", "Bo👍🏽"];
  const roll = chance(11);
  const one = (of: string[]) => of[Math.floor(roll() * of.length)];
  const cased = [(n: string) => n, (n: string) => n.normalize("NFD"), (n: string) => n.toUpperCase().normalize("NFD")];
  const seen = { named: 0, not: 0 };
  for (let round = 0; round < 20_000; round++) {
    let [text, out] = ["", ""];
    for (let i = 0; i < 3; i++) {
      const [n, whole, starts] = [Math.floor(roll() * names.length), roll() < 0.7, roll() < 0.7];
      const typed = `@${cased[Math.floor(roll() * cased.length)](names[n])}`;
      const [before, after] = [one(starts ? begins : within), one(whole ? ends : goes)];
      const named = whole && starts;
      // Something between them, so that no two are one word.
      text += `${before}${typed}${after} . `;
      out += `${before}${named ? `[${n + 1}]` : typed}${after} . `;
      seen[named ? "named" : "not"]++;
    }
    expect(sent(text, ...names), JSON.stringify(text)).toBe(out);
  }
  expect(Math.min(seen.named, seen.not)).toBeGreaterThan(10_000);
});

test("the text marks @everyone and @here exactly where the engine has them wake everyone", () => {
  const rows = readFileSync(new URL("./data/after-everyone.txt", import.meta.url), "utf8").split("\n").filter((l) => l && !l.startsWith("#"));
  expect(rows.length).toBeGreaterThan(40);
  for (const row of rows) {
    const [code, goes] = row.trim().split(" ");
    for (const word of ["@everyone", "@here"]) {
      const text = `a ${word}${String.fromCodePoint(parseInt(code, 16))}b`;
      expect(mentionNames(text, new Map(), new Map()), code).toEqual(goes === "mention" ? [word] : []);
    }
  }
});

test("in any text a mention stands only where the text shows that name whole", () => {
  const pieces = ["a", "A", "e", "é", "e\u0301", "\u0301", "İ", "i", "ß", "ς", "Σ", "रा", "म", "ा", "น", "้", "م", "ُ", "가", "\u1100", "\u1161", "\u11a8", "👍", "🏽", "\u200d", "👩", "\u200b", "\ufe0f", " ", " ", ",", "_", "1", "@", "@", "`", "\n"];
  const roll = chance(7);
  const some = (most: number) => Array.from({ length: 1 + Math.floor(roll() * most) }, () => pieces[Math.floor(roll() * pieces.length)]).join("");
  const same = (text: string) => text.normalize("NFC").toLowerCase().normalize("NFC").replaceAll("ς", "σ");
  let named = 0;
  for (let round = 0; round < 20_000; round++) {
    const names = Array.from({ length: 4 }, () => some(3).replace(/[@`\n]/g, "").trim()).filter(Boolean);
    const all = options(...names);
    const text = Array.from({ length: 4 }, () => some(3) + (roll() < 0.7 && names.length ? `@${names[Math.floor(roll() * names.length)]}` : "")).join(roll() < 0.5 ? " " : "");
    const out = withTokens(text, [], all);
    const shown = all.reduce((t, o) => t.split(o.token).join(o.shown), out);
    const what = JSON.stringify({ text, names, out });
    expect(same(shown), what).toBe(same(text));
    for (const m of out.matchAll(/<@[0-9a-f]{64}>/g)) {
      named++;
      expect(/^\p{Cf}*[\p{L}\p{M}\p{N}_]/u.test(out.slice(m.index + m[0].length)), what).toBe(false);
      // One of that name alone, or it wouldn't say who.
      const { shown } = all.find((o) => o.token === m[0])!;
      expect(all.filter((o) => same(o.shown) === same(shown)), what).toHaveLength(1);
    }
  }
  expect(named).toBeGreaterThan(5_000);
});
