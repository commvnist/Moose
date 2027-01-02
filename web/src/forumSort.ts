// How each forum's posts are sorted, as chosen on this device.

import { localSettings } from "./localSettings";
import type { PostSort } from "./shared/protocol";
import { FORUM_SORT } from "./shared/storageNames";

/// The forums, by a name of their own, that are sorted by when posts were sent.
const newest = localSettings<Record<string, true>>(FORUM_SORT, (saved) =>
  Object.fromEntries(Object.keys((saved as object | null) ?? {}).map((forum) => [forum, true as const])),
);

export const forumSort = (forum: string): PostSort => (newest.get()[forum] ? "newest" : "activity");

export const useForumSort = (forum: string): PostSort => (newest.use()[forum] ? "newest" : "activity");

export function setForumSort(forum: string, sort: PostSort) {
  const { [forum]: _, ...others } = newest.get();
  newest.replace(sort === "newest" ? { ...others, [forum]: true } : others);
}
