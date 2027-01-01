// What a library holds, as its messages say it (shared/library.ts).

import { test, expect } from "@playwright/test";
import { itemsOf, type LibraryNote, type NotedFile } from "../src/shared/library";
import type { ChatMessage } from "../src/shared/protocol";
import { fold } from "../src/shared/rich";
import { watchConsole } from "./console";

watchConsole();

const OWNER = "owner";
const OTHER = "other";
const ROOT = 1;

const file = (name: string): NotedFile => ({ name, size: 5, sha256: "ab".repeat(32) });

function message(id: number, more: Partial<ChatMessage> = {}): ChatMessage {
  return { id, channel: 1, sender: OWNER, sentAt: id, serverTime: id, text: "", attachments: [], ref: `ref${id}`, hash: `hash${id}`, ...more };
}

const item = (kind: "releases" | "document" = "releases") => message(ROOT, { title: "Tools", text: "what it is", library: { item: kind } });

const inItem = { thread: { id: ROOT, hash: `hash${ROOT}` } };

function version(id: number, files: string[], more: Partial<ChatMessage> = {}, said: Partial<NonNullable<LibraryNote["version"]>> = {}): ChatMessage {
  const version = { preRelease: false, withdrawn: null, number: 0, madeFrom: null, ...said };
  return message(id, { ...inItem, title: `v${id}`, text: "notes", library: { version, files: files.map(file) }, ...more });
}

const addition = (id: number, to: number, files: string[], more: Partial<ChatMessage> = {}) =>
  message(id, { ...inItem, library: { addsTo: { version: to, ref: `ref${to}` }, files: files.map(file) }, ...more });

const edit = (id: number, of: number, state: NonNullable<LibraryNote["state"]>, more: Partial<ChatMessage> = {}) =>
  message(id, { ...inItem, edit: { target: of }, targetRef: `ref${of}`, title: `v${of}`, text: "notes", library: { state }, ...more });

const items = (list: ChatMessage[], mayPublish: (who: string) => boolean = () => true, me = OWNER) => itemsOf(fold(list, me, true), me, mayPublish);

const names = (list: ChatMessage[]) => items(list)[0].versions[0].files.map((f) => f.name);

test("files added by someone else are not the version's", () => {
  const list = [item(), version(2, ["a"]), addition(3, 2, ["theirs"], { sender: OTHER }), addition(4, 2, ["elsewhere"], { thread: { id: 9, hash: "hash9" } })];
  // Nor one that names another version of that number.
  list.push(message(5, { ...inItem, library: { addsTo: { version: 2, ref: "another" }, files: [file("renamed")] } }));
  expect(names(list)).toEqual(["a"]);
});

test("added files show with their version", () => {
  const list = [item(), version(2, ["a", "b"]), addition(3, 2, ["c", "A"]), version(4, ["d"])];
  const [first, second] = items(list)[0].versions;
  expect(first.files.map((f) => f.name)).toEqual(["d"]);
  expect(second.files.map((f) => [f.name, f.message, f.index])).toEqual([
    ["a", 2, 0],
    ["b", 2, 1],
    ["c", 3, 0],
  ]);
});

test("a version whose list can't be opened says so", () => {
  const broken = version(2, []);
  broken.library = { ...broken.library!, unopened: true };
  expect(items([item(), broken])[0].versions[0].unopened).toBe(true);
  expect(items([item(), version(2, ["a"])])[0].versions[0].unopened).toBe(false);
});

test("latest skips pre-releases and withdrawn ones", () => {
  const list = [item(), version(2, ["a"]), version(3, ["b"], {}, { preRelease: true }), version(4, ["c"], {}, { withdrawn: "" })];
  expect(items(list)[0].latest?.message).toBe(2);
  expect(items([item(), version(3, ["b"], {}, { preRelease: true })])[0].latest).toBe(null);
  // Of a document the highest number counts, not the last one published.
  const document = [item("document"), version(2, ["a"], {}, { number: 2 }), version(3, ["b"], {}, { number: 1 })];
  expect(items(document)[0].latest?.message).toBe(2);
});

test("two fourth versions both show and name each other", () => {
  const list = [item("document"), version(2, ["a"], {}, { number: 4 }), version(3, ["b"], { sender: OTHER }, { number: 4 }), version(4, ["c"], {}, { number: 3 })];
  const { versions, latest } = items(list)[0];
  expect(versions.map((v) => [v.message, v.beside])).toEqual([
    [3, [2]],
    [2, [3]],
    [4, []],
  ]);
  expect(latest?.message).toBe(3);
});

test("no more than 1000 files of one version show", () => {
  const many = Array.from({ length: 999 }, (_, i) => `${i}`);
  const list = [item(), version(2, many), addition(3, 2, ["last", "one too many"])];
  const files = names(list);
  expect(files).toHaveLength(1000);
  expect(files.at(-1)).toBe("last");
});

test("someone who may no longer publish keeps their versions, marked", () => {
  const list = [item(), version(2, ["a"], { sender: OTHER }), version(3, ["b"])];
  const versions = items(list, (who) => who === OWNER)[0].versions;
  expect(versions.map((v) => [v.by, v.mayPublishNow])).toEqual([
    [OWNER, true],
    [OTHER, false],
  ]);
  // An item with no version yet is its maker's alone to see.
  expect(items([item()])).toHaveLength(1);
  expect(items([item()], () => true, OTHER)).toHaveLength(0);
});

test("the newest edit alone counts", () => {
  const withdrawn = edit(3, 2, { preRelease: false, withdrawn: "crashes" });
  const back = edit(4, 2, { preRelease: true, withdrawn: null });
  // Another member's changes nothing.
  const theirs = edit(5, 2, { preRelease: false, withdrawn: "" }, { sender: OTHER });
  const [v] = items([item(), version(2, ["a"]), withdrawn, back, theirs])[0].versions;
  expect([v.preRelease, v.withdrawn]).toEqual([true, null]);
  const [before] = items([item(), version(2, ["a"]), withdrawn])[0].versions;
  expect([before.preRelease, before.withdrawn]).toEqual([false, "crashes"]);
  expect(before.files.map((f) => f.name)).toEqual(["a"]);
});
