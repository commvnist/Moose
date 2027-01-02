// What a forum is listed by, on the real disk of a real browser: the store
// (src/postIndex.ts, src/store.ts) and the worker's window over it
// (src/forum.ts), with no server. Each page is a tab of its own.

import { test as base, expect, type Page } from "@playwright/test";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import { watchConsole } from "./console";

watchConsole();

let server: ViteDevServer;

/// What each tab has as `is`.
async function share() {
  const { Store } = await import("/src/shared/store.ts" as string);
  // As the worker does as it starts: until told, the store waits 3 s.
  const { setApp } = await import("/src/shared/disk.ts" as string);
  setApp(() => Promise.resolve(undefined), () => Promise.resolve("done"));
  const { ForumReading } = await import("/src/forum.ts" as string);
  const { ThreadReading } = await import("/src/thread.ts" as string);
  const { holesIn, nextBefore } = await import("/src/shared/ranges.ts" as string);
  /// How what the server has beside what it gave stands: null for nothing.
  const moreOf = (span: any) => (span.until ? "more" : nextBefore(span.given) === null ? null : (span.asking ?? "more"));
  const place = { where: "here", root: "r" };
  const post = (id: number, more: object = {}) => ({ id, channel: 1, sender: "a", sentAt: id, serverTime: id * 10, text: `post ${id}`, title: `Post ${id}`, hash: `hash-of-${id}-`, ref: `ref${id}`, attachments: [], ...more });
  const reply = (id: number, to: number, more: object = {}) => ({ ...post(id), title: undefined, text: `reply ${id}`, thread: { id: to, hash: `hash-of-${to}-`, time: to * 10 }, ...more });
  const store = await Store.open();
  const history = await store.openHistory(() => {});
  const is = {
    place,
    post,
    reply,
    store,
    history,
    keep: (...all: object[]) => all.forEach((m) => history.keep(place, m)),
    written: async () => {
      while (history.unwritten().length > 0) await new Promise((done) => setTimeout(done, 5));
    },
    /// Every post as the store lists it, `count` at a time: its id, replies,
    /// and newest reply.
    posts: async (count = 50) => {
      // As it stands once all that is kept was looked through.
      while ((await history.posts(place, 1, null, 1)).partial);
      const all: number[][] = [];
      let after = null;
      let total = null;
      do {
        const page: any = await history.posts(place, 1, after, count);
        all.push(...page.posts.map((p: any) => [p.id, p.replies, p.lastReply]));
        after = page.next;
        total = page.total;
      } while (after);
      return { all, total };
    },
    /// A worker's window over the forum, `server` answering for it.
    reading: (server: ((before: number) => object | null) | null = () => ({ next: 0, posts: [] }), kept = true, headlines: (roots: number[]) => void = () => {}) => {
      const list: { now: any[] } = { now: [] };
      const asked: number[] = [];
      /// What the page was told last.
      const told: { now: any } = { now: null };
      const add = (m: any) => {
        if (list.now.some((x) => x.id === m.id)) return;
        list.now = [...list.now, m].sort((a, b) => a.id - b.id);
      };
      const r = new ForumReading({
        history: kept ? history : null,
        place,
        channel: 1,
        list: () => list.now,
        setList: (next: any[]) => (list.now = next),
        add,
        readTo: () => Infinity,
        live: () => true,
        changed: (span: any) => (told.now = span),
        ask: async (before: number) => (asked.push(before), server?.(before) ?? null),
        fetch: () => {},
        headlines,
      });
      const moved = (m: any) => Math.max(m.serverTime, m.lastReplyAt ?? 0);
      return {
        r,
        add,
        asked,
        list: () => list.now,
        posts: () => list.now.filter((m) => !m.thread && !m.reaction && !m.edit && !m.postState).sort((a, b) => moved(b) - moved(a) || b.id - a.id).map((m) => [m.id, m.replies ?? 0]),
        told,
        more: () => moreOf(r.span().posts),
      };
    },
    /// A worker's window over the thread under post `root`. The server has
    /// messages `all` of it and gives them a page at a time, each once.
    thread: (root: number, all: any[] = [], kept = true) => {
      const list: { now: any[] } = { now: [] };
      const given = new Set<number>();
      const asked: number[] = [];
      const lost: number[] = [];
      const its = { id: root, hash: `hash-of-${root}-` };
      const add = (m: any) => {
        if (list.now.some((x) => x.id === m.id)) return false;
        list.now = [...list.now, m].sort((a, b) => a.id - b.id);
        return true;
      };
      const replies = kept ? history.inThread(place, 1, its) : null;
      const w = {
        away: false,
        /// How often what is kept was read back.
        reads: 0,
        more: () => (w.span.asking === null && holesIn(w.span.given, root).length === 0 ? null : (w.span.asking ?? "more")),
        /// The numbers that the server didn't give.
        holes: () => holesIn(w.span.given, root).map((h: any) => [h.from, h.to]),
        /// Until it is left.
        live: true,
        /// While it is a list, requests wait in it to be let go: with false,
        /// unanswered.
        held: null as ((answers?: boolean) => void)[] | null,
        /// How many replies the server gives at a time.
        size: 100,
        span: null as any,
        /// Every span the page was told.
        spans: [] as any[],
        asked,
        lost,
        /// One that arrives, live or on a page.
        come: (m: any) => {
          given.add(m.id);
          if (kept) history.keep(place, m);
          if (add(m)) r.arrived(m);
        },
        list: () => list.now.map((m) => m.id),
        /// The server gave it to this connection before.
        gave: (id: number) => given.add(id),
        goes: (id: number) => {
          list.now = list.now.filter((m) => m.id !== id);
          r.forget(id);
        },
        /// The replies the page lists, by number.
        shown: () => list.now.filter((m) => w.span && m.thread && m.id >= w.span.from && (!w.span.gap || m.id <= w.span.gap.after || m.id >= w.span.gap.before)).map((m) => m.id),
        /// Those of `ids` that aren't listed and of which the page isn't told
        /// where they may be missing.
        silent: (ids: number[]) => {
          const { from, before, gap } = w.span;
          const there = new Set(w.shown());
          const holes = w.holes();
          return ids.filter((id) => {
            if (there.has(id) || holes.some(([from, to]: number[]) => id >= from && id <= to)) return false;
            if (id < from && before > 0) return false;
            return !(gap && id > gap.after && id < gap.before);
          });
        },
        r: null as any,
      };
      const r = new ThreadReading({
        root: its,
        history: replies && { ...replies, earlier: (...all: unknown[]) => ((w.reads += 1), replies.earlier(...all)) },
        place,
        channel: 1,
        list: () => list.now,
        setList: (next: any[]) => (list.now = next),
        add,
        readTo: () => Infinity,
        live: () => w.live,
        changed: (span: any) => void w.spans.push((w.span = span)),
        ask: async (before: number) => {
          asked.push(before);
          if (w.held && !(await new Promise((done) => w.held!.push((answers = true) => done(answers))))) return null;
          if (w.away) return null;
          const page = all.filter((m) => !before || m.id < before).slice(-w.size);
          const had = page.map((m) => m.id).filter((id) => given.has(id));
          for (const m of page) if (!given.has(m.id)) w.come(m);
          return { next: page.length === w.size ? page[0].id : 0, ids: page.map((m) => m.id), had };
        },
        again: (ids: number[]) => lost.push(...ids),
      });
      w.r = r;
      return w;
    },
    /// Has every write of an index fail, as on a full disk.
    full: () => {
      const put = IDBObjectStore.prototype.put;
      IDBObjectStore.prototype.put = function (value: unknown, key?: IDBValidKey) {
        if (Array.isArray(key) && ["forum", "of", "on", "active"].includes(String(key[0]))) throw new DOMException("full", "QuotaExceededError");
        return key === undefined ? put.call(this, value) : put.call(this, value, key);
      };
    },
  };
  Object.assign(globalThis, { is });
}
declare const is: any;
declare const w: any;

const test = base.extend<{ tab: () => Promise<Page> }>({
  tab: ({ context }, use) =>
    use(async () => {
      const page = await context.newPage();
      await page.goto(server.resolvedUrls!.local[0]);
      await page.evaluate(share);
      return page;
    }),
});

test.beforeAll(async () => {
  server = await createServer({
    root: fileURLToPath(new URL("..", import.meta.url)),
    configFile: false,
    logLevel: "error",
    cacheDir: fileURLToPath(new URL("../node_modules/.vite-posts", import.meta.url)),
    server: { host: "127.0.0.1", port: 0, hmr: false },
    plugins: [
      {
        name: "a-tab",
        configureServer: (s) => () => {
          s.middlewares.use((_, response) => response.setHeader("content-type", "text/html").end("<title>a tab</title>"));
        },
      },
    ],
  });
  await server.listen();
});
test.afterAll(() => server.close());

