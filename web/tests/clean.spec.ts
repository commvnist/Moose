// Names, links and file names chosen by others, as they are shown.

import { test, expect } from "@playwright/test";
import { cleaned, fileName, looks, personName, webLink } from "../src/shared/clean";
import { parse } from "../src/shared/markdown";
import { shownName } from "../src/shared/names";
import type { View } from "../src/shared/protocol";
import { watchConsole } from "./console";

watchConsole();

const shown = (written: string) => webLink(written)?.text;

test("a name keeps its letters and loses what nobody sees", () => {
  expect(personName("Ana\u202Egnp\u200B\u0000\n\tB")).toBe("Anagnp B");
  expect(personName("\u3164\u2800\u200B")).toBe("No name");
  expect([...personName("x".repeat(8000))]).toHaveLength(64);
  // What goes can leave a letter and its accent to become one, and with it what stood behind.
  expect(personName("e\u200B\u0301\u200D")).toBe("\u00e9");
  for (const real of ["José Ñandú", "می‌خواهم", "क्‍ष", "👩‍👩‍👧 Zoë", "❤️", "李小龍", "O’Brien-Smith"]) expect(personName(real)).toBe(real.normalize("NFC"));
});

test("members whose names look the same are marked, and only they", () => {
  for (const [a, b] of [["Ana", "Аnа"], ["Ana", "ana "], ["paypal", "paypaI"], ["Ben", "\u0412en"], ["Henry", "\u041denry"], ["Nina", "\u039dina"], ["\u0391\u039d\u039d\u0391", "\u0386\u03bd\u03bd\u03b1"], ["Mo\u200Bderator", "Moderator"], ["Warren", "Warnen"]]) {
    const same = looks(personName(a)).some((look) => looks(personName(b)).includes(look));
    expect(same, `${a} and ${b}`).toBe(a !== "Warren");
  }
  const member = (name: string, nickname = "") => ({ name, nickname });
  const view = { community: { name: "c", channels: [], categories: [], roles: [], webhooks: [], bans: [], members: [member("Ana"), member("Zed", "Аna"), member("Ben")] } };
  const { members } = cleaned(view as unknown as View).community!;
  expect(members.map((m) => !!m.alike)).toEqual([true, true, false]);
  // Those without a name yet show a mark of their key instead.
  const unnamed = (mark: string, nickname = "") => ({ ...member("someone unnamed", nickname), unnamed: mark });
  view.community.members = [unnamed("3pom62"), unnamed("k2x9qa"), unnamed("aaaaaa", "Ben"), member("Ben")];
  expect(cleaned(view as unknown as View).community!.members.map((m) => !!m.alike)).toEqual([false, false, true, true]);
});

test("the word that someone's keys changed stands outside their name, which is cleaned, cut and compared without it", () => {
  const changed = { name: `\u202E${"x".repeat(300)}`, nickname: "", keysChanged: "unread" };
  const members = [changed, { name: "Аna", nickname: "", keysChanged: "doubted" }, { name: "Ana", nickname: "" }];
  const view = { community: { name: "c", channels: [], categories: [], roles: [], webhooks: [], bans: [], members } };
  const [long, doubted, plain] = cleaned(view as unknown as View).community!.members;
  expect(shownName(long)).toBe(`${"x".repeat(63)}… (keys changed)`);
  expect(shownName({ ...long, keysTold: true })).toBe(long.name);
  expect(shownName({ ...long, nickname: "Bee" })).toBe("Bee (keys changed)");
  expect(shownName(plain)).toBe("Ana");
  expect(members.map((m) => !!(m as { alike?: boolean }).alike)).toEqual([false, true, true]);
  // That somebody else may be using a key is said for as long as it is so.
  expect(shownName({ ...doubted, keysTold: true })).toBe(`${doubted.name} (may be someone else)`);
});

test("a link shows the site it opens", () => {
  expect(webLink("https://bank.example@evil.example/login")).toEqual({ href: "https://evil.example/login", text: "https://evil.example/login" });
  expect(shown("https://аpple.example/")).toBe("https://xn--pple-43d.example/");
  expect(shown("https://аррӏе.example/")).toMatch(/^https:\/\/xn--/);
  expect(shown("https://bank.example\u2215login.evil.example/")).toMatch(/^https:\/\/[\x21-\x7e]+$/);
  expect(shown("https:///evil.example/x")).toBe("https://evil.example/x");
  for (const real of ["https://münchen.example/straße?q=ä#1", "https://пример.example/", "http://例え.example:8080/a", "https://a-b.example/@name"]) expect(shown(real)).toBe(real);
  expect(webLink("javascript:alert(1)")).toBeNull();
  // Nothing before a link can turn it around.
  expect(JSON.stringify(parse("\u202Ehttps://evil.example/"))).not.toContain("\u202E");
});

test("a file name shows what it really ends in", () => {
  expect(fileName("photo\u202Egpj.exe")).toBe("photogpj.exe");
  expect(fileName(`photo.jpg${" ".repeat(300)}.exe`)).toBe("photo.jpg .exe");
  expect(fileName(`${"a".repeat(300)}.jpg.exe`)).toMatch(/…a+\.jpg\.exe$/);
  expect(fileName("../../x.txt")).toBe(".._.._x.txt");
});
