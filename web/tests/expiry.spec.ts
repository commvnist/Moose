// When a message that disappears is due, and what goes with it.

import { test, expect } from "@playwright/test";
import { clockBehind, dueAt, dueUntil, hadAt, hiddenUntil, isDue, strays, sweep, type Sweepable } from "../src/shared/expiry";

const DAY = 86_400;
const YEAR = 365 * DAY;
/// Now, by a right clock.
const NOW = 1_800_000_000;

/// Whether a message to stay a week is due where this device's clock is
/// `wrong` seconds ahead and it believes the server's is `ahead` of its own.
const due = (m: { sentAt: number; serverTime: number; received: number }, { wrong = 0, ahead = -wrong as number | null, newestSent = 0 } = {}) =>
  isDue({ ...m, disappearsAfter: 7 * DAY }, dueUntil({ serverAhead: ahead, newestSent }, NOW + wrong));
const at = (time: number) => ({ sentAt: time, serverTime: time, received: time });

test("a message goes once its time is over, and one without a time never", () => {
  expect(due(at(NOW - 7 * DAY + 1))).toBe(false);
  expect(due(at(NOW - 7 * DAY))).toBe(true);
  expect(dueAt(at(NOW))).toBe(null);
  expect(isDue(at(NOW - YEAR), NOW)).toBe(false);
});

test("a server that lies about the time takes no message early", () => {
  // It says it had the message a year ago.
  expect(due({ ...at(NOW - DAY), serverTime: NOW - YEAR })).toBe(false);
  // It says that a year has passed.
  expect(due(at(NOW - DAY), { ahead: YEAR })).toBe(false);
  expect(due({ ...at(NOW - DAY), serverTime: NOW - YEAR }, { ahead: YEAR })).toBe(false);
  // It says that it is a year ago: what others signed since counts.
  expect(due(at(NOW - 8 * DAY), { ahead: -YEAR })).toBe(false);
  expect(due(at(NOW - 8 * DAY), { ahead: -YEAR, newestSent: NOW - DAY })).toBe(true);
});

test("a wrong clock of this device or of the sender takes no message early, nor keeps one for good", () => {
  expect(due(at(NOW - DAY), { wrong: YEAR })).toBe(false);
  expect(due(at(NOW - DAY), { wrong: YEAR, ahead: null })).toBe(false);
  // Nothing goes by this device's clock alone, right or not.
  expect(due(at(NOW - 8 * DAY), { ahead: null })).toBe(false);
  expect(due(at(NOW - 8 * DAY), { ahead: null, newestSent: NOW - DAY })).toBe(true);
  expect(due({ ...at(NOW - DAY), sentAt: NOW - YEAR })).toBe(false);
  expect(due({ ...at(NOW - DAY), sentAt: NOW + YEAR })).toBe(false);
  expect(due({ ...at(NOW - 8 * DAY), sentAt: NOW + YEAR })).toBe(true);
  // Had here days after it was sent, its time is over when it is for others.
  expect(due({ ...at(NOW - 8 * DAY), received: NOW - DAY })).toBe(true);
});

test("one's own message, written while this device's clock was behind, has its time once that is put right", () => {
  const slow = { serverAhead: YEAR, newestSent: 0 };
  const now = NOW - YEAR;
  const sent = (own: boolean) => ({ sentAt: now, serverTime: NOW, received: hadAt(slow, now, NOW, own), disappearsAfter: 7 * DAY });
  expect(dueAt(sent(true))).toBe(NOW + 7 * DAY);
  // One from another device: its clock and this one's agree.
  expect(dueAt(sent(false))).toBe(now + 7 * DAY);
  // Unless what others signed says that this one's is wrong.
  expect(hadAt({ ...slow, newestSent: NOW - 60 }, now, NOW, false)).toBe(NOW - 60);
  // Nothing makes it earlier than this device's clock.
  expect(hadAt({ serverAhead: -YEAR, newestSent: 5 }, NOW, NOW - YEAR, true)).toBe(NOW);
});

