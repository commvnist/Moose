// The list of messages is kept from one change to the next, and only what a
// change touches is worked out again. What comes out must be what going
// through every message gives, whatever happens and in whatever order.

import { isDeepStrictEqual } from "node:util";
import { test, expect } from "@playwright/test";
import { Layout } from "../src/log/layout";
import { Listing } from "../src/log/listing";
import { foldBlocked, keepSame } from "../src/log/rows";
import type { ChatMessage, Span } from "../src/shared/protocol";
import { fold, numberOf, type Shown } from "../src/shared/rich";
import { Places } from "../src/shared/sorted";
import { repliesOf, replyCounts } from "../src/shared/threads";
import { watchConsole } from "./console";

watchConsole();

const ME = "me";
const NONE: ChatMessage[] = [];
const PEOPLE = [ME, "ada", "ben", "cy"];

interface Row {
  shown: Shown;
  saving?: string;
  blocked?: number[];
}

interface Stands {
  me: string;
  pages: ChatMessage[];
  loaded: ChatMessage[];
  online: boolean;
  blocked: ReadonlySet<string>;
  /// Blocked ones asked to be shown.
  unhidden: ReadonlySet<number>;
  root: number | null;
  threaded: boolean;
  span: Span | null;
}

const rowOf = (online: boolean) => (shown: Shown): Row => ({ shown, ...(shown.message.saving ? { saving: online ? "sending" : "waiting" } : {}) });
const hides = (s: Stands) => (m: ChatMessage) => s.blocked.has(m.sender) && m.webhook == null && !s.unhidden.has(m.id);
const rootOf = (s: Stands, shown: Shown[]) => shown.find((x) => x.message.id === s.root)?.message ?? null;

/// Everything gone through, with nothing kept. What one message shows is
/// worked out by the same `shownOf` either way, so a fault in that goes
/// unseen here: rich.spec.ts and blocked.spec.ts hold it to fixed examples.
function whole(s: Stands, breaks: readonly number[]) {
  const ids = new Set(s.pages.map((m) => m.id));
  const all = [...s.pages, ...s.loaded.filter((m) => !ids.has(m.id))].sort((a, b) => a.id - b.id);
  const shown = fold(all, s.me, s.online, s.blocked);
  const root = rootOf(s, shown);
  const here = root ? [root, ...repliesOf(root, all)] : s.threaded ? s.pages.filter((m) => !m.thread) : all;
  const listedIds = new Set(here.map((m) => m.id));
  const { span } = s;
  const gap = span?.gap;
  const listed = shown.filter(({ message: m }) => listedIds.has(m.id) && (m.id === root?.id || !span || (m.id >= span.from && (!gap || m.id <= gap.after || m.id >= gap.before))));
  const rows = foldBlocked(listed.map(rowOf(s.online)), hides(s), (above, below, at) => (listed[0]?.message.id === root?.id && at === 1) || (!!gap && above.id <= gap.after && below.id >= gap.before) || breaks.some((b) => above.id < b && below.id >= b));
  const counts = replyCounts(all);
  const moved = new Map(all.map((m) => [m.id, Math.max(m.serverTime, counts.get(m.id)?.more ? (m.lastReplyAt ?? 0) : 0, repliesOf(m, all).at(-1)?.serverTime ?? 0)]));
  return { all, shown, listed, rows, counts, moved };
}

/// A number below `n`, the same ones for the same seed (mulberry32).
function dice(seed: number) {
  let at = seed * 7919;
  return (n: number) => {
    at = (at + 0x6d2b79f5) | 0;
    let t = Math.imul(at ^ (at >>> 15), 1 | at);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return Math.floor((((t ^ (t >>> 14)) >>> 0) / 2 ** 32) * n);
  };
}