test("however many replies one post has, every other is listed, the one last written in first", async ({ tab }) => {
  const page = await tab();
  const { all, total } = await page.evaluate(async () => {
    for (let id = 1; id <= 120; id++) is.keep(is.post(id));
    // More replies than are taken in at a time.
    for (let id = 121; id <= 1400; id++) is.keep(is.reply(id, 7));
    is.keep(is.reply(1401, 3), is.post(1402));
    await is.written();
    return is.posts();
  });
  const others = Array.from({ length: 120 }, (_, i) => 120 - i).filter((id) => id !== 7 && id !== 3);
  expect(all).toEqual([[1402, 0, 0], [3, 1, 1401], [7, 1280, 1400], ...others.map((id) => [id, 0, 0])]);
  expect(total).toBe(121);
});

test("what is listed is what is kept, after any change in any order", async ({ tab }) => {
  test.setTimeout(120_000);
  const page = await tab();
  for (const seed of [1, 2, 3, 4, 5, 6]) {
    const wrong = await page.evaluate(async (seed) => {
      let x = seed;
      const chance = (n: number) => ((x = (x * 48271) % 2147483647), x % n);
      is.history.forget("here");
      const all = new Map<number, any>();
      const expected = () => {
        const kept = [...all.values()];
        return kept
          .filter((m) => !m.thread && !m.reaction)
          .map((p) => {
            const replies = kept.filter((m) => m.thread?.id === p.id).sort((a, b) => a.serverTime - b.serverTime || a.id - b.id);
            return { p, n: replies.length, last: replies.at(-1), at: Math.max(p.serverTime, replies.at(-1)?.serverTime ?? 0) };
          })
          .filter(({ p, n }) => !p.deleted || n > 0)
          .sort((a, b) => b.at - a.at || b.p.id - a.p.id)
          .map(({ p, n, last }) => [p.id, n, last?.id ?? 0]);
      };
      // Some come late: a reply before its post.
      const ids = Array.from({ length: 400 }, (_, i) => i + 1);
      for (let i = 0; i < ids.length; i++) {
        if (chance(4) !== 0) continue;
        const j = Math.min(ids.length - 1, i + chance(30));
        [ids[i], ids[j]] = [ids[j], ids[i]];
      }
      /// What each is to be, known before any came.
      const made = new Map<number, any>();
      for (let id = 1; id <= ids.length; id++) {
        const [kind, to] = [chance(10), 1 + chance(id)];
        const on = made.get(to);
        const names = to !== id && on && !on.reaction;
        if (names && kind > 7) made.set(id, { ...is.post(id), title: undefined, reaction: { target: to, emoji: "x", remove: false }, targetRef: `ref${to}` });
        else if (names && kind > 2 && !on.thread) made.set(id, is.reply(id, to));
        else made.set(id, is.post(id));
      }
      const deleted = new Set<number>();
      for (const [i, id] of ids.entries()) {
        const m = made.get(id);
        if (deleted.has(m.reaction?.target)) continue;
        all.set(id, m);
        is.keep(m);
        if (chance(8) === 0) {
          const gone = [...all.keys()][chance(all.size)];
          const was = all.get(gone);
          if (was.reaction || was.deleted) continue;
          deleted.add(gone);
          if (was.thread) {
            all.delete(gone);
            is.history.dropAnswered(is.place, 1, gone);
          } else {
            // Its place stays for the replies.
            all.set(gone, { ...was, deleted: true });
            is.history.empty(is.place, 1, gone, was.sender, was.ref, false, () => {});
          }
          for (const m of [...all.values()]) if (m.reaction?.target === gone) all.delete(m.id);
        }
        // The index begins somewhere in the middle, and is looked at since.
        if (i > 150 && chance(25) === 0) {
          await is.written();
          const { all: now } = await is.posts(1 + chance(20));
          if (JSON.stringify(now) !== JSON.stringify(expected())) return { at: i, now, expected: expected() };
        }
      }
      await is.written();
      const { all: now, total } = await is.posts(7);
      return JSON.stringify(now) === JSON.stringify(expected()) && total === now.length ? null : { at: -1, total, now, expected: expected() };
    }, seed);
    expect(wrong, `seed ${seed}`).toBeNull();
  }
});

test("another tab lists what this one keeps and deletes", async ({ tab }) => {
  const [one, two] = [await tab(), await tab()];
  await one.evaluate(async () => (is.keep(is.post(1), is.post(2), is.post(3)), is.written()));
  expect((await two.evaluate(() => is.posts())).all).toEqual([[3, 0, 0], [2, 0, 0], [1, 0, 0]]);
  await one.evaluate(async () => (is.keep(is.reply(4, 1)), is.written()));
  expect((await two.evaluate(() => is.posts())).all).toEqual([[1, 1, 4], [3, 0, 0], [2, 0, 0]]);
  await two.evaluate(async () => {
    is.history.drop(is.place, 1, 4);
    is.history.drop(is.place, 1, 3);
    await is.written();
  });
  expect((await one.evaluate(() => is.posts())).all).toEqual([[2, 0, 0], [1, 0, 0]]);
});

test("a forum is listed where a full disk has no room for its index", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    for (let id = 1; id <= 70; id++) is.keep(is.post(id));
    for (let id = 71; id <= 130; id++) is.keep(is.reply(id, 2));
    await is.written();
    is.full();
    const first = await is.posts();
    // One kept since is in it as well.
    is.keep(is.reply(131, 1));
    await is.written();
    return [first, await is.posts()];
  });
  expect(seen.map((s: any) => [s.all.length, s.all[0], s.total])).toEqual([
    [70, [2, 60, 130], 70],
    [70, [1, 1, 131], 70],
  ]);
});

test("a forum kept by 0.17.2 lists all its posts", async ({ context }) => {
  const page = await context.newPage();
  await page.goto(server.resolvedUrls!.local[0]);
  await page.evaluate(async () => {
    const { Store } = await import("/tests/data/store-0.17.2.js" as string);
    const store = await Store.open();
    await store.save({ home: "here.example" }, []);
    const history = await store.openHistory(() => {});
    const post = (id: number, more = {}) => ({ id, channel: 1, sender: "a", sentAt: id, serverTime: id * 10, text: `post ${id}`, title: `Post ${id}`, hash: `hash-of-${id}-`, attachments: [], ...more });
    for (let id = 1; id <= 60; id++) history.keep({ where: "here", root: "r" }, post(id));
    for (let id = 61; id <= 160; id++) history.keep({ where: "here", root: "r" }, post(id, { title: undefined, thread: { id: 5, hash: "hash-of-5-", time: 50 } }));
    while (history.unwritten().length > 0) await new Promise((done) => setTimeout(done, 5));
  });
  await page.reload();
  await page.evaluate(share);
  const { all } = await page.evaluate(() => is.posts());
  expect(all).toHaveLength(60);
  expect(all[0]).toEqual([5, 100, 160]);
});

test("the window lists posts a page at a time, then those of the server until one came", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    for (let id = 101; id <= 160; id++) is.keep(is.post(id));
    for (let id = 161; id <= 260; id++) is.keep(is.reply(id, 101));
    await is.written();
    // Eight pages of rows that show nothing lie before the last post.
    const server = (before: number) => {
      if (before === 0) return { next: 102, posts: [{ id: 101, at: 2600, replies: 100, lastReplyAt: 2600, lastReply: 260 }, { id: 102, at: 1020, replies: 0, lastReplyAt: 0, lastReply: 0 }] };
      if (before > 94) return { next: before - 1, posts: [] };
      if (before > 40) {
        w.add({ ...is.post(40), replies: 2, lastReplyAt: 420, lastReply: 42 });
        return { next: 0, posts: [{ id: 40, at: 420, replies: 2, lastReplyAt: 420, lastReply: 42 }] };
      }
      throw new Error("asked past the end");
    };
    const w = is.reading(server);
    await w.r.count();
    const first = [w.posts().length, w.posts()[0]];
    await w.r.up();
    const second = [w.posts().length, w.more()];
    await w.r.up();
    return { first, second, third: [w.posts().length, w.posts().at(-1), w.more()], total: w.r.span().posts.total, replies: w.list().filter((m: any) => m.thread).length };
  });
  expect(seen).toEqual({ first: [50, [101, 100]], second: [60, "more"], third: [61, [40, 2], null], total: 60, replies: 0 });
});

test("a forum whose past may not be read says so, and one whose server is away asks again", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    is.keep(is.post(500));
    await is.written();
    // The server names posts that never come: they can't be opened.
    let pages = 0;
    const shut = is.reading((before: number) => {
      pages++;
      const id = (before || 500) - 1;
      return { next: id, posts: [{ id, at: id * 10, replies: 0, lastReplyAt: 0, lastReply: 0 }] };
    });
    await shut.r.count();
    await shut.r.up();
    const first = [shut.more(), pages <= 11];
    let away = true;
    const gone = is.reading(() => (away ? null : { next: 0, posts: [] }));
    await gone.r.count();
    await gone.r.up();
    const offline = gone.more();
    away = false;
    gone.r.connected();
    await gone.r.up();
    return { first, offline, then: gone.more() };
  });
  expect(seen).toEqual({ first: ["unopened", true], offline: "failed", then: null });
});

