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
  const gone = (m: ChatMessage) => !!m.deleted || (!!m.deleting && online);
  const edits = new Map<number, ChatMessage>();
  const reactions = new Map<number, Map<string, { emoji: string; custom?: CustomEmoji; who: Set<string> }>>();
  // A reaction, edit or reply names its message by id and by ref, so a
  // server that answers the id with another message moves none of them.
  const named = (id: number, ref: string | undefined) => {
    const target = byId.get(id);
    return target && ref !== undefined && target.ref === ref ? target : undefined;
  };
  for (const m of list) {
    if (m.edit) {
      const target = byId.get(m.edit.target);
      if (target && editsMessage(m, target)) edits.set(target.id, m);
    } else if (m.reaction) {
      if (blocked.has(m.sender)) continue;
      const { target, emoji, custom, remove } = m.reaction;
      if (!named(target, m.targetRef)) continue;
      const on = reactions.get(target) ?? new Map<string, { emoji: string; custom?: CustomEmoji; who: Set<string> }>();
      reactions.set(target, on);
      const key = custom ? `${emoji}|${custom.image}` : emoji;
      const entry = on.get(key) ?? { emoji, custom, who: new Set<string>() };
      // Whoever reacts again comes last.
      entry.who.delete(m.sender);
      if (!remove) entry.who.add(m.sender);
      if (entry.who.size > 0) on.set(key, entry);
      else on.delete(key);
    }
  }
  const current = (m: ChatMessage) => edits.get(m.id) ?? m;
  let counts: Map<number, number> | undefined;
  const rows = [...byId.values()].filter((m) => !gone(m) || (!m.hidden && !m.thread && (counts ??= replyCounts(list)).has(m.id)));
  return rows.map((m) => {
    if (gone(m)) {
      return { message: m, current: m, text: "", emoji: [], previews: [], edited: false, held: null, reactions: [], gone: true };
    }
    const now = current(m);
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
      reactions: [...(reactions.get(m.id) ?? new Map()).entries()].map(([key, r]) => ({
        key,
        emoji: r.emoji,
        ...(r.custom ? { custom: r.custom } : {}),
        who: [...r.who],
        mine: me !== undefined && r.who.has(me),
      })),
      gone: false,
    };
    if (m.replyTo !== undefined) {
      const target = named(m.replyTo, m.targetRef);
      const quoted = target && current(target);
      shown.replied = target && gone(target) ? (target.hidden ? null : target.disappeared ? "disappeared" : "deleted") : target && quoted ? { message: target, text: quoted.held || blocked.has(target.sender) ? "(hidden)" : (target.saving ?? quoted).text } : null;
    }
    return shown;
  });
}
