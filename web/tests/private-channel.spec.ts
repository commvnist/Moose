// A private channel is closed from its first moment, wherever its making
// stops: on a stand-in for the connection that can be cut after any change.

import { test, expect } from "@playwright/test";
import { P } from "../src/shared/permissions";
import { createPrivate, keepClosed } from "../src/shared/privateChannel";
import type { Hands } from "../src/shared/removal";
import type { Action, Overwrite, View } from "../src/shared/protocol";
import { watchConsole } from "./console";

watchConsole();

const VIEW = Number(P.viewChannel);
const SEND = Number(P.sendMessages);
const PUBLISH = Number(P.sendMessages | P.attachFiles);
const EVERYONE = 0;

/// A community with a category "Projects" (5), on a server that takes `takes`
/// changes and then goes quiet, or refuses. Permissions follow as in
/// crates/log/src/community.rs: a channel made in a category follows it, and
/// keeps what it had through it once that is deleted.
function community(takes: number, permissions: number, refuses = "") {
  type Chan = { id: number; category: number | null; synced: boolean; own: Overwrite[]; name: string };
  const categories = new Map<number, { name: string; overwrites: Overwrite[] }>([[5, { name: "Projects", overwrites: [] }]]);
  const channels = new Map<number, Chan>();
  const log: string[] = [];
  let everOpen = false;
  let everWritable = false;
  let next = 10;
  const limit = { takes };
  let queue: Action[] = [];
  const of = (c: Chan) => (c.synced && c.category !== null ? categories.get(c.category)!.overwrites : c.own);
  const land = (a: Action) => {
    log.push(a.kind);
    if (a.kind === "createCategory") categories.set(next++, { name: a.name, overwrites: [] });
    if (a.kind === "createChannel") channels.set(next, { id: next++, name: a.name, category: a.category ?? null, synced: a.category !== undefined, own: [] });
    if (a.kind === "setOverwrite") {
      const { allow, deny, role, member } = a;
      const on = "category" in a ? null : channels.get(a.channel)!;
      if (on?.synced) Object.assign(on, { own: [...of(on)], synced: false });
      const list = "category" in a ? categories.get(a.category)!.overwrites : on!.own;
      const same = list.findIndex((o) => o.role === role && o.member === member);
      list.splice(same < 0 ? list.length : same, same < 0 ? 0 : 1, { allow, deny, ...(role !== undefined ? { role } : { member }) });
    }
    if (a.kind === "deleteCategory") {
      for (const c of channels.values()) if (c.category === a.category) Object.assign(c, { own: of(c), category: null, synced: false });
      categories.delete(a.category);
    }
    if (a.kind === "editChannel" && a.category !== undefined) {
      const c = channels.get(a.channel)!;
      c.category = a.category || null;
      if (c.category === null) c.synced = false;
    }
    for (const c of channels.values()) {
      everOpen ||= !of(c).some((o) => o.role === EVERYONE && (o.deny & VIEW) !== 0);
      everWritable ||= !of(c).some((o) => o.role === EVERYONE && (o.deny & SEND) !== 0);
    }
  };
  const hands: Pick<Hands, "view" | "act" | "settled"> = {
    view: () =>
      ({
        me: "me",
        community: {
          permissions,
          roles: [{ id: EVERYONE, everyone: true }],
          categories: [...categories].map(([id, k]) => ({ id, ...k })),
          channels: [...channels.values()].map((c) => ({ ...c, overwrites: of(c) })),
        },
      }) as unknown as View,
    act: (a) => void queue.push(a),
    async settled() {
      while (queue.length && log.length < limit.takes) land(queue.shift()!);
      const refused = queue.length > 0 && refuses ? refuses : null;
      if (refused) queue = [];
      return { refused, waiting: queue.length > 0 };
    },
  };
  return { hands, log, channels, categories, of, limit, open: () => everOpen, writable: () => everWritable };
}

const wanted = { name: "plans", voice: false, forum: false, category: 5 };