test("a reply takes its post into the window and to the top, from wherever it was", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    for (let id = 1; id <= 200; id++) is.keep(is.post(id));
    await is.written();
    const w = is.reading();
    await w.r.count();
    const had = w.posts().some(([id]: number[]) => id === 1);
    const until = async (is: () => boolean) => {
      for (let i = 0; i < 200 && !is(); i++) await new Promise((done) => setTimeout(done, 10));
      return w.posts()[0];
    };
    const come = async (m: any) => {
      is.keep(m);
      w.add(m);
      w.r.arrived(m);
      await is.written();
      return until(() => w.posts()[0][0] === (m.thread?.id ?? m.id));
    };
    const after = await come(is.reply(201, 1));
    // The reply was there before its post.
    is.keep(is.reply(205, 204));
    await come(is.post(204));
    const late = await until(() => w.posts()[0][1] === 1);
    is.history.drop(is.place, 1, 205);
    await is.written();
    w.r.fewer([204]);
    return { had, after, late, less: await until(() => w.posts()[0][1] === 0) };
  });
  expect(seen).toEqual({ had: false, after: [1, 1], late: [204, 1], less: [204, 0] });
});

test("of the replies to a post it is known which are here, reactions and edits apart, in the index and without room for one", async ({ tab }) => {
  for (const full of [false, true]) {
    const page = await tab();
    const seen = await page.evaluate(async (full) => {
      if (full) is.full();
      is.history.forget("here");
      is.keep(is.post(1), is.reply(2, 1), is.reply(3, 1), { ...is.post(4), title: undefined, reaction: { target: 2, emoji: "x", custom: null, remove: false } });
      is.keep({ ...is.post(5), replies: 4, lastReplyAt: 80, lastReply: 8 }, is.reply(6, 5), is.reply(9, 5));
      await is.written();
      const read = async () => Object.fromEntries((await is.history.posts(is.place, 1, null, 50)).posts.map((p: any) => [p.id, p.here]));
      const first = await read();
      await is.history.told(is.place, 1, [{ id: 1, replies: 3, lastReplyAt: 40, lastReply: 4 }]);
      return [first[5], (await read())[1]];
    }, full);
    expect(seen).toEqual([{ replies: 2, all: 1, of: 4, upTo: 8 }, { replies: 2, all: 3, of: 3, upTo: 4 }]);
    await page.close();
  }
});

test("where nothing is kept, a forum is listed from its server", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const w = is.reading((before: number) => {
      const ids = before === 0 ? [9, 8] : [7];
      ids.forEach((id) => w.add(is.post(id)));
      return { next: before === 0 ? 8 : 0, posts: ids.map((id) => ({ id, at: id * 10, replies: id === 9 ? 3 : 0, lastReplyAt: id === 9 ? 95 : 0, lastReply: id === 9 ? 12 : 0 })) };
    }, false);
    await w.r.count();
    await w.r.up();
    await w.r.up();
    const m = is.reply(20, 7);
    w.add(m);
    w.r.arrived(m);
    return [w.posts(), w.more()];
  });
  expect(seen).toEqual([[[7, 1], [9, 3], [8, 0]], null]);
});

test("the newest word of the server on a post's replies counts, also where it is lower", async ({ tab }) => {
  for (const full of [false, true]) {
    const page = await tab();
    const seen = await page.evaluate(async (full) => {
      if (full) is.full();
      is.history.forget("here");
      is.keep(is.post(1), is.post(2));
      await is.written();
      await is.posts();
      const said = async (replies: number, lastReplyAt: number, lastReply: number) => {
        await is.history.told(is.place, 1, [{ id: 1, replies, lastReplyAt, lastReply }]);
        return (await is.posts()).all;
      };
      const out = [await said(5, 1000, 100), await said(1, 500, 50), await said(0, 0, 0), await said(1, 10 ** 12, 60), await said(1, 70, 7)];
      // In the same second as the last that the server counted.
      is.keep({ ...is.reply(8, 1), serverTime: 70 });
      await is.written();
      return [...out, (await is.posts()).all];
    }, full);
    expect(seen).toEqual([
      [[1, 5, 100], [2, 0, 0]],
      [[1, 1, 50], [2, 0, 0]],
      [[2, 0, 0], [1, 0, 0]],
      [[1, 1, 60], [2, 0, 0]],
      [[1, 1, 7], [2, 0, 0]],
      [[1, 2, 8], [2, 0, 0]],
    ]);
    await page.close();
  }
});

test("a reaction in a thread that is all here moves its post nowhere, and is no reply", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    is.keep(is.post(1), is.post(2), is.reply(3, 1), is.reply(4, 2), { ...is.post(5), title: undefined, reaction: { target: 3, emoji: "x", custom: null, remove: false } });
    await is.written();
    await is.posts();
    await is.history.told(is.place, 1, [{ id: 1, replies: 2, lastReplyAt: 50, lastReply: 5 }, { id: 2, replies: 1, lastReplyAt: 40, lastReply: 4 }]);
    return (await is.posts()).all;
  });
  expect(seen).toEqual([[2, 1, 4], [1, 1, 3]]);
});

test("after a reconnect in a long forum the server is asked past what is known, to its last post", async ({ tab }) => {
  test.setTimeout(120_000);
  const page = await tab();
  const seen = await page.evaluate(async () => {
    // Between the posts lie reactions to them, which the server lists as well.
    const all: any[] = [];
    for (let id = 11; id <= 1410; id++) all.push(id > 700 && id <= 1300 ? { ...is.post(id), title: undefined, reaction: { target: 11, emoji: "x", custom: null, remove: false } } : is.post(id));
    is.keep(...all);
    await is.written();
    // Those before are the server's alone.
    const old = Array.from({ length: 10 }, (_, i) => is.post(i + 1));
    const server = (before: number) => {
      const page = [...old, ...all].filter((m) => !before || m.id < before).slice(-50).reverse();
      for (const m of page) if (m.id <= 10) (is.keep(m), w.add(m));
      return { next: page.at(-1).id === 1 ? 0 : page.at(-1).id, posts: page.map((m) => ({ id: m.id, at: m.serverTime, replies: 0, lastReplyAt: 0, lastReply: 0 })) };
    };
    const w = is.reading(server);
    const to = async () => {
      for (let i = 0; i < 60 && w.more() !== null && w.more() !== "unopened"; i++) await w.r.up();
      return [w.posts().length, w.more()];
    };
    await w.r.count();
    const first = await to();
    const asked = w.asked.length;
    w.r.connected();
    return { first, again: await to(), few: w.asked.length - asked };
  });
  expect(seen.first).toEqual([810, null]);
  expect(seen.again).toEqual([810, null]);
  expect(seen.few).toBeLessThan(4);
});

test("few posts in a long forum are listed before all of it was looked through, and one the server doesn't name after", async ({ tab }) => {
  test.setTimeout(120_000);
  const page = await tab();
  const seen = await page.evaluate(async () => {
    for (let id = 1; id <= 40; id++) is.keep(is.post(id));
    for (let id = 41; id <= 8000; id++) is.keep(is.reply(id, 40));
    await is.written();
    const posts = Array.from({ length: 40 }, (_, i) => 40 - i).filter((id) => id !== 20);
    const w = is.reading(() => ({ next: 0, posts: posts.map((id) => ({ id, at: id === 40 ? 80_000 : id * 10, replies: id === 40 ? 7960 : 0, lastReplyAt: id === 40 ? 80_000 : 0, lastReply: id === 40 ? 8000 : 0 })) }));
    // As the worker has it once all is looked through.
    is.history.counted = () => (w.r.refresh ?? w.r.counted).call(w.r);
    const began = w.r.count();
    const until = async (is: () => boolean) => {
      for (let i = 0; i < 3000 && !is(); i++) await new Promise((done) => setTimeout(done, 10));
    };
    await until(() => w.posts().length >= 39);
    const early = [w.posts().length, w.r.span().posts.total];
    await began;
    await until(() => w.r.span().posts.total !== null);
    return { early, late: [w.posts().length, w.posts()[0], w.r.span().posts] };
  });
  expect(seen).toEqual({ early: [39, null], late: [40, [40, 7960], { until: null, total: 40, given: [{ from: 0, to: Number.MAX_SAFE_INTEGER, since: 0 }], asking: null, sort: "activity", headlined: false }] });
});

test("an index that isn't of what is kept is made anew at the next start", async ({ tab }) => {
  const one = await tab();
  await one.evaluate(async () => {
    is.keep(is.post(1), is.post(2), is.reply(3, 1));
    await is.written();
    for (let i = 0; i < 100 && (await is.posts()).total === null; i++) await new Promise((done) => setTimeout(done, 10));
    await new Promise<void>((done) => {
      const asked = indexedDB.open("moose-history");
      asked.onsuccess = () => {
        const tx = asked.result.transaction("meta", "readwrite");
        const meta = tx.objectStore("meta");
        const keys = meta.getAllKeys();
        keys.onsuccess = () => {
          const at = (k: any) => Array.isArray(k) && ((k[0] === "of" && k[2] === 2) || (k[0] === "active" && k[3] === 2));
          for (const k of keys.result.filter(at)) meta.delete(k);
        };
        tx.oncomplete = () => (asked.result.close(), done());
      };
    });
  });
  const two = await tab();
  await two.evaluate(() => is.posts());
  await expect.poll(() => two.evaluate(async () => (await is.posts()).all)).toEqual([[1, 1, 3], [2, 0, 0]]);
});

