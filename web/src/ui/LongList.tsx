// Lists of maybe thousands, drawn in full only near the screen. Far from it a
// row is what a screen reader says of it and the browser's search finds, as
// thousands in full cost time at every frame; those are made once it is quiet
// (quiet.ts), and until all are, each row says which of how many it is.

import { memo, useDeferredValue, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { whenQuiet } from "../quiet";
import { newStood, runsOf } from "./runs";
import { searchable, SearchField } from "./SearchField";

/// How many rows are drawn in full before it is known which are near the
/// screen, and how many of the others are made in one step.
export const AT_FIRST = 50;
const IN_A_STEP = 6;

/// What the runs of a list know of each other: how many of them aren't made
/// yet, how many still number their rows, and who waits for the first to be
/// none.
interface Tally {
  begun: boolean;
  unmade: number;
  numbered: number;
  waiting: Set<() => void>;
}

/// Tells each run when it comes near the part of the list on the screen, or
/// leaves it: one watcher for all runs of a list.
class Nearness {
  private readonly told = new Map<Element, (near: boolean) => void>();
  private watcher: IntersectionObserver | null = null;
  watch(el: Element, tell: (near: boolean) => void): () => void {
    this.watcher ??= new IntersectionObserver((seen) => seen.forEach((e) => this.told.get(e.target)?.(e.isIntersecting)), {
      root: el.closest(".members, .surface-section, .dialog-body"),
      rootMargin: "100% 0px",
    });
    this.told.set(el, tell);
    this.watcher.observe(el);
    return () => {
      this.told.delete(el);
      this.watcher?.unobserve(el);
    };
  }
  /// Tells the run `el` that it is near, before the watcher does.
  need(el: Element | null) {
    if (el) this.told.get(el)?.(true);
  }
}

export interface Together {
  tally: Tally;
  nearness: Nearness;
  /// The runs near the screen, by name.
  near: Set<string>;
}

/// What the runs of one list share; another for another `list`.
export function useTogether(list: unknown): Together {
  const together = useMemo<Together>(() => ({ tally: { begun: false, unmade: 0, numbered: 0, waiting: new Set() }, nearness: new Nearness(), near: new Set() }), [list]);
  // After the runs' own effects, which count themselves first.
  useEffect(() => {
    together.tally.begun = true;
  }, [together]);
  return together;
}

interface RunProps<T> {
  /// Its own among the runs of the list.
  name: string;
  from: number;
  of: number;
  items: T[];
  /// Whether it is made in full at once.
  first: boolean;
  /// Whether one of them has the focus, so that it is needed now.
  held?: boolean;
  /// Whether it is in full wherever it is.
  full?: boolean;
  together: Together;
  /// A row in full, or as far from the screen. Drawn anew where this is
  /// another function.
  row: (item: T, near: boolean) => ReactNode;
  /// The height of a row in full, about, in rem.
  height: number;
  className?: string;
}

/// Part of a list.
export const Run = memo(
  function Run<T extends { id: string | number }>({ name, from, of, items, first, held = false, full: always = false, together: { tally, nearness, near: allNear }, row, height, className }: RunProps<T>) {
    const [seen, setSeen] = useState(first);
    const near = seen || always;
    /// How many of its rows are made; without end once all were.
    const [upTo, setUpTo] = useState(() => (first || (tally.begun && tally.unmade === 0) ? Infinity : 0));
    const made = upTo === Infinity;
    if ((held || always) && !made) setUpTo(Infinity);
    const [numbered, setNumbered] = useState(() => !(tally.begun && tally.unmade === 0 && tally.numbered === 0));
    const ref = useRef<HTMLDivElement>(null);
    /// As `near`, or about to be: each run is told where it stands at first,
    /// too, and most have nothing to change then.
    const full = useRef(first);
    /// How high it was in full, which it stays: nothing moves as it is left.
    const [was, setWas] = useState<number | null>(null);
    useEffect(() => {
      let off = () => {};
      const at = ref.current!;
      const list = at.parentElement!;
      const beside = () => [at.previousElementSibling, at.nextElementSibling];
      // Tab goes on to a button of the run beside, sooner than the watcher may say that that one is near.
      const entered = () => beside().forEach((run) => nearness.need(run));
      const leave = () => {
        // What has the focus stays, and the runs beside it.
        if ([at, ...beside()].some((run) => run?.contains(document.activeElement))) return list.addEventListener("focusout", later, { once: true });
        full.current = false;
        setWas(at.offsetHeight / items.length);
        setSeen(false);
      };
      const later = () => void (off = whenQuiet(leave));
      const stop = nearness.watch(at, (is) => {
        off();
        list.removeEventListener("focusout", later);
        if (is) {
          full.current = true;
          setUpTo(Infinity);
          setSeen(true);
        } else if (full.current) {
          later();
        }
      });
      at.addEventListener("focusin", entered);
      return () => (off(), stop(), at.removeEventListener("focusin", entered), list.removeEventListener("focusout", later));
    }, [nearness, items.length]);
    useEffect(() => {
      if (!near) return;
      allNear.add(name);
      return () => void allNear.delete(name);
    }, [near, name, allNear]);
    useEffect(() => {
      if (made) return;
      tally.unmade++;
      return () => {
        if (--tally.unmade === 0) for (const tell of [...tally.waiting]) tell();
      };
    }, [made, tally]);
    useEffect(() => {
      if (made) return;
      return whenQuiet(() => setUpTo(upTo + IN_A_STEP < items.length ? upTo + IN_A_STEP : Infinity));
    }, [made, upTo, items.length]);
    useEffect(() => {
      if (!made || !numbered) return;
      tally.numbered++;
      let off = () => {};
      const look = () => {
        off();
        // Another may have come since.
        off = whenQuiet(() => tally.unmade === 0 && setNumbered(false));
      };
      tally.waiting.add(look);
      if (tally.unmade === 0) look();
      return () => {
        off();
        tally.waiting.delete(look);
        tally.numbered--;
      };
    }, [made, numbered, tally]);
    return (
      <div ref={ref} role="presentation" className={near ? "run" : "run far"} style={near ? undefined : was === null ? { minHeight: `${items.length * height}rem` } : { height: items.length * was }}>
        {upTo > 0 &&
          items.slice(0, upTo).map((item, i) => (
            <div key={item.id} role="listitem" className={near ? className : undefined} aria-posinset={numbered ? from + i + 1 : undefined} aria-setsize={numbered ? of : undefined}>
              {row(item, near)}
            </div>
          ))}
      </div>
    );
  },
  (a, b) => {
    // Rows that aren't numbered any more don't mind where they stand. Those far
    // away may be a few out while the rest is made: thousands would be numbered
    // anew otherwise, each time somebody comes online.
    const { tally, near } = b.together;
    const numbers = near.has(b.name) && (tally.unmade > 0 || tally.numbered > 0);
    return (
      (!numbers || (a.from === b.from && a.of === b.of)) &&
      a.name === b.name && a.row === b.row && a.together === b.together && a.held === b.held && a.full === b.full &&
      (a.items === b.items || (a.items.length === b.items.length && a.items.every((item, i) => item === b.items[i])))
    );
  },
) as <T extends { id: string | number }>(props: RunProps<T> & { key?: string }) => ReactNode;

/// A list this long is drawn near the screen alone, and has a search: far from
/// the screen a row has no buttons.
const LONG = 100;

/// The rows of `items` in a dialog, each `className`. `row` stays the same
/// function while nothing else in the rows changes; `words` is what a row far
/// from the screen says, and what is searched in.
export function LongList<T extends { id: string | number }>({
  items,
  row,
  words,
  search,
  height,
  className,
  list = "",
}: {
  items: T[];
  row: (item: T) => ReactNode;
  words: (item: T) => string;
  /// What the search is called.
  search: string;
  height: number;
  className?: string;
  /// Classes of the list.
  list?: string;
}) {
  // Once long it stays so: nobody's place in it is lost as the last goes.
  const [long, setLong] = useState(items.length > LONG);
  if (!long && items.length > LONG) setLong(true);
  const [query, setQuery] = useState("");
  const asked = searchable(useDeferredValue(query).trim());
  const found = useMemo(() => (long && asked ? items.filter((item) => searchable(words(item)).includes(asked)) : items), [items, long, asked]);
  const stood = useMemo(newStood, []);
  const runs = useMemo(() => (long ? runsOf(found, (item) => String(item.id), stood) : []), [found, long, stood]);
  const together = useTogether(null);
  const drawn = useMemo(() => (item: T, near: boolean) => (near ? row(item) : words(item)), [row]);
  if (!long)
    return (
      <ul className={`plain ${list}`}>
        {items.map((item) => (
          <li key={item.id} className={className}>
            {row(item)}
          </li>
        ))}
      </ul>
    );
  return (
    <>
      <SearchField label={search} value={query} onChange={setQuery}>
        {asked ? (found.length ? `${found.length} of ${items.length} found.` : "Nothing found.") : `${items.length} in all. Search to get straight to one and its buttons.`}
      </SearchField>
      <div role="list" className={`long-list ${list}`}>
        {/* Its ends are in full, for whoever comes in by the keyboard, and all of
            a few that were found. */}
        {runs.map(({ key, from, items: some }, i) => (
          <Run
            key={key}
            name={key}
            {...{ from, of: found.length, items: some, together, height, className }}
            first={from < AT_FIRST}
            full={found.length <= LONG || i === 0 || i === runs.length - 1}
            row={drawn}
          />
        ))}
      </div>
    </>
  );
}
