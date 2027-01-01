// How reactions, edits and replies fold into the messages they name, and
// how message text is formatted.

import { test, expect } from "@playwright/test";
import { deletionKey, emptied } from "../src/shared/deletions";
import { foldLater, stateOf } from "../src/shared/postState";
import { fold } from "../src/shared/rich";
import { tagsShown } from "../src/shared/tags";
import { onlyEmoji, parse, plain } from "../src/shared/markdown";
import type { ChatMessage } from "../src/shared/protocol";
import { watchConsole } from "./console";

watchConsole();

const ALICE = "a1";
const BOB = "b2";
const CAROL = "c3";

function message(id: number, sender: string, text: string, extra: Partial<ChatMessage> = {}): ChatMessage {
  return { id, channel: 1, sender, sentAt: id, serverTime: id, text, attachments: [], ref: `r${id}`, ...extra };
}

test("an edit counts only from the message's own sender and only for the message its ref names", () => {
  const list = [
    message(1, ALICE, "helo"),
    message(2, BOB, "not yours", { edit: { target: 1 }, targetRef: "r1" }),
    message(3, ALICE, "moved by the server", { edit: { target: 1 }, targetRef: "r9" }),
    message(4, ALICE, "hello", { edit: { target: 1 }, targetRef: "r1" }),
  ];
  const shown = fold(list, ALICE, true);
  expect(shown.map((s) => s.message.id)).toEqual([1]);
  expect(shown[0].text).toBe("hello");
  expect(shown[0].edited).toBe(true);
  // Only Bob's and the misdirected edit: the original stands.
  expect(fold(list.slice(0, 3), ALICE, true)[0]).toMatchObject({ text: "helo", edited: false });
});

test("an edit and a reaction stay with their message where another took its number", () => {
  const list = [
    message(3, BOB, "new three", { ref: "n3" }),
    message(3.5, ALICE, "three", { ref: "r3" }),
    message(4, ALICE, "three, edited", { edit: { target: 3 }, targetRef: "r3" }),
    message(5, BOB, "", { reaction: { target: 3, emoji: "👍", remove: false }, targetRef: "r3" }),
  ];
  const [other, its] = fold(list, ALICE, true);
  expect(other).toMatchObject({ text: "new three", edited: false, reactions: [] });
  expect(its).toMatchObject({ text: "three, edited", edited: true, reactions: [{ emoji: "👍", who: [BOB] }] });
});

test("reactions count per member until taken back, and one naming another message's ref counts nowhere", () => {
  const react = (id: number, sender: string, emoji: string, remove = false, targetRef = "r1") =>
    message(id, sender, "", { reaction: { target: 1, emoji, remove }, targetRef });
  const list = [
    message(1, ALICE, "lunch?"),
    react(2, BOB, "👍"),
    react(3, ALICE, "👍"),
    react(4, BOB, "👍"),
    react(5, BOB, "🎉"),
    react(6, BOB, "🎉", true),
    react(7, ALICE, "😂", false, "r5"),
  ];
  const [shown] = fold(list, ALICE, true);
  expect(shown.reactions).toEqual([{ key: "👍", emoji: "👍", who: [ALICE, BOB], mine: true }]);
});

test("a reply shows the newest text of the message it names, or that it isn't loaded", () => {
  const list = [
    message(1, ALICE, "first"),
    message(2, ALICE, "first!", { edit: { target: 1 }, targetRef: "r1" }),
    message(3, BOB, "agreed", { replyTo: 1, targetRef: "r1" }),
    message(4, BOB, "what?", { replyTo: 1, targetRef: "r8" }),
  ];
  const shown = fold(list, BOB, true);
  expect(shown[1].replied).toEqual({ message: list[0], text: "first!" });
  expect(shown[2].replied).toBeNull();
  expect(shown[0].replied).toBeUndefined();
  // One's own edit on its way is quoted as its message shows it.
  list[0].saving = { text: "first of all", emoji: [], previews: [] };
  expect(fold(list, ALICE, false)[1].replied).toEqual({ message: list[0], text: "first of all" });
});

test("an edit an automod rule holds hides the message, and a reply quoting it, until shown", () => {
  const list = [
    message(1, ALICE, "fine"),
    message(2, ALICE, "rude", { edit: { target: 1 }, targetRef: "r1", held: "words" }),
    message(3, BOB, "hm", { replyTo: 1, targetRef: "r1" }),
  ];
  const shown = fold(list, BOB, true);
  expect(shown[0]).toMatchObject({ text: "rude", held: "words", current: list[1] });
  expect(shown[1].replied).toEqual({ message: list[0], text: "(hidden)" });
  // A held original stays hidden only until an edit the rules pass.
  const passed = fold([{ ...list[0], held: "words" }, { ...list[1], held: null }], BOB, true);
  expect(passed[0].held).toBeNull();
});

test("an edit leaves a forum post's title held by its rule", () => {
  const post = message(1, ALICE, "body", { title: "rude title", held: "words", titleHeld: "words" });
  const [shown] = fold([post, message(2, ALICE, "clean body", { edit: { target: 1 }, targetRef: "r1", held: null })], BOB, true);
  expect(shown).toMatchObject({ text: "clean body", held: "words" });
});

