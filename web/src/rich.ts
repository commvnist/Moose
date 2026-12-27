// How a channel's messages are shown: reactions and edits arrive as
// messages of their own, and are folded into the messages they name.

import type { ChatMessage, CustomEmoji, LinkPreview } from "./protocol";
import { replyCounts } from "./threads";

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
  emoji: CustomEmoji[];
  previews: LinkPreview[];
  edited: boolean;
  /// The automod rule its shown text matches, from its newest edit where
  /// it has one, or its title does: shown hidden until asked for.
  held: string | null;
  reactions: Reacted[];
  /// The message it replies to as now shown; `null` when that message
  /// isn't loaded, "deleted" when it was deleted, "disappeared" when its
  /// time was over.
  replied?: { message: ChatMessage; text: string } | "deleted" | "disappeared" | null;
  /// Deleted, and shown only because others' replies are in its thread.
  gone: boolean;
}

/// Whether `edit` changes what `target` shows: it names the target by id
/// and by ref (so a server answering the id with another message moves
/// nothing), came from the target's own sender, and after the target.
/// Search keeps to the same rule (web/src/store.ts).
export function editsMessage(
  edit: Pick<ChatMessage, "id" | "sender" | "targetRef" | "edit">,
  target: Pick<ChatMessage, "id" | "sender" | "ref">,
): boolean {
  return (
    edit.edit?.target === target.id &&
    target.ref !== undefined &&
    edit.targetRef === target.ref &&
    edit.sender === target.sender &&
    edit.id > target.id
  );
}

const NOBODY: ReadonlySet<string> = new Set();

/// What a message is shown with.
export interface Around {
  me: string | undefined;
  online: boolean;
  blocked: ReadonlySet<string>;
  /// The message `id` names, no reaction or edit.
  message(id: number): ChatMessage | undefined;
  /// The newest edit that changes `of`.
  edit(of: ChatMessage): ChatMessage | undefined;
  /// The reactions that name message `id`, oldest first.
  reactions(id: number): readonly ChatMessage[];
  /// Whether message `id` has replies in its thread.
  hasReplies(id: number): boolean;
}

/// A reaction, edit or reply names its message by id and by ref, so a
/// server that answers the id with another message moves none of them.
const names = (ref: string | undefined, target: ChatMessage) => ref !== undefined && target.ref === ref;

function reacted(m: ChatMessage, { me, blocked, reactions }: Around): Reacted[] {
  const on = new Map<string, { emoji: string; custom?: CustomEmoji; who: Set<string> }>();
  for (const r of reactions(m.id)) {
    if (blocked.has(r.sender) || !names(r.targetRef, m)) continue;
    const { emoji, custom, remove } = r.reaction!;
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
    return { message: m, current: m, text: "", emoji: [], previews: [], edited: false, held: null, reactions: [], gone: true };
  }
  const now = around.edit(m) ?? m;
  // One's own edit shows before it is sent, as a message does.
  const says = m.saving ?? now;
  const shown: Shown = {
    message: m,
    current: now,
    text: says.text,
    emoji: says.emoji ?? [],
    previews: says.previews ?? [],
    edited: says !== m,
    // An edit changes only the body: a forum post's title stays judged.
    held: now.held ?? (now !== m ? m.titleHeld : null) ?? null,
    reactions: reacted(m, around),
    gone: false,
  };
  if (m.replyTo !== undefined) {
    const named = around.message(m.replyTo);
    const target = named && names(m.targetRef, named) ? named : undefined;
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
  for (const m of list) if (!m.reaction && !m.edit) byId.set(m.id, m);
  const edits = new Map<number, ChatMessage>();
  const reactions = new Map<number, ChatMessage[]>();
  for (const m of list) {
    if (m.edit) {
      const target = byId.get(m.edit.target);
      if (target && editsMessage(m, target)) edits.set(target.id, m);
    } else if (m.reaction) {
      const { target } = m.reaction;
      const on = reactions.get(target);
      if (on) on.push(m);
      else reactions.set(target, [m]);
    }
  }
  let counts: Map<number, number> | undefined;
  const around: Around = {
    ...{ me, online, blocked },
    message: (id) => byId.get(id),
    edit: (of) => edits.get(of.id),
    reactions: (id) => reactions.get(id) ?? [],
    hasReplies: (id) => (counts ??= replyCounts(list)).has(id),
  };
  return [...byId.values()].flatMap((m) => shownOf(m, around) ?? []);
}