/// What can happen to a channel, each with how often.
function happenings(seed: number) {
  const roll = dice(seed);
  const pick = <T>(list: readonly T[]): T | undefined => list[roll(list.length)];
  /// Every message there ever was, as this device keeps them.
  const kept = new Map<number, ChatMessage>();
  let next = 1000;
  // Mostly of the newest, as people do.
  const near = (list: ChatMessage[]) => (roll(3) ? list[Math.max(0, list.length - 1 - roll(12))] : pick(list));
  const made = (s: Stands, id: number): ChatMessage => {
    const m: ChatMessage = { id, channel: 1, sender: pick(PEOPLE)!, sentAt: id, serverTime: id * 40, text: `text ${id}`, attachments: [], ref: `r${id}`, hash: `h${id}` };
    const of = near(s.pages.filter((x) => x.id < id));
    // Now and then a server's lie: another message under the id named.
    const ref = of && (roll(12) ? of.ref : "another");
    // As its sender knew it.
    const target = of && numberOf(of);
    const what = roll(12);
    if (of && what < 3) Object.assign(m, { reaction: { target, emoji: pick(["👍", "🎉"])!, remove: roll(3) === 0 }, targetRef: ref });
    else if (of && what < 5) Object.assign(m, { edit: { target }, targetRef: ref, sender: roll(5) ? of.sender : m.sender, ...(roll(6) ? {} : { held: "a rule" }) });
    else if (of && what < 7) Object.assign(m, { replyTo: target, targetRef: ref });
    if (of && s.threaded && roll(4) === 0) m.thread = of.thread ?? { id: target!, hash: roll(10) ? of.hash! : "another" };
    if (roll(20) === 0) m.webhook = 7;
    if (roll(20) === 0) m.call = "ended" as ChatMessage["call"];
    if (roll(15) === 0) m.unsaved = { text: "unsaved", why: "" };
    kept.set(id, m);
    return m;
  };
  const change = (s: Stands, m: ChatMessage | undefined, to: Partial<ChatMessage>): Stands => {
    if (!m) return s;
    const now = { ...m, ...to };
    kept.set(m.id, now);
    const swap = (list: ChatMessage[]) => (list.includes(m) ? list.map((x) => (x === m ? now : x)) : list);
    return { ...s, pages: swap(s.pages), loaded: swap(s.loaded) };
  };
  const arrive = (s: Stands, count: number): Stands => {
    let pages = s.pages;
    for (let i = 0; i < count; i++) pages = [...pages, made({ ...s, pages }, (next += 1 + roll(3)))];
    return { ...s, pages };
  };
  const flip = <T>(set: ReadonlySet<T>, x: T): ReadonlySet<T> => new Set(set.has(x) ? [...set].filter((y) => y !== x) : [...set, x]);
  const plain = (s: Stands) => near(s.pages.filter((m) => !m.reaction && !m.edit));
  const ways: [number, string, (s: Stands) => Stands][] = [
    [30, "one arrives", (s) => arrive(s, 1)],
    [4, "several arrive at once", (s) => arrive(s, 2 + roll(8))],
    [4, "one arrives late, between others", (s) => {
      const id = pick(s.pages)?.id;
      if (id === undefined || id >= next || kept.has(id + 1)) return s;
      const m = made(s, id + 1);
      return { ...s, pages: [...s.pages, m].sort((a, b) => a.id - b.id) };
    }],
    [6, "one goes", (s) => {
      const m = near(s.pages);
      if (m) kept.delete(m.id);
      return { ...s, pages: s.pages.filter((x) => x !== m), loaded: s.loaded.filter((x) => x.id !== m?.id) };
    }],
    [3, "one goes with its thread", (s) => {
      const root = near(s.pages)?.thread?.id;
      return { ...s, pages: s.pages.filter((x) => x.id !== root && x.thread?.id !== root) };
    }],
    [6, "one is deleted", (s) => change(s, plain(s), { deleted: true, text: "", ...(roll(3) ? {} : { hidden: true }), ...(roll(3) ? {} : { disappeared: true }) })],
    [3, "a deletion goes out, or fails", (s) => {
      const m = plain(s);
      return change(s, m, { deleting: m?.deleting ? undefined : true } as Partial<ChatMessage>);
    }],
    [3, "one's own edit is on its way, or arrives", (s) => {
      const m = plain(s);
      return change(s, m, { saving: m?.saving ? undefined : { text: "changed", emoji: [], previews: [] } } as unknown as Partial<ChatMessage>);
    }],
    [2, "the server counts replies", (s) => change(s, plain(s), { replies: roll(4), lastReplyAt: next * 40, lastReply: next })],
    [2, "a message is given its hash, or a mention", (s) => {
      const m = plain(s);
      return change(s, m, roll(2) ? { hash: m?.hash ? undefined : `h${m?.id}` } : { mention: true });
    }],
    [2, "the oldest disappear", (s) => {
      const until = s.pages[roll(Math.min(s.pages.length, 30))]?.id ?? 0;
      return { ...s, pages: s.pages.filter((m) => m.id >= until) };
    }],
    [2, "history above is read", (s) => {
      const first = s.pages[0]?.id ?? next;
      const above = [...kept.values()].filter((m) => m.id < first).sort((a, b) => a.id - b.id);
      if (above.length === 0 && first > 60) for (let i = 1; i <= 20; i++) above.push(made(s, first - 41 + i));
      const read = above.slice(-roll(40));
      return { ...s, pages: [...read, ...s.pages], span: s.span && read[0] ? { ...s.span, from: read[0].id } : s.span };
    }],
    [2, "the middle is let go, or read again", (s) => {
      if (s.span?.gap) {
        const { after, before } = s.span.gap;
        const again = [...kept.values()].filter((m) => m.id > after && m.id < before);
        return { ...s, span: { ...s.span, gap: null }, pages: [...new Set([...s.pages, ...again])].sort((a, b) => a.id - b.id) };
      }
      if (s.pages.length < 30) return s;
      const from = 5 + roll(10);
      const to = from + 2 + roll(10);
      const gap = { after: s.pages[from].id, before: s.pages[to].id, count: to - from - 1 };
      // What names one that stays, and an open thread, stays with it.
      const stays = (i: number) => i <= from || i >= to || roll(4) === 0;
      return { ...s, pages: s.pages.filter((_, i) => stays(i)), span: { from: s.pages[0].id, before: 3, gap } };
    }],
    [2, "someone is blocked, or no more", (s) => ({ ...s, blocked: flip(s.blocked, pick(PEOPLE.slice(1))!) })],
    [2, "a blocked one is shown after all", (s) => ({ ...s, unhidden: flip(s.unhidden, near(s.pages)?.id ?? 0) })],
    [2, "the connection goes, or comes back", (s) => ({ ...s, online: !s.online })],
    [3, "a thread is opened, or left", (s) => ({ ...s, root: s.root !== null || !s.threaded ? null : (plain(s)?.id ?? null) })],
    [2, "one is fetched by its id", (s) => {
      const m = pick([...kept.values()]);
      return !m || !s.threaded || s.loaded.some((x) => x.id === m.id) ? s : { ...s, loaded: [...s.loaded, s.pages.find((x) => x.id === m.id) ?? m] };
    }],
    [1, "those fetched go", (s) => ({ ...s, loaded: [] })],
    [1, "another is me", (s) => ({ ...s, me: pick(PEOPLE)! })],
    [1, "all is read anew", (s) => {
      // As from another server: the same messages, none the same object.
      const anew = (list: ChatMessage[]) => list.map((m) => structuredClone(m));
      const read = { ...s, pages: anew(s.pages), loaded: anew(s.loaded) };
      for (const m of read.pages) if (kept.has(m.id)) kept.set(m.id, m);
      return read;
    }],
    [4, "one arrives in a thread, whose first message counts it", (s) => {
      const root = plain(s);
      if (!root || root.thread || !root.hash) return s;
      const told = arrive(change(s, root, { replies: (root.replies ?? 0) + 1, lastReplyAt: next * 40, lastReply: next }), 1);
      const m = told.pages.at(-1)!;
      return change(told, m, { thread: { id: numberOf(root), hash: root.hash } });
    }],
    [3, "another server gives a message's number to another", (s) => {
      const m = near(s.pages);
      if (!m || !Number.isInteger(m.id) || kept.has(m.id + 0.5)) return s;
      const beside = { ...m, id: m.id + 0.5 };
      kept.set(beside.id, beside);
      const other = { ...made({ ...s, pages: s.pages.filter((x) => x.id < m.id) }, m.id), ref: `s${m.id}`, hash: `i${m.id}` };
      kept.set(m.id, other);
      const at = s.pages.indexOf(m);
      return { ...s, pages: s.pages.toSpliced(at, 1, other, beside), loaded: s.loaded.filter((x) => x.id !== m.id) };
    }],
    [1, "nothing changes", (s) => ({ ...s, pages: [...s.pages] })],
  ];
  const times = ways.flatMap((way) => Array.from({ length: way[0] }, () => way));
  return () => pick(times)!;
}

