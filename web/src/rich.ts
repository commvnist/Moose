// How a channel's messages are shown: reactions and edits arrive as
// messages of their own, and are folded into the messages they name.

import type { ChatMessage, CustomEmoji, LinkPreview } from "./protocol";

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
  /// isn't loaded or was deleted.
  replied?: { message: ChatMessage; text: string } | null;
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

/// Folds `list` (ordered by id) into the messages to show. An edit counts
/// only when its sender sent the message it names, and the newest edit
/// wins; a reaction counts until its sender removes it. Reactions and
/// edits whose message isn't loaded wait in the list until it is.
export function fold(list: ChatMessage[], me: string | undefined): Shown[] {
  const byId = new Map<number, ChatMessage>();
  for (const m of list) if (!m.reaction && !m.edit) byId.set(m.id, m);
  const edits = new Map<number, ChatMessage>();
  const reactions = new Map<number, Map<string, { emoji: string; custom?: CustomEmoji; who: string[] }>>();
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
      const { target, emoji, custom, remove } = m.reaction;
      if (!named(target, m.targetRef)) continue;
      const on = reactions.get(target) ?? new Map<string, { emoji: string; custom?: CustomEmoji; who: string[] }>();
      reactions.set(target, on);
      const key = custom ? `${emoji}|${custom.image}` : emoji;
      const entry = on.get(key) ?? { emoji, custom, who: [] };
      entry.who = entry.who.filter((w) => w !== m.sender);
      if (!remove) entry.who.push(m.sender);
      if (entry.who.length > 0) on.set(key, entry);
      else on.delete(key);
    }
  }
  const current = (m: ChatMessage) => edits.get(m.id) ?? m;
  return [...byId.values()].map((m) => {
    const now = current(m);
    const shown: Shown = {
      message: m,
      current: now,
      text: now.text,
      emoji: now.emoji ?? [],
      previews: now.previews ?? [],
      edited: now !== m,
      // An edit changes only the body: a forum post's title stays judged.
      held: now.held ?? (now !== m ? m.titleHeld : null) ?? null,
      reactions: [...(reactions.get(m.id) ?? new Map()).entries()].map(([key, r]) => ({
        key,
        emoji: r.emoji,
        ...(r.custom ? { custom: r.custom } : {}),
        who: r.who,
        mine: me !== undefined && r.who.includes(me),
      })),
    };
    if (m.replyTo !== undefined) {
      const target = named(m.replyTo, m.targetRef);
      const quoted = target && current(target);
      shown.replied = target && quoted ? { message: target, text: quoted.held ? "(hidden)" : quoted.text } : null;
    }
    return shown;
  });
}
