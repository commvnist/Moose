// A list of any length that draws only the rows near the screen, and never
// moves what is being read (layout.ts says where rows lie).
//
// The browser scrolls it like any other element: the list is as tall as it
// would be with every row drawn, and the rows drawn stand in normal flow in
// one block placed within it. Nothing here writes the scroll position while
// someone scrolls.

import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useReducer, useRef, type ReactNode, type Ref } from "react";
import { flushSync } from "react-dom";
import type { Places } from "../shared/sorted";
import { Layout, type Hole } from "./layout";

/// How near the end, in pixels, still counts as reading the newest.
const NEAR_END = 64;
/// And as near as to be kept there as it grows.
const AT_END = 4;
/// Left free above and below a row brought into view.
const MARGIN = 8;
/// Below the newest row.
const FOOT = 16;
/// Rows drawn beyond the screen, in screens: ahead, where the list is
/// moving, and behind.
const AHEAD = 1.5;
const BEHIND = 0.75;
/// Rows added in one frame beyond those the screen needs, and the time, in
/// milliseconds, they may take: a slow device adds fewer at once.
const PER_FRAME = 3;
const BUDGET = 3;
/// Screens from what isn't held at which it is asked for.
const ASK = 4;
/// The tallest that what isn't held makes the list, whatever the history.
/// Browsers place things to seven digits: past 4 million pixels rows shake
/// by a pixel or two as they scroll, and past 17 million some show none.
const TALLEST = 3_500_000;
/// How long the list stands still before it counts as at rest.
const REST = 140;

export type Where = "middle" | "third" | "least" | "end";

export interface LogHandle {
  /// Scrolls to the newest row, and follows it.
  toEnd(): void;
  /// Brings row `key` into view: in the middle, a third from the top, by
  /// as little as it takes, or its end alone, as far as its start stays in
  /// view. False where the row isn't held.
  reveal(key: string, where: Where): boolean;
  /// Keeps row `key` where it is through the change about to be drawn,
  /// whatever grows or goes above it.
  hold(key: string): void;
  /// As `reveal`, "least", and gives the row focus.
  focus(key: string): void;
  /// The row drawn for `key`.
  row(key: string): HTMLElement | null;
  element(): HTMLElement | null;
}

export interface Missing {
  /// Messages not held before the first row.
  above: number;
  /// Older ones may come, nobody knows how many.
  older?: boolean;
  /// The row that older ones come before: those above it stay at the top.
  first: number;
  /// Messages not held between rows, before the row at each `index`. The one
  /// before `first` has older ones, any other what was let go of.
  holes: { index: number; count: number }[];
  /// Held messages per row: some, as reactions, are no row of their own.
  perRow: number;
}

