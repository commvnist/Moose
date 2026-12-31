// What the page and worker say about local search: the query and what a
// match shows. The search service owns these.

import type { SearchHit, SearchResult } from "../store";

/// The search service's request: the messages this device kept of the
/// community shown, of a conversation, or of all of them (`everywhere`).
export type SearchRequest =
  /// Searches the messages this device kept of the community shown, of a
  /// conversation, or of all of them (`everywhere`): answers a
  /// `SearchReply`, or null where this device keeps no messages.
  { op: "search"; query: string; conversation?: string; everywhere: boolean; limit: number };

/// A kept message that matched, with what is shown beside it.
export interface FoundMessage extends SearchHit {
  /// `where` is a conversation, not a community.
  conversation: boolean;
  /// The community's or conversation's name.
  place: string;
  channelName: string | null;
  /// Who sent it, and the webhook it is a relayed post of.
  name: string;
  relayed: string | null;
}

export interface SearchReply extends SearchResult {
  hits: FoundMessage[];
  /// The time of the oldest message looked through, if any.
  since: number | null;
  /// The account has other devices, which may keep other messages.
  others: boolean;
}
