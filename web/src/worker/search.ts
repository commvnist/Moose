// Local search over the messages this device kept: which places may be
// searched, what each match may show, and how its words are matched. It owns
// the search's parts and calls the kept-message index through the history
// the worker hands it.

import { matches, terms, words } from "../shared/search";
import { plain } from "../shared/markdown";
import { conversationChannel, type Member, type View } from "../shared/protocol";
import type { PendingMessage } from "../shared/protocol/files";
import type { FoundMessage, SearchReply } from "../shared/protocol/search";
import type { History, KeptMessage, Place, Saved, SearchHit, SearchPlace, ConversationEntry } from "../shared/store";
import type { Session } from "../wasm/moose_wasm.js";

/// What the search service asks of the worker around it. The keeper it is
/// handed back by `keeper` is opaque here: the host's other calls read it.
export interface SearchHost {
  keeper(where: string, conversation: boolean): unknown | null;
  view(k: unknown): View | null;
  pending(k: unknown): PendingMessage[];
  session(k: unknown): Session | null;
  placeOf(where: string, k: unknown): Place | null;
  sidesOf(where: string, k: unknown, channel: number | null, place: Place): Place[];
  numbered(k: unknown, h: SearchHit, m: KeptMessage): boolean;
  wentAs(k: unknown, byLog: Set<string>, channel: number, id: number, m: KeptMessage): unknown;
  isGivenAgain(k: unknown, m: KeptMessage): boolean;
  deletedByLog(where: string, session: Session | null): Set<string>;
  conversation(where: string): ConversationEntry | undefined;
  conversationTitle(where: string): string;
  placeName(where: string): string;
  peopleOf(where: string): Record<string, { name?: string } | undefined>;
  nameOf(session: Session | null, id: string): string | null;
  shownName(member: Member): string;
  relayedAs(view: View | null, h: SearchHit): string | null;
  history(): History | null;
  saved(): Saved | null;
  blockedIn(entry: ConversationEntry): unknown;
  blocked(): Set<string>;
  others(): boolean;
}

export class SearchService {
  constructor(private readonly host: SearchHost) {}

  /// One place's part in a search: what of it may be shown, and by which
  /// names.
  searchable(where: string, conversation: boolean) {
    const k = this.host.keeper(where, conversation);
    const place = k ? this.host.placeOf(where, k) : null;
    const view = k ? this.host.view(k) : null;
    const own = conversation ? conversationChannel(view) : null;
    const shown = conversation
      ? own ? [own] : []
      : (view?.community?.channels ?? []).filter((c) => c.kind === "text" && c.canView);
    if (!k || !place || shown.length === 0) return null;
    // What automod hides is found only by those who may show it.
    const moderated = new Set(shown.filter((c) => c.canManageMessages).map((c) => c.id));
    const session = this.host.session(k);
    // Gone from view already, and found again only if the server refuses.
    const queued = JSON.parse(session?.deletions_queued() || "[]") as [number, number][];
    const deleting = new Set(queued.map(([channel, id]) => `${channel}:${id}`));
    const byLog = this.host.deletedByLog(where, session);
    const entry = conversation ? this.host.conversation(where) : undefined;
    const channels = shown.map((c) => c.id);
    return {
      places: [place, ...this.host.sidesOf(where, k, null, place)].map((at): SearchPlace => ({ ...at, channels })),
      /// One's own messages on screen here that the server hasn't taken
      /// yet, by the same words as kept ones (store.ts `messageWords`),
      /// newest first.
      pending: (wanted: string[]): SearchHit[] =>
        this.host
          .pending(k)
          .filter((p) => channels.includes(p.channel) && matches(wanted, [plain(p.text), ...p.files.map((f) => f.name)].flatMap(words)))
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
        this.host.numbered(k, h, m) &&
        !deleting.has(`${h.channel}:${h.id}`) &&
        !this.host.wentAs(k, byLog, m.channel, m.id, m) &&
        !this.host.isGivenAgain(k, m) &&
        (moderated.has(h.channel) || !session?.held(h.sender, h.channel, h.title, h.text)),
      named: (h: SearchHit): FoundMessage => {
        const member = view?.community?.members.find((m) => m.id === h.sender);
        return {
          ...h,
          conversation,
          place: entry ? this.host.conversationTitle(where) : (view?.community?.name ?? this.host.placeName(where)),
          channelName: conversation ? null : (shown.find((c) => c.id === h.channel)?.name ?? null),
          name: member
            ? this.host.shownName(member)
            : ((conversation && this.host.peopleOf(where)[h.sender]?.name) || this.host.nameOf(session, h.sender) || "Someone"),
          relayed: this.host.relayedAs(view, h),
        };
      },
    };
  }

  /// Searches what this device kept of `where`'s current session, a
  /// community's or a conversation's, or of all of this account's.
  async search(where: string, conversation: boolean, everywhere: boolean, query: string, limit: number): Promise<SearchReply | null> {
    const history = this.host.history();
    const saved = this.host.saved();
    if (!history || !saved) return null;
    const all = everywhere
      ? [
          ...Object.keys(saved.servers).map((host) => [host, false] as const),
          // One with someone blocked is hidden, so nothing in it is found.
          ...saved.conversations.filter((e) => !this.host.blockedIn(e)).map((e) => [e.conversation, true] as const),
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
    const blocked = this.host.blocked();
    const [result, since] = await Promise.all([
      history.search(places, query, limit, (h, m) => !blocked.has(h.sender) && parts.get(h.where)!.shows(h, m), own),
      history.oldest(places),
    ]);
    return {
      ...result,
      hits: result.hits.map((h) => parts.get(h.where)!.named(h)),
      since,
      others: this.host.others(),
    };
  }
}