for (const seed of [1, 2, 3, 4, 5, 6, 7, 8]) {
  test(`what is kept of a list is what going through all of it gives, whatever happens (seed ${seed})`, () => {
    const happens = happenings(seed);
    const listing = new Listing<Row>();
    const seen = new Set<string>();
    let s: Stands = { me: ME, pages: [], loaded: [], online: true, blocked: new Set(), unhidden: new Set(), root: null, threaded: seed % 4 !== 0, span: null };
    let hidden = hides(s);
    let before = listing.shown([], [], ME, true, s.blocked);
    let counts = listing.folding.counts;
    let told: ReturnType<typeof replyCounts> = new Map();
    for (let step = 0; step < 1500; step++) {
      const [, name, act] = happens();
      const was = s;
      s = act(s);
      if (s.blocked !== was.blocked || s.unhidden !== was.unhidden) hidden = hides(s);
      // Where a thread's replies may be missing.
      const breaks = step % 3 ? [] : [7, 11].flatMap((n) => s.pages[(step * n) % s.pages.length]?.id ?? []);
      const right = whole(s, breaks);
      const shown = listing.shown(s.pages, s.loaded, s.me, s.online, s.blocked);
      const root = rootOf(s, shown);
      const { span } = s;
      const listed = listing.listed(shown, root, s.threaded, span);
      const rows = listing.rows(listed, [s.online], rowOf(s.online), hidden, span?.gap ?? null, !!root && listed[0]?.message.id === root.id, breaks);
      const at = `step ${step}: ${name}`;
      // Told in full only where they differ: that takes long.
      for (const [part, is, should] of [["known", listing.all, right.all], ["shown", shown, right.shown], ["listed", listed, right.listed], ["rows", rows, right.rows]] as const) {
        if (!isDeepStrictEqual(is, should)) expect(is, `${at}, ${part}`).toEqual(should);
      }
      for (const m of right.all) {
        const { folding } = listing;
        const is = [folding.counts.get(m.id) ?? 0, folding.wroteIn(m), m.thread ? 0 : folding.lastActivity(m)];
        const should = [right.counts.get(m.id) ?? 0, right.all.some((r) => r.thread?.id === numberOf(m) && r.sender === s.me), m.thread ? 0 : right.moved.get(m.id)];
        if (!isDeepStrictEqual(is, should)) expect(is, `${at}, message ${m.id}`).toEqual(should);
      }
      // A message that shows as it did is the object it was, and so is the
      // list: only then is no row drawn again.
      const same = keepSame(before, right.shown);
      expect(shown.length === same.length && shown.every((x, i) => x === same[i] || !before.includes(same[i])), `${at}, the same objects`).toBe(true);
      if (same === before) expect(shown, at).toBe(before);
      // The counts are another object once one of them is another.
      if (!isDeepStrictEqual(told, right.counts)) expect(listing.folding.counts, `${at}, the counts`).not.toBe(counts);
      counts = listing.folding.counts;
      told = right.counts;
      before = shown;
      if (s !== was) seen.add(name);
    }
    expect(seen.size).toBeGreaterThan(14);
  });
}

