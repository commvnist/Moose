// The tags of a forum and of its posts, and how far a list filtered by one is
// read. A post names its tags by id; the forum's list has their names, which
// travel sealed.

import type { Channel } from "./protocol";

export type ForumTag = NonNullable<Channel["tags"]>[number];

export const MAX_FORUM_TAGS = 20;
export const MAX_TAG_NAME = 30;
export const MAX_POST_TAGS = 5;

/// The tags of `of` that `ids` name, in the post's order. One the forum no
/// longer has isn't shown, and no more than a post may have.
export function tagsShown(ids: readonly number[], of: Channel["tags"]): ForumTag[] {
  return [...new Set(ids)].flatMap((id) => of?.find((tag) => tag.id === id) ?? []).slice(0, MAX_POST_TAGS);
}

/// An id for a new tag. Posts keep the ids of tags removed since, so none is
/// used again: the list can't say which were, and a number drawn at random
/// isn't one of them.
export function newTagId(of: readonly ForumTag[]): number {
  let id = 0;
  while (id === 0 || of.some((tag) => tag.id === id)) id = crypto.getRandomValues(new Uint32Array(1))[0];
  return id;
}

/// How far a filtered list is read before it says that it stopped: until this
/// many posts match, or this many pages were looked through.
export interface Look {
  found: number;
  pages: number;
}
export const LOOK: Look = { found: 20, pages: 10 };

export const looksOn = (found: number, pages: number, to: Look) => found < to.found && pages < to.pages;

/// As far again, from where `found` posts matched after `pages` pages.
export const lookFurther = (found: number, pages: number): Look => ({ found: found + LOOK.found, pages: pages + LOOK.pages });
