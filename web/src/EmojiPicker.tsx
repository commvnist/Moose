// The emoji to choose from: those last used, this device's own, and every
// other, found by name. The whole set is fetched as this opens; until it
// is there, those used most stand in their places and nothing moves.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { COMMON, emojiUrl, recent, used } from "./emoji";
import type { EmojiGroup } from "./emojiData";
import { useEmojiLibrary } from "./MessageParts";
import { fetched } from "./fetched";
import type { CustomEmoji } from "./shared/protocol";
import { EMOJI_TONE } from "./shared/storageNames";
import { Popover } from "./ui/Popover";

interface Choice {
  /// What goes into the text.
  emoji: string;
  name: string;
  /// Lower case, for the search: its name, then other words.
  words: string;
  custom?: CustomEmoji;
}

interface Section {
  name: string;
  icon: string;
  choices: Choice[];
}

// -- The set ------------------------------------------------------------------

const data = fetched(() => import("./emojiData"));
let whole: Section[] | null = null;

async function load(): Promise<Section[]> {
  if (whole) return whole;
  const { GROUPS, COUNTRIES } = await data();
  const sections = GROUPS.map(({ name, icon, emoji }: EmojiGroup) => ({
    name,
    icon,
    choices: emoji.split("\n").map((line) => {
      const [label, more = ""] = line.slice(line.indexOf(" ") + 1).split("|");
      return { emoji: line.slice(0, line.indexOf(" ")), name: label, words: `${label} ${more}`.toLowerCase() };
    }),
  }));
  const names = new Intl.DisplayNames(undefined, { type: "region" });
  const countries = COUNTRIES.split(" ").map((code) => {
    const name = names.of(code) ?? code;
    const emoji = String.fromCodePoint(...[...code].map((c) => 0x1f1e6 + c.charCodeAt(0) - 65));
    return { emoji, name: `flag of ${name}`, words: plain(`${name} flag ${code}`) };
  });
  sections.at(-1)!.choices.push(...countries.sort((a, b) => a.words.localeCompare(b.words)));
  return (whole = sections);
}

/// Lower case and without accents, as people type in a hurry.
const plain = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/// Those all of whose typed words begin a word of theirs: first where the
/// name begins so, then where a word of the name does.
function search(sections: Section[], query: string): Choice[] {
  const terms = plain(query).split(/[\s:_]+/).filter(Boolean);
  const found: [number, Choice][] = [];
  const seen = new Set<string>();
  for (const { choices } of sections) {
    for (const c of choices) {
      if (seen.has(c.emoji) || !terms.every((t) => c.words.startsWith(t) || c.words.includes(` ${t}`))) continue;
      seen.add(c.emoji);
      const first = c.words.indexOf(terms[0]);
      found.push([first === 0 ? (c.words.split(" ", 1)[0] === terms[0] ? 0 : 1) : first < c.name.length ? 2 : 3, c]);
    }
  }
  return found.sort((a, b) => a[0] - b[0]).map(([, c]) => c);
}

// -- Skin tones ------------------------------------------------------------------

const TONES = ["", "\u{1f3fb}", "\u{1f3fc}", "\u{1f3fd}", "\u{1f3fe}", "\u{1f3ff}"];
const TONE_NAMES = ["Yellow", "Light", "Medium light", "Medium", "Medium dark", "Dark"];
/// What a device can draw as one picture, where this browser can tell.
const ONE = (() => {
  try {
    return new RegExp("^\\p{RGI_Emoji}$", "v");
  } catch {
    return null;
  }
})();

/// `emoji` with skin of `tone`, or as it is where there is no such one.
function toned(emoji: string, tone: string): string {
  if (!tone) return emoji;
  const joined = emoji.includes("\u200d");
  const made = emoji.replace(/\p{Emoji_Modifier_Base}\ufe0f?/gu, (c) => (joined && c === "🤝" ? c : c.replace("\ufe0f", "") + tone));
  return made === emoji || (ONE ? ONE.test(made) : !joined) ? made : emoji;
}

// -- The picker ---------------------------------------------------------------------

const NONE: CustomEmoji[] = [];

/// How much is drawn beyond what shows, in lines.
const SPARE = 3;

type Line = { head: string } | { choices: Choice[]; from: number };

