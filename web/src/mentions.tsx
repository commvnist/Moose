// Mentions in a message's text. The text carries them as tokens, as the
// engine reads them for its wake hints: `<@{identity hex}>` names a member,
// `<@&{role id}>` a role, and `@everyone` and `@here` their groups. The
// composer shows "@Name" and sends the token; a message shows the name.

import { Fragment, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { doubtOf, shownName } from "./shared/names";
import type { Member, Role } from "./shared/protocol";

/// `text` in small letters, for two spellings of one name to be the same: an
/// accent may be part of its letter or stand behind it, and a Greek word ends
/// in another small letter than it has within.
const small = (text: string) => (/^[\0-\x7f]*$/.test(text) ? text.toLowerCase() : text.normalize("NFC").toLowerCase().normalize("NFC").replaceAll("ς", "σ"));

const capital = (text: string) => text.slice(0, 1).toUpperCase() + text.slice(1);

/// What follows "@everyone" or "@here" and makes it another word is told by the
/// engine too (`has_word` in crates/client/src/messages/mentions.rs): were the two not the
/// same, one would wake everyone with nothing marked in the text.
const TOKEN = /<@&(\d+)>|<@([0-9a-f]{64})>|@(everyone|here)(?![\p{Alphabetic}\p{N}_\u0300-\u036f])/gu;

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
      return member ? `@${shownName(member)}` : "@someone";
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
  /// The name alone, where `shown` says more: it doesn't say who is meant.
  bare?: string;
}

/// A name that says of whom it is, as the app itself does.
const POSES = /\([^()]*@[^()]*\)|\(\s*role\s*\)/i;

/// What may be mentioned here: members by name, roles that are
/// mentionable (all of them for one who may mention everyone), and
/// @everyone and @here where the member may (always, in a conversation).
export function mentionOptions(
  members: Member[],
  roles: Role[],
  me: string | undefined,
  mayEveryone: boolean,
): MentionOption[] {
  const named = members.filter((m) => m.id !== me).map((m) => ({ m, name: m.nickname || m.name }));
  const theirs = roles.filter((r) => !r.everyone && (r.mentionable || mayEveryone));
  const times = new Map<string, number>();
  for (const { name } of [...named, ...theirs]) times.set(small(name), (times.get(small(name)) ?? 0) + 1);
  // Where another's looks the same, or could be taken for what the app says of
  // another, the text says which it is.
  const which = (name: string, is: string, alike = false) =>
    is && (alike || times.get(small(name))! > 1 || POSES.test(name.normalize("NFKC"))) ? { shown: `@${name} (${is})`, bare: `@${name}` } : { shown: `@${name}` };
  const options: MentionOption[] = named.map(({ m, name }) => ({
    ...which(name, m.address, m.alike),
    token: `<@${m.id}>`,
    detail: capital(doubtOf(m) ?? "") || (!m.nickname && m.unnamed) || m.address,
  }));
  for (const r of theirs) options.push({ ...which(r.name, "role"), token: `<@&${r.id}>`, detail: "Role" });
  if (mayEveryone) {
    options.push({ shown: "@everyone", token: "@everyone", detail: "Everyone who can see this channel" });
    options.push({ shown: "@here", token: "@here", detail: "Everyone online who can see this channel" });
  }
  return options;
}

/// The "@" being typed before the caret, as its start and the text after it.
function typing(draft: string, caret: number): { start: number; query: string } | null {
  const m = /(^|\s)@([^\s@<>]{0,32})$/u.exec(draft.slice(0, caret));
  return m ? { start: caret - m[2].length - 1, query: small(m[2]) } : null;
}

