// What the worker does for forum posts, and what a message carries beyond its
// words, as it is kept.

import { Problem } from "../problem";
import { changes } from "../shared/expiry";
import type { ChatMessage, CustomEmoji, LinkPreview } from "../shared/protocol";
import { numberOf } from "../shared/sorted";

/// Has the engine close the post `post` among `list`, or mark it solved. It
/// stays as long as the post does.
export function setPostState(
  session: { set_post_state(channel: number, post: string, closed: boolean, solved: boolean, now: number): void },
  list: readonly ChatMessage[],
  { channel, post, closed, solved }: { channel: number; post: number; closed: boolean; solved: boolean },
) {
  const m = list.find((x) => x.channel === channel && numberOf(x) === post && changes(x) === undefined);
  if (!m?.hash || !m.ref) throw new Problem("That post isn't here any more.");
  const named = { id: post, hash: m.hash, ref: m.ref, disappearsAfter: m.disappearsAfter ?? 0, targetTime: m.serverTime };
  session.set_post_state(channel, JSON.stringify(named), closed, solved, Date.now());
}

/// What a message carries beyond its text and files, leaving out what it
/// lacks.
export function rich(m: {
  ref?: string;
  replyTo?: number | null;
  targetRef?: string | null;
  emoji?: CustomEmoji[];
  previews?: LinkPreview[];
  reaction?: ChatMessage["reaction"] | null;
  edit?: ChatMessage["edit"] | null;
  postState?: Omit<NonNullable<ChatMessage["postState"]>, "byModerator"> | null;
  poll?: ChatMessage["poll"] | null;
  vote?: ChatMessage["vote"] | null;
  byModerator?: boolean;
  tags?: number[] | null;
  disappearsAfter?: number;
  received?: number;
  disappeared?: boolean;
  library?: ChatMessage["library"] | null;
}): Partial<Pick<ChatMessage, "library" | "ref" | "replyTo" | "targetRef" | "emoji" | "previews" | "reaction" | "edit" | "postState" | "poll" | "vote" | "byModerator" | "tags" | "disappearsAfter" | "received" | "disappeared">> {
  const out: ReturnType<typeof rich> = {};
  if (m.ref) out.ref = m.ref;
  if (m.replyTo != null) out.replyTo = m.replyTo;
  if (m.targetRef) out.targetRef = m.targetRef;
  if (m.emoji?.length) out.emoji = m.emoji;
  if (m.previews?.length) out.previews = m.previews;
  if (m.reaction) {
    const { target, emoji, custom, remove } = m.reaction;
    out.reaction = { target, emoji, remove, ...(custom ? { custom } : {}) };
  }
  if (m.edit) out.edit = { target: m.edit.target };
  if (m.poll) out.poll = m.poll;
  if (m.vote) out.vote = m.vote;
  if (m.postState) {
    const { target, closed, solved } = m.postState;
    out.postState = { target, closed, solved, byModerator: !!m.byModerator };
  }
  if (m.byModerator) out.byModerator = true;
  if (m.library) out.library = m.library;
  // `[]` is an edit that takes them off.
  if (m.tags) out.tags = m.tags;
  if (m.disappearsAfter) out.disappearsAfter = m.disappearsAfter;
  if (m.received !== undefined) out.received = m.received;
  if (m.disappeared) out.disappeared = true;
  return out;
}