export function Log({
  ref,
  keys,
  places,
  row,
  missing,
  onAsk,
  onFar,
  onAway,
  keep,
  label,
  className,
  children,
  empty,
  foot,
  ...events
}: {
  ref?: Ref<LogHandle>;
  /// The rows, oldest first, each by a name of its own.
  keys: string[];
  /// Where each is.
  places: Places;
  row: (index: number) => ReactNode;
  missing: Missing;
  /// Rows that aren't held are near: those above, or those in the hole, from
  /// its older end ("below") or its newer ("over").
  onAsk: (side: "above" | "below" | "over", drawn: { from: number; to: number }) => void;
  /// The reader went where no row is held: `rank` messages from the oldest.
  onFar: (rank: number) => Promise<string | null>;
  /// Whether the reader is away from the newest row.
  onAway: (away: boolean) => void;
  /// Rows drawn wherever they are: the first and last selected, the focused.
  keep: string[];
  label: string;
  className: string;
  children?: ReactNode;
  empty?: ReactNode;
  foot?: ReactNode;
} & Pick<React.HTMLAttributes<HTMLDivElement>, "onKeyDown" | "onPointerDown" | "onPointerOver" | "onPointerLeave" | "onClick" | "onFocus" | "onBlur" | "onCopy" | "onDragOver" | "onDrop">) {
  const scroller = useRef<HTMLDivElement>(null);
  const space = useRef<HTMLDivElement>(null);
  const block = useRef<HTMLDivElement>(null);
  const [, draw] = useReducer((n: number) => n + 1, 0);
  const layout = useMemo(() => new Layout(places), [places]);
  /// What the list is doing, between renders.
  const at = useRef({
    top: 0,
    height: 0,
    width: 0,
    /// At the newest row, and kept there.
    following: true,
    /// Near enough to it to follow a row that is added.
    near: true,
    keys,
    away: false,
    /// Rows drawn now, `to` < `from` for none.
    from: 0,
    to: -1,
    direction: -1,
    touching: false,
    /// A press on the list, held: rows stay where they are under it until
    /// it ends, so that it ends on what it began on.
    pressed: false,
    resting: 0,
    frame: 0,
    /// When rows were last drawn for the screen's sake.
    drew: 0,
    /// Drawing ahead until there is enough of it again.
    filling: true,
    /// What drawing one row takes here, in milliseconds, by the last ones:
    /// as slow as can be until it is known.
    cost: BUDGET,
    /// The list's height and scroll position as last written.
    total: 0,
    put: -1,
    far: false,
    /// A row to put at a place once it is held.
    land: null as { key: string; top: number } | null,
    all: false,
    /// A row to scroll to once it is drawn.
    goal: null as { key: string; where: Where } | null,
    /// A row to give focus once it is drawn.
    focus: null as string | null,
    tops: new Map<string, number>(),
    /// How far down in its row each message begins, under a day's name, say.
    insets: new Map<string, number>(),
  }).current;

  /// The room one message that isn't held is given.
  const roomEach = () =>
    Math.min(layout.mean() / Math.max(missing.perRow, 1), TALLEST / Math.max(missing.holes.reduce((all, h) => all + h.count, missing.above), 1));
  const perMessage = roomEach();
  const pixels = useRef({ each: perMessage });
  // Taken anew only at rest, so the list's height doesn't breathe as rows
  // are measured.
  if (at.keys !== keys) {
    if (at.keys.at(-1) !== keys.at(-1) && at.near) at.following = true;
  }
  if (at.to < at.from || at.following) pixels.current.each = perMessage;
  const holesNow = (): Hole[] => missing.holes.map(({ index, count }) => ({ index, height: count * pixels.current.each }));
  const holes = holesNow();
  layout.set(keys, missing.above * pixels.current.each, holes, at.tops);
  const hang = () => layout.hang(at.top, at.from, at.to, missing.first, at.top + at.height, at.insets.get(keys[missing.first - 1]));
  if (at.keys !== keys) {
    // The rows drawn, by where they are in the list now.
    const still = at.to < at.from ? [] : at.keys.slice(at.from, at.to + 1).filter((k) => layout.has(k));
    at.keys = keys;
    at.from = still.length > 0 ? layout.indexOf(still[0]) : 0;
    at.to = still.length > 0 ? layout.indexOf(still[still.length - 1]) : -1;
  }
  if (at.land && layout.has(at.land.key)) {
    layout.put(at.land.key, at.land.top);
    at.land = null;
    at.to = -1;
    at.tops = new Map();
  }
  plan(false);

  /// Chooses the rows to draw. Those the screen needs at once, the rest a
  /// few at a time.
  function plan(more: boolean) {
    const n = keys.length;
    if (n === 0) {
      at.from = 0;
      at.to = -1;
      return;
    }
    if (at.all) {
      at.from = 0;
      at.to = n - 1;
      return;
    }
    const view = at.height || 800;
    if (at.following && !at.goal && !at.pressed) {
      const total = layout.total();
      at.top = Math.max(0, total + FOOT - view);
    }
    if (at.goal) {
      const i = layout.indexOf(at.goal.key);
      if (i >= 0) at.top = Math.max(0, layout.top(i) - view * (at.goal.where === "third" ? 1 / 3 : 1 / 2));
    }
    const need = layout.span(at.top, at.top + view);
    if (need.to < need.from) {
      at.from = 0;
      at.to = -1;
      return;
    }
    const up = (at.direction < 0 ? AHEAD : BEHIND) * view;
    const down = (at.direction < 0 ? BEHIND : AHEAD) * view;
    const want = layout.span(at.top - up, at.top + view + down);
    const touch = at.to >= at.from && at.from <= need.to && at.to >= need.from;
    let from = touch ? Math.min(Math.max(at.from, 0), need.from) : need.from;
    let to = touch ? Math.max(Math.min(at.to, n - 1), need.to) : need.to;
    // What has gone far out of view goes, a little later than it came.
    const loose = layout.span(at.top - up - view, at.top + view + down + view);
    if (loose.from > from && loose.from <= need.from) from = loose.from;
    if (loose.to < to && loose.to >= need.to) to = loose.to;
    const ready = at.direction < 0 ? at.top - layout.top(from) : layout.top(to) + layout.height(to) - at.top - view;
    if (ready < (AHEAD / 2) * view) at.filling = true;
    if (more && at.filling) {
      let left = Math.max(1, Math.min(PER_FRAME, Math.floor(BUDGET / at.cost)));
      const ahead = () => (at.direction < 0 ? from > want.from && (from -= 1) >= 0 : to < want.to && (to += 1) > 0);
      const behind = () => (at.direction < 0 ? to < want.to && (to += 1) > 0 : from > want.from && (from -= 1) >= 0);
      while (left > 0 && (ahead() || behind())) left -= 1;
      if (left > 0) at.filling = false;
    }
    // Never across what was let go of: what lies on the far side isn't next to
    // it.
    for (const { index } of holes) {
      if (index === missing.first || from >= index || to < index) continue;
      if (need.from >= index) from = index;
      else to = index - 1;
    }
    at.from = from;
    at.to = to;
  }

  /// Measures what is drawn and puts the block where its anchor belongs,
  /// before any of it is painted.
  const place = useCallback((): void => {
    const el = scroller.current;
    const rows = block.current;
    if (!el || !rows || !space.current) return;
    const box = rows.getBoundingClientRect();
    const drawn: { key: string; offset: number; height: number }[] = [];
    const insets = new Map<string, number>();
    for (const child of rows.children as HTMLCollectionOf<HTMLElement>) {
      const key = child.dataset.key;
      if (!key) continue;
      const r = child.getBoundingClientRect();
      drawn.push({ key, offset: r.top - box.top, height: r.height });
      let main = child.firstElementChild;
      while (main?.hasAttribute("data-before")) main = main.nextElementSibling;
      if (main) insets.set(key, main.getBoundingClientRect().top - r.top);
    }
    let pending = false;
    let anchor = layout.anchored();
    let held = anchor && drawn.find((d) => d.key === anchor!.key);
    if (!held && drawn.length > 0) {
      // Where the guesses put the first row drawn.
      const first = drawn.find((d) => layout.indexOf(d.key) === at.from) ?? drawn[0];
      const i = layout.indexOf(first.key);
      if (i >= 0) {
        layout.put(first.key, layout.top(i));
        anchor = layout.anchored();
        held = first;
      }
    }
    for (const d of drawn) layout.measured(d.key, d.height);
    // The message stays, whatever came or went above it in its row.
    const [was, now] = anchor ? [at.insets.get(anchor.key), insets.get(anchor.key)] : [];
    if (was !== undefined && now !== undefined && was !== now) layout.put(anchor!.key, anchor!.top + was - now);
    at.insets = insets;
    if (anchor && held) {
      // Only where no room is left above, or there is some above the very
      // first row, is the scroll position moved, by as much as the rows.
      const above = layout.missing().above;
      const wrong = above < 0 || (missing.above === 0 && at.from === 0 && above > 0.5);
      // Under a press the rows stay where they are, as off the end.
      const following = at.following && !at.pressed;
      if (following || wrong) {
        // By whole pixels at the end: with a part of one, the browser would
        // round every row to another place.
        const by = wrong ? layout.drift() : Math.round(layout.drift());
        layout.shift(by);
        if (!following && by !== 0) {
          at.top += by;
          pending = true;
        }
      }
      const top = layout.anchored()!.top - held.offset;
      rows.style.top = `${top}px`;
      at.tops = new Map(drawn.map((d) => [d.key, top + d.offset]));
      const total = layout.total() + FOOT;
      const grew = total !== at.total;
      at.total = total;
      if (grew) space.current.style.height = `${total}px`;
      const view = at.height;
      const goal = at.goal;
      const row = goal && at.tops.get(goal.key);
      if (at.pressed) {
        // Following the newest row, or a row asked for, waits for the
        // press to end.
      } else if (goal && row != null) {
        const height = layout.height(layout.indexOf(goal.key));
        const now = el.scrollTop;
        const under = goal.key === keys.at(-1) ? FOOT : MARGIN;
        let to = now;
        if (goal.where === "third") to = row - view / 3;
        else if (goal.where === "middle") to = row - Math.max((view - height) / 2, MARGIN);
        else if (goal.where === "end") to = Math.max(now, Math.min(row + height + under - view, row - MARGIN));
        else if (row < now + MARGIN) to = row - MARGIN;
        else if (row + height > now + view - under) to = Math.min(row + height + under - view, row - MARGIN);
        at.top = Math.min(Math.max(0, to), Math.max(0, total - view));
        at.near = total - view - at.top < NEAR_END;
        at.following = total - view - at.top < AT_END;
        at.goal = null;
        hang();
        pending = true;
      } else if (at.following || total - view - at.top < AT_END) {
        // Also where what went below leaves the reader at the newest.
        at.following = true;
        at.top = Math.max(0, total - view);
        at.near = true;
        pending = grew || at.put !== at.top;
      }
      if (pending) el.scrollTop = at.put = at.top;
      // The anchor may have gone, or something grown above it.
      hang();
    } else {
      at.total = keys.length > 0 ? layout.total() + FOOT : 0;
      space.current.style.height = at.total > 0 ? `${at.total}px` : "";
      at.tops = new Map();
    }
  }, [layout, at, keys, missing]);

  /// Whether the rows drawn cover the screen.
  const covered = useCallback(() => {
    if (at.to < at.from) return keys.length === 0;
    const need = layout.span(at.top, at.top + at.height);
    return need.to < need.from || (need.from >= at.from && need.to <= at.to);
  }, [layout, at, keys]);

  const again = useRef(0);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    if (at.height !== el.clientHeight || at.width !== el.clientWidth) {
      at.height = el.clientHeight;
      at.width = el.clientWidth;
    }
    place();
    if (!covered() && again.current < 8) {
      again.current += 1;
      draw();
      return;
    }
    again.current = 0;
    at.goal = null;
    if (at.focus !== null) {
      const key = at.focus;
      at.focus = null;
      block.current?.querySelector<HTMLElement>(`:scope > [data-key="${CSS.escape(key)}"] .message`)?.focus({ preventScroll: true });
    }
    away();
    ask();
    more();
  });

  function away() {
    const is = !at.near;
    if (is === at.away) return;
    at.away = is;
    onAway(is);
  }

  /// Asks for what isn't held once it is near.
  function ask() {
    if (at.to < at.from || at.far) return;
    const near = ASK * at.height;
    const lies = layout.missing();
    const drawn = { from: at.from, to: at.to };
    // Where what is listed begins, under what stands at the top.
    const begins = missing.first === 0 ? lies.above : missing.first < keys.length ? layout.top(missing.first) : layout.total();
    const some = missing.above > 0 || lies.holes.some((h) => h.index === missing.first) || missing.older;
    if (some && at.top - Math.max(begins, 0) < near && begins - at.top - at.height < near) onAsk("above", drawn);
    for (const hole of lies.holes) {
      if (hole.index === missing.first) continue;
      if (at.to < hole.index && hole.top - (at.top + at.height) < near) onAsk("below", drawn);
      else if (at.from >= hole.index && at.top - hole.bottom < near) onAsk("over", drawn);
    }
  }

  /// Draws the rows beyond the screen, a few each frame.
  function more() {
    if (at.frame || at.all) return;
    at.frame = requestAnimationFrame((now) => {
      at.frame = 0;
      if (at.drew >= now) return more();
      const { from, to } = at;
      latest.current.plan(true);
      // Drawing asks for the next few.
      if (at.from !== from || at.to !== to) latest.current.drawn(from, to);
    });
  }

  /// Draws the rows chosen where `from` to `to` were, at once, and learns
  /// what a row takes.
  function drawn(from: number, to: number) {
    const fresh = Math.max(0, from - at.from) + Math.max(0, at.to - to);
    const began = (at.drew = performance.now());
    flushSync(draw);
    if (fresh > 0) at.cost += (Math.min((performance.now() - began) / fresh, BUDGET) - at.cost) / 8;
  }

  const latest = useRef({ plan, more, ask, place, covered, away, far, settle, drawn, hang });
  latest.current = { plan, more, ask, place, covered, away, far, settle, drawn, hang };

  /// At rest: what the guesses got wrong is put right, rows and scroll
  /// position moving as one.
  function settle() {
    const el = scroller.current;
    if (!el || at.touching) return;
    pixels.current.each = roomEach();
    layout.set(keys, missing.above * pixels.current.each, holesNow(), at.tops);
    if (at.to < at.from) return;
    const by = Math.round(layout.drift());
    if (at.following || by === 0) return;
    layout.shift(by);
    at.top += by;
    place();
    el.scrollTop = at.top;
  }

  /// The reader went past what is held: the messages there are shown.
  async function far() {
    if (at.far) return;
    const lies = layout.missing();
    const each = pixels.current.each;
    // With only what stands at the top in view, the oldest are wanted under it.
    const under = at.to >= at.from;
    if (under && (missing.first === 0 || layout.span(at.top, at.top + at.height).to >= missing.first)) return;
    let rank: number | null = null;
    if (at.top < lies.above) rank = at.top / each;
    let before = missing.above;
    for (const [i, hole] of lies.holes.entries()) {
      if (rank === null && at.top + (under ? at.height : 0) >= hole.top - (under ? 0 : at.height) && at.top < hole.bottom) {
        rank = before + Math.max(hole.index - missing.first, 0) * missing.perRow + (at.top - hole.top) / each;
      }
      before += missing.holes[i].count;
    }
    if (rank === null) return;
    at.far = true;
    const top = at.top;
    const key = await onFar(Math.max(0, Math.round(rank))).catch(() => null);
    at.far = false;
    if (key !== null && !under) at.land = { key, top: top + MARGIN };
    draw();
  }

  useEffect(() => {
    const el = scroller.current!;
    const settles = "onscrollend" in window;
    const rest = () => {
      clearTimeout(at.resting);
      at.resting = window.setTimeout(() => {
        void latest.current.far();
        latest.current.more();
        if (!settles) latest.current.settle();
      }, REST);
    };
    // Also as the scroll bar's handle is let go, which a pause isn't.
    const ended = () => latest.current.settle();
    const onScroll = () => {
      const top = el.scrollTop;
      const by = top - at.top;
      at.put = -1;
      if (Math.abs(by) < 1) return;
      at.top = top;
      at.direction = by < 0 ? -1 : 1;
      const left = el.scrollHeight - top - el.clientHeight;
      at.near = left < NEAR_END;
      latest.current.hang();
      const { from, to } = at;
      at.following = false;
      // What the screen needs now, at once. The rest is drawn in a frame
      // that has only that to do.
      latest.current.plan(false);
      at.following = left < AT_END;
      if (at.from !== from || at.to !== to) latest.current.drawn(from, to);
      else latest.current.ask();
      latest.current.more();
      latest.current.away();
      rest();
    };
    // A picture that came, text that grew, the window's size: measured and
    // put right before it is painted.
    const sized = new ResizeObserver(() => {
      const width = el.clientWidth;
      const height = el.clientHeight;
      if (width !== at.width) layout.widthChanged(at.tops.keys());
      at.width = width;
      at.height = height;
      latest.current.place();
      if (!latest.current.covered()) flushSync(draw);
    });
    const press = (e: PointerEvent) => {
      if (e.pointerType !== "touch" && e.button === 0) at.pressed = true;
    };
    const release = () => {
      if (!at.pressed) return;
      at.pressed = false;
      // After the click this press makes, which lands where it began.
      setTimeout(() => latest.current.place());
    };
    const touch = (e: TouchEvent) => {
      at.touching = e.touches.length > 0;
      if (!at.touching) rest();
    };
    const printing = (all: boolean) => () => {
      at.all = all;
      flushSync(draw);
    };
    const before = printing(true);
    const after = printing(false);
    el.addEventListener("scroll", onScroll, { passive: true });
    el.addEventListener("scrollend", ended);
    // Ended where no pointerup comes: let go outside the window, a dialog
    // or another tab in between, the pointer taken elsewhere.
    const moved = (e: PointerEvent) => {
      if (e.buttons === 0) release();
    };
    const hidden = () => {
      if (document.visibilityState === "hidden") release();
    };
    el.addEventListener("pointerdown", press, true);
    for (const t of ["pointerup", "pointercancel", "lostpointercapture"] as const) addEventListener(t, release, true);
    addEventListener("pointermove", moved, true);
    addEventListener("blur", release);
    document.addEventListener("visibilitychange", hidden);
    for (const t of ["touchstart", "touchend", "touchcancel"] as const) el.addEventListener(t, touch, { passive: true });
    addEventListener("beforeprint", before);
    addEventListener("afterprint", after);
    sized.observe(el);
    sized.observe(block.current!);
    return () => {
      el.removeEventListener("scroll", onScroll);
      el.removeEventListener("scrollend", ended);
      el.removeEventListener("pointerdown", press, true);
      for (const t of ["pointerup", "pointercancel", "lostpointercapture"] as const) removeEventListener(t, release, true);
      removeEventListener("pointermove", moved, true);
      removeEventListener("blur", release);
      document.removeEventListener("visibilitychange", hidden);
      for (const t of ["touchstart", "touchend", "touchcancel"] as const) el.removeEventListener(t, touch);
      removeEventListener("beforeprint", before);
      removeEventListener("afterprint", after);
      sized.disconnect();
      clearTimeout(at.resting);
      cancelAnimationFrame(at.frame);
      at.frame = 0;
    };
  }, [layout, at]);

  useImperativeHandle(
    ref,
    () => ({
      toEnd() {
        at.following = true;
        at.near = true;
        at.goal = null;
        draw();
      },
      reveal(key, where) {
        if (!layout.has(key)) return false;
        at.goal = { key, where };
        at.following = false;
        draw();
        return true;
      },
      hold(key) {
        const top = at.tops.get(key);
        if (top === undefined) return;
        layout.put(key, top);
        at.following = false;
      },
      focus(key) {
        if (!layout.has(key)) return;
        at.goal = { key, where: "least" };
        at.focus = key;
        at.following = false;
        draw();
      },
      row: (key) => block.current?.querySelector<HTMLElement>(`:scope > [data-key="${CSS.escape(key)}"]`) ?? null,
      element: () => scroller.current,
    }),
    [layout, at],
  );

  // The rows near the screen, and any other that must stay, each in its
  // place, with the room between them.
  const shown = new Set<number>();
  for (let i = at.from; i <= at.to; i++) shown.add(i);
  for (const key of keep) {
    const i = layout.indexOf(key);
    if (i >= 0) shown.add(i);
  }
  const rows: ReactNode[] = [];
  let last = -1;
  for (const i of [...shown].sort((a, b) => a - b)) {
    if (last >= 0 && i > last + 1) {
      const room = layout.top(i) - layout.top(last) - layout.height(last);
      rows.push(<div key={`room-${keys[i]}`} className="log-room" style={{ height: room }} />);
    } else if (last >= 0) {
      const height = holes.reduce((all, h) => all + (h.index === i ? h.height : 0), 0);
      if (height > 0) rows.push(<div key={`room-${keys[i]}`} className="log-room" style={{ height }} />);
    }
    rows.push(row(i));
    last = i;
  }

  // With rows, one of them is the Tab key's stop. Without, the list itself
  // is, as what it says may be longer than the window is high.
  const stop = keys.length === 0 ? 0 : undefined;

  return (
    <div ref={scroller} className={className} role="log" aria-live="off" aria-label={label} tabIndex={stop} {...events}>
      {children}
      <div ref={space} className="log-space">
        <div ref={block} className="log-block">
          {rows}
        </div>
      </div>
      {keys.length === 0 && empty}
      {foot}
    </div>
  );
}