/// What would make a name before it another one.
const LETTER = /^\p{Cf}*[\p{L}\p{M}\p{N}_]/u;
/// An "@" that begins a name: not within a word or an address. An accent before
/// it belongs to the letter it stands on; the marks that make an emoji of a
/// sign, or a key of a digit, are part of no word.
const BEGINS = /(?<![\p{L}\p{N}_@<](?:(?![\ufe0f\u20e3])\p{M})*)@/gu;
const CODE = /(```[\s\S]*?```|`[^`\n]+`)/;

/// The options by their small names, null for one that doesn't say who is
/// meant, and the length of the longest.
interface Table {
  names: Map<string, MentionOption | null>;
  most: number;
}

function tableOf(options: MentionOption[]): Table {
  const names = new Map<string, MentionOption | null>();
  for (const o of options) {
    const name = small(o.shown);
    names.set(name, names.has(name) ? null : o);
  }
  // In capitals a name with ı looks like the one with i.
  for (const name of [...names.keys()]) if (name.includes("ı")) names.set(name.replaceAll("ı", "i"), null);
  for (const { bare } of options) if (bare && !names.has(small(bare))) names.set(small(bare), null);
  return { names, most: [...names.keys()].reduce((most, n) => Math.max(most, n.length), 0) };
}

const letters = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/// The option whose whole name `text` begins with, and how much of it that is.
/// Read a letter at a time, each with all that belongs to it: only what looks
/// like the name is it, and a small letter may be longer than its capital.
function namedAt(text: string, { names, most }: Table): { option: MentionOption; length: number } | null {
  // Written apart, an accent and its letter are longer than the two in one.
  const near = text.slice(0, 4 * most + 40);
  let low = "";
  let found: { option: MentionOption | null; length: number } | null = null;
  for (const { segment, index } of letters.segment(near)) {
    low += small(segment);
    if (low.length > most) break;
    const option = names.get(low);
    const length = index + segment.length;
    // The longest wins: a shorter name that it begins with isn't meant.
    if (option !== undefined && !(option && option.shown === option.token) && !LETTER.test(text.slice(length, length + 40))) found = { option, length };
  }
  return found?.option ? { option: found.option, length: found.length } : null;
}

/// Kept for as long as the options are: a draft is read at every key, and a
/// community may have thousands of members.
const tables = new WeakMap<MentionOption[], Table>();
function kept(options: MentionOption[]): Table {
  let table = tables.get(options);
  if (!table) tables.set(options, (table = tableOf(options)));
  return table;
}

/// Someone picked from the list, and where in the text the name stands.
export interface Pick {
  at: number;
  shown: string;
  token: string;
}

/// `picks` of the text `was`, once it is `now`: each where its name stands by
/// then. One whose name was touched is none any more.
export function picksIn(picks: Pick[], was: string, now: string): Pick[] {
  if (was === now || picks.length === 0) return picks;
  const most = Math.min(was.length, now.length);
  let before = 0;
  while (before < most && was[before] === now[before]) before += 1;
  let after = 0;
  while (after < most - before && was[was.length - 1 - after] === now[now.length - 1 - after]) after += 1;
  const by = now.length - was.length;
  return picks.flatMap((p) => {
    if (p.at + p.shown.length <= before) return [p];
    return p.at >= was.length - after ? [{ ...p, at: p.at + by }] : [];
  });
}

/// `text` as sent: each "@Name" in it becomes its token. A name picked
/// from the list is the one picked, where it stands; one typed out is the only
/// member or role of that name, in any case, and stays as typed where there are
/// two. The longest name wins, so "@Ann Lee" isn't taken for "@Ann", and code
/// stays as written.
export function withTokens(text: string, picks: Pick[], options: MentionOption[]): string {
  if (!text.includes("@")) return text;
  const table = kept(options);
  const own = new Map(picks.map((p) => [p.at, p]));
  let begins = 0;
  return text
    .split(CODE)
    .map((part, i) => {
      const at = begins;
      begins += part.length;
      // Code.
      if (i % 2 === 1) return part;
      let out = "";
      let from = 0;
      for (const m of part.matchAll(BEGINS)) {
        if (m.index < from) continue;
        const pick = own.get(at + m.index);
        if (pick && part.startsWith(pick.shown, m.index) && !LETTER.test(part.slice(m.index + pick.shown.length))) {
          out += part.slice(from, m.index) + pick.token;
          from = m.index + pick.shown.length;
          continue;
        }
        const named = namedAt(part.slice(m.index, m.index + 4 * table.most + 80), table);
        if (!named) continue;
        out += part.slice(from, m.index) + named.option.token;
        from = m.index + named.length;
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
  const [held, setHeld] = useState<{ text: string; picks: Pick[] }>({ text: draft, picks: [] });
  const picks = picksIn(held.picks, held.text, draft);
  if (held.text !== draft) setHeld({ text: draft, picks });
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
      .filter((o) => small(o.shown.slice(1)).includes(at.query))
      .sort((a, b) => Number(!small(a.shown.slice(1)).startsWith(at.query)) - Number(!small(b.shown.slice(1)).startsWith(at.query)))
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
    setHeld({ text: next, picks: [...picksIn(picks, draft, next), { at: at.start, shown: o.shown, token: o.token }] });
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

  /// `text`: what is in the field, or that without the space around it.
  const sent = (text: string) => {
    const by = text === draft ? 0 : draft.length - draft.trimStart().length;
    return withTokens(text, by ? picks.map((p) => ({ ...p, at: p.at - by })) : picks, options);
  };

  /// A sent text with each mention token it holds shown as its name.
  const named = (text: string) => options.reduce((out, o) => (o.shown === o.token ? out : out.split(o.token).join(o.shown)), text);

  /// A sent text back as a draft, to edit it: each mention token it holds
  /// shown as its name, and counted as picked, so `sent` gives the tokens
  /// back.
  function restore(text: string): string {
    const by = new Map(options.map((o) => [o.token, o]));
    const picks: Pick[] = [];
    let out = "";
    let from = 0;
    for (const m of text.matchAll(TOKEN)) {
      const o = by.get(m[0]);
      if (!o || o.shown === o.token) continue;
      out += text.slice(from, m.index);
      picks.push({ at: out.length, shown: o.shown, token: o.token });
      out += o.shown;
      from = m.index + m[0].length;
    }
    out += text.slice(from);
    setHeld({ text: out, picks });
    return out;
  }

  return {
    open,
    offered,
    index,
    pick,
    onKey,
    sent,
    named,
    reset: () => setHeld({ text: "", picks: [] }),
    restore,
    track: (input: HTMLTextAreaElement) => setCaret(input.selectionStart ?? input.value.length),
  };
}