test("at the browser's limit an index goes before any message, and is kept in memory from then on", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    for (let id = 1; id <= 200; id++) is.keep(is.post(id));
    await is.written();
    await is.posts();
    // There is room again once the index went.
    const { put, delete: remove } = IDBObjectStore.prototype;
    let room = false;
    IDBObjectStore.prototype.delete = function (key: any) {
      if (Array.isArray(key) && key[0] === "forum") room = true;
      return remove.call(this, key);
    };
    IDBObjectStore.prototype.put = function (value: any, key?: any) {
      if (this.name === "messages" && !room) throw new DOMException("full", "QuotaExceededError");
      return key === undefined ? put.call(this, value) : put.call(this, value, key);
    };
    is.keep(is.reply(201, 5));
    await is.written();
    const { all, total } = await is.posts();
    return [all.length, all[0], total, await is.history.count(is.place, 1, Infinity)];
  });
  expect(seen).toEqual([200, [5, 1, 201], 200, 201]);
});

test("where a full disk has no room for an index, a new message doesn't have the forum read again", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    for (let id = 1; id <= 1500; id++) is.keep(is.post(id));
    await is.written();
    is.full();
    await is.posts();
    let opened = 0;
    const { decrypt } = SubtleCrypto.prototype;
    SubtleCrypto.prototype.decrypt = function (...all: any) {
      opened++;
      return (decrypt as any).apply(this, all);
    };
    const first = [];
    for (let id = 1501; id <= 1503; id++) {
      is.keep(is.reply(id, id - 1500));
      await is.written();
      first.push((await is.history.posts(is.place, 1, null, 50)).posts[0].id);
    }
    return { first, few: opened < 500 };
  });
  expect(seen).toEqual({ first: [1, 2, 3], few: true });
});

test("a thread of more replies than are held at once is read back to its first, and one of them is gone to", async ({ tab }) => {
  test.setTimeout(120_000);
  const page = await tab();
  const seen = await page.evaluate(async () => {
    is.keep(is.post(1), is.post(2));
    for (let id = 3; id <= 3002; id++) is.keep(is.reply(id, id % 2 ? 1 : 2));
    is.keep({ ...is.post(3003), title: undefined, reaction: { target: 5, emoji: "x", custom: null, remove: false } });
    await is.written();
    const w = is.thread(1);
    let known = false;
    is.history.counted = () => void w.r.refresh().then(() => (known = true));
    await w.r.start();
    const held = w.shown().length;
    while (!known) await new Promise((done) => setTimeout(done, 10));
    const first = [w.shown().length, w.shown().at(-1), w.span.before];
    let most = 0;
    let whole = true;
    for (let i = 0; i < 30 && w.span.before > 0; i++) {
      const all = w.shown();
      await w.r.up({ from: all[0], to: all[20] });
      const now = w.shown();
      most = Math.max(most, now.length);
      whole &&= now.every((id: number, i: number) => i === 0 || id === now[i - 1] + 2 || id === w.span.gap?.before);
    }
    const back = [w.shown()[0], whole, most <= 1300, w.list().includes(3003)];
    await w.r.rest();
    const rested = [w.shown().length <= 500, w.span.gap];
    const to = [await w.r.jump({ id: 701 }), w.shown().includes(701), w.span.before];
    const root = [await w.r.jump({ id: 1 }), await w.r.jump({ rank: 0 }), w.shown()[0], w.span.before];
    return { held, first, back, rested, to, root, none: await w.r.jump({ id: 702 }) };
  });
  expect(seen).toEqual({
    held: 200,
    first: [200, 3001, 1300],
    back: [3, true, true, true],
    rested: [true, null],
    to: [701, true, 230],
    root: [1, 3, 3, 0],
    none: null,
  });
});

test("replies the server has are read without a gap, whatever was lost of the connection meanwhile", async ({ tab }) => {
  test.setTimeout(120_000);
  for (const kept of [true, false]) {
    const page = await tab();
    const seen = await page.evaluate(async (kept) => {
      const replies = Array.from({ length: 1200 }, (_, i) => is.reply(i + 10, 1));
      if (kept) {
        // Kept from the time before, with some missing between.
        is.keep(is.post(1), ...replies.filter((m) => m.id >= 700 && m.id < 720));
        await is.written();
      }
      const now = replies.filter((m) => m.id < 1000);
      const w = is.thread(1, now, kept);
      const settle = async () => {
        for (let was = -1; was !== w.asked.length; ) {
          was = w.asked.length;
          await new Promise((done) => setTimeout(done, 30));
        }
      };
      const up = async () => {
        const all = w.shown();
        await w.r.up({ from: all[0] ?? Infinity, to: all[10] ?? Infinity });
        await settle();
      };
      await w.r.start();
      await settle();
      for (let i = 0; i < 2; i++) await up();
      w.away = true;
      await up();
      await up();
      const offline = w.more();
      // Meanwhile a hundred came, of which the newest reach this device.
      now.push(...replies.filter((m) => m.id >= 1000));
      for (const m of replies.slice(-120)) w.come(m);
      w.away = false;
      w.r.connected();
      await settle();
      for (let i = 0; i < 40 && (w.span.before > 0 || w.more() !== null); i++) await up();
      const missing: number[] = [];
      const all = new Set(w.shown());
      const { gap } = w.span;
      for (const { id } of replies) if (!all.has(id) && !(gap && id > gap.after && id < gap.before)) missing.push(id);
      return { offline, missing, first: w.shown()[0], more: w.more() };
    }, kept);
    expect(seen, kept ? "kept" : "nothing kept").toEqual({ offline: "failed", missing: [], first: 10, more: null });
    await page.close();
  }
});

test("a reply gone to that only the server has is read back to, and one lost here is asked for again", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const replies = Array.from({ length: 500 }, (_, i) => is.reply(i + 10, 1));
    is.keep(is.post(1), ...replies.filter((m) => m.id >= 400));
    await is.written();
    const w = is.thread(1, replies);
    await w.r.start();
    const to = await w.r.jump({ id: 150 });
    const shown = w.shown().includes(150);
    const none = await w.r.jump({ id: 5000 });
    // Gone from the disk, as where that was full.
    is.history.drop(is.place, 1, 505);
    await is.written();
    w.goes(505);
    w.r.connected();
    for (let i = 0; i < 200 && w.lost.length === 0; i++) await new Promise((done) => setTimeout(done, 10));
    return { to, shown, none, lost: w.lost };
  });
  expect(seen).toEqual({ to: 150, shown: true, none: null, lost: [505] });
});

test("a reply far back is gone to while the channel isn't looked through yet, with and without the server", async ({ tab }) => {
  for (const [count, online] of [[4000, true], [4000, false], [1500, false]] as const) {
    const page = await tab();
    const seen = await page.evaluate(
      async ([count, online]) => {
        is.history.forget("here");
        const replies = [is.reply(6, 5), is.reply(7, 5)];
        for (let id = 1; id <= count; id++) is.keep(id === 6 || id === 7 ? replies[id - 6] : is.post(id));
        await is.written();
        const w = is.thread(5, replies);
        w.away = !online;
        void w.r.start();
        const to = await w.r.jump({ id: 6 });
        return { to, shown: w.shown(), none: await w.r.jump({ id: 9 }) };
      },
      [count, online] as const,
    );
    expect(seen, `${count}, ${online ? "online" : "offline"}`).toEqual({ to: 6, shown: [6, 7], none: null });
    await page.close();
  }
});

test("replies the server gives show at once, before this device has looked through its channel", async ({ tab }) => {
  test.setTimeout(120_000);
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const replies = [is.reply(6, 5), is.reply(9000, 5)];
    for (let id = 1; id <= 9000; id++) is.keep(replies.find((m) => m.id === id) ?? is.post(id));
    await is.written();
    const w = is.thread(5, replies);
    let whole = false;
    is.history.counted = () => ((whole = true), void w.r.refresh());
    void w.r.start();
    while (w.shown().length < 2) await new Promise((done) => setTimeout(done, 1));
    const early = [w.shown(), whole, w.silent([6, 9000])];
    while (!whole) await new Promise((done) => setTimeout(done, 10));
    await new Promise((done) => setTimeout(done, 100));
    return { early, late: [w.shown(), w.span.before, w.more()] };
  });
  expect(seen).toEqual({ early: [[6, 9000], false, []], late: [[6, 9000], 0, null] });
});