test("more changed at once than is worked out one by one shows as going through all of it does", () => {
  const message = (id: number, more: Partial<ChatMessage> = {}): ChatMessage => ({ id, channel: 1, sender: PEOPLE[id % 4], sentAt: id, serverTime: id, text: `text ${id}`, attachments: [], ref: `r${id}`, hash: `h${id}`, ...more });
  const listing = new Listing<Row>();
  const nobody: ReadonlySet<string> = new Set();
  const show = (pages: ChatMessage[]) => {
    const shown = listing.shown(pages, NONE, ME, true, nobody);
    expect(isDeepStrictEqual(shown, fold(pages, ME, true)), "all of it").toBe(true);
    return shown;
  };
  // 3,000 that answer the first, which is then changed: all of them quote it.
  const pages = [message(1), ...Array.from({ length: 6000 }, (_, i) => message(i + 2, i % 2 ? { replyTo: 1, targetRef: "r1" } : {}))];
  const first = show(pages);
  const edited = show([...pages, message(7000, { edit: { target: 1 }, targetRef: "r1", sender: PEOPLE[1], text: "changed" })]);
  expect(edited.filter((s, i) => s !== first[i])).toHaveLength(3001);
  // 1,500 places at once, each of its own.
  const marked = show(pages.map((m, i) => (i % 4 === 0 ? { ...m, mention: true } : m)));
  expect(marked[1]).toBe(first[1]);
});

