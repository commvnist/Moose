// Which of a forum's posts show where.

import type { ChatMessage, ThreadRef } from "../shared/protocol";
import type { Shown } from "../shared/rich";
import { pinned } from "../shared/threads";

/// The pinned posts, in the order of the pins, newest first: those of `shown`
/// that the pins in `pins` name among `all`. A pinned reply is none, nor is a
/// post that is gone.
export function pinnedPosts(pins: readonly ThreadRef[], all: ChatMessage[], shown: Shown[]): Shown[] {
  return pins.flatMap((pin) => {
    const m = pinned(pin, all);
    if (m === null || m === "changed" || m.thread || m.deleted || m.disappeared) return [];
    const post = shown.find((s) => s.message.id === m.id);
    return post && !post.gone ? [post] : [];
  });
}

/// The posts listed below `above`, the largest `order` first, down to `until`
/// where the list doesn't go further.
export function listedPosts(shown: Shown[], above: Shown[], until: readonly [number, number] | null, order: (m: ChatMessage) => number): { shown: Shown; moved: number }[] {
  const taken = new Set(above.map((s) => s.message.id));
  return shown
    .filter((s) => !taken.has(s.message.id))
    .map((s) => ({ shown: s, moved: order(s.message) }))
    .filter(({ moved, shown }) => !until || moved > until[0] || (moved === until[0] && shown.message.id >= until[1]))
    .sort((a, b) => b.moved - a.moved || b.shown.message.id - a.shown.message.id);
}
