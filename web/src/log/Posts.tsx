// A forum's posts, the one last written in first, drawn only near the screen.
//
// Posts move: a reply takes its post to the top. Whoever has scrolled down
// keeps what they read where it is, whatever goes on above; at the very top
// the newest is what they came for, and shows. How high a post is is known
// once it was drawn, and guessed until then.

import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { time } from "../shared/dates";
import { TimerMark } from "../Disappearing";
import { Row } from "../ErrorBoundary";
import type { Folding } from "../folding";
import { repliesSaid } from "../shared/threads";
import { plain } from "../shared/markdown";
import type { ChatMessage, ForumSpan, PendingMessage, PostSort } from "../shared/protocol";
import { lacksAmong, nextBefore } from "../shared/ranges";
import type { Shown } from "../shared/rich";
import { LOOK, lookFurther, looksOn, type ForumTag, type Look } from "../shared/tags";
import { FileCard } from "./Files";
import { TagChips, TagFilter } from "./PostTags";
import { listedPosts } from "./postList";
import { Asking, failureOf, NotSent, type RowActions } from "./MessageRow";
import { Fetches, Foot } from "./Messages";
import { Queued } from "./Queued";

/// A post's height until any is drawn, in pixels.
const GUESS = 96;
/// Screens drawn beyond what is in view, and from which end more is asked for.
const BEYOND = 1;
const ASK = 2;
/// Free above and below the posts, as the list's own padding.
const PAD = 16;
/// How long the list stands still before it counts as at rest.
const REST = 140;
/// How long what came may take to show.
const SHOWS_IN = 1000;

/// Where the reader was as a thread opened, to be found there on the way back.
interface Left {
  forum: string;
  /// The post opened, and those in view; none for the very top.
  opened: number;
  view: Seen[];
}
/// A post in view: how far from the window's top it stands, and when it was
/// last written in.
interface Seen {
  key: string;
  top: number;
  moved: number | null;
}
let left: Left | null = null;
/// The newest reply each post had as it was last opened, by forum and post.
const read = new Map<string, number>();
/// The tag each forum's list was last filtered by, while the app is open.
const filtered = new Map<string, number>();

/// How much of a text is looked at for the few lines of it that show, how
/// many letters those have at most, and the lines of one that wasn't sent.
const LOOKED = 1000;
const LETTERS = 300;
const LINES = 10;

const cut = (text: string, letters: number) => (text.length > letters ? `${text.slice(0, letters).replace(/[\uD800-\uDBFF]$/, "").trimEnd()}…` : text);

/// The beginning of `text` in plain words, whatever its length.
function beginning(text: string): string {
  const all = text.trimStart();
  if (all.length <= LOOKED) return cut(plain(all, true), LETTERS);
  // The end of a spoiler may lie behind the cut, and nothing would hide it.
  const [before, ...after] = all.slice(0, LOOKED).split("||");
  return cut(`${plain(before, true)}${after.length > 0 ? " (spoiler)" : ""}…`.trimStart(), LETTERS);
}

interface Item {
  key: string;
  /// What it is listed by: when it was last written in, or its number; null
  /// for one on its way.
  moved: number | null;
  shown?: Shown;
  pending?: PendingMessage;
}

