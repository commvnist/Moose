// Local search over the messages this device kept: which places may be
// searched, what each match may show, and how its words are matched. It owns
// the search's parts and calls the kept-message index through the history
// that state.ts holds.

import { serverName } from "../shared/links";
import { shownName } from "../shared/names";
import { matches, terms, words } from "../shared/search";
import { plain } from "../shared/markdown";
import { conversationChannel } from "../shared/protocol";
import type { FoundMessage, SearchReply } from "../shared/protocol/search";
import type { KeptMessage, Place, SearchHit, SearchPlace } from "../shared/store";
import type { Session } from "../wasm/moose_wasm.js";
import { blockedIn } from "./blocking";
import { isGivenAgain, numbered, type Keeper } from "./conn";
import { devices } from "./document";
import { blocked, conversationTitle, peopleOf, relayedAs } from "./people";
import { conns, findSpace, history, placeOf, saved, sessionIn } from "./state";
import { nameOf } from "./verifying";

/// What the search service asks of the worker around it: what of a place's
/// messages is still to be shown, which rests on what the worker alone keeps.
export interface SearchHost {
  sidesOf(where: string, k: Keeper, channel: number | null, place: Place): Place[];
  wentAs(k: Keeper, byLog: Set<string>, channel: number, id: number, m: KeptMessage): unknown;
  deletedByLog(where: string, session: Session | null): Set<string>;
}

export class SearchService {
  constructor(private readonly host: SearchHost) {}

  /// One place's part in a search: what of it may be shown, and by which
  /// names.
  searchable(where: string, conversation: boolean) {
    const k = conversation ? findSpace(where) : conns.get(where);
    const place = k ? placeOf(where, k) : null;
    const view = k ? k.screen.view : null;
    const own = conversation ? conversationChannel(view) : null;
    const shown = conversation
      ? own ? [own] : []
      : (view?.community?.channels ?? []).filter((c) => c.kind === "text" && c.canView);
    if (!k || !place || shown.length === 0) return null;
    // What automod hides is found only by those who may show it.
    const moderated = new Set(shown.filter((c) => c.canManageMessages).map((c) => c.id));
    const session = sessionIn(k);
    // Gone from view already, and found again only if the server refuses.
    const queued = JSON.parse(session?.deletions_queued() || "[]") as [number, number][];
    const deleting = new Set(queued.map(([channel, id]) => `${channel}:${id}`));
    const byLog = this.host.deletedByLog(where, session);
    const entry = conversation ? saved?.conversations.find((e) => e.conversation === where) : undefined;
    const channels = shown.map((c) => c.id);
    return {
      places: [place, ...this.host.sidesOf(where, k, null, place)].map((at): SearchPlace => ({ ...at, channels })),
      /// One's own messages on screen here that the server hasn't taken
      /// yet, by the same words as kept ones (store/searchIndex.ts `messageWords`),
      /// newest first.
      pending: (wanted: string[]): SearchHit[] =>
        k.screen.pending
          .filter((p) => channels.includes(p.channel) && matches(wanted, [p.title ?? "", plain(p.text), ...p.files.map((f) => f.name)].flatMap(words)))
          .map((p) => ({
            where,
            channel: p.channel,
            id: 0,
            sender: view?.me ?? "",
            serverTime: p.at,
            text: p.text,
            title: p.title ?? "",
            files: p.files.map((f) => f.name),
            pending: { key: p.key, failed: p.failed },
          }))
          .reverse(),
      shows: (h: SearchHit, m: KeptMessage) =>
        numbered(k, h, m) &&
        !deleting.has(`${h.channel}:${h.id}`) &&
        !this.host.wentAs(k, byLog, m.channel, m.id, m) &&
        !isGivenAgain(k, m) &&
        (moderated.has(h.channel) || !session?.held(h.sender, h.channel, h.title, h.text)),
      named: (h: SearchHit): FoundMessage => {
        const member = view?.community?.members.find((m) => m.id === h.sender);
        return {
          ...h,
          conversation,
          place: entry ? (conversationTitle(where) ?? serverName(where)) : (view?.community?.name ?? serverName(where)),
          channelName: conversation ? null : (shown.find((c) => c.id === h.channel)?.name ?? null),
          name: member
            ? shownName(member)
            : ((conversation && peopleOf(where)[h.sender]?.name) || nameOf(session, h.sender) || "Someone"),
          relayed: relayedAs(view, h),
        };
      },
    };
  }

  /// Searches what this device kept of `where`'s current session, a
  /// community's or a conversation's, or of all of this account's.
  async search(where: string, conversation: boolean, everywhere: boolean, query: string, limit: number): Promise<SearchReply | null> {
    // The history and the account as they are when the search begins: both are
    // replaced while one runs.
    const kept = history;
    const account = saved;
    if (!kept || !account) return null;
    const all = everywhere
      ? [
          ...Object.keys(account.servers).map((host) => [host, false] as const),
          // One with someone blocked is hidden, so nothing in it is found.
          ...account.conversations.filter((e) => !blockedIn(e)).map((e) => [e.conversation, true] as const),
        ]
      : [[where, conversation] as const];
    const parts = new Map(all.flatMap(([key, isOne]) => {
      const part = this.searchable(key, isOne);
      return part ? [[key, part] as const] : [];
    }));
    const places = [...parts.values()].flatMap((p) => p.places);
    // One's own messages still on their way are shown, so they are found
    // too, ahead of what is kept.
    const wanted = terms(query);
    const own = () => [...parts.values()].flatMap((p) => p.pending(wanted));
    const hidden = blocked();
    const [result, since] = await Promise.all([
      kept.search(places, query, limit, (h, m) => !hidden.has(h.sender) && parts.get(h.where)!.shows(h, m), own),
      kept.oldest(places),
    ]);
    return {
      ...result,
      hits: result.hits.map((h) => parts.get(h.where)!.named(h)),
      since,
      others: !!saved && devices(saved).some((d) => !d.current),
    };
  }
}