test("a list that isn't by id shows as going through all of it does", () => {
  const message = (id: number, more: Partial<ChatMessage> = {}): ChatMessage => ({ id, channel: 1, sender: "ada", sentAt: id, serverTime: id, text: `text ${id}`, attachments: [], ref: `r${id}`, hash: `h${id}`, ...more });
  const listing = new Listing<Row>();
  const show = (list: ChatMessage[]) => listing.listed(listing.shown(list, [], ME, true, new Set()), null, true, null);
  const list = [message(1), message(3), message(2, { replyTo: 1, targetRef: "r1" }), message(4, { thread: { id: 1, hash: "h1" } })];
  expect(show(list)).toEqual(fold(list, ME, true).filter((x) => !x.message.thread));
  expect(listing.folding.counts.get(1)).toEqual({ count: 1, more: false });
  const more = [...list, message(5, { edit: { target: 1 }, targetRef: "r1" })];
  expect(show(more)).toEqual(fold(more, ME, true).filter((x) => !x.message.thread));
  // In order again.
  const sorted = [...more].sort((a, b) => a.id - b.id);
  expect(show(sorted)).toEqual(fold(sorted, ME, true).filter((x) => !x.message.thread));
  expect(listing.folding.lastActivity(sorted[0])).toBe(4);
});

test("a message that arrives has only those looked at that it touches, however many are held", () => {
  const looks = (held: number) => {
    let looked = 0;
    const message = (id: number, more: Partial<ChatMessage> = {}): ChatMessage => {
      const m: ChatMessage = { id, channel: 1, sender: PEOPLE[id % 4], sentAt: id, serverTime: id * 40, text: `text ${id}`, attachments: [], ref: `r${id}`, hash: `h${id}`, ...more };
      return new Proxy(m, { get: (of, name) => ((looked += 1), of[name as keyof ChatMessage]) });
    };
    const listing = new Listing<Row>();
    const row = rowOf(true);
    const nobody: ReadonlySet<string> = new Set();
    const shows = () => false;
    let pages = Array.from({ length: held }, (_, i) => message(i + 1, i % 10 === 9 ? { reaction: { target: i, emoji: "👍", remove: false }, targetRef: `r${i}` } : {}));
    const show = () => listing.rows(listing.listed(listing.shown(pages, NONE, ME, true, nobody), null, true, null), [], row, shows, null, false, []);
    show();
    // Last, one in a thread whose first message the server counts it on.
    const of = [{}, { reaction: { target: 8, emoji: "🎉", remove: false }, targetRef: "r8" }, { edit: { target: 5 }, targetRef: "r5", sender: PEOPLE[1] }, { replyTo: 3, targetRef: "r3" }, { thread: { id: 7, hash: "h7" } }, { thread: { id: 9, hash: "h9" } }];
    return of.map((more, i) => {
      if (i === of.length - 1) pages = pages.with(8, message(9, { replies: 1 }));
      pages = [...pages, message(held + 1 + i, more)];
      looked = 0;
      expect(show().at(-1)!.shown.message.id).toBeGreaterThan(held - 2);
      return looked;
    });
  };
  const few = looks(300);
  const many = looks(20_000);
  // Finding one by its id takes a few more looks where there are more.
  many.forEach((n, i) => expect(n, `arrival ${i}`).toBeLessThan(few[i] * 2));
});