test("a connection that is back before its loss was noticed has the server asked again", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const until = async (so: () => boolean) => {
      for (let i = 0; i < 300 && !so(); i++) await new Promise((done) => setTimeout(done, 10));
    };
    const replies = Array.from({ length: 300 }, (_, i) => is.reply(i + 10, 1));
    is.keep(is.post(1), ...replies.slice(0, 5));
    await is.written();
    const w = is.thread(1, replies);
    w.held = [];
    await w.r.start();
    await until(() => w.held.length === 1);
    const cut = w.held.splice(0);
    w.held = null;
    w.r.connected();
    cut[0](false);
    await until(() => w.shown().length === 300 && w.more() !== "asking");
    const thread = [w.shown().length, w.more()];
    if (thread[0] !== 300) return { thread };

    // A forum: another reply, and one more post.
    let go: ((answer: object | null) => void) | null = null;
    const f = is.reading(() => {
      if (!go) return new Promise((done) => (go = done));
      f.add(is.post(900));
      return { next: 0, posts: [{ id: 900, at: 9000, replies: 0, lastReplyAt: 0, lastReply: 0 }, { id: 1, at: 10_000, replies: 400, lastReplyAt: 10_000, lastReply: 1000 }] };
    });
    await f.r.count();
    await until(() => !!go);
    f.r.connected();
    go!(null);
    // `more` is null before the server's count is in: it is read from the store after.
    await until(() => f.posts().length === 2 && f.more() === null && f.posts().some(([id, replies]: number[]) => id === 1 && replies === 400));
    return { thread, forum: [f.posts(), f.more()] };
  });
  expect(seen).toEqual({ thread: [300, "more"], forum: [[[1, 400], [900, 0]], null] });
});

test("replies missing among those listed are said to be, and are asked for again", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const until = async (so: () => boolean) => {
      for (let i = 0; i < 300 && !so(); i++) await new Promise((done) => setTimeout(done, 10));
    };
    const replies = Array.from({ length: 600 }, (_, i) => is.reply(i + 10, 1));
    is.keep(is.post(1), ...replies.slice(0, 50));
    await is.written();
    const w = is.thread(1, replies);
    w.held = [];
    await w.r.start();
    for (const answers of [true, false]) {
      await until(() => w.held.length === 1);
      w.held.splice(0)[0](answers);
    }
    await until(() => w.more() === "failed");
    const lost = [w.shown().filter((id: number) => id > 55 && id < 515), w.holes(), w.more(), w.silent(replies.map((m) => m.id))];
    w.held = null;
    await w.r.up({ from: 0, to: 0 });
    await until(() => w.shown().length === 600 && w.more() !== "asking");
    return { lost, then: [w.shown().length, w.more()] };
  });
  expect(seen).toEqual({ lost: [[56, 57, 58, 59, 510, 511, 512, 513, 514], [[2, 509]], "failed", []], then: [600, null] });
});

test("two tabs that read one thread each list what the other keeps and deletes", async ({ tab }) => {
  const [one, two] = [await tab(), await tab()];
  await one.evaluate(async () => {
    is.keep(is.post(1), ...[2, 3, 4].map((id) => is.reply(id, 1)));
    await is.written();
  });
  for (const page of [one, two])
    await page.evaluate(async () => {
      const replies = [2, 3, 4, 5, 6].map((id) => is.reply(id, 1));
      (globalThis as any).w = is.thread(1, replies);
      [2, 3, 4, 5, 6].forEach((id) => w.gave(id));
      // Nothing of 5 and 6 before they are there.
      w.away = true;
      await w.r.start();
    });
  // The first keeps two more, which the server gave the second as well, whose
  // own were lost: it finds them on the disk.
  await one.evaluate(async () => (w.come(is.reply(5, 1)), w.come(is.reply(6, 1)), is.written()));
  const shown = (page: Page) =>
    page.evaluate(async () => {
      w.away = false;
      w.r.connected();
      for (let i = 0; i < 300 && (w.more() !== null || w.shown().length < 5); i++) await new Promise((done) => setTimeout(done, 10));
      return [w.shown(), w.lost, w.more()];
    });
  expect(await shown(two)).toEqual([[2, 3, 4, 5, 6], [], null]);
  expect(await shown(one)).toEqual([[2, 3, 4, 5, 6], [], null]);
  // One deleted in the first is told to the second, and stays away there.
  await one.evaluate(async () => (is.history.drop(is.place, 1, 3), w.goes(3), is.written()));
  expect(
    await two.evaluate(async () => {
      w.goes(3);
      await w.r.refresh();
      return w.shown();
    }),
  ).toEqual([2, 4, 5, 6]);
});

test("a thread left with its community while its server is asked changes nothing, and is read anew once joined again", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const until = async (so: () => boolean) => {
      for (let i = 0; i < 300 && !so(); i++) await new Promise((done) => setTimeout(done, 10));
    };
    const failed: string[] = [];
    addEventListener("unhandledrejection", (e) => failed.push(String(e.reason)));
    const replies = Array.from({ length: 250 }, (_, i) => is.reply(i + 10, 1));
    is.keep(is.post(1), ...replies.slice(0, 150));
    await is.written();
    const old = is.thread(1, replies);
    old.held = [];
    await old.r.start();
    await until(() => old.held.length === 1);
    const went = old.r.jump({ id: 10 });
    old.live = false;
    is.history.forget("here");
    const [spans, was] = [old.spans.length, old.shown()];
    old.held.splice(0)[0](false);
    await went;
    await new Promise((done) => setTimeout(done, 100));
    const left = [old.spans.length - spans, JSON.stringify(old.shown()) === JSON.stringify(was), old.asked.length];

    is.keep(is.post(1));
    await is.written();
    const now = is.thread(1, replies);
    await now.r.start();
    for (let i = 0; i < 50 && (now.span.before > 0 || now.more() !== null); i++) {
      await now.r.up({ from: now.shown()[0] ?? Infinity, to: now.shown()[15] ?? Infinity });
      await new Promise((done) => setTimeout(done, 5));
    }
    return { failed, left, now: [now.shown().length, now.shown()[0], now.span.before, now.more(), now.lost] };
  });
  expect(seen).toEqual({ failed: [], left: [0, true, 1], now: [250, 10, 0, null, []] });
});

test("an index that lost a reply is made anew as its thread is opened, looked through whole or in part", async ({ tab }) => {
  for (const count of [10, 3000]) {
    const one = await tab();
    await one.evaluate(async (count) => {
      is.history.forget("here");
      const root = count - 5;
      for (let id = 1; id <= count; id++) is.keep(id > root ? is.reply(id, root) : is.post(id));
      await is.written();
      const w = is.thread(root);
      await w.r.start();
      await new Promise((done) => setTimeout(done, 500));
      await new Promise<void>((done) => {
        const asked = indexedDB.open("moose-history");
        asked.onsuccess = () => {
          const tx = asked.result.transaction("meta", "readwrite");
          const meta = tx.objectStore("meta");
          const keys = meta.getAllKeys();
          keys.onsuccess = () => {
            for (const k of keys.result as any[]) if (Array.isArray(k) && ((k[0] === "of" && k[2] === root + 3) || (k[0] === "on" && k[3] === root + 3))) meta.delete(k);
          };
          tx.oncomplete = () => (asked.result.close(), done());
        };
      });
    }, count);
    await one.close();
    const two = await tab();
    const seen = await two.evaluate(async (count) => {
      const w = is.thread(count - 5);
      is.history.counted = () => void w.r.refresh();
      await w.r.start();
      for (let i = 0; i < 300 && w.shown().length < 5; i++) await new Promise((done) => setTimeout(done, 10));
      return w.shown();
    }, count);
    expect(seen, `${count}`).toEqual([4, 3, 2, 1, 0].map((n) => count - n));
    await two.close();
  }
});