test("a body edited after the title keeps the new title", () => {
  const post = message(1, ALICE, "body", { title: "First" });
  const edit = (id: number, text: string, more: Partial<ChatMessage>) => message(id, ALICE, text, { edit: { target: 1 }, targetRef: "r1", ...more });
  const list = [post, edit(2, "body", { title: "Second" }), edit(3, "new body", { title: "Second" })];
  expect(fold(list, BOB, true)[0]).toMatchObject({ title: "Second", text: "new body", edited: true });
  // The newest counts alone: one that names no title leaves the first.
  expect(fold([...list, edit(4, "newer", {})], BOB, true)[0]).toMatchObject({ title: "First", text: "newer" });
  // Nor does an edit give a title to what had none.
  expect(fold([message(1, ALICE, "chat"), edit(2, "chat!", { title: "Sneaky" })], BOB, true)[0].title).toBe("");
});

test("an edit by someone else changes no title", () => {
  const list = [message(1, ALICE, "body", { title: "First" }), message(2, BOB, "body", { edit: { target: 1 }, targetRef: "r1", title: "Bob's" })];
  expect(fold(list, ALICE, true)[0]).toMatchObject({ title: "First", edited: false });
});

test("a title automod forbids is hidden after an edit too", () => {
  const edit = (title: string, held: string | null) => message(2, ALICE, "body", { edit: { target: 1 }, targetRef: "r1", title, held });
  // The edit brings the title the rule forbids.
  const clean = message(1, ALICE, "body", { title: "fine", held: null, titleHeld: null });
  expect(fold([clean, edit("rude title", "words")], BOB, true)[0]).toMatchObject({ title: "rude title", held: "words" });
  // Or takes it away.
  const rude = message(1, ALICE, "body", { title: "rude title", held: "words", titleHeld: "words" });
  expect(fold([rude, edit("fine", null)], BOB, true)[0]).toMatchObject({ title: "fine", held: null });
});

test("text is formatted without any of it becoming markup or a hidden link", () => {
  expect(parse("**bold _and italic_** `<b>code</b>`")).toEqual([
    { t: "p", lines: [[{ t: "strong", c: ["bold ", { t: "em", c: ["and italic"] }] }, " ", { t: "code", text: "<b>code</b>" }]] },
  ]);
  // A link shows where it leads; other schemes stay text.
  expect(parse("[safe](https://evil.example) javascript:alert(1)")).toEqual([
    {
      t: "p",
      lines: [
        ["[safe](", { t: "link", href: "https://evil.example/", text: "https://evil.example" }, ") javascript:alert(1)"],
      ],
    },
  ]);
  expect(parse("see https://example.com/a_b_c.")).toEqual([
    { t: "p", lines: [["see ", { t: "link", href: "https://example.com/a_b_c", text: "https://example.com/a_b_c" }, "."]] },
  ]);
  expect(parse("snake_case_name and \\*not italic\\*")).toEqual([
    { t: "p", lines: [["snake_case_name and ", "*", "not italic", "*"]] },
  ]);
});

test("blocks, custom emoji and spoilers", () => {
  expect(parse("> quoted\n- one\n- two\n```\nlet x = **1**;\n```\n||secret|| :wave:")).toEqual([
    { t: "quote", lines: [["quoted"]] },
    { t: "ul", items: [["one"], ["two"]] },
    { t: "pre", text: "let x = **1**;" },
    { t: "p", lines: [[{ t: "spoiler", c: ["secret"] }, " ", { t: "emoji", name: "wave" }]] },
  ]);
  const known = new Map([["wave", "data:"]]);
  expect(onlyEmoji(":wave: :wave:", known)).toBe(true);
  expect(onlyEmoji(":wave: hi", known)).toBe(false);
  expect(onlyEmoji(":other:", known)).toBe(false);
});

test("a reply quotes the text it answers without its marks", () => {
  expect(plain("is **anyone**\n> reading `the` _first_ https://x.example :wave:")).toBe(
    "is anyone reading the first https://x.example :wave:",
  );
});

test("text longer than the composer allows is shown as written, so no message is slow to show", () => {
  const long = "**a** ".repeat(700);
  expect(parse(long)).toEqual([{ t: "p", lines: [[long]] }]);
});

test("a deleted message says nothing more, and shows only as the place of a thread others replied in", () => {
  const thread = { id: 1, hash: "h1" };
  const list = [
    emptied(message(1, ALICE, "SECRET", { hash: "h1", title: "SECRET" })),
    message(2, BOB, "a reply", { thread }),
    emptied(message(3, ALICE, "SECRET")),
    message(4, ALICE, "newer SECRET", { edit: { target: 3 }, targetRef: "r3" }),
    message(5, BOB, "quoting", { replyTo: 3, targetRef: "r3" }),
    message(6, ALICE, "going", { deleting: true }),
  ];
  const shown = fold(list, ALICE, true);
  expect(shown.map((s) => [s.message.id, s.gone])).toEqual([[1, true], [2, false], [5, false]]);
  expect(shown[2].replied).toBe("deleted");
  expect(JSON.stringify(shown)).not.toContain("SECRET");
  // Offline, the one whose deletion waits keeps its place until it goes.
  expect(fold(list, ALICE, false).map((s) => s.message.id)).toEqual([1, 2, 5, 6]);
});