test("a message is over for the eye once two of the three clocks say so, and is never deleted before", () => {
  const hidden = (serverAhead: number | null, newestSent: number, now = NOW) => hiddenUntil({ serverAhead, newestSent }, now);
  // This device a year behind.
  expect(hidden(YEAR, NOW + YEAR - 60)).toBe(NOW + YEAR - 60);
  expect(hidden(YEAR, 0)).toBe(NOW);
  expect(hidden(0, NOW + YEAR)).toBe(NOW);
  // A year ahead.
  expect(hidden(-YEAR, NOW - YEAR - 60)).toBe(NOW - YEAR);
  expect(hidden(null, 0)).toBe(NOW);
  for (const ahead of [null, -YEAR, -5, 0, 5, YEAR]) {
    for (const newestSent of [0, NOW - YEAR, NOW - 9, NOW, NOW + 9, NOW + YEAR]) {
      const clock = { serverAhead: ahead, newestSent };
      expect(hiddenUntil(clock, NOW)).toBeGreaterThanOrEqual(dueUntil(clock, NOW));
      expect(dueUntil(clock, NOW)).toBeLessThanOrEqual(NOW);
    }
  }
  expect(clockBehind(3_700)).toContain("at least 1 hour behind");
  expect(clockBehind(47 * 3_600)).toContain("at least 47 hours behind");
  expect(clockBehind(3 * DAY + 5)).toContain("at least 3 days behind");
});

const m = (id: number, more: Partial<Sweepable> = {}): Sweepable => ({ id, sentAt: id, serverTime: id, received: id, disappearsAfter: 10, ref: `r${id}`, hash: `h${id}`, ...more });
const swept = (list: Sweepable[], until: number, own?: (id: number) => boolean) => {
  const { gone, emptied } = sweep(list, until, own);
  return { gone: [...gone].sort((a, b) => a - b), emptied: [...emptied] };
};

test("edits and reactions go with their message, and with no other", () => {
  const list = [
    m(1),
    m(2, { disappearsAfter: undefined }),
    m(5, { edit: { target: 1 }, targetRef: "r1" }),
    m(6, { reaction: { target: 1, emoji: "x", remove: false }, targetRef: "r1" }),
    m(7, { edit: { target: 1 }, targetRef: "another" }),
    m(8, { edit: { target: 2 }, targetRef: "r2", disappearsAfter: undefined }),
  ];
  expect(swept(list, 11)).toEqual({ gone: [1, 5, 6], emptied: [] });
  expect(swept(list, 10)).toEqual({ gone: [], emptied: [] });
});

test("an edit of a message that isn't here goes with the messages sent after that one", () => {
  const edit = (target: number, more = {}) => m(6, { edit: { target }, targetRef: `r${target}`, ...more });
  const over = (e: Sweepable) => strays([e], m(3)).length > 0;
  expect(over(edit(1))).toBe(true);
  expect(over(edit(1, { disappearsAfter: 99 }))).toBe(false);
  expect(over(edit(1, { disappearsAfter: undefined }))).toBe(false);
  expect(over(edit(4))).toBe(false);
});

test("the place of a message stays for the replies that need it, and goes with the last of them", () => {
  const root = m(1);
  const reply = m(5, { thread: { id: 1, hash: "h1" } });
  const answer = m(7, { replyTo: 1, targetRef: "r1" });
  expect(swept([root, reply, answer], 11)).toEqual({ gone: [], emptied: [1] });
  const left = { ...root, disappearsAfter: undefined, disappeared: true };
  expect(swept([left, reply, answer], 15)).toEqual({ gone: [5], emptied: [] });
  expect(swept([left, reply, answer], 17)).toEqual({ gone: [1, 5, 7], emptied: [] });
  expect(swept([root, m(5, { thread: { id: 1, hash: "another" } }), m(6, { replyTo: 1, targetRef: "another" })], 11)).toEqual({ gone: [1], emptied: [] });
});

test("the place of a message stays while its server counted more replies in its thread than went from here", () => {
  const root = m(1, { replies: 2, lastReplyAt: 6 });
  const reply = (id: number) => m(id, { thread: { id: 1, hash: "h1" } });
  expect(swept([root], 11)).toEqual({ gone: [], emptied: [1] });
  expect(swept([root, reply(5)], 15)).toEqual({ gone: [5], emptied: [1] });
  expect(sweep([root, reply(5)], 15).fewer).toEqual(new Map([[1, 1]]));
  expect(swept([root, reply(5), reply(6)], 16)).toEqual({ gone: [1, 5, 6], emptied: [] });
  // One that came after they were counted isn't one of them.
  expect(swept([root, reply(5), reply(7)], 17)).toEqual({ gone: [5, 7], emptied: [1] });
  const left = { ...root, disappearsAfter: undefined, disappeared: true, replies: 1 };
  expect(swept([left, reply(6)], 16)).toEqual({ gone: [1, 6], emptied: [] });
  // What isn't known whole stays for now, and is counted once.
  expect(swept([root, reply(5), reply(6)], 16, (id) => id === 1)).toEqual({ gone: [1], emptied: [] });
  expect(sweep([root, reply(5), reply(8)], 16, (id) => id === 1).fewer.size).toBe(0);
});