for (const seed of [1, 2, 3, 4, 5, 6]) {
  test(`whatever happens as a thread is read, no reply is missing without a word (seed ${seed})`, async ({ tab }) => {
    test.setTimeout(180_000);
    const page = await tab();
    const seen = await page.evaluate(async (seed) => {
      let x = seed;
      const chance = (n: number) => ((x = (x * 48271) % 2147483647), x % n);
      const failed: string[] = [];
      addEventListener("unhandledrejection", (e) => failed.push(String(e.reason)));
      const [last, root] = [3000 + chance(3000), 5];
      const server: any[] = [];
      const only: number[] = [];
      for (let id = 1; id <= last; id++) {
        const reply = id > root && (id < 40 || chance(6) === 0);
        const m = reply ? is.reply(id, root) : is.post(id);
        // Some are only here, or only there, or in neither's order.
        const where = id === root ? 1 : chance(id > last / 2 ? 8 : 3);
        if (where > 0 || !reply) is.keep(m);
        if (reply && where !== 2) server.push(m);
        else if (reply) only.push(id);
      }
      await is.written();
      const w = is.thread(root, server);
      w.size = 20 + chance(100);
      let whole = false;
      is.history.counted = () => ((whole = true), void w.r.refresh());
      const rest = () => new Promise((done) => setTimeout(done, chance(3) ? chance(30) : 0));
      const wrong: string[] = [];
      const steps: string[] = [];
      const running: Promise<unknown>[] = [];
      let next = last;
      // Those that came while the connection was gone, as the app says that it is.
      const unheard = new Set<number>();
      const anew = () => (unheard.clear(), w.r.connected());
      const look = async () => {
        if (!w.span) return;
        const now = () => w.silent(server.map((m) => m.id).filter((id) => !unheard.has(id)));
        let silent = now();
        // Those given a moment ago are still being read from the disk.
        for (let i = 0; i < 1000 && silent.length > 0; i++) (await new Promise((done) => setTimeout(done, 5)), (silent = now()));
        if (silent.length > 0) wrong.push(`${steps.slice(-4).join(", ")}: ${silent.slice(0, 5)} ${JSON.stringify(w.span)}`);
      };
      const does = async (name: string, act: () => unknown) => {
        steps.push(name);
        const done = Promise.resolve(act()).catch((e) => failed.push(`${name}: ${e}`));
        running.push(done);
        await Promise.race([done, new Promise((done) => setTimeout(done, 50))]);
        await rest();
        await look();
      };
      const around = () => {
        const all = w.shown();
        const i = chance(Math.max(1, all.length));
        return { from: all[i] ?? Infinity, to: all[Math.min(all.length - 1, i + 15)] ?? Infinity };
      };
      void w.r.start();
      for (let i = 0; i < 70 && wrong.length === 0; i++) {
        const what = chance(12);
        if (what < 3) await does("up", () => w.r.up({ from: w.shown()[0] ?? Infinity, to: w.shown()[15] ?? Infinity }));
        else if (what === 3) await does("down", () => w.r.down(around()));
        else if (what === 4) await does("the oldest", () => w.r.jump({ id: server[chance(3)].id }));
        else if (what === 5) await does("any", () => w.r.jump({ id: server[chance(server.length)].id }));
        else if (what === 6) await does("by rank", () => w.r.jump({ rank: chance(50) }));
        else if (what === 7) await does("held", () => (w.held ??= []));
        else if (what === 8)
          await does("cut", () => {
            const cut = w.held?.splice(0) ?? [];
            w.held = null;
            w.away = false;
            // Back before or after the loss is noticed.
            if (chance(2)) (anew(), cut.forEach((go: any) => go(false)));
            else (cut.forEach((go: any) => go(false)), anew());
          });
        else if (what === 9) await does("a page lost", () => w.held?.splice(0).forEach((go: any) => go(chance(2) === 0)));
        else if (what === 10)
          await does("one arrives", () => {
            const m = is.reply((next += 1), root);
            server.push(m);
            if (w.away) unheard.add(m.id);
            else w.come(m);
          });
        else await does(w.away ? "back" : "away", () => ((w.away = !w.away), w.away || anew()));
      }
      const held = w.held?.splice(0) ?? [];
      w.held = null;
      w.away = false;
      held.forEach((go: any) => go(false));
      anew();
      for (let i = 0; i < 1000 && !whole; i++) await new Promise((done) => setTimeout(done, 20));
      // One still on its way would move the window later.
      await Promise.all(running);
      await w.r.rest();
      const all = new Set<number>();
      for (let i = 0; i < 400; i++) {
        w.shown().forEach((id: number) => all.add(id));
        if (w.span.before === 0 && w.more() === null) break;
        await w.r.up({ from: w.shown()[0] ?? Infinity, to: w.shown()[15] ?? Infinity });
        await new Promise((done) => setTimeout(done, 5));
      }
      await look();
      return { failed, wrong, missing: [...server.map((m) => m.id), ...only].filter((id) => !all.has(id)).slice(0, 5) };
    }, seed);
    expect(seen).toEqual({ failed: [], wrong: [], missing: [] });
  });
}

/// How the replies on this device stand to its server's as a thread is opened.
const STARTS = ["empty", "only old", "only new", "a hole", "nothing kept", "all disappeared"] as const;
for (const start of STARTS)
  for (const seed of [1, 2]) {
    test(`a thread that begins with ${start} is whole or says where it isn't, through sleep and reconnecting (seed ${seed})`, async ({ tab }) => {
      test.setTimeout(120_000);
      const page = await tab();
      const seen = await page.evaluate(
        async ([start, seed]) => {
          let x = seed * 7919 + start.length;
          const chance = (n: number) => ((x = (x * 48271) % 2147483647), x % n);
          const failed: string[] = [];
          addEventListener("unhandledrejection", (e) => failed.push(String(e.reason)));
          const root = 5;
          const over = { sentAt: 100, received: 100, disappearsAfter: 50 };
          let next = root;
          const some = (n: number) => Array.from({ length: n }, () => is.reply((next += 1 + chance(3)), root));
          const server = start === "empty" ? [] : some(350);
          const here = {
            empty: () => [],
            "only old": () => server.slice(0, 40),
            "only new": () => server.slice(-40),
            "a hole": () => [...server.slice(0, 30), ...server.slice(-30)],
            "nothing kept": () => [],
            "all disappeared": () => server.splice(0).map((m: any) => ({ ...m, ...over })),
          }[start]();
          if (start === "all disappeared") {
            // Those before them don't.
            const old = [1, 2, 3].map((n) => is.reply(root + n, root));
            const first = here[0].id;
            here.forEach((m: any, i: number) => (here[i] = { ...is.reply(m.id + 10, root), ...over }));
            here.unshift(...old);
            next += 10;
            if (first + 10 <= root + 3) throw new Error("they lie over each other");
          }
          is.history.over = () => 150;
          is.keep(is.post(root), ...here);
          await is.written();
          const w = is.thread(root, server, start !== "nothing kept");
          const wrong: string[] = [];
          const steps: string[] = [];
          const unheard = new Set<number>();
          const settle = async () => {
            for (let was = "", same = 0; same < 4; ) {
              await new Promise((done) => setTimeout(done, 15));
              const now = `${w.asked.length} ${w.reads} ${w.spans.length}`;
              same = now === was ? same + 1 : 0;
              was = now;
              // What never ends is told by the bound.
              if (w.reads > 5000) return;
            }
          };
          const kept = here.filter((m: any) => !m.disappearsAfter).map((m: any) => m.id);
          let connects = 1;
          const step = async (name: string, act: () => unknown) => {
            steps.push(name);
            const [asked, reads] = [w.asked.length, w.reads];
            const done = Promise.resolve(act()).catch((e) => failed.push(`${name}: ${e}`));
            await settle();
            await Promise.race([done, new Promise((done) => setTimeout(done, 2000))]);
            const at = steps.slice(-5).join(", ");
            const silent = w.silent([...new Set([...server.map((m: any) => m.id), ...kept])].filter((id) => !unheard.has(id)));
            if (silent.length > 0) wrong.push(`${at}: ${silent.length} missing, as ${silent.slice(0, 3)}, ${JSON.stringify(w.span)}`);
            const pages = Math.ceil(server.length / w.size) + 2;
            if (w.asked.length - asked > pages) wrong.push(`${at}: asked ${w.asked.length - asked} times`);
            if (w.shown().length === 0 && w.span.before > 0) wrong.push(`${at}: nothing shows of those kept`);
            if (w.reads - reads > 30) wrong.push(`${at}: read ${w.reads - reads} times`);
          };
          const up = () => w.r.up({ from: w.shown()[0] ?? root, to: w.shown()[15] ?? root });
          if (start === "all disappeared") w.away = true;
          await step("opened", () => w.r.start());
          for (let i = 0; i < 30 && wrong.length === 0; i++) {
            const what = i === 0 ? 0 : chance(6);
            if (what === 0)
              await step("sleep", () => {
                // More than a page of them comes meanwhile, or a few.
                for (const m of some(chance(2) ? 3 : 206)) (server.push(m), unheard.add(m.id));
                unheard.clear();
                w.away = false;
                connects += 1;
                w.r.connected();
              });
            else if (what === 1) await step("offline", () => (w.away = true));
            else if (what === 2) await step("connected", () => ((w.away = false), w.r.connected()));
            else if (what === 3 && !w.away) await step("one arrives", () => some(1).forEach((m: any) => (server.push(m), w.come(m))));
            else if (what === 4) await step("again", () => w.r.up({ from: 0, to: 0 }));
            else await step("up", up);
          }
          w.away = false;
          w.r.connected();
          await settle();
          await w.r.rest();
          const all = new Set<number>();
          for (let i = 0; i < 100; i++) {
            w.shown().forEach((id: number) => all.add(id));
            if (w.span.before === 0 && w.more() === null) break;
            await up();
            await settle();
          }
          return { failed, wrong, missing: [...server.map((m: any) => m.id), ...kept].filter((id) => !all.has(id)).slice(0, 5) };
        },
        [start, seed] as const,
      );
      expect(seen).toEqual({ failed: [], wrong: [], missing: [] });
    });
  }

test("a thread without replies says what it lacks once many came while this device slept", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const wait = () => new Promise((done) => setTimeout(done, 200));
    is.keep(is.post(5));
    await is.written();
    const server: any[] = [];
    const w = is.thread(5, server);
    await w.r.start();
    await wait();
    const whole = w.more();
    server.push(...Array.from({ length: 300 }, (_, i) => is.reply(6 + i, 5)));
    w.r.connected();
    await wait();
    const first = [w.shown().length, w.silent(server.map((m) => m.id)).length];
    for (let i = 0; i < 3; i++) (await w.r.up({ from: w.shown()[0], to: w.shown()[9] }), await wait());
    return { whole, first, then: [w.shown().length, w.more()] };
  });
  expect(seen).toEqual({ whole: null, first: [100, 0], then: [300, null] });
});