for (const seed of [1, 2, 3]) {
  test(`rows lie where adding up every height puts them (seed ${seed})`, () => {
    const roll = dice(seed);
    const places = new Places();
    const layout = new Layout(places);
    let keys: string[] = [];
    let next = 0;
    let heights = new Map<string, number>();
    const fresh = (n: number) => Array.from({ length: n }, () => `k${(next += 1)}`);
    for (let step = 0; step < 1200; step++) {
      const what = roll(12);
      const i = roll(keys.length + 1);
      if (what < 5) keys = [...keys, ...fresh(1)];
      else if (what === 5) keys = [...keys.slice(0, i), ...fresh(1 + roll(3)), ...keys.slice(i)];
      else if (what === 6) keys = [...keys.slice(0, i), ...keys.slice(i + 1 + roll(3))];
      else if (what === 7) keys = [...fresh(roll(120)), ...keys];
      else if (what === 8) keys = [...keys.slice(roll(40))];
      const holes = keys.length > 3 ? [1, 1 + roll(keys.length - 1)].filter(() => roll(3) === 0).map((index, i) => ({ index, height: 500 + i })) : [];
      places.take(keys);
      layout.set(keys, 300, holes, new Map());
      for (const key of [...heights.keys()]) if (!keys.includes(key)) heights.delete(key);
      for (let n = roll(6); n > 0 && keys.length > 0; n--) {
        const key = keys[roll(2) ? keys.length - 1 - roll(Math.min(5, keys.length)) : roll(keys.length)];
        const height = 20 + roll(4000) / 64;
        heights.set(key, height);
        layout.measured(key, height);
      }
      if (what === 9 && keys.length > 0) {
        const drawn = keys.slice(i, i + 20);
        layout.widthChanged(drawn);
        heights = new Map(drawn.flatMap((k) => (heights.has(k) ? [[k, heights.get(k)!] as const] : [])));
      }
      if (what === 10 && keys.length > 0) layout.put(keys[roll(keys.length)], roll(5000));
      const mean = heights.size > 0 ? [...heights.values()].reduce((a, b) => a + b, 0) / heights.size : 56;
      const each = keys.map((k) => heights.get(k) ?? mean);
      expect(keys.every((k, n) => places.indexOf(k) === n) && places.indexOf("none") === -1, `step ${step}, places`).toBe(true);
      const first = keys.length > 0 ? layout.top(0) : 0;
      let top = first;
      for (let n = 0; n < keys.length; n++) {
        for (const hole of holes) if (hole.index === n) top += hole.height;
        if (Math.abs(layout.top(n) - top) > 0.001) expect(layout.top(n), `step ${step}, row ${n}`).toBeCloseTo(top, 2);
        top += each[n];
      }
      if (keys.length > 0) expect(layout.total(), `step ${step}, all`).toBeCloseTo(top, 2);
      expect(layout.drift(), `step ${step}, drift`).toBeCloseTo(keys.length > 0 ? 300 - first : 0, 2);
    }
  });
}