test("a private channel is closed before it is there, and ends where it was wanted", async () => {
  const c = community(100, Number(P.manageChannels | P.manageRoles | P.viewChannel));
  expect(await createPrivate(c.hands, wanted)).toBeNull();
  expect(c.log).toEqual(["createCategory", "setOverwrite", "setOverwrite", "createChannel", "setOverwrite", "deleteCategory", "editChannel"]);
  const [made] = c.channels.values();
  expect(made).toMatchObject({ name: "plans", category: 5, synced: false });
  expect(c.of(made)).toEqual([{ allow: VIEW, deny: 0, member: "me" }, { allow: 0, deny: VIEW, role: EVERYONE }]);
  expect([...c.categories.keys()]).toEqual([5]);
  expect(c.open()).toBe(false);
});

for (const refuses of ["", "Too many changes today."]) {
  test(`cut off after any change${refuses && " by a refusal"}, it is never open to others`, async () => {
    for (let takes = 0; takes < 6; takes += 1) {
      // An administrator, who needs no entry of their own.
      const c = community(takes, Number(P.administrator), refuses);
      const said = await createPrivate(c.hands, wanted).catch((e: Error) => e);
      // The channel is there once three changes landed: then what is left is told, else why it isn't.
      if (takes < 3) expect((said as Error).message, `${takes}`).toContain(refuses || "hasn't answered");
      else expect(said, `${takes}`).toContain("The channel is there and private");
      expect(c.channels.size, `${takes}`).toBe(takes < 3 ? 0 : 1);
      expect(c.open(), `${takes}`).toBe(false);
    }
  });
}

for (const [where, category] of [["an open category", 5], ["no category", 0]] as const) {
  test(`one left where it was made stays closed when it is moved to ${where}`, async () => {
    const c = community(3, Number(P.administrator), "Too many changes today.");
    await createPrivate(c.hands, wanted);
    const [left] = c.channels.values();
    expect(left).toMatchObject({ synced: true, category: 10 });
    const move: Action = { kind: "editChannel", channel: left.id, category };
    const page = async () => {
      await keepClosed(c.hands, move);
      c.hands.act(move);
      await c.hands.settled();
    };
    // Not moved before the server took its permissions.
    await expect(page()).rejects.toThrow("Too many changes today.");
    expect(left.category).toBe(10);
    c.limit.takes = 100;
    await page();
    expect(left).toMatchObject({ synced: false, category: category || null });
    expect(c.of(left)).toEqual([{ allow: 0, deny: VIEW, role: EVERYONE }]);
    expect(c.open()).toBe(false);
  });
}

test("a library is closed to publishing before it is there, but to the roles picked", async () => {
  const c = community(100, Number(P.manageChannels | P.manageRoles | P.viewChannel));
  expect(await createPrivate(c.hands, { ...wanted, library: { publishers: [7], private: false } })).toBeNull();
  const [made] = c.channels.values();
  expect(made).toMatchObject({ category: 5, synced: false });
  expect(c.of(made)).toEqual([{ allow: PUBLISH, deny: 0, role: 7 }, { allow: 0, deny: SEND, role: EVERYONE }]);
  expect(c.writable()).toBe(false);
});

test("a private library is hidden too, from all but its maker and those who publish", async () => {
  const c = community(100, Number(P.manageChannels | P.manageRoles | P.viewChannel));
  expect(await createPrivate(c.hands, { ...wanted, library: { publishers: [7], private: true } })).toBeNull();
  const [made] = c.channels.values();
  expect(c.of(made)).toEqual([
    { allow: PUBLISH + VIEW, deny: 0, role: 7 },
    { allow: VIEW, deny: 0, member: "me" },
    { allow: 0, deny: VIEW + SEND, role: EVERYONE },
  ]);
  expect([c.open(), c.writable()]).toEqual([false, false]);
});

test("a library cut off while it is made is never open to publishing", async () => {
  for (let takes = 0; takes < 6; takes += 1) {
    const c = community(takes, Number(P.administrator), "Too many changes today.");
    await createPrivate(c.hands, { ...wanted, library: { publishers: [], private: false } }).catch(() => {});
    expect(c.writable(), `${takes}`).toBe(false);
  }
});