export function Posts({
  forum,
  name,
  messages,
  pinned: allPinned,
  tags: offered,
  sort,
  onSort,
  changed,
  pending,
  span,
  online,
  held,
  unanswered,
  actions,
  folding,
  me,
  readTo,
  nameOf,
  relayed,
  isBlocked,
  reveal,
  undone,
  ready,
  empty,
  onOpen,
  onMore,
}: {
  /// A name of its own for the forum.
  forum: string;
  name: string;
  messages: Shown[];
  /// Those of them that show above the list, newest pin first.
  pinned: Shown[];
  /// The forum's tags.
  tags: ForumTag[] | undefined;
  sort: PostSort;
  onSort: (sort: PostSort) => void;
  /// Another object whenever a message of the channel changed, replies too.
  changed: unknown;
  pending: PendingMessage[];
  span: ForumSpan | null;
  online: boolean;
  held: boolean;
  unanswered: boolean;
  actions: RowActions;
  folding: Folding;
  me: string | undefined;
  /// The newest message read before this opened, once known: what was written
  /// after it is new.
  readTo: number | null;
  nameOf: (m: ChatMessage) => string;
  relayed: (m: ChatMessage) => string | undefined;
  isBlocked: (m: ChatMessage) => boolean;
  /// May see what a rule hides.
  reveal: boolean;
  undone: (m: ChatMessage) => boolean;
  /// The channel's messages can be read by now; what it says without any.
  ready: boolean;
  empty: ReactNode;
  onOpen: (id: number) => void;
  /// More posts are wanted at the end; settles once some came, or none can.
  onMore: () => Promise<unknown>;
}) {
  const scroller = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const [, draw] = useReducer((n: number) => n + 1, 0);
  const [back] = useState(() => (left?.forum === forum ? left : null));
  const at = useRef({
    height: 0,
    width: 0,
    top: 0,
    heights: new Map<string, number>(),
    sum: 0,
    /// The posts in view, top to bottom.
    view: [] as Seen[],
    /// While it scrolls, what the guesses got wrong moves the posts and not
    /// the scroll position, which would end the scrolling: by so many pixels.
    shift: 0,
    rolling: 0,
    /// Rows stay where they are under a press until it ends.
    pressed: false,
    asking: false,
    /// What showed as more was last asked for, until what came of it does.
    asked: null as { items: Item[]; span: ForumSpan | null } | null,
    /// The row with the focus, or that is to get it.
    focused: null as string | null,
    focus: false,
    /// React is changing the page: a row it moves loses the focus.
    changing: false,
    all: false,
    /// The pages looked through for the tag filtered by, and how far to look.
    search: { of: "", pages: 0, to: LOOK as Look },
  }).current;

  at.changing = true;

  /// The tag filtered by; one removed since filters nothing.
  const tag = offered?.find((t) => t.id === filtered.get(forum))?.id ?? null;
  if (at.search.of !== `${forum} ${tag}`) at.search = { of: `${forum} ${tag}`, pages: 0, to: LOOK };
  const has = (s: Shown) => tag === null || s.tags.includes(tag);
  const pinned = useMemo(() => allPinned.filter(has), [allPinned, tag]);

  const until = span?.until ?? null;
  const listed = useMemo(
    () => listedPosts(messages, allPinned, until, (m) => (span?.sort === "newest" ? m.id : folding.lastActivity(m))),
    [messages, allPinned, changed, folding, span?.sort, until?.[0], until?.[1]],
  );
  const fresh = useMemo<Item[]>(
    () => [
      ...pending.map((p) => ({ key: `p${p.key}`, moved: null, pending: p })),
      ...listed.filter((post) => has(post.shown)).map((post) => ({ key: `${post.shown.message.id}`, ...post })),
    ],
    [listed, pending, tag],
  );
  const last = useRef(fresh);
  if (!at.pressed) last.current = fresh;
  const items = last.current;
  const indexOf = useMemo(() => new Map(items.map((item, i) => [item.key, i])), [items]);

  // -- Where each lies ------------------------------------------------------------

  const mean = at.heights.size > 0 ? at.sum / at.heights.size : GUESS;
  const tops = new Float64Array(items.length + 1);
  for (let i = 0; i < items.length; i++) tops[i + 1] = tops[i] + (at.heights.get(items[i].key) ?? mean);
  const total = tops[items.length];

  // What was in view stays, by the first of it that didn't move itself.
  const holds = () => {
    if (at.view.length === 0 || at.top < 1) return null;
    for (const v of at.view) {
      const i = indexOf.get(v.key);
      if (i !== undefined && items[i].moved === v.moved) return { i, top: v.top };
    }
    return null;
  };
  const hold = holds();
  if (hold && at.rolling) at.shift = at.top + hold.top - tops[hold.i];
  else if (hold) at.top = Math.max(0, tops[hold.i] - hold.top);
  if (!at.rolling) at.shift = 0;
  const rowAt = (y: number) => {
    y -= at.shift;
    let [low, high] = [0, items.length];
    while (low < high) {
      const middle = (low + high) >> 1;
      if (tops[middle + 1] <= y) low = middle + 1;
      else high = middle;
    }
    return low;
  };
  const height = at.height || 800;
  const from = at.all ? 0 : rowAt(at.top - BEYOND * height);
  const to = at.all ? items.length - 1 : Math.min(items.length - 1, rowAt(at.top + (1 + BEYOND) * height));
  const drawn: number[] = [];
  for (let i = from; i <= to; i++) drawn.push(i);
  const kept = at.focused === null ? undefined : indexOf.get(at.focused);
  if (kept !== undefined && kept < from) drawn.unshift(kept);
  else if (kept !== undefined && kept > to) drawn.push(kept);

  const look = () => {
    at.view = [];
    for (let i = rowAt(at.top); i < items.length && tops[i] + at.shift < at.top + height; i++) at.view.push({ key: items[i].key, top: tops[i] + at.shift - at.top, moved: items[i].moved });
  };

  const button = (key: string) => list.current?.querySelector<HTMLElement>(`:scope > [data-key="${CSS.escape(key)}"] button`);

  /// Whether posts may be missing among those listed, and whether there are
  /// more after them: those kept come first, then the server's.
  const among = !!span && lacksAmong(span.given, span.until, listed.map((post) => post.moved));
  const more = !span ? null : span.until ? "more" : nextBefore(span.given) === null ? null : (span.asking ?? "more");
  /// What the end of the list says stays while it is tried again.
  const ended = useRef(false);
  if (more !== "asking") ended.current = more === "failed" || more === "unopened";
  const again = () => void onMore().catch(() => undefined);
  /// Its button went with the focus: the last post drawn has it.
  const refocus = () =>
    queueMicrotask(() => {
      if (document.activeElement !== document.body) return;
      const to = [...(list.current?.querySelectorAll<HTMLElement>(":scope > [data-key] button") ?? [])].at(-1);
      (to ?? scroller.current)?.focus({ preventScroll: true });
    });

  /// How many posts have the tag filtered by, and whether more are looked for.
  const found = items.length - pending.length + pinned.length;
  const looking = tag !== null && looksOn(found, at.search.pages, at.search.to);

  const ask = () => {
    if (at.asking || more !== "more") return;
    // Filtered, it reads on until enough match, and then only when asked.
    if (tag === null ? total - at.top - height > ASK * height : !looking) return;
    if (at.asked?.items === items && at.asked.span === span) return;
    if (tag !== null) at.search.pages += 1;
    at.asking = true;
    const asked = (at.asked = { items, span });
    onMore()
      .catch(() => undefined)
      .finally(() => {
        at.asking = false;
        draw();
        // Where nothing came of it.
        setTimeout(() => {
          if (at.asked !== asked) return;
          at.asked = null;
          draw();
        }, SHOWS_IN);
      });
  };

  const latest = useRef({ look });
  latest.current = { look };
  const measured = useRef(0);
  const sizes = useRef<ResizeObserver>(null);
  useLayoutEffect(() => {
    const el = scroller.current!;
    at.changing = false;
    if (el.clientHeight !== at.height || el.clientWidth !== at.width) {
      if (el.clientWidth !== at.width) {
        at.heights.clear();
        at.sum = 0;
      }
      [at.height, at.width] = [el.clientHeight, el.clientWidth];
      return draw();
    }
    let grew = false;
    if (!at.all) {
      for (const row of list.current!.children as HTMLCollectionOf<HTMLElement>) {
        const key = row.dataset.key!;
        const [was, now] = [at.heights.get(key), row.getBoundingClientRect().height];
        if (was !== undefined && Math.abs(was - now) < 0.5) continue;
        at.heights.set(key, now);
        at.sum += now - (was ?? 0);
        grew = true;
      }
    }
    // Drawn once more, now that the heights are known, before any is seen.
    if (grew && measured.current < 6) {
      measured.current += 1;
      return draw();
    }
    measured.current = 0;
    if (Math.abs(el.scrollTop - at.top) >= 1) {
      el.scrollTop = at.top;
      at.top = el.scrollTop;
    }
    look();
    if (at.focused !== null && (at.focus || document.activeElement === document.body)) button(at.focused)?.focus({ preventScroll: true });
    at.focus = false;
    ask();
    // One that grows by itself, as its letters come.
    sizes.current ??= new ResizeObserver(() => {
      const grown = [...(list.current?.children ?? [])].some((row) => Math.abs((at.heights.get((row as HTMLElement).dataset.key!) ?? 0) - row.getBoundingClientRect().height) >= 0.5);
      if (grown && !at.all) flushSync(draw);
    });
    sizes.current.disconnect();
    for (const row of list.current!.children) sizes.current.observe(row);
  });

  // On the way back from a thread: where the reader was, on the post opened.
  useLayoutEffect(() => {
    if (!back) return;
    left = null;
    at.view = back.view;
    at.top = back.view.length > 0 ? 1 : 0;
    if (document.activeElement === document.body) [at.focused, at.focus] = [`${back.opened}`, true];
    draw();
  }, []);

  useEffect(() => {
    const el = scroller.current!;
    const onScroll = () => {
      if (Math.abs(el.scrollTop - at.top) < 1) return;
      at.top = el.scrollTop;
      latest.current.look();
      clearTimeout(at.rolling);
      at.rolling = window.setTimeout(rest, REST);
      flushSync(draw);
    };
    const rest = () => {
      clearTimeout(at.rolling);
      at.rolling = 0;
      flushSync(draw);
    };
    const resized = new ResizeObserver(() => (el.clientHeight !== at.height || el.clientWidth !== at.width) && flushSync(draw));
    const press = (e: PointerEvent) => void (at.pressed = e.button === 0);
    const release = () => {
      if (!at.pressed) return;
      at.pressed = false;
      // After the click this press makes.
      setTimeout(draw);
    };
    const print = (all: boolean) => () => {
      at.all = all;
      flushSync(draw);
    };
    const [before, after] = [print(true), print(false)];
    el.addEventListener("scroll", onScroll, { passive: true });
    el.addEventListener("pointerdown", press);
    for (const type of ["pointerup", "pointercancel", "blur"]) addEventListener(type, release);
    addEventListener("beforeprint", before);
    addEventListener("afterprint", after);
    resized.observe(el);
    return () => {
      clearTimeout(at.rolling);
      at.rolling = 0;
      el.removeEventListener("scroll", onScroll);
      el.removeEventListener("pointerdown", press);
      for (const type of ["pointerup", "pointercancel", "blur"]) removeEventListener(type, release);
      removeEventListener("beforeprint", before);
      removeEventListener("afterprint", after);
      resized.disconnect();
      sizes.current?.disconnect();
      sizes.current = null;
    };
  }, []);

  /// Brings the row at `i` into view by as little as it takes, and gives it
  /// the focus.
  const go = (i: number) => {
    const item = items[Math.max(0, Math.min(items.length - 1, i))];
    if (!item) return;
    const n = indexOf.get(item.key)!;
    if (tops[n] < at.top) at.top = tops[n];
    else if (tops[n + 1] + 2 * PAD > at.top + height) at.top = tops[n + 1] + 2 * PAD - height;
    at.view = [];
    [at.focused, at.focus] = [item.key, true];
    draw();
  };
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || at.focused === null) return;
    const i = indexOf.get(at.focused);
    if (i === undefined) return;
    const next = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: items.length - 1 }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    go(next);
  };

  // -- What is new ------------------------------------------------------------------

  /// The newest reply to `m`, 0 for none, and whether this member wrote it.
  const newest = (m: ChatMessage): [id: number, own: boolean] => {
    const here = folding.lastReply(m);
    const said = folding.byServer(m) ? (m.lastReply ?? 0) : 0;
    return here && here.id >= said ? [here.id, here.sender === me] : [said, false];
  };
  const isNew = (m: ChatMessage) => {
    if (readTo === null) return false;
    const [id, own] = newest(m);
    const seen = Math.max(readTo, read.get(`${forum}:${m.id}`) ?? 0);
    return id > 0 ? id > seen && !own : m.id > seen && m.sender !== me;
  };
  const note = (m: ChatMessage) => void read.set(`${forum}:${m.id}`, Math.max(m.id, newest(m)[0]));
  // What came while its thread was open was read there.
  useLayoutEffect(() => {
    const m = back && [...pinned, ...messages].find((s) => s.message.id === back.opened)?.message;
    if (m) note(m);
  }, []);
  const opening = useRef<(id: number) => void>(null!);
  opening.current = (id) => {
    const m = [...pinned, ...messages].find((s) => s.message.id === id)?.message;
    if (m) note(m);
    look();
    left = { forum, opened: id, view: at.top < 1 ? [] : at.view };
    onOpen(id);
  };
  const open = useCallback((id: number) => opening.current(id), []);

  const posts = items.length - pending.length + pinned.length;
  const count = tag === null && (more || !span) ? (span?.total ?? posts) : posts;
  const lookAgain = () => {
    at.search.to = lookFurther(found, at.search.pages);
    at.asked = null;
    draw();
    refocus();
  };

  const post = (shown: Shown) => {
    const m = shown.message;
    return (
      <Row what={`post ${m.id}`} reset={shown}>
        <Post
          shown={shown}
          replies={repliesSaid(folding.counts.get(m.id), "Has replies") || "0 replies"}
          when={time(folding.lastActivity(m))}
          fresh={isNew(m)}
          by={relayed(m)}
          sender={nameOf(m)}
          blocked={isBlocked(m)}
          reveal={reveal}
          offered={offered}
          undone={!shown.gone && !m.deleting && undone(m)}
          onOpen={open}
        />
      </Row>
    );
  };

  return (
    <>
    <label className="posts-sort muted">
      Sort by
      <select value={sort} onChange={(e) => onSort(e.target.value as PostSort)}>
        <option value="activity">Latest activity</option>
        <option value="newest">Newest posts</option>
      </select>
    </label>
    {!!offered?.length && (
      <div className="posts-sort muted">
        <TagFilter
          of={offered}
          tag={tag}
          onChange={(next) => {
            if (next === null) filtered.delete(forum);
            else filtered.set(forum, next);
            draw();
          }}
        />
      </div>
    )}
    {pinned.length > 0 && (
      <section className="posts-pinned" aria-labelledby={`pinned-${forum}`}>
        <h3 id={`pinned-${forum}`}>Pinned</h3>
        <ul className="posts whole">
          {pinned.map((shown) => (
            <li key={shown.message.id}>{post(shown)}</li>
          ))}
        </ul>
      </section>
    )}
    {/* Each post is a stop of the Tab key; without one, the list is. */}
    <div ref={scroller} className="messages in-flow" role="log" aria-live="off" aria-label={`Messages in ${name}`} tabIndex={items.length === 0 ? 0 : undefined}>
      {items.length === 0 && (!ready || (span && more === null && pinned.length === 0)) && <div className="empty">{tag === null ? empty : "No posts with this tag."}</div>}
      {items.length === 0 && ready && (!span || more === "asking" || (more === "more" && (tag === null || looking))) && <div className="empty">Loading…</div>}
      {items.length > 0 && (
        <p id={`posts-${forum}`} className="visually-hidden">
          {count === 1 ? "1 post" : `${count} posts`}
          {more ? ", more below" : ""}
        </p>
      )}
      <ul
        ref={list}
        className={at.all ? "posts whole" : "posts"}
        aria-label={`Posts in ${name}`}
        aria-describedby={items.length > 0 ? `posts-${forum}` : undefined}
        style={at.all ? undefined : { height: total }}
        onKeyDown={onKeyDown}
        onFocus={(e) => (at.focused = (e.target as HTMLElement).closest<HTMLElement>("[data-key]")?.dataset.key ?? null)}
        onBlur={() => {
          if (!at.changing) at.focused = null;
        }}
      >
        {drawn.map((i) => {
          const { key, shown, pending: p } = items[i];
          const place = { "data-key": key, "aria-setsize": more ? -1 : items.length, "aria-posinset": i + 1, style: at.all ? undefined : { top: tops[i] + at.shift } };
          if (p) return <Waiting key={key} place={place} p={p} {...{ online, held, unanswered, actions }} />;
          return (
            <li key={key} {...place}>
              {post(shown!)}
            </li>
          );
        })}
      </ul>
      {ready && (ended.current || (more === "asking" && items.length > 0)) && (
        <div className="posts-end muted">
          <Fetches is={more === "failed" || more === "unopened" ? more : "loading"} what="older posts" onAgain={again} onLeft={refocus} />
        </div>
      )}
      {ready && tag !== null && more === "more" && !looking && !at.asking && (
        <div className="posts-end muted">
          <p role="status">Older posts weren't looked through.</p>
          <button type="button" onClick={lookAgain}>
            Look further
          </button>
        </div>
      )}
    </div>
    {items.length > 0 && <Foot is={!among ? null : !online || !ready ? "away" : span?.asking === "failed" ? "failed" : "loading"} what="newer posts" onAgain={again} onLeft={refocus} />}
    </>
  );
}

