// How a channel's messages are shown: reactions and edits arrive as
// messages of their own, and are folded into the messages they name.

import { changes } from "./expiry";
import { stateOf, type PostStated } from "./postState";
import type { ChatMessage, CustomEmoji, LinkPreview } from "./protocol";
import { numberOf } from "./sorted";
import { isEmoji } from "./status";
import { replyCounts, type Replies } from "./threads";

export { numberOf };

/// One reaction under a message: the emoji and who chose it.
export interface Reacted {
  /// Tells two reactions apart: the emoji, and a custom one's image.
  key: string;
  emoji: string;
  custom?: CustomEmoji;
  /// The members who reacted, in the order they did.
  who: string[];
  mine: boolean;
}

/// A message as shown: its newest text, and the reactions and reply it
/// carries.
export interface Shown {
  message: ChatMessage;
  /// The message whose text is shown: its newest edit, else `message`.
  current: ChatMessage;
  text: string;
  /// A post's title as last edited; empty for anything else.
  title: string;
  /// A post's tags as last edited, by id.
  tags: number[];
  emoji: CustomEmoji[];
  previews: LinkPreview[];
  edited: boolean;
  /// The automod rule its shown text matches, from its newest edit where
  /// it has one, or its title does: shown hidden until asked for.
  held: string | null;
  reactions: Reacted[];
  /// Of a poll: what names its number as a vote, oldest first (polls.ts
  /// counts them).
  votes?: readonly ChatMessage[];
  /// Of a forum post that was closed or marked solved at any time.
  state?: PostStated;
  /// The message it replies to as now shown; `null` when that message
  /// isn't loaded, "deleted" when it was deleted, "disappeared" when its
  /// time was over.
  replied?: { message: ChatMessage; text: string } | "deleted" | "disappeared" | null;
  /// Deleted, and shown only because others' replies are in its thread.
  gone: boolean;
}

/// `m` with what it names, where that is `old`, naming the same message as it
/// is now, with another number: by ref, or in a thread by hash.
export function namingNow<M extends Pick<ChatMessage, "edit" | "reaction" | "vote" | "postState" | "replyTo" | "targetRef" | "thread" | "library">>(m: M, old: { id: number; ref?: string; hash?: string }, now: ChatMessage): M {
  const names = old.ref !== undefined && m.targetRef === old.ref;
  const inIt = !!m.thread && !!old.hash && !!now.hash && m.thread.id === old.id && m.thread.hash === old.hash;
  const edit = names && m.edit?.target === old.id;
  const reaction = names && m.reaction?.target === old.id;
  const vote = names && m.vote?.target === old.id;
  const answers = names && m.replyTo === old.id;
  const state = names && m.postState?.target === old.id;
  // Files added to a version name it by number and ref.
  const added = m.library?.addsTo;
  const adds = added?.version === old.id && added.ref === old.ref;
  if (!inIt && !edit && !reaction && !vote && !answers && !state && !adds) return m;
  return {
    ...m,
    ...(edit ? { edit: { target: now.id } } : {}),
    ...(reaction ? { reaction: { ...m.reaction!, target: now.id } } : {}),
    ...(vote ? { vote: { ...m.vote!, target: now.id } } : {}),
    ...(answers ? { replyTo: now.id } : {}),
    ...(state ? { postState: { ...m.postState!, target: now.id } } : {}),
    ...(adds ? { library: { ...m.library, addsTo: { version: now.id, ref: added.ref } } } : {}),
    ...(inIt ? { thread: { id: now.id, hash: now.hash! } } : {}),
  };
}

