import { expect, test } from "@playwright/test";
import { askFor, type Source } from "../src/worker/downloads";

// The pass a community's file is asked for with (downloads.ts, `askFor`).

/// A server that takes the pass `good`, and passes that come in this order.
function setUp(good: string, given: string[]) {
  const asked: (string | undefined)[] = [];
  const over: string[] = [];
  const left = [...given];
  const fetched = globalThis.fetch;
  globalThis.fetch = (async (_url: string, init: { headers: Record<string, string> }) => {
    const pass = init.headers["moose-pass"];
    asked.push(pass);
    return new Response(null, { status: pass === good ? 200 : 401 });
  }) as unknown as typeof fetch;
  const source = {
    url: "https://chat.example/v1/media/00",
    file: { readSecret: "secret" },
    passes: { get: async () => left[0]!, over: (pass: string) => void (over.push(pass), left.shift()) },
  } as unknown as Source;
  return { asked, over, source, done: () => void (globalThis.fetch = fetched) };
}

test("a pass the server takes no more is given up for the next", async () => {
  const at = setUp("second", ["first", "second"]);
  try {
    expect((await askFor(at.source, 0)).status).toBe(200);
    expect(at.asked).toEqual(["first", "second"]);
    expect(at.over).toEqual(["first"]);
  } finally {
    at.done();
  }
});

test("somebody who may read nothing more asks three times, not for ever", async () => {
  const at = setUp("none", ["a", "b", "c", "d"]);
  try {
    expect((await askFor(at.source, 0)).status).toBe(401);
    expect(at.asked).toEqual(["a", "b", "c"]);
  } finally {
    at.done();
  }
});

test("a file elsewhere, or of a conversation, is asked for without one", async () => {
  const at = setUp("none", []);
  try {
    await askFor({ ...at.source, passes: undefined }, 0);
    expect(at.asked).toEqual([undefined]);
  } finally {
    at.done();
  }
});