test("a reply to a message that disappeared or was removed unseen says so, and one's own edit on its way shows", () => {
  const list = [
    message(1, ALICE, "", { deleted: true, disappeared: true }),
    message(2, ALICE, "", { deleted: true, hidden: true }),
    message(3, BOB, "to the first", { replyTo: 1, targetRef: "r1" }),
    message(4, BOB, "to the second", { replyTo: 2, targetRef: "r2" }),
    message(5, ALICE, "helo", { saving: { text: "hello", emoji: [], previews: [] } }),
  ];
  const shown = fold(list, ALICE, false);
  expect(shown.map((s) => s.message.id)).toEqual([3, 4, 5]);
  expect(shown.map((s) => s.replied)).toEqual(["disappeared", null, undefined]);
  expect(shown[2]).toMatchObject({ text: "hello", edited: true, current: list[4] });
});

test("a deletion by one person never stands for another's message", () => {
  expect(deletionKey("a".repeat(64), "r1")).not.toBe(deletionKey("b".repeat(64), "r1"));
});

/// A message that says post 1 is closed or not, solved or not.
const state = (id: number, sender: string, closed: boolean, solved = false, byModerator = false) =>
  message(id, sender, "", { postState: { target: 1, closed, solved, byModerator }, targetRef: "r1" });
const post = () => message(1, ALICE, "body", { title: "Dark mode" });
const reply = (id: number, sender: string, more: Partial<ChatMessage> = {}) => message(id, sender, `reply ${id}`, { thread: { id: 1, hash: "h" }, ...more });

test("the author and a moderator can close, others can't", () => {
  // A member's forged state changes nothing.
  const forged = fold([post(), state(2, BOB, true)], BOB, true);
  expect(forged.map((s) => s.message.id)).toEqual([1]);
  expect(forged[0].state).toMatchObject({ closed: false, solved: false });
  expect(fold([post(), state(2, ALICE, true)], BOB, true)[0].state).toMatchObject({ closed: true, by: ALICE });
  expect(fold([post(), state(2, BOB, true, true, true)], ALICE, true)[0].state).toMatchObject({ closed: true, solved: true, by: BOB });
  // A post needs no title for it.
  expect(fold([{ ...post(), title: undefined }, state(2, ALICE, true)], BOB, true)[0].state).toMatchObject({ closed: true });
  // Nor does one that names another message under the post's number.
  expect(fold([post(), { ...state(2, ALICE, true), targetRef: "r9" }], BOB, true)[0].state).toMatchObject({ closed: false });
});

test("the newest state counts, by number and not by arrival", () => {
  const [closing, reopening, solving] = [state(2, ALICE, true), state(3, ALICE, false), state(4, ALICE, false, true)];
  expect(stateOf(post(), [reopening, closing])).toMatchObject({ closed: false, solved: false });
  expect(stateOf(post(), [solving, reopening, closing])).toMatchObject({ closed: false, solved: true });
  // Marked solved while closed, it has been closed since it first was.
  expect(stateOf(post(), [state(8, CAROL, true, true, true), closing])).toMatchObject({ closed: true, solved: true, since: 2, by: ALICE });
});

test("later replies fold away, a moderator's don't", () => {
  const list = [post(), reply(2, BOB), state(3, ALICE, true), reply(4, BOB), reply(5, CAROL, { byModerator: true }), reply(6, ALICE)];
  const [root, ...replies] = fold(list, BOB, true);
  const { listed, hidden } = foldLater([root, ...replies], root.state!.since);
  expect(listed.map((s) => s.message.id)).toEqual([1, 2, 5]);
  expect(hidden).toBe(2);
});

test("reopening shows them", () => {
  const shown = fold([post(), state(2, ALICE, true), reply(3, BOB), state(4, ALICE, false)], BOB, true);
  expect(shown[0].state).toMatchObject({ closed: false, since: null });
  expect(foldLater(shown, shown[0].state!.since)).toEqual({ listed: shown, hidden: 0 });
});

test("an edit of a post names its tags, and an empty list takes them off", () => {
  const tagged = { ...post(), tags: [5, 7] };
  const edit = (id: number, tags?: number[]) => message(id, ALICE, "body", { edit: { target: 1 }, targetRef: "r1", title: "Dark mode", ...(tags ? { tags } : {}) });
  const shown = (...edits: ChatMessage[]) => fold([tagged, ...edits], BOB, true)[0].tags;
  expect(shown()).toEqual([5, 7]);
  expect(shown(edit(2, [7]))).toEqual([7]);
  expect(shown(edit(2, []))).toEqual([]);
  // One that names none leaves them.
  expect(shown(edit(2))).toEqual([5, 7]);
  expect(tagsShown([7, 5, 7, 9], [{ id: 5, name: "bug" }, { id: 7, name: "idea" }])).toEqual([{ id: 7, name: "idea" }, { id: 5, name: "bug" }]);
});