/// Whether two messages of one channel are the same one, sent again under
/// another number after its server was put back. Their sender alone can give
/// two the same ref, so what they say must be the same too: else words or files
/// others have seen would go, or become others, without a word. The later one
/// may say what the earlier was edited to (`shown`), as an edit lost with its
/// message goes in it. What is quoted may be missing: it may have been lost.
export function isSentAgain(a: ChatMessage, b: ChatMessage): boolean {
  if (a.id === b.id || !a.ref || a.ref !== b.ref || a.sender !== b.sender) return false;
  if (!Number.isInteger(a.id) || !Number.isInteger(b.id)) return false;
  const [old, now] = a.id < b.id ? [a, b] : [b, a];
  const carried = (m: ChatMessage) =>
    JSON.stringify([
      !!m.thread,
      m.webhook ?? null,
      !!m.deleted,
      !!m.disappearsAfter,
      m.attachments.map(({ blob, name, type, size }) => [blob, name, type, size]),
      !!m.edit,
      m.postState ? [m.postState.closed, m.postState.solved] : null,
      m.library ? [m.library.item, m.library.version?.number, m.library.addsTo?.ref] : null,
      m.reaction ? [m.reaction.emoji, m.reaction.remove, m.reaction.custom?.image ?? null] : null,
      m.poll ? [m.poll.options, m.poll.several, m.poll.endsAt] : null,
      m.vote?.choices ?? null,
    ]);
  const drawn = (m: ChatMessage) => JSON.stringify([m.emoji ?? [], m.previews ?? []]);
  // A library's files too, where both have them at hand.
  const listed = (m: ChatMessage) => (m.library?.files?.length ? JSON.stringify(m.library.files.map((f) => [f.name, f.size, f.sha256])) : null);
  if (listed(old) && listed(now) && listed(old) !== listed(now)) return false;
  // With what is left of its time: never more.
  if (carried(old) !== carried(now) || (now.disappearsAfter ?? 0) > (old.disappearsAfter ?? 0)) return false;
  // A title too may be the one the earlier was edited to.
  if ((now.title ?? "") !== (old.title ?? "") && now.title !== (old as { shown?: { title?: string } }).shown?.title) return false;
  const tags = (of: { tags?: number[] } | undefined) => JSON.stringify(of?.tags ?? []);
  if (tags(now) !== tags(old) && tags(now) !== tags((old as { shown?: { tags?: number[] } }).shown)) return false;
  return (old.text === now.text && drawn(old) === drawn(now)) || (old as { shown?: { text: string } }).shown?.text === now.text;
}

/// Whether `edit` changes what `target` shows: it names the target by id
/// and by ref (so a server answering the id with another message moves
/// nothing), came from the target's own sender, and after the target.
/// Search keeps to the same rule (web/src/shared/store.ts).
export function editsMessage(
  edit: Pick<ChatMessage, "id" | "sender" | "targetRef" | "edit">,
  target: Pick<ChatMessage, "id" | "sender" | "ref" | "was" | "poll">,
): boolean {
  // A poll can't be edited: its votes are for the options as sent.
  return (
    !target.poll &&
    edit.edit?.target === numberOf(target) &&
    target.ref !== undefined &&
    edit.targetRef === target.ref &&
    edit.sender === target.sender &&
    edit.id > (target.was?.id ?? target.id)
  );
}

const NOBODY: ReadonlySet<string> = new Set();
/// One list for all without any, so that a message unchanged stays the same.
const NO_TAGS: number[] = [];

/// What a message is shown with.
export interface Around {
  me: string | undefined;
  online: boolean;
  blocked: ReadonlySet<string>;
  /// The message `id` and `ref` name, no reaction or edit.
  message(id: number, ref: string | undefined): ChatMessage | undefined;
  /// The newest edit that changes `of`.
  edit(of: ChatMessage): ChatMessage | undefined;
  /// The reactions that name the number of `of`, oldest first.
  reactions(of: ChatMessage): readonly ChatMessage[];
  /// The votes that name the number of `of`, oldest first.
  votes(of: ChatMessage): readonly ChatMessage[];
  /// The state messages that name the number of `of`.
  states(of: ChatMessage): readonly ChatMessage[];
  /// Whether message `id` has replies in its thread.
  hasReplies(id: number): boolean;
}

/// A reaction, edit or reply names its message by id and by ref, so a
/// server that answers the id with another message moves none of them.
export const names = (ref: string | undefined, target: ChatMessage) => ref !== undefined && target.ref === ref;

function reacted(m: ChatMessage, { me, blocked, reactions }: Around): Reacted[] {
  const on = new Map<string, { emoji: string; custom?: CustomEmoji; who: Set<string> }>();
  for (const r of reactions(m)) {
    if (blocked.has(r.sender) || !names(r.targetRef, m)) continue;
    const { emoji, custom, remove } = r.reaction!;
    // Words under someone's message are no reaction to it.
    if (!custom && !isEmoji(emoji)) continue;
    const key = custom ? `${emoji}|${custom.image}` : emoji;
    const entry = on.get(key) ?? { emoji, custom, who: new Set<string>() };
    // Whoever reacts again comes last.
    entry.who.delete(r.sender);
    if (!remove) entry.who.add(r.sender);
    if (entry.who.size > 0) on.set(key, entry);
    else on.delete(key);
  }
  return [...on.entries()].map(([key, r]) => ({
    key,
    emoji: r.emoji,
    ...(r.custom ? { custom: r.custom } : {}),
    who: [...r.who],
    mine: me !== undefined && r.who.has(me),
  }));
}