function Waiting({ place, p, online, held, unanswered, actions }: { place: object; p: PendingMessage; online: boolean; held: boolean; unanswered: boolean; actions: RowActions }) {
  return (
    <li {...place}>
      <div className="post waiting">
        <strong dir="auto">{p.title}</strong>
        {p.text && (
          <span className={p.failed ? "whole" : "muted snippet"} dir="auto">
            {p.failed ? cut(p.text.split("\n", LINES + 1).slice(0, LINES).join("\n"), LOOKED) : beginning(p.text)}
          </span>
        )}
        {p.files.map((file, i) => (
          <FileCard key={i} file={{ blob: "", ...file }} at={null} />
        ))}
        {p.failed ? (
          <NotSent how={failureOf(p)} text={p.text} onRemove={() => actions.discard(p.key)} onRetry={() => actions.retry(p.key)} />
        ) : p.waits ? (
          <Queued waits={p.waits} online={online} onTakeBack={() => actions.takeBack(p.key)} onAsIs={(files) => actions.asIs(p.key, files)} />
        ) : unanswered && online && !held && p.ref ? (
          <Asking onRemove={() => actions.discard(p.key)} />
        ) : (
          <small className="muted">{held ? "Waiting: read the notice below" : online ? "Sending…" : "Waiting for a connection"}</small>
        )}
      </div>
    </li>
  );
}

