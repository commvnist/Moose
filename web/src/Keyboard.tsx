import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import type { Client } from "./client";
import { Dialog } from "./ui/Dialog";
import type { FoundMessage, Screen } from "./shared/protocol";
import { orSay } from "./ui/Notice";

// -- Going to a channel ---------------------------------------------------------

/// A channel, and perhaps a message in it, asked for until the community
/// or conversation it is in is shown and takes it.
let wanted: { host: string; channel: number; message?: number } | null = null;
const wanting = new Set<() => void>();
/// The channel each community shows when it is opened: the last one shown.
export const lastChannel = new Map<string, number>();

/// Shows `channel` of the community at `host`, switching to it first unless
/// `screen` already shows it.
export function goToChannel(client: Client, screen: Screen | null, host: string, channel: number, go = true) {
  wanted = { host, channel };
  lastChannel.set(host, channel);
  if (go && (!screen || screen.atHome || screen.host !== host)) {
    // A server left since: what is shown stays.
    client.request({ op: "switch", host }).catch(() => (wanted = null));
  }
  for (const f of wanting) f();
}

/// Shows the message a search found, in its community or conversation.
export function goToMessage(client: Client, screen: Screen | null, hit: FoundMessage) {
  if (!hit.conversation) goToChannel(client, screen, hit.where, hit.channel);
  // One not sent yet has no id: it waits at the end of its channel.
  wanted = { host: hit.where, channel: hit.channel, message: hit.pending ? undefined : hit.id };
  if (hit.conversation) orSay(client.request({ op: "home", conversation: hit.where }));
  for (const f of wanting) f();
}

/// Calls `show` with each channel, and message, asked for of the community
/// at `host` or the conversation of that key.
export function useWantedChannel(host: string, show: (channel: number, message?: number) => void) {
  const latest = useRef(show);
  latest.current = show;
  useEffect(() => {
    const take = () => {
      if (wanted?.host !== host) return;
      const { channel, message } = wanted;
      wanted = null;
      latest.current(channel, message);
    };
    take();
    wanting.add(take);
    return () => {
      wanting.delete(take);
    };
  }, [host]);
}

// -- Matching ---------------------------------------------------------------------

/// How well `query` matches `name` as letters in order (higher is better),
/// or null when it doesn't: runs of letters and the starts of words count
/// most, so "gen" finds "general" before "agent-notes".
export function fuzzy(query: string, name: string): number | null {
  const q = query.toLowerCase().replace(/\s+/g, "");
  const n = name.toLowerCase();
  if (!q) return 0;
  let score = 0;
  let at = 0;
  let run = 0;
  for (const ch of q) {
    const found = n.indexOf(ch, at);
    if (found < 0) return null;
    run = found === at ? run + 1 : 0;
    const wordStart = found === 0 || /[\s\-_#.]/.test(n[found - 1]);
    score += 1 + run * 2 + (wordStart ? 3 : 0) - Math.min(found - at, 5) * 0.2;
    at = found + 1;
  }
  return score - n.length * 0.01;
}

// -- The quick switcher -----------------------------------------------------------

export interface Destination {
  key: string;
  kind: "channel" | "conversation" | "community";
  name: string;
  /// Where it is, shown beside the name.
  detail: string;
  unread: boolean;
  mentions: number;
  go: () => void;
}

/// What the quick switcher offers: the shown community's text channels,
/// the conversations, and the communities.
export function destinations(client: Client, screen: Screen): Destination[] {
  const out: Destination[] = [];
  const community = screen.atHome ? null : screen.view?.community;
  if (community) {
    for (const c of community.channels) {
      if (!c.canView || c.kind !== "text") continue;
      const badge = screen.badges[c.id];
      out.push({
        key: `channel:${c.id}`,
        kind: "channel",
        name: `#${c.name}`,
        detail: community.name,
        unread: !!badge,
        mentions: badge?.mentions ?? 0,
        go: () => goToChannel(client, screen, screen.host, c.id),
      });
    }
  }
  for (const t of screen.home?.conversations ?? []) {
    out.push({
      key: `conversation:${t.key}`,
      kind: "conversation",
      name: t.name,
      detail: t.kind === "direct" ? "Direct message" : "Group",
      unread: t.unread,
      mentions: t.mentions,
      go: () => orSay(client.request({ op: "home", conversation: t.key })),
    });
  }
  for (const s of screen.servers) {
    if (!s.member) continue;
    out.push({
      key: `community:${s.host}`,
      kind: "community",
      name: s.name ?? s.host,
      detail: s.host,
      unread: s.unread,
      mentions: s.mentions,
      go: () => orSay(client.request({ op: "switch", host: s.host })),
    });
  }
  return out;
}

/// The places matching `query`, best first; with no query, the unread
/// ones first.
export function ranked(all: Destination[], query: string): Destination[] {
  const scored: { d: Destination; score: number }[] = [];
  for (const d of all) {
    const score = fuzzy(query, d.name);
    if (score !== null) scored.push({ d, score: score + (d.mentions > 0 ? 0.5 : 0) + (d.unread ? 0.25 : 0) });
  }
  if (!query) return scored.filter(({ d }) => d.unread).concat(scored.filter(({ d }) => !d.unread)).map(({ d }) => d);
  return scored.sort((a, b) => b.score - a.score).map(({ d }) => d);
}

const KIND_WORD = { channel: "Channel", conversation: "Conversation", community: "Community" } as const;

export function QuickSwitcher({ all, onClose }: { all: Destination[]; onClose: () => void }) {
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const list = useId();
  const shown = useMemo(() => ranked(all, query).slice(0, 30), [all, query]);
  const index = Math.min(active, shown.length - 1);

  function choose(d: Destination | undefined) {
    if (!d) return;
    onClose();
    d.go();
  }

  function onKey(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (shown.length === 0) return;
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive((index + step + shown.length) % shown.length);
    } else if (event.key === "Enter") {
      event.preventDefault();
      choose(shown[index]);
    }
  }

  return (
    <Dialog title="Jump to a channel or conversation" onClose={onClose}>
      <div className="quick-switcher">
        <input
          autoFocus data-autofocus
          type="text"
          role="combobox"
          aria-label="Find a channel, conversation or community"
          aria-autocomplete="list"
          aria-expanded={shown.length > 0}
          aria-controls={list}
          aria-activedescendant={shown.length > 0 ? `${list}-${index}` : undefined}
          placeholder="Where to?"
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setActive(0);
          }}
          onKeyDown={onKey}
        />
        <ul id={list} role="listbox" aria-label="Places">
          {shown.map((d, i) => (
            <li
              key={d.key}
              id={`${list}-${i}`}
              role="option"
              aria-selected={i === index}
              className={i === index ? "active" : undefined}
              onMouseMove={() => setActive(i)}
              onClick={() => choose(d)}
            >
              <span className={d.unread ? "name unread" : "name"}>{d.name}</span>
              <span className="muted detail">
                {KIND_WORD[d.kind]}
                {d.kind !== "community" ? ` · ${d.detail}` : ""}
              </span>
              {d.mentions > 0 && (
                <span className="count" aria-label={`${d.mentions} ${d.mentions === 1 ? "mention" : "mentions"}`}>
                  {d.mentions}
                </span>
              )}
            </li>
          ))}
        </ul>
        {shown.length === 0 && <p className="muted">Nothing here matches "{query}".</p>}
      </div>
    </Dialog>
  );
}