test("replies that all disappeared are passed over for those before them, without a server too", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    is.history.over = () => 150;
    is.keep(is.post(5), ...[6, 7, 8].map((id) => is.reply(id, 5)), ...Array.from({ length: 450 }, (_, i) => ({ ...is.reply(9 + i, 5), sentAt: 100, received: 100, disappearsAfter: 50 })));
    await is.written();
    const w = is.thread(5, []);
    w.away = true;
    void w.r.start();
    await new Promise((done) => setTimeout(done, 1500));
    return { shown: w.shown(), before: w.span?.before, few: w.reads < 12 };
  });
  expect(seen).toEqual({ shown: [6, 7, 8], before: 0, few: true });
});

test("a forum whose server goes on to name no post is asked only so often, then says so and goes on when asked", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    is.keep(is.post(5));
    await is.written();
    let pages = 0;
    const w = is.reading(async (before: number) => (await new Promise((done) => setTimeout(done, 1)), pages++, { next: (before || 1_000_000) - 2000, posts: [] }));
    const wait = () => new Promise((done) => setTimeout(done, 400));
    void w.r.count();
    await wait();
    const first = [pages, w.more(), w.posts().length];
    void w.r.up();
    await wait();
    return { first, then: [pages, w.more()] };
  });
  expect(seen).toEqual({ first: [10, "failed", 1], then: [20, "failed"] });
});

for (const start of ["empty", "only old", "only new", "a hole", "nothing kept", "all disappeared"] as const)
  for (const seed of [1, 2]) {
    test(`a forum that begins with ${start} is whole or says that it isn't, through sleep and reconnecting (seed ${seed})`, async ({ tab }) => {
      test.setTimeout(120_000);
      const page = await tab();
      const seen = await page.evaluate(
        async ([start, seed]) => {
          const { nextBefore, lacksAmong } = await import("/src/shared/ranges.ts" as string);
          let x = seed * 7919 + start.length;
          const chance = (n: number) => ((x = (x * 48271) % 2147483647), x % n);
          let next = 0;
          /// The posts on the server, each with the number of its newest reply and how many it has.
          const server = new Map<number, { id: number; last: number; replies: number }>();
          const some = (n: number) => Array.from({ length: n }, () => (server.set((next += 1), { id: next, last: 0, replies: 0 }), next));
          const answered = (n: number) => {
            const ids = [...server.keys()];
            if (ids.length > 0) for (let i = 0; i < n; i++) Object.assign(server.get(ids[chance(ids.length)])!, { last: (next += 1) }).replies += 1;
          };
          const all = start === "empty" ? [] : some(180);
          const over = { sentAt: 100, received: 100, disappearsAfter: 50 };
          is.history.over = () => 150;
          if (start === "all disappeared") all.forEach((id) => (is.keep({ ...is.post(id), ...over }), server.delete(id)));
          else {
            const here = { empty: [], "nothing kept": [], "only old": all.slice(0, 40), "only new": all.slice(-40), "a hole": [...all.slice(0, 30), ...all.slice(-30)] }[start];
            is.keep(...here.map((id) => is.post(id)));
            answered(30);
          }
          await is.written();
          const kept = start !== "nothing kept";
          const active = (p: { id: number; last: number }) => Math.max(p.id, p.last);
          let away = false;
          let asked = 0;
          const w = is.reading(async (before: number) => {
            asked += 1;
            await new Promise((done) => setTimeout(done, 1));
            if (away) return null;
            const posts = [...server.values()].filter((p) => !before || active(p) < before).sort((a, b) => active(b) - active(a)).slice(0, 50);
            for (const { id } of posts) {
              if (kept) is.keep(is.post(id));
              w.add(is.post(id));
              w.r.arrived(is.post(id));
            }
            return { next: posts.length === 50 ? active(posts.at(-1)!) : 0, posts: posts.map((p) => ({ id: p.id, at: active(p) * 10, replies: p.replies, lastReplyAt: p.last * 10, lastReply: p.last })) };
          }, kept);
          const settle = async () => {
            for (let was = "", same = 0; same < 6; ) {
              await new Promise((done) => setTimeout(done, 15));
              const now = `${asked} ${JSON.stringify(w.told.now)}`;
              same = now === was && w.told.now && w.told.now.posts.asking !== "asking" ? same + 1 : 0;
              was = now;
              if (asked > 2000) return;
            }
          };
          const steps: string[] = [];
          const wrong: string[] = [];
          const step = async (name: string, act: () => unknown) => {
            steps.push(name);
            const had = asked;
            await act();
            await settle();
            const at = steps.slice(-5).join(", ");
            const { until, given } = w.told.now.posts;
            const list = w.list();
            const listed = new Map<number, any>(list.map((m: any) => [m.id, m]));
            const among = lacksAmong(given, until, list.map((m: any) => Math.max(m.serverTime, m.lastReplyAt ?? 0)));
            if (!among && !away) {
              const lacks = [...server.values()].filter((p) => !listed.has(p.id) && !(w.more() !== null && active(p) < given[0].from));
              if (lacks.length > 0) wrong.push(`${at}: without ${lacks.slice(0, 3).map((p) => p.id)} ${JSON.stringify(w.r.span())}`);
              const stale = [...server.values()].filter((p) => listed.has(p.id) && active(p) >= given[0].from && (listed.get(p.id).lastReply ?? 0) < p.last);
              if (stale.length > 0) wrong.push(`${at}: ${stale[0].id} not known to be answered ${JSON.stringify(w.r.span())}`);
            }
            if (asked - had > server.size / 50 + 3) wrong.push(`${at}: asked ${asked - had} times`);
          };
          await step("opened", () => w.r.count());
          for (let i = 0; i < 25 && wrong.length === 0; i++) {
            const what = i === 0 ? 0 : chance(5);
            if (what === 0) await step("sleep", () => (some(chance(2) ? 3 : 110), answered(chance(60)), (away = false), w.r.connected()));
            else if (what === 1) await step("offline", () => void (away = true));
            else if (what === 2) await step("connected", () => ((away = false), w.r.connected()));
            else await step("up", () => w.r.up());
          }
          away = false;
          w.r.connected();
          await settle();
          for (let i = 0; i < 40 && w.more() !== null; i++) (await w.r.up(), await settle());
          const listed = new Set(w.posts().map(([id]: number[]) => id));
          return { wrong, whole: nextBefore(w.r.span().posts.given) === null, missing: [...server.keys()].filter((id) => !listed.has(id)).slice(0, 5) };
        },
        [start, seed] as const,
      );
      expect(seen).toEqual({ wrong: [], whole: true, missing: [] });
    });
  }

test("what a server said before the connection was another isn't taken for what it has now", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    is.keep(is.post(1));
    await is.written();
    const server = [1];
    const w = is.reading(() => {
      server.forEach((id) => (is.keep(is.post(id)), w.add(is.post(id)), w.r.arrived(is.post(id))));
      return { next: 0, posts: [...server].reverse().map((id) => ({ id, at: id * 10, replies: 0, lastReplyAt: 0, lastReply: 0 })) };
    });
    const { told } = is.history;
    let first = true;
    is.history.told = async (...all: unknown[]) => {
      const news = await told.apply(is.history, all);
      // The device slept while the first answer was noted.
      if (first) (server.push(2), w.r.connected());
      first = false;
      return news;
    };
    await w.r.count();
    await new Promise((done) => setTimeout(done, 500));
    return [w.posts().map(([id]: number[]) => id), w.more(), w.asked.length];
  });
  expect(seen).toEqual([[2, 1], null, 2]);
});

test("replies that come of the server while one is gone to stay in the list", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const all = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => is.reply(from + i, 5));
    is.keep(is.post(5), ...all(6, 31), ...all(1000, 1250));
    await is.written();
    const { inThread } = is.history;
    let meanwhile = () => {};
    is.history.inThread = (...of: unknown[]) => {
      const its = inThread.apply(is.history, of);
      return { ...its, later: async (...asked: unknown[]) => { const read = await its.later(...asked); meanwhile(); return read; } };
    };
    const came = all(600, 650);
    const w = is.thread(5, [...all(6, 31), ...came, ...all(1000, 1250)]);
    w.held = [];
    await w.r.start();
    const first = w.shown()[0];
    meanwhile = () => ((meanwhile = () => {}), came.forEach((m) => w.come(m)));
    const to = await w.r.jump({ id: 20 });
    const lacks = () => came.filter((m) => !w.shown().includes(m.id)).length;
    for (let i = 0; i < 40 && lacks() > 0; i++) await new Promise((done) => setTimeout(done, 50));
    return { first, to, gap: w.span.gap, lacks: lacks() };
  });
  expect(seen).toEqual({ first: 1050, to: 20, gap: null, lacks: 0 });
});

