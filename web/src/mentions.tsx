// Mentions in a message's text. The text carries them as tokens, as the
// engine reads them for its wake hints: `<@{identity hex}>` names a member,
// `<@&{role id}>` a role, and `@everyone` and `@here` their groups. The
// composer shows "@Name" and sends the token; a message shows the name.

import { Fragment, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { Member, Role } from "./protocol";

const TOKEN = /<@&(\d+)>|<@([0-9a-f]{64})>|@(everyone|here)(?![\p{L}\p{N}_])/gu;

/// The names a text's mentions show, in order: "@Name" for a member or
/// role, as written for @everyone and @here.
export function mentionNames(text: string, members: Map<string, Member>, roles: Map<number, Role>): string[] {
  if (!text.includes("@")) return [];
  return [...text.matchAll(TOKEN)].map((m) => {
    if (m[1] !== undefined) {
      const role = roles.get(Number(m[1]));
      return role ? `@${role.name}` : "@deleted-role";
    }
    if (m[2] !== undefined) {
      const member = members.get(m[2]);
      return member ? `@${member.nickname || member.name}` : "@someone";
    }
    return m[0];
  });
}

/// Each mention token of `text` and the name it shows, from
/// `mentionNames`.
export function mentionsShown(text: string, names: string[]): Map<string, string> {
  return new Map([...text.matchAll(TOKEN)].map((m, i) => [m[0], names[i] ?? m[0]]));
}

/// `text` as its reader sees it, to copy it as a whole.
export const withMentions = (text: string, mentions: Map<string, string>) => text.replace(TOKEN, (token) => mentions.get(token) ?? token);

/// Shows `text` with each mention token in it as its name (`mentionsShown`).
export function MentionsIn({ text, mentions }: { text: string; mentions: Map<string, string> }) {
  if (mentions.size === 0) return <>{text}</>;
  const parts: ReactNode[] = [];
  let at = 0;
  for (const m of text.matchAll(TOKEN)) {
    parts.push(text.slice(at, m.index));
    at = m.index + m[0].length;
    parts.push(
      <span key={m.index} className="mention">
        {mentions.get(m[0]) ?? m[0]}
      </span>,
    );
  }
  parts.push(text.slice(at));
  return (
    <>
      {parts.map((p, k) => (
        <Fragment key={k}>{p}</Fragment>
      ))}
    </>
  );
}

/// A message's text with its mentions shown by `names`, from
/// `mentionNames`: a row compares those rather than the member list,
/// which is new with each update.
export function MentionText({ text, names }: { text: string; names: string[] }) {
  const parts: ReactNode[] = [];
  let at = 0;
  let i = 0;
  for (const m of text.matchAll(TOKEN)) {
    parts.push(text.slice(at, m.index));
    at = m.index + m[0].length;
    parts.push(
      <span key={m.index} className="mention">
        {names[i++] ?? m[0]}
      </span>,
    );
  }
  parts.push(text.slice(at));
  return (
    <>
      {parts.map((p, k) => (
        <Fragment key={k}>{p}</Fragment>
      ))}
    </>
  );
}

/// Something the composer offers after "@".
export interface MentionOption {
  /// Shown in the list and put in the draft.
  shown: string;
  /// Sent in its place.
  token: string;
  detail: string;
}

/// What may be mentioned here: members by name, roles that are
/// mentionable (all of them for one who may mention everyone), and
/// @everyone and @here where the member may (always, in a conversation).
export function mentionOptions(
  members: Member[],
  roles: Role[],
  me: string | undefined,
  mayEveryone: boolean,
): MentionOption[] {
  const options: MentionOption[] = members
    .filter((m) => m.id !== me)
    .map((m) => ({ shown: `@${m.nickname || m.name}`, token: `<@${m.id}>`, detail: (!m.nickname && m.unnamed) || m.address }));
  for (const r of roles) {
    if (!r.everyone && (r.mentionable || mayEveryone)) options.push({ shown: `@${r.name}`, token: `<@&${r.id}>`, detail: "Role" });
  }
  if (mayEveryone) {
    options.push({ shown: "@everyone", token: "@everyone", detail: "Everyone who can see this channel" });
    options.push({ shown: "@here", token: "@here", detail: "Everyone online who can see this channel" });
  }
  return options;
}

/// The "@" being typed before the caret, as its start and the text after it.
function typing(draft: string, caret: number): { start: number; query: string } | null {
  const m = /(^|\s)@([^\s@<>]{0,32})$/u.exec(draft.slice(0, caret));
  return m ? { start: caret - m[2].length - 1, query: m[2].toLowerCase() } : null;
}

const CODE = /(```[\s\S]*?```|`[^`\n]+`)/;

/// The options by their small names, null where two share one, and the lengths
/// of those, the longest first.
interface Table {
  names: Map<string, MentionOption | null>;
  lengths: number[];
}

function tableOf(options: MentionOption[]): Table {
  const names = new Map<string, MentionOption | null>();
  for (const o of options) {
    const name = o.shown.toLowerCase();
    names.set(name, names.has(name) ? null : o);
  }
  return { names, lengths: [...new Set([...names.keys()].map((n) => n.length))].sort((a, b) => b - a) };
}

/// Kept for as long as the options are: a draft is read at every key, and a
/// community may have thousands of members.
const tables = new WeakMap<MentionOption[], Table>();
function kept(options: MentionOption[]): Table {
  let table = tables.get(options);
  if (!table) tables.set(options, (table = tableOf(options)));
  return table;
}

/// `text` as sent: each "@Name" in it becomes its token. A name picked
/// from the list is the one picked; one typed out is the only member or
/// role of that name, in any case, and stays as typed where there are two.
/// The longest name wins, so "@Ann Lee" isn't taken for "@Ann", and code
/// stays as written.
export function withTokens(text: string, picked: MentionOption[], options: MentionOption[]): string {
  if (!text.includes("@")) return text;
  const { names, lengths } = kept(options);
  const own = new Map(picked.map((o) => [o.shown.toLowerCase(), o]));
  const all = [...new Set([...lengths, ...[...own.keys()].map((n) => n.length)])].sort((a, b) => b - a);
  return text
    .split(CODE)
    .map((part, i) => {
      const low = part.toLowerCase();
      // Code, or a letter whose small form is of another length, which
      // would shift the rest.
      if (i % 2 === 1 || low.length !== part.length) return part;
      let out = "";
      let from = 0;
      for (const m of part.matchAll(/(?<![\p{L}\p{N}_@<])@/gu)) {
        if (m.index < from) continue;
        for (const length of all) {
          const end = m.index + length;
          if (end > part.length) continue;
          const name = low.slice(m.index, end);
          const found = own.get(name) ?? names.get(name);
          if (!found || found.shown === found.token || /^[\p{L}\p{N}_]/u.test(part.slice(end, end + 2))) continue;
          out += part.slice(from, m.index) + found.token;
          from = end;
          break;
        }
      }
      return out + part.slice(from);
    })
    .join("");
}

/// The composer's mention picker: what it offers for the "@" before the
/// caret, the keys that move through and pick from it, and the draft as
/// sent, with each picked name as its token.
export function useMentions(draft: string, setDraft: (d: string) => void, options: MentionOption[]) {
  const [caret, setCaret] = useState(0);
  const [active, setActive] = useState(0);
  const [closed, setClosed] = useState<string | null>(null);
  const [picked, setPicked] = useState<MentionOption[]>([]);
  /// Where the caret goes once a pick's draft is shown.
  const place = useRef<{ input: HTMLTextAreaElement; at: number } | null>(null);
  useLayoutEffect(() => {
    if (!place.current) return;
    place.current.input.setSelectionRange(place.current.at, place.current.at);
    place.current = null;
  }, [draft]);
  const at = typing(draft, caret);
  const offered = useMemo(() => {
    if (!at) return [];
    return options
      .filter((o) => o.shown.slice(1).toLowerCase().includes(at.query))
      .sort((a, b) => Number(!a.shown.slice(1).toLowerCase().startsWith(at.query)) - Number(!b.shown.slice(1).toLowerCase().startsWith(at.query)))
      .slice(0, 8);
  }, [at?.query, at?.start, options]);
  const open = offered.length > 0 && closed !== `${at?.start}:${draft}`;
  const index = Math.min(active, offered.length - 1);

  function pick(o: MentionOption, input: HTMLTextAreaElement | null) {
    if (!at) return;
    const before = draft.slice(0, at.start);
    const after = draft.slice(caret);
    const next = `${before}${o.shown} ${after}`;
    setDraft(next);
    setPicked((p) => (p.some((x) => x.shown === o.shown) ? p : [...p, o]));
    const to = before.length + o.shown.length + 1;
    setCaret(to);
    setActive(0);
    if (input) place.current = { input, at: to };
  }

  /// Handles a key for the picker; true when it took the key.
  function onKey(event: KeyboardEvent<HTMLTextAreaElement>): boolean {
    if (!open) return false;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive((index + step + offered.length) % offered.length);
      return true;
    }
    if ((event.key === "Enter" || event.key === "Tab") && !event.shiftKey) {
      event.preventDefault();
      pick(offered[index], event.currentTarget);
      return true;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      setClosed(`${at?.start}:${draft}`);
      return true;
    }
    return false;
  }

  const sent = (text: string) => withTokens(text, picked, options);

  /// A sent text back as a draft, to edit it: each mention token it holds
  /// shown as its name, and counted as picked, so `sent` gives the tokens
  /// back.
  function restore(text: string): string {
    const found = options.filter((o) => o.shown !== o.token && text.includes(o.token));
    setPicked(found);
    return found.reduce((out, o) => out.split(o.token).join(o.shown), text);
  }

  return {
    open,
    offered,
    index,
    pick,
    onKey,
    sent,
    reset: () => setPicked([]),
    restore,
    track: (input: HTMLTextAreaElement) => setCaret(input.selectionStart ?? input.value.length),
  };
}