// -- The list of shortcuts --------------------------------------------------------

export const MOD = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘" : "Ctrl";

const SHORTCUTS: [string, string][] = [
  [`${MOD} K`, "Jump to a channel, conversation or community"],
  ["Alt ↑ / Alt ↓", "Previous or next channel"],
  ["Alt Shift ↑ / Alt Shift ↓", "Previous or next unread channel"],
  ["Esc", "Done with what's new: back to the newest messages"],
  ["↑ in an empty message box", "Edit your last message"],
  ["Enter / Shift Enter", "Send / new line"],
  ["Shift F10 on a channel or conversation", "Mute it, or choose what it notifies of"],
  [`${MOD} /`, "This list"],
];

export function ShortcutsList() {
  return (
    <div className="shortcuts-help">
      <table className="shortcuts">
        <tbody>
          {SHORTCUTS.map(([keys, what]) => (
            <tr key={keys}>
              <th scope="row">
                <kbd>{keys}</kbd>
              </th>
              <td>{what}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function ShortcutsHelp({ onClose }: { onClose: () => void }) {
  return (
    <Dialog title="Keyboard shortcuts" onClose={onClose}>
      <ShortcutsList />
    </Dialog>
  );
}

/// Ctrl or Cmd K opens the quick switcher and Ctrl or Cmd / the list of
/// shortcuts, wherever the focus is.
export function Keyboard({ client, screen }: { client: Client; screen: Screen }) {
  const [open, setOpen] = useState<"switch" | "help" | null>(null);
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      const k = e.key.toLowerCase();
      if (k !== "k" && k !== "/") return;
      e.preventDefault();
      setOpen((was) => {
        const next = k === "k" ? "switch" : "help";
        return was === next ? null : next;
      });
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);
  const all = useMemo(() => (open === "switch" ? destinations(client, screen) : []), [open, client, screen]);
  if (open === "switch") return <QuickSwitcher all={all} onClose={() => setOpen(null)} />;
  if (open === "help") return <ShortcutsHelp onClose={() => setOpen(null)} />;
  return null;
}

/// Alt Up and Down: the channel before or after the one shown; with Shift,
/// the nearest with unread messages, from the end once past it.
export function useChannelKeys(order: number[], shown: number | null, unread: (id: number) => boolean, show: (id: number) => void) {
  const latest = useRef({ order, shown, unread, show });
  latest.current = { order, shown, unread, show };
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (!e.altKey || e.ctrlKey || e.metaKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
      if (document.querySelector("dialog[open]")) return;
      const { order, shown, unread, show } = latest.current;
      if (order.length === 0) return;
      const step = e.key === "ArrowDown" ? 1 : -1;
      const from = shown === null ? -1 : order.indexOf(shown);
      e.preventDefault();
      if (!e.shiftKey) {
        const next = order[from + step];
        if (next !== undefined) show(next);
        return;
      }
      for (let n = 1; n < order.length + (from < 0 ? 1 : 0); n++) {
        const id = order[(((from + step * n) % order.length) + order.length) % order.length];
        if (unread(id)) return show(id);
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);
}