const Post = memo(function Post({
  shown: { message: m, text, title, held, gone, state, tags },
  offered,
  replies,
  when,
  fresh,
  by,
  sender,
  blocked,
  reveal,
  undone,
  onOpen,
}: {
  shown: Shown;
  replies: string;
  /// When its thread last moved, in words: they change with the day.
  when: string;
  /// Written in since this member last looked.
  fresh: boolean;
  by: string | undefined;
  sender: string;
  blocked: boolean;
  reveal: boolean;
  /// The forum's tags.
  offered: ForumTag[] | undefined;
  /// A moderator had deleted it, and it is there again.
  undone: boolean;
  onOpen: (id: number) => void;
}) {
  return (
    <button type="button" className="post" onClick={() => onOpen(m.id)}>
      {gone || m.deleting ? (
        <span className="muted">{!gone ? "Waiting to delete" : m.disappeared ? "This post disappeared." : "Post deleted"}</span>
      ) : blocked ? (
        <strong>Blocked post</strong>
      ) : held && !reveal ? (
        <>
          <strong>Hidden post</strong>
          <span className="muted snippet">Hidden by this server's rule "{held}".</span>
        </>
      ) : (
        <>
          <strong dir="auto">{title || beginning(text) || "Untitled post"}</strong>
          {held && <span className="muted snippet">Hidden from members by this server's rule "{held}".</span>}
          {text && (
            <span className="muted snippet" dir="auto">
              {beginning(text)}
            </span>
          )}
        </>
      )}
      <small className="muted">
        {fresh && <span className="post-new">New</span>}
        {!gone && (
          <>
            {by && <><bdi>{by}</bdi>, relayed by </>}
            <bdi>{sender}</bdi> ·{" "}
          </>
        )}
        <span>{replies}</span> · {when} {!gone && <TimerMark message={m} />}
        {state?.closed && <span className="post-mark">Closed</span>}
        {state?.solved && <span className="post-mark">Solved</span>}
        <TagChips ids={tags} of={offered} />
      </small>
      {undone && <small className="undone">Its deletion was lost</small>}
    </button>
  );
});