test("a new member sees the edited title without opening the post", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const { fold } = await import("/src/shared/rich.ts" as string);
    // Nothing is kept here yet: the post and its newer title come of the server.
    const asked: number[][] = [];
    const w: any = is.reading(
      () => {
        w.add(is.post(1));
        return { next: 0, posts: [{ id: 1, at: 10, replies: 0, lastReplyAt: 0, lastReply: 0 }] };
      },
      true,
      (roots: number[]) => {
        asked.push(roots);
        w.add(is.post(2, { title: "New title", text: "post 1", edit: { target: 1 }, targetRef: "ref1" }));
      },
    );
    await w.r.count();
    await w.r.up();
    const shown = fold(w.list(), "b", true).map((s: any) => [s.message.id, s.title]);
    const once = asked.length;
    // Again once connected anew, as it may have changed meanwhile.
    w.r.connected();
    await w.r.up();
    return { shown, once, asked };
  });
  expect(seen).toEqual({ shown: [[1, "New title"]], once: 1, asked: [[1], [1]] });
});

test("an edited title is found by search, the old one isn't", async ({ tab }) => {
  const page = await tab();
  const found = await page.evaluate(async () => {
    is.keep(is.post(1, { title: "Bicycles", text: "for sale" }));
    await is.written();
    is.keep(is.post(2, { title: "Tandems", text: "for sale", edit: { target: 1 }, targetRef: "ref1" }));
    await is.written();
    const finds = async (word: string) => (await is.history.search([{ ...is.place, channels: [1] }], word, 9, () => true)).hits.map((h: any) => [h.id, h.title]);
    // The index takes what was written a moment later.
    for (let i = 0; i < 1000 && (await finds("tandems")).length === 0; i++) await new Promise((done) => setTimeout(done, 10));
    return [await finds("tandems"), await finds("bicycles")];
  });
  expect(found).toEqual([[[1, "Tandems"]], []]);
});

/// What the page lists of posts pinned by `pins`: those above, and those below
/// by when each was last written in.
async function pinnedList(page: Page, pins: number[], posts: { id: number; moved?: number; gone?: boolean; in?: number }[]) {
  return page.evaluate(
    async ({ pins, posts }) => {
      const { pinnedPosts, listedPosts } = await import("/src/log/postList.ts" as string);
      const all = posts.map((p) => ({ ...(p.in ? is.reply(p.id, p.in) : is.post(p.id)), deleted: p.gone }));
      const shown = all.filter((m: any) => !m.thread).map((message: any) => ({ message, gone: !!message.deleted }));
      const above = pinnedPosts(pins.map((id) => ({ id, hash: `hash-of-${id}-` })), all, shown);
      const moved = (m: any) => posts.find((p) => p.id === m.id)!.moved ?? m.id;
      return [above.map((s: any) => s.message.id), listedPosts(shown, above, null, moved).map((s: any) => s.shown.message.id)];
    },
    { pins, posts },
  );
}

test("pinned posts stay on top whatever is answered", async ({ tab }) => {
  const page = await tab();
  expect(await pinnedList(page, [2, 1], [{ id: 1 }, { id: 2 }, { id: 3 }, { id: 4 }])).toEqual([[2, 1], [4, 3]]);
  // Answered, the others move among themselves alone.
  expect(await pinnedList(page, [2, 1], [{ id: 1, moved: 20 }, { id: 2 }, { id: 3, moved: 30 }, { id: 4 }])).toEqual([[2, 1], [3, 4]]);
});

test("a pinned post shows once", async ({ tab }) => {
  const page = await tab();
  // A pinned reply is no post, and stays in its thread.
  expect(await pinnedList(page, [1, 3], [{ id: 1, moved: 20 }, { id: 2 }, { id: 3, in: 2 }])).toEqual([[1], [2]]);
});

test("a pinned post that was deleted leaves no gap", async ({ tab }) => {
  const page = await tab();
  // One that has replies is still listed as deleted; one not here is nothing.
  expect(await pinnedList(page, [2, 9, 1], [{ id: 1 }, { id: 2, gone: true }, { id: 3 }])).toEqual([[1], [3, 2]]);
});

test("sorted by newest, a reply moves nothing", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const { listedPosts } = await import("/src/log/postList.ts" as string);
    for (let id = 1; id <= 3; id++) is.keep(is.post(id));
    await is.written();
    const w = is.reading();
    const listed = () => {
      const { until, sort } = w.r.span().posts;
      const shown = w.list().filter((m: any) => !m.thread).map((message: any) => ({ message }));
      const order = (m: any) => (sort === "newest" ? m.id : Math.max(m.serverTime, m.lastReplyAt ?? 0));
      return listedPosts(shown, [], until, order).map((s: any) => [s.shown.message.id, s.shown.message.replies ?? 0]);
    };
    await w.r.sort(true);
    const before = listed();
    is.keep(is.reply(4, 1));
    w.r.arrived(is.reply(4, 1));
    await is.written();
    for (let i = 0; i < 200 && listed().at(-1)?.[1] !== 1; i++) await new Promise((done) => setTimeout(done, 10));
    const after = listed();
    await w.r.sort(false);
    return { before, after, back: listed() };
  });
  expect(seen).toEqual({
    before: [[3, 0], [2, 0], [1, 0]],
    after: [[3, 0], [2, 0], [1, 1]],
    back: [[1, 1], [3, 0], [2, 0]],
  });
});

test("the choice of sorting is kept after a restart", async ({ tab }) => {
  const page = await tab();
  await page.evaluate(async () => {
    const { setForumSort } = await import("/src/forumSort.ts" as string);
    setForumSort("here#1", "newest");
  });
  await page.reload();
  const kept = await page.evaluate(async () => {
    const { forumSort, setForumSort } = await import("/src/forumSort.ts" as string);
    const was = [forumSort("here#1"), forumSort("here#2")];
    setForumSort("here#1", "activity");
    return [...was, forumSort("here#1")];
  });
  expect(kept).toEqual(["newest", "activity", "activity"]);
});

test("sorting by newest goes on past 50 posts", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    for (let id = 1; id <= 120; id++) is.keep(is.post(id));
    // By activity the first post would lead.
    is.keep(is.reply(121, 1));
    await is.written();
    const w = is.reading();
    await w.r.sort(true);
    const listed = () => {
      const { until } = w.r.span().posts;
      const ids = w.list().filter((m: any) => !m.thread && (!until || m.id >= until[1])).map((m: any) => m.id);
      return [ids.length, Math.min(...ids), Math.max(...ids)];
    };
    const pages = [listed()];
    for (let i = 0; i < 2; i++) {
      await w.r.up();
      pages.push(listed());
    }
    return pages;
  });
  expect(seen).toEqual([[50, 71, 120], [100, 21, 120], [120, 1, 120]]);
});

test("a new member sees in the list that a post is closed", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const { fold } = await import("/src/shared/rich.ts" as string);
    // The state lies in the post's thread, and comes as one of its headlines.
    const w: any = is.reading(
      () => {
        w.add(is.post(1));
        return { next: 0, posts: [{ id: 1, at: 10, replies: 0, lastReplyAt: 0, lastReply: 0 }] };
      },
      true,
      () => w.add(is.post(2, { title: undefined, text: "", postState: { target: 1, closed: true, solved: true, byModerator: false }, targetRef: "ref1" })),
    );
    await w.r.count();
    await w.r.up();
    return { shown: fold(w.list(), "b", true).map((s: any) => [s.message.id, s.state?.closed, s.state?.solved]), posts: w.posts() };
  });
  // Nor is it a post or a reply of the list.
  expect(seen).toEqual({ shown: [[1, true, true]], posts: [[1, 0]] });
});

test("a kept state comes with its post, and is neither a post nor a reply", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    is.keep(is.post(1), is.post(2, { title: undefined, text: "", postState: { target: 1, closed: true, solved: false, byModerator: false }, targetRef: "ref1" }));
    await is.written();
    const listed = await is.posts();
    const w = is.reading();
    await w.r.count();
    return { listed, held: w.list().map((m: any) => m.id) };
  });
  expect(seen).toEqual({ listed: { all: [[1, 0, 0]], total: 1 }, held: [1, 2] });
});

test("filtering finds a post on the third page", async ({ tab }) => {
  const page = await tab();
  const seen = await page.evaluate(async () => {
    const { fold } = await import("/src/shared/rich.ts" as string);
    const { LOOK, looksOn } = await import("/src/shared/tags.ts" as string);
    is.keep(...Array.from({ length: 150 }, (_, i) => is.post(i + 1, i + 1 === 20 ? { tags: [5] } : {})));
    await is.written();
    while ((await is.history.posts(is.place, 1, null, 1)).partial);
    const w = is.reading();
    await w.r.count();
    const found = () => fold(w.list(), "b", true).filter((s: any) => s.tags.includes(5)).length;
    const first = found();
    let pages = 0;
    while (w.more() === "more" && looksOn(found(), pages, LOOK)) {
      pages++;
      await w.r.up();
    }
    return { first, found: found(), third: pages >= 2 };
  });
  expect(seen).toEqual({ first: 0, found: 1, third: true });
});
