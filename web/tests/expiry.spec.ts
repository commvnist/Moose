// When a message that disappears is due, and what goes with it.

import { test, expect } from "@playwright/test";
import { dueAt, dueUntil, isDue, sweep, type Sweepable } from "../src/expiry";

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

const m = (id: number, more: Partial<Sweepable> = {}): Sweepable => ({ id, sentAt: id, serverTime: id, received: id, disappearsAfter: 10, ref: `r${id}`, hash: `h${id}`, ...more });
const swept = (list: Sweepable[], until: number, missing?: (id: number) => boolean) => {
  const { gone, emptied } = sweep(list, until, missing);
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
  const edit = m(6, { edit: { target: 1 }, targetRef: "r1" });
  expect(swept([m(3), edit], 13, (id) => id === 1).gone).toEqual([3, 6]);
  expect(swept([m(3), edit], 13, () => false).gone).toEqual([3]);
  expect(swept([m(3), { ...edit, disappearsAfter: 99 }], 13, () => true).gone).toEqual([3]);
  expect(swept([m(3), m(6, { edit: { target: 4 }, targetRef: "r4" })], 13, () => true).gone).toEqual([3]);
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
