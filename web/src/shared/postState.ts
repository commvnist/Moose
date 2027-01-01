// Whether a forum post is closed, and solved. Each state message says both,
// and the newest from the post's author or a moderator counts, by its number:
// they may arrive in any order.

import type { ChatMessage } from "./protocol";
import type { Shown } from "./rich";
import { numberOf } from "./sorted";

export interface PostStated {
  closed: boolean;
  solved: boolean;
  /// Who closed it; for one that is open, who said the last.
  by: string;
  /// Where it is closed: the number of the message that closed it, after
  /// which others' replies fold away.
  since: number | null;
}

/// The state of post `root`, by those of `states` that name it. With none
/// that counts, it is open and not solved.
export function stateOf(root: ChatMessage, states: readonly ChatMessage[]): PostStated {
  const counting = states
    .filter(
      (m) =>
        m.postState?.target === numberOf(root) &&
        root.ref !== undefined &&
        m.targetRef === root.ref &&
        (m.sender === root.sender || m.postState.byModerator) &&
        m.id > (root.was?.id ?? root.id),
    )
    .sort((a, b) => a.id - b.id);
  let closing: ChatMessage | null = null;
  for (const m of counting) {
    if (!m.postState!.closed) closing = null;
    // Solved or not since, it has been closed since the first of these.
    else closing ??= m;
  }
  const last = counting.at(-1);
  return { closed: !!closing, solved: !!last?.postState!.solved, by: (closing ?? last)?.sender ?? "", since: closing?.id ?? null };
}

/// The replies of `listed` that show in a post closed since message `since`:
/// those before it and moderators', and how many others there are.
export function foldLater(listed: Shown[], since: number | null): { listed: Shown[]; hidden: number } {
  if (since === null) return { listed, hidden: 0 };
  const shows = listed.filter(({ message: m }) => !m.thread || m.id < since || !!m.byModerator);
  return { listed: shows, hidden: listed.length - shows.length };
}
