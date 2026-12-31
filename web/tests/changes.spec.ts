// What the worker sends the page when little changed, and that the page
// puts it together again as the worker has it.

import { test, expect } from "@playwright/test";
import { apply, Sent, type Change } from "../src/shared/changes";
import type { ChatMessage, Member, Screen } from "../src/shared/protocol";
import { watchConsole } from "./console";

watchConsole();

function message(id: number, fields: Partial<ChatMessage> = {}): ChatMessage {
  return {
    id,
    channel: 1,
    sender: "a".repeat(64),
    sentAt: id,
    serverTime: id,
    text: `Message ${id}, about as long as most are.`,
    attachments: [],
    ref: `r${id}`,
    ...fields,
  };
}

/// A community as large as one gets on a screen: 500 members, 1,000
/// messages of the channel read.
function screen(): Screen {
  const members = Array.from({ length: 500 }, (_, i) => ({ id: `${i}`, name: `Member ${i}`, roles: [], online: true }) as unknown as Member);
  const list = Array.from({ length: 1000 }, (_, i) => message(i + 1));
  return {
    host: "one.example",
    view: { me: "a".repeat(64), community: { root: "r", members, channels: [], automod: [] } },
    messages: { 1: list, 2: [message(5, { channel: 2 })] },
    loaded: {},
    pending: [],
    earlier: [1],
    spans: {},
    home: { conversation: { key: "c1", name: "One", view: null, messages: { 1: [message(1)] } } },
  } as unknown as Screen;
}

/// The worker's screen and the page's, with what goes between them as
/// `postMessage` would carry it.
function pair() {
  const sent = new Sent();
  let page: Screen | null = null;
  return (now: Screen) => {
    const before = page;
    const change = sent.change(now);
    const carried = change === null ? null : (structuredClone(change) as Change);
    if (carried) page = apply(page, carried);
    expect(page).toEqual(JSON.parse(JSON.stringify(now)));
    return { before, page: page!, bytes: change === null ? 0 : JSON.stringify(change).length };
  };
}

test("a message among a thousand costs the page that message, and leaves the rest the same objects", () => {
  const send = pair();
  const now = screen();
  send(now);
  now.messages[1].push(message(1001));
  // The engine gives its view anew each time.
  now.view = structuredClone(now.view);
  const { before, page, bytes } = send(now);
  expect(bytes).toBeLessThan(20_000);
  expect(page.messages[1]).toHaveLength(1001);
  expect(page.messages[1][0]).toBe(before!.messages[1][0]);
  expect(page.messages[1][999]).toBe(before!.messages[1][999]);
  expect(page.messages[2]).toBe(before!.messages[2]);
  expect(page.view!.community!.members).toBe(before!.view!.community!.members);
  expect(page.home).toBe(before!.home);
});

test("an answer in an old thread costs the page it and the thread's first message, and leaves the rest the same objects", () => {
  const send = pair();
  const now = screen();
  send(now);
  now.messages[1][20] = { ...now.messages[1][20], replies: 1 };
  now.messages[1].push(message(1001, { thread: { id: 21, hash: "h" } }));
  const { before, page, bytes } = send(now);
  expect(bytes).toBeLessThan(2_000);
  const same = page.messages[1].filter((m, i) => m === before!.messages[1][i]);
  expect(same).toHaveLength(999);
  // One goes, one comes between, and one is changed, all at once.
  now.messages[1] = now.messages[1].filter((m) => m.id !== 500);
  now.messages[1].splice(700, 0, message(701.5));
  now.messages[1][900] = { ...now.messages[1][900], mention: true };
  expect(send(now).bytes).toBeLessThan(2_000);
});

test("nothing changed sends nothing", () => {
  const send = pair();
  const now = screen();
  send(now);
  expect(send(now).bytes).toBe(0);
});

test("someone coming online costs the page that member, and leaves the others the same objects", () => {
  const send = pair();
  const now = screen();
  send(now);
  const members = () => now.view!.community!.members;
  const change = (to: (list: Member[]) => Member[]) => {
    const { community } = now.view!;
    now.view = { ...now.view!, community: { ...community!, members: to(structuredClone(community!.members)) } };
    return send(now);
  };
  const online = change((list) => list.map((m, i) => (i === 7 ? { ...m, online: false } : m)));
  expect(online.bytes).toBeLessThan(500);
  const [was, is] = [online.before, online.page].map((s) => s!.view!.community!.members);
  expect(is.filter((m, i) => m !== was[i]).map((m) => m.id)).toEqual(["7"]);
  // One comes, one goes, and two change places.
  change((list) => [...list, { ...list[0], id: "new" }]);
  change((list) => list.filter((m) => m.id !== "3"));
  change(([a, b, ...rest]) => [b, a, ...rest]);
  change(() => []);
  change(() => [{ id: "1", name: "Back" } as Member]);
  expect(members()).toHaveLength(1);
  // Two under one id are sent as they are.
  change((list) => [...list, ...list]);
  change((list) => list.slice(1));
});

test("whatever changes in a member or channel reaches the page, however deep, and what says the same doesn't", () => {
  const send = pair();
  const now = screen();
  const row = { id: "1", name: "Ada", roles: [1, 2], bot: null, badge: { of: { kind: "a" } } };
  const set = (one: object) => {
    now.view = { ...now.view!, community: { ...now.view!.community!, members: [{ ...row, ...one }, { ...row, id: "2" }] as unknown as Member[] } };
    return send(now);
  };
  set({});
  for (const [one, sent] of [
    [{}, false],
    [{ nickname: undefined }, false],
    [{ nickname: "" }, true],
    [{ nickname: "" }, false],
    [{}, true],
    [{ roles: [2, 1] }, true],
    [{ roles: [2] }, true],
    [{ roles: { 0: 2 } }, true],
    [{ bot: { owner: "x" } }, true],
    [{ bot: null }, true],
    [{ badge: { of: { kind: "b" } } }, true],
    [{ badge: { of: { kind: "b" } } }, false],
    [{ badge: { of: null } }, true],
  ] as [object, boolean][])
    expect(set(one).bytes > 0, JSON.stringify(one)).toBe(sent);
});

test("messages added above, changed, deleted, and a channel gone all reach the page", () => {
  const send = pair();
  const now = screen();
  send(now);
  now.messages[1] = [message(-2), message(-1), ...now.messages[1]];
  send(now);
  now.messages[1][500] = { ...now.messages[1][500], invalidState: true };
  send(now);
  now.messages[1] = now.messages[1].filter((m) => m.id < 300 || m.id > 600);
  send(now);
  delete now.messages[2];
  send(now);
  now.messages[1] = [];
  send(now);
});

test("another server, and another conversation, start from nothing", () => {
  const send = pair();
  const now = screen();
  send(now);
  const home = now.home as unknown as { conversation: object | null };
  home.conversation = { key: "c2", view: null, messages: { 1: [message(9)] } };
  send(now);
  home.conversation = null;
  send(now);
  home.conversation = { key: "c2", view: null, messages: { 1: [message(9)] } };
  send(now);
  const other = { host: "two.example", view: null, messages: {}, loaded: {}, pending: [], earlier: [], spans: {}, home: null } as unknown as Screen;
  send(other);
  other.view = { me: "b", community: null } as unknown as Screen["view"];
  send(other);
  other.view = null;
  send(other);
});