/// `m` as shown; null where it isn't: deleted, or its deletion on its way
/// (`online`), but for one whose thread has others' replies.
export function shownOf(m: ChatMessage, around: Around): Shown | null {
  const { online, blocked } = around;
  const gone = (x: ChatMessage) => !!x.deleted || (!!x.deleting && online);
  if (gone(m)) {
    if (m.hidden || m.thread || !around.hasReplies(m.id)) return null;
    return { message: m, current: m, text: "", title: "", tags: NO_TAGS, emoji: [], previews: [], edited: false, held: null, reactions: [], gone: true };
  }
  const now = around.edit(m) ?? m;
  // One's own edit shows before it is sent, as a message does.
  const says = m.saving ?? now;
  // Only what has a title can be given another, and an edit that names none
  // leaves the first.
  const edited = m.title ? says !== m && says.title : undefined;
  const shown: Shown = {
    message: m,
    current: now,
    text: says.text,
    title: edited || (m.title ?? ""),
    // `[]` of an edit is none; without any it leaves them.
    tags: (m.title && says !== m ? says.tags : undefined) ?? m.tags ?? NO_TAGS,
    emoji: says.emoji ?? [],
    previews: says.previews ?? [],
    edited: says !== m,
    // An edit is judged with the title it names; without one, the first
    // title stays judged.
    held: now.held ?? (now !== m && !(m.title && now.title) ? m.titleHeld : null) ?? null,
    reactions: reacted(m, around),
    gone: false,
  };
  if (m.poll) shown.votes = around.votes(m);
  const states = m.thread ? [] : around.states(m);
  if (states.length > 0) shown.state = stateOf(m, states);
  if (m.replyTo !== undefined) {
    const target = around.message(m.replyTo, m.targetRef);
    if (!target) shown.replied = null;
    else if (gone(target)) shown.replied = target.hidden ? null : target.disappeared ? "disappeared" : "deleted";
    else {
      const quoted = around.edit(target) ?? target;
      shown.replied = { message: target, text: quoted.held || blocked.has(target.sender) ? "(hidden)" : (target.saving ?? quoted).text };
    }
  }
  return shown;
}

/// Folds `list` (ordered by id) into the messages to show. An edit counts
/// only when its sender sent the message it names, and the newest edit
/// wins; a reaction counts until its sender removes it. Reactions and
/// edits whose message isn't loaded wait in the list until it is. Deleted
/// messages are left out, and those whose deletion is on its way (`online`),
/// except where others' replies are in the thread one roots. What the
/// `blocked` react with and what they said in a quote stay out.
export function fold(list: ChatMessage[], me: string | undefined, online: boolean, blocked: ReadonlySet<string> = NOBODY): Shown[] {
  const byId = new Map<number, ChatMessage>();
  for (const m of list) if (changes(m) === undefined) byId.set(m.id, m);
  const edits = new Map<number, ChatMessage>();
  const reactions = new Map<number, ChatMessage[]>();
  const votes = new Map<number, ChatMessage[]>();
  const states = new Map<number, ChatMessage[]>();
  const beside = list.filter((m) => !Number.isInteger(m.id));
  const named = (id: number, ref: string | undefined) =>
    [byId.get(id), ...beside.filter((m) => numberOf(m) === id)].find((m) => m && changes(m) === undefined && names(ref, m));
  for (const m of list) {
    if (m.edit) {
      const target = named(m.edit.target, m.targetRef);
      if (target && editsMessage(m, target)) edits.set(target.id, m);
    } else if (m.reaction) {
      const { target } = m.reaction;
      const on = reactions.get(target);
      if (on) on.push(m);
      else reactions.set(target, [m]);
    } else if (m.vote) {
      const { target } = m.vote;
      const on = votes.get(target);
      if (on) on.push(m);
      else votes.set(target, [m]);
    } else if (m.postState) {
      const { target } = m.postState;
      states.set(target, [...(states.get(target) ?? []), m]);
    }
  }
  let counts: Map<number, Replies> | undefined;
  const around: Around = {
    ...{ me, online, blocked },
    message: named,
    edit: (of) => edits.get(of.id),
    reactions: (of) => reactions.get(numberOf(of)) ?? [],
    votes: (of) => votes.get(numberOf(of)) ?? [],
    states: (of) => states.get(numberOf(of)) ?? [],
    hasReplies: (id) => (counts ??= replyCounts(list)).has(id),
  };
  return [...byId.values()].flatMap((m) => shownOf(m, around) ?? []);
}
