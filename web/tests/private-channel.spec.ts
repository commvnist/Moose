// A private channel is closed from its first moment, wherever its making
// stops: on a stand-in for the connection that can be cut after any change.

import { test, expect } from "@playwright/test";
import { P } from "../src/permissions";
import { createPrivate } from "../src/privateChannel";
import type { Hands } from "../src/removal";
import type { Action, Overwrite, View } from "../src/protocol";
import { watchConsole } from "./console";

watchConsole();

const VIEW = Number(P.viewChannel);
const EVERYONE = 0;

/// A community with a category "Projects" (5), on a server that takes `takes`
/// changes and then goes quiet, or refuses. Permissions follow as in
/// crates/core/src/community.rs: a channel made in a category follows it, and
/// keeps what it had through it once that is deleted.
function community(takes: number, permissions: number, refuses = "") {
  type Chan = { id: number; category: number | null; synced: boolean; own: Overwrite[]; name: string };
  const categories = new Map<number, { name: string; overwrites: Overwrite[] }>([[5, { name: "Projects", overwrites: [] }]]);
  const channels = new Map<number, Chan>();
  const log: string[] = [];
  let everOpen = false;
  let next = 10;
  let queue: Action[] = [];
  const of = (c: Chan) => (c.synced && c.category !== null ? categories.get(c.category)!.overwrites : c.own);
  const land = (a: Action) => {
    log.push(a.kind);
    if (a.kind === "createCategory") categories.set(next++, { name: a.name, overwrites: [] });
    if (a.kind === "createChannel") channels.set(next, { id: next++, name: a.name, category: a.category ?? null, synced: a.category !== undefined, own: [] });
    if (a.kind === "setOverwrite") {
      const { allow, deny, role, member } = a;
      const list = "category" in a ? categories.get(a.category)!.overwrites : of(channels.get(a.channel)!);
      list.push({ allow, deny, ...(role !== undefined ? { role } : { member }) });
    }
    if (a.kind === "deleteCategory") {
      for (const c of channels.values()) if (c.category === a.category) Object.assign(c, { own: of(c), category: null, synced: false });
      categories.delete(a.category);
    }
    if (a.kind === "editChannel" && a.category !== undefined) channels.get(a.channel)!.category = a.category;
    for (const c of channels.values()) everOpen ||= !of(c).some((o) => o.role === EVERYONE && (o.deny & VIEW) !== 0);
  };
  const hands: Pick<Hands, "view" | "act" | "settled"> = {
    view: () =>
      ({
        me: "me",
        community: {
          permissions,
          roles: [{ id: EVERYONE, everyone: true }],
          categories: [...categories].map(([id, k]) => ({ id, ...k })),
          channels: [...channels.values()],
        },
      }) as unknown as View,
    act: (a) => void queue.push(a),
    async settled() {
      while (queue.length && log.length < takes) land(queue.shift()!);
      const refused = queue.length > 0 && refuses ? refuses : null;
      if (refused) queue = [];
      return { refused, waiting: queue.length > 0 };
    },
  };
  return { hands, log, channels, categories, of, open: () => everOpen };
}

const wanted = { name: "plans", voice: false, forum: false, category: 5 };

test("a private channel is closed before it is there, and ends where it was wanted", async () => {
  const c = community(100, Number(P.manageChannels | P.manageRoles | P.viewChannel));
  expect(await createPrivate(c.hands, wanted)).toBeNull();
  expect(c.log).toEqual(["createCategory", "setOverwrite", "setOverwrite", "createChannel", "deleteCategory", "editChannel"]);
  const [made] = c.channels.values();
  expect(made).toMatchObject({ name: "plans", category: 5, synced: false });
  expect(c.of(made)).toEqual([{ allow: VIEW, deny: 0, member: "me" }, { allow: 0, deny: VIEW, role: EVERYONE }]);
  expect([...c.categories.keys()]).toEqual([5]);
  expect(c.open()).toBe(false);
});

for (const refuses of ["", "Too many changes today."]) {
  test(`cut off after any change${refuses && " by a refusal"}, it is never open to others`, async () => {
    for (let takes = 0; takes < 5; takes += 1) {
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
