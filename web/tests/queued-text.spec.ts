// What the app reads of the texts its engine gives to be kept.

import { test, expect } from "@playwright/test";
import { queuedText } from "../src/queuedText";

/// A field of a protobuf message with a length.
const field = (at: number, of: number[]) => [at * 8 + 2, ...(of.length < 128 ? [of.length] : [(of.length % 128) + 128, of.length >> 7]), ...of];
const id = Array.from({ length: 16 }, (_, i) => i + 1);

test("a text's send id and whether it is done with are read, whatever else it has", () => {
  const body = field(1, Array(300).fill(65));
  const text = field(2, [...body, ...field(2, id), 40, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1, ...field(4, field(2, [9, 9]))]);
  const channel = [8, 200, 1];
  expect(queuedText(Uint8Array.from([...channel, ...text]))).toEqual({ sendId: Uint8Array.from(id), at: expect.any(Number), done: false });
  expect(queuedText(Uint8Array.from([...channel, ...field(2, [...field(2, id), 40, 200, 1])]))?.at).toBe(200);
  expect(queuedText(Uint8Array.from([...channel, ...field(2, field(2, id)), 24, 1]))).toEqual({ sendId: Uint8Array.from(id), done: true });
  expect(queuedText(Uint8Array.from(channel))).toBeNull();
  expect(() => queuedText(Uint8Array.from([...channel, 18, 40, 1]))).toThrow("cut short");
});
