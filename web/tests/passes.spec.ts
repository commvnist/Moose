import { expect, test } from "@playwright/test";
import { askFor, type Source } from "../src/worker/downloads";

// The pass a file is asked for with (downloads.ts, `askFor`).

/// A server that takes the pass `good`, and passes that come in this order.
function setUp(good: string, given: string[]) {
  const asked: (string | undefined)[] = [];
  const from: (string | undefined)[] = [];
  const over: string[] = [];
  const left = [...given];
  const fetched = globalThis.fetch;
  globalThis.fetch = (async (_url: string, init: { headers: Record<string, string> }) => {
    const pass = init.headers["moose-pass"];
    asked.push(pass);
    from.push(init.headers.range);
    return new Response(null, { status: pass === good ? 200 : 401 });
  }) as unknown as typeof fetch;
  const source = {
    url: "https://chat.example/v1/media/00",
    file: { readSecret: "secret" },
    passes: { get: async () => left[0]!, over: (pass: string) => void (over.push(pass), left.shift()) },
  } as unknown as Source;
  return { asked, from, over, source, done: () => void (globalThis.fetch = fetched) };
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

test("a download that goes on after a while shows the pass of then", async () => {
  const at = setUp("second", ["first", "second"]);
  const given: Source["passes"] = at.source.passes;
  try {
    expect((await askFor({ ...at.source, passes: { ...given, get: async () => "second" } }, 0)).status).toBe(200);
    expect((await askFor(at.source, 65_552)).status).toBe(200);
    expect(at.asked).toEqual(["second", "first", "second"]);
    expect(at.from).toEqual([undefined, "bytes=65552-", "bytes=65552-"]);
  } finally {
    at.done();
  }
});