export function EmojiPicker({
  anchor,
  label,
  standard,
  onPick,
  onClose,
}: {
  anchor: RefObject<HTMLElement | null>;
  label: string;
  /// Without this device's own.
  standard?: boolean;
  onPick: (emoji: string, custom?: CustomEmoji) => void;
  onClose: () => void;
}) {
  const library = useEmojiLibrary();
  const own = standard ? NONE : library;
  const [touch] = useState(() => matchMedia("(pointer: coarse)").matches);
  const [sections, setSections] = useState(whole);
  const [lost, setLost] = useState(false);
  useEffect(() => {
    let live = true;
    load().then(
      (s) => live && setSections(s),
      () => live && setLost(true),
    );
    return () => void (live = false);
  }, []);
  // As they were when this opened: what is picked moves none of them.
  const [last] = useState(recent);
  const [tone, setTone] = useState(() => localStorage.getItem(EMOJI_TONE) ?? "");
  const [choosingTone, setChoosingTone] = useState(false);
  const [query, setQuery] = useState("");

  const all = useMemo<Section[]>(() => {
    const custom = own.map((e): Choice => ({ emoji: `:${e.name}:`, name: `:${e.name}:`, words: `${e.name.toLowerCase()} ${e.name.toLowerCase().replaceAll("_", " ")}`, custom: e }));
    const named = new Map([...custom, ...(sections ?? []).flatMap((s) => s.choices)].map((c) => [c.emoji, c]));
    const known = (emoji: string): Choice => {
      const c = named.get(emoji) ?? named.get(emoji.replace(/[\u{1f3fb}-\u{1f3ff}]/gu, ""));
      return { emoji, name: c?.name ?? emoji, words: c?.words ?? "", custom: c?.custom };
    };
    // One's own is gone from here once it is taken out of the settings.
    const often = [...new Set([...last.filter((e) => !e.startsWith(":") || named.has(e)), ...COMMON])].slice(0, 18).map(known);
    return [
      { name: "Often used", icon: "🕘", choices: often },
      ...(custom.length > 0 ? [{ name: "Your own", icon: "🌟", choices: custom }] : []),
      ...(sections ?? []),
    ];
  }, [own, sections, last]);

  // -- Lines of them ------------------------------------------------------------------

  const scroller = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ cell: 36, columns: 9, height: 288 });
  useLayoutEffect(() => {
    const el = scroller.current!;
    const cell = touch ? 44 : 36;
    setSize({ cell, columns: Math.max(1, Math.floor(el.clientWidth / cell)), height: el.clientHeight });
  }, []);
  const lines = useMemo(() => {
    const out: Line[] = [];
    let from = 0;
    const add = (choices: Choice[]) => {
      for (let i = 0; i < choices.length; i += size.columns) out.push({ choices: choices.slice(i, i + size.columns), from: from + i });
      from += choices.length;
    };
    if (query.trim()) add(search(all.slice(1), query));
    else {
      for (const s of all) {
        out.push({ head: s.name });
        add(s.choices);
      }
    }
    return out;
  }, [all, query, size.columns]);
  const [top, setTop] = useState(0);
  const first = Math.max(0, Math.floor(top / size.cell) - SPARE);
  const shown = lines.slice(first, Math.ceil((top + size.height) / size.cell) + SPARE);
  const group = lines.slice(0, Math.floor(top / size.cell) + 1).findLast((l) => "head" in l);

  // -- With the keyboard ---------------------------------------------------------------

  /// The one the Tab key comes to, and whether it is to have focus.
  const [at, setAt] = useState({ index: 0, focus: false });
  const [over, setOver] = useState<Choice | null>(null);
  const field = useRef<HTMLInputElement>(null);
  const lineOf = (index: number) => lines.findIndex((l) => "from" in l && index >= l.from && index < l.from + l.choices.length);
  const count = lines.reduce((n, l) => n + ("from" in l ? l.choices.length : 0), 0);
  const go = (index: number) => {
    const line = lineOf(index);
    const el = scroller.current!;
    if (line < 0) return;
    const y = line * size.cell;
    if (y < el.scrollTop) el.scrollTop = y;
    else if (y + size.cell > el.scrollTop + size.height) el.scrollTop = y + size.cell - size.height;
    setTop(el.scrollTop);
    setAt({ index, focus: true });
  };
  useLayoutEffect(() => {
    if (!at.focus) return;
    scroller.current!.querySelector<HTMLElement>(`[data-at="${at.index}"]`)?.focus({ preventScroll: true });
  }, [at]);
  const onKeyDown = (e: KeyboardEvent) => {
    const from = (e.target as HTMLElement).dataset.at;
    if (from === undefined) return;
    const i = Number(from);
    const line = lineOf(i);
    const here = lines[line] as Extract<Line, { from: number }>;
    /// The one above or below, in the next line of emoji that way.
    const next = (by: 1 | -1) => {
      let l = line + by;
      while (lines[l] && "head" in lines[l]) l += by;
      const to = lines[l] as typeof here | undefined;
      return to ? to.from + Math.min(i - here.from, to.choices.length - 1) : -1;
    };
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1, ArrowDown: next(1), ArrowUp: next(-1), Home: here.from, End: here.from + here.choices.length - 1 }[e.key];
    if (to !== undefined) {
      e.preventDefault();
      if (to < 0) field.current?.focus();
      else if (to < count) go(to);
    } else if (e.key.length === 1 && e.key !== " " && !e.ctrlKey && !e.metaKey && !e.altKey) field.current?.focus();
  };

  const pick = (c: Choice) => {
    const emoji = c.custom ? c.emoji : toned(c.emoji, tone);
    used(emoji);
    onPick(emoji, c.custom);
  };
  return (
    <Popover anchor={anchor} label={label} onClose={onClose} side="above" align="end" className="emoji-picker">
      <input
        ref={field}
        type="search"
        value={query}
        data-autofocus={touch ? undefined : ""}
        placeholder="Find an emoji"
        aria-label="Find an emoji"
        onChange={(e) => {
          setQuery(e.target.value);
          setAt({ index: 0, focus: false });
          setTop((scroller.current!.scrollTop = 0));
        }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") {
            e.preventDefault();
            go(0);
          } else if (e.key === "Enter" && query.trim()) {
            e.preventDefault();
            const best = lines[0];
            if (best && "from" in best) pick(best.choices[0]);
          }
        }}
      />
      <div className="emoji-groups" role="group" aria-label="Go to">
        {all.map((s) => (
          <button
            key={s.name}
            type="button"
            tabIndex={-1}
            className={group && "head" in group && group.head === s.name ? "emoji-group on" : "emoji-group"}
            aria-label={s.name}
            title={s.name}
            onClick={() => {
              setQuery("");
              requestAnimationFrame(() => {
                let line = 0;
                for (const before of all.slice(0, all.indexOf(s))) line += 1 + Math.ceil(before.choices.length / size.columns);
                setTop((scroller.current!.scrollTop = line * size.cell));
              });
            }}
          >
            {s.icon}
          </button>
        ))}
      </div>
      <div
        ref={scroller}
        className="emoji-all"
        tabIndex={-1}
        // On a touch screen the keyboard would cover what opens.
        data-autofocus={touch ? "" : undefined}
        onScroll={(e) => setTop(e.currentTarget.scrollTop)}
        onKeyDown={onKeyDown}
        onPointerLeave={() => setOver(null)}
      >
        <div style={{ height: lines.length * size.cell, paddingTop: first * size.cell }}>
          {shown.map((l, n) =>
            "head" in l ? (
              <h2 key={`${l.head}`} className="emoji-head" style={{ height: size.cell }}>
                {l.head}
              </h2>
            ) : (
              <div key={first + n} className="emoji-line" style={{ height: size.cell }}>
                {l.choices.map((c, k) => (
                  <button
                    key={c.emoji}
                    type="button"
                    data-at={l.from + k}
                    tabIndex={l.from + k === at.index ? 0 : -1}
                    className="emoji-choice"
                    style={{ width: size.cell }}
                    aria-label={c.name}
                    onClick={() => pick(c)}
                    onFocus={() => {
                      setOver(c);
                      if (at.index !== l.from + k) setAt({ index: l.from + k, focus: false });
                    }}
                    onPointerEnter={() => setOver(c)}
                  >
                    {c.custom ? <img className="emoji" src={emojiUrl(c.custom) ?? undefined} alt="" /> : toned(c.emoji, tone)}
                  </button>
                ))}
              </div>
            ),
          )}
          {lines.length === 0 && <p className="emoji-none muted">No emoji by that name.</p>}
        </div>
      </div>
      <div className="emoji-foot">
        {choosingTone ? (
          TONES.map((t, i) => (
            <button
              key={TONE_NAMES[i]}
              type="button"
              className="emoji-choice"
              aria-label={`${TONE_NAMES[i]} skin`}
              aria-pressed={t === tone}
              autoFocus={t === tone}
              onClick={() => {
                try {
                  localStorage.setItem(EMOJI_TONE, t);
                } catch {
                  // Kept for this page only.
                }
                setTone(t);
                setChoosingTone(false);
              }}
            >
              {`✋${t}`}
            </button>
          ))
        ) : (
          <>
            <span className="muted">
              {over?.name ?? (lost ? "The other emoji couldn't be loaded." : own.length === 0 ? "Add your own in Settings." : "")}
            </span>
            <button type="button" className="emoji-choice" aria-label="Skin tone" title="Skin tone" onClick={() => setChoosingTone(true)}>
              {`✋${tone}`}
            </button>
          </>
        )}
      </div>
    </Popover>
  );
}
