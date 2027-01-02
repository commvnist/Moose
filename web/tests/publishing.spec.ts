// What the worker does about release sets, against a stand-in of the engine
// and with no page or server.

import { expect, test } from "@playwright/test";
import type { PublishingHost } from "../src/worker/publishing";
import { watchConsole } from "./console";

watchConsole();

const PLACE = "a.example";

test("a set given up counts as gone only once the server says so", async () => {
  // The worker's modules name their own server as they load.
  Object.assign(globalThis, { location: { protocol: "https:", host: PLACE } });
  const [{ join }, { Publishing }, { setConn }] = await Promise.all([
    import("../src/worker/hub"),
    import("../src/worker/publishing"),
    import("../src/worker/state"),
  ]);
  const asked: unknown[][] = [];
  const session = { drop_set: (...of: unknown[]) => asked.push(of) };
  const conn = { host: PLACE, session, signedIn: true, screen: {}, spaces: new Map() };
  join({ after: () => asked.push(["sent"]) } as unknown as Parameters<typeof join>[0]);
  setConn(conn as unknown as Parameters<typeof setConn>[0]);
  const publishing = new Publishing({} as PublishingHost);

  let gone = false;
  const drop = Promise.resolve(publishing.asked(PLACE, { op: "dropUnfinished", channel: 7, set: "S" })).then(() => (gone = true));
  await expect.poll(() => asked).toEqual([[7, "S", [], expect.any(Number)], ["sent"]]);
  // Another set's answer says nothing of this one.
  publishing.heard(PLACE, { type: "setDropped", set: "T" });
  await new Promise(setImmediate);
  expect(gone).toBe(false);
  publishing.heard(PLACE, { type: "setDropped", set: "S" });
  await drop;
  expect(gone).toBe(true);
});
