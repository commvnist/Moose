// The conversation of a channel, or of one outside communities.

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { flushSync } from "react-dom";
import { useBlocked } from "../Blocking";
import { CallBack, CallButton, placeOf } from "../calls/CallStart";
import { letBe, stillThereOf } from "../TakenOver";
import { slowmodeText } from "../slowmode";
import { isLoading, isUnread } from "../shared/names";
import { NameHere } from "../NamesAnew";
import { OpenedNotice } from "../Opened";
import { OwnerAwayNotice } from "../OwnerAway";
import { client } from "../session";
import { takeBack } from "../Deleting";
import { Part, Row } from "../ErrorBoundary";
import { ask } from "../ui/ask";
import { Dialog } from "../ui/Dialog";
import { Notice, Told, orSay, quietly, say } from "../ui/Notice";
import { WhoSends } from "./WhoSends";
import { NoticeWhileWriting } from "../NoticeBar";
import { act } from "../community";
import { ChevronLeftIcon, ForumIcon, HashIcon, LibraryIcon, EllipsisIcon, LockIcon, PinIcon, SearchIcon, ShieldCheckIcon, ThreadIcon, UsersIcon } from "../icons/index";
import { play } from "../sounds";
import { PeerStatus } from "../Status";
import { PlaceBell, type Target } from "../PlaceMenu";
import { deleting } from "../Moderate";
import { DISAPPEARED, TimerLine } from "../Disappearing";
import { KeyChangeNotice, VerifiedBadge, VerifyDialog } from "../Verify";
import { numberOf, type Shown } from "../shared/rich";
import { byId } from "../shared/sorted";
import { library, named } from "../emoji";
import { ANSWERS_ANOTHER, answered, backTo, draftKey, keepDraft, keptDraft } from "../drafts";
import { changes } from "../shared/expiry";
import { foldLater } from "../shared/postState";
import { PostStateBar } from "../log/PostStateBar";
import { ForumTags, TagChips } from "../log/PostTags";
import { tagsShown } from "../shared/tags";
import { Composer, type ComposerHandle, type Written } from "../log/Composer";
import { pollWords, type MadePoll } from "../log/MakePoll";
import { deliver, forget, ownOf, useOwn, useOwnFiles, type Adding, type Own } from "../log/own";
import { failureOf, type RowActions } from "../log/MessageRow";
import { Posts } from "../log/Posts";
import { ItemView } from "../library/ItemView";
import { Library } from "../library/Library";
import { holdsVersion, itemsOf } from "../shared/library";
import { pinnedPosts } from "../log/postList";
import { setForumSort, useForumSort } from "../forumSort";
import { LoneMessage, Messages, ownWords, webhookName, type Common, type Entry, type Fetching, type MessagesHandle, type ThreadNotes } from "../log/Messages";
import type { FileRef } from "../log/opened";
import { Listing } from "../log/listing";
import { pendingShown, rowKey } from "../log/rows";
import { Viewer } from "../log/Viewer";
import { MentionOptions } from "../log/writing";
import { useNamed } from "../memberGroups";
import { mentionOptions } from "../mentions";
import { MAX_PINS } from "../shared/protocol";
import { holesIn, NEWEST } from "../shared/ranges";
import { pinned, refOf, repliesSaid } from "../shared/threads";
import type {
  Channel,
  ChatMessage,
  Contacts,
  ConversationCall,
  CustomEmoji,
  Draft,
  KeyChange,
  LinkPreview,
  Member,
  PendingMessage,
  Role,
  Screen,
  TakenBack,
  ThreadRef,
  Verification,
  Webhook,
} from "../shared/protocol";
import { label } from "../memberLabel";
import { BackButton } from "../ui/pane";
import { reportMessage } from "./reporting";

/// Asks whether to send a message again that may have arrived.
function sendTwice() {
  return ask({
    title: "Send this message again?",
    about: "Your keys were changed after it went out. If it arrived, it will be there twice, or come back if it was deleted.",
    act: "Send again",
  });
}

/// Where messages wait for a key that this device lacks.
const EARLIER = "Some messages can't be opened here yet. They show once another device that has them is online.";

/// Why a channel waits whose device the members `names` list as theirs too,
/// and what ends that. With none left, apps of 0.10.0 let the device in only
/// once its member has joined again.
function listedToo(names: string[], conversation: boolean): string {
  if (!names.length)
    return `Someone's app is letting this device in. If that takes more than a few minutes, ${conversation ? "leave this conversation and ask to be added again" : "leave this community and join again"}.`;
  const them = names.join(" and ");
  return `This device is also on the device list of ${them}, so the apps of others here may not let it in. That ends once ${conversation ? `${them} is out of this conversation` : `whoever manages this community removes ${them}`}.`;
}

/// Shared so a conversation with no webhooks passes the same list each
/// render, and the memoized message list keeps its rows.
export const NO_WEBHOOKS: Webhook[] = [];

export function Conversation({
  channel,
  screen,
  where,
  members,
  roles = [],
  me,
  webhooks = NO_WEBHOOKS,
  onMembers,
  conversation,
  calls: callsTo,
  title,
  call,
  readOnly = null,
  onBack,
  backLabel,
  banners,
  onSearch,
  onAccess,
  onRemove,
  onDetails,
  onTimer,
  focus = null,
  peer = null,
  community,
  reportAs,
  communityName,
  verification,
  verifyWait: verifyWaitLeft = 0,
  unread = 0,
  onPerson,
}: {
  channel: Channel;
  /// The community's webhooks, whose posts show under their names.
  webhooks?: Webhook[];
  screen: Pick<Screen, "view" | "messages" | "pending" | "uploads" | "ready" | "waiting" | "awaits" | "lacking" | "spans" | "threadSpan" | "publishing" | "notice" | "connection" | "unopened">;
  /// The server's host, or the conversation's key: where its files live.
  where: string;
  members: Map<string, Member>;
  /// The community's roles, highest first; none in a conversation.
  roles?: Role[];
  /// This member's identity.
  me: string | undefined;
  onMembers?: () => void;
  /// A conversation's key, when this is one rather than a community's channel.
  conversation?: string;
  /// Whom its call rings for: the other person, or everyone in the group.
  calls?: "direct" | "group";
  /// Shown in place of the channel's name.
  title?: string;
  /// A conversation's call under way.
  call?: ConversationCall | null;
  /// Its server is gone, or can't be reached (its history is read from a
  /// copy), another conversation replaced it, this account is no longer
  /// or not yet in it, or blocked the other person: nothing can be sent.
  readOnly?: "gone" | "reading" | "replaced" | "removed" | "waiting" | "refused" | "blocked" | null;
  /// Goes back to the list of channels or conversations, named `backLabel`.
  onBack: () => void;
  backLabel: string;
  /// What is wrong now, under the header, which so keeps its place.
  banners?: React.ReactNode;
  /// Opens the search of its messages.
  onSearch?: () => void;
  /// Opens who sees the channel, for those who may set it.
  onAccess?: () => void;
  /// Opens what removes a member, for those who may.
  onRemove?: (member: string) => void;
  /// Opens a group's name and members.
  onDetails?: () => void;
  /// Opens how long messages stay in a direct conversation.
  onTimer?: () => void;
  /// A message of this channel to show and scroll to: a search's match.
  focus?: Focus | null;
  /// In a direct conversation: the other person (hex identity key), whom
  /// it offers to verify, and the notice that their key changed, until
  /// acknowledged.
  /// `known`: whether they are online can be told now.
  peer?: { identity: string; name: string; contacts: Contacts; keyChange: KeyChange | null; member: Member; known: boolean } | null;
  /// A community channel's threads and pins: `root` is the thread shown in
  /// place of the channel, `onThread` opens one (null: back to the channel),
  /// and `gone` says that its first message is known to be deleted.
  community?: {
    /// Null until the channel's pin lists are read, so a pin never
    /// replaces a list not yet known.
    pins: ThreadRef[] | null;
    loaded: ChatMessage[];
    root: number | null;
    gone: boolean;
    onThread: (root: number | null, message?: number) => void;
  };
  /// In a community: its name.
  communityName?: string;
  /// In a community: this member, who may report others' messages.
  reportAs?: string;
  /// In a community: its verification level, which may hold this member back.
  verification?: Verification;
  /// Seconds until the wait level stops holding this member back.
  verifyWait?: number;
  /// Messages from others not yet read when it opened: marked "New".
  unread?: number;
  /// Opens the card of who sent a message.
  onPerson?: (id: string) => void;
}) {
  const pages = screen.messages[channel.id] ?? NO_MESSAGES;
  // Each list is kept while what it is made of is, and each message in it
  // while it shows the same.
  const loaded = community?.loaded ?? NO_MESSAGES;
  const [listing] = useState(() => new Listing<Entry>());
  const { folding } = listing;
  // Reactions and edits fold into the messages they name, wherever those
  // show; they are never rows of their own.
  const online = screen.connection === "online";
  const blocked = useBlocked();
  const shownAll = useMemo(() => listing.shown(pages, loaded, me, online, blocked), [listing, pages, loaded, me, online, blocked]);
  const { all } = listing;
  const rootId = community?.root ?? null;
  const found = useMemo(
    () => (rootId === null ? null : (byId(shownAll, rootId, shownId)?.message ?? null)),
    [shownAll, rootId],
  );
  // Its first message was sent again and has another number.
  const other = rootId === null || found ? undefined : shownAll.find((s) => s.message.was?.id === rootId)?.message.id;
  useEffect(() => {
    if (other !== undefined) community?.onThread(other);
  }, [other]);
  // Gone while its thread is open, for good or until it is fetched again, that
  // stays, with what was being written in it: the channel in its place would
  // take those words.
  const stood = useRef<ChatMessage | null>(null);
  if (found) stood.current = found;
  const root = found ?? (rootId === null ? null : stood.current);
  const threadGone = rootId !== null && !found && community!.gone;
  const forum = channel.forum && !root;
  const isLibrary = !!channel.library;
  const threaded = !!community;
  const posts = forum || (isLibrary && !root) ? (screen.spans[channel.id]?.posts ?? null) : null;
  const { threadSpan } = screen;
  const inSpan = root && threadSpan?.channel === channel.id && threadSpan.root === numberOf(root) ? threadSpan : null;
  const span = root ? inSpan : forum || isLibrary ? null : (screen.spans[channel.id] ?? null);
  const messages = useMemo(() => listing.listed(shownAll, root, threaded, span), [listing, shownAll, root, threaded, span]);

  const bell: Target | null = conversation
    ? readOnly === "removed" || readOnly === "gone" || readOnly === "blocked"
      ? null
      : { kind: onDetails ? "group" : "direct", where, name: title ?? channel.name }
    : root
      ? {
          kind: "thread",
          where,
          channel: channel.id,
          root: numberOf(root),
          follows: root.sender === me || folding.wroteIn(root),
          library: isLibrary,
        }
      : community
        ? { kind: "channel", where, channel: channel.id, name: channel.name, community: communityName ?? "the community" }
        : null;

  // -- Messages on their way ------------------------------------------------------

  /// Drawn by this page as Enter is pressed (own.ts).
  const own = useOwn(where);
  const pending = useMemo(() => {
    const here = (p: PendingMessage) => p.channel === channel.id && (p.thread ?? null) === (root ? numberOf(root) : null);
    const taken = screen.pending.filter(here);
    const there = new Set([...taken.map((p) => p.key), ...pages.slice(-200).map((m) => m.sentKey)]);
    const all = [...taken, ...own.filter((p) => !there.has(p.key) && here(p))];
    // One that waits is overtaken by those that don't, so it stands below them,
    // and is dated no earlier than what is above it.
    const last = messages.at(-1)?.message.serverTime ?? 0;
    return [...all.filter((p) => !p.waits), ...all.filter((p) => p.waits).map((p) => (p.at < last ? { ...p, at: last } : p))];
  }, [messages, screen.pending, own, pages, channel.id, root]);
  /// Messages of people blocked that were asked to be shown, by channel.
  const [unhidden, setUnhidden] = useState<ReadonlySet<string>>(NONE_UNHIDDEN);
  const channelKey = `${where}#${channel.id}`;
  const sort = useForumSort(channelKey);
  // The worker's list starts by activity, and again on another server.
  useEffect(() => {
    if (forum && posts && sort !== posts.sort) quietly(client.request({ op: "sortPosts", channel: channel.id, by: sort }));
  }, [forum, sort, posts?.sort, channelKey]);
  const hidden = useCallback(
    (m: ChatMessage) => blocked.has(m.sender) && m.webhook == null && !unhidden.has(`${channelKey}#${m.id}`),
    [blocked, unhidden, channelKey],
  );
  const openBlocked = useCallback(
    (ids: number[]) => setUnhidden((was) => new Set([...was, ...ids.map((id) => `${channelKey}#${id}`)])),
    [channelKey],
  );
  const gap = span?.gap;
  const inThread = !!root && messages[0]?.message.id === root.id;
  /// Of an open forum post: closed or not, solved or not.
  const isPost = !!channel.forum && !!root && !root.thread;
  const state = isPost ? (byId(shownAll, root.id, shownId)?.state ?? null) : null;
  /// The post whose later replies were asked to be shown.
  const [unfolded, setUnfolded] = useState<string | null>(null);
  const postKey = `${channelKey}#${rootId}`;
  const since = state && unfolded !== postKey ? state.since : null;
  const later = useMemo(() => foldLater(messages, since), [messages, since]);
  /// Nobody but moderators writes in a closed post.
  const shut = !!state?.closed && !channel.canManageMessages;
  /// Where replies may be missing that the server has, by what it gave.
  const lacks = useMemo(() => {
    if (!inThread) return { older: false, breaks: [], more: false, all: false };
    const [first, last] = [messages[1]?.message.id, messages.at(-1)!.message.id];
    const holes = holesIn(inSpan?.given ?? [], root!.id);
    const newest = holes.find((h) => h.to === NEWEST);
    return {
      older: first === undefined ? !newest && holes.length > 0 : holes.some((h) => h.from < first),
      breaks: first === undefined ? [] : holes.filter((h) => h.to >= first && h.to < last).map((h) => h.to + 1),
      more: !!newest || (first !== undefined && holes.some((h) => h.to >= last)),
      /// Nothing is known of any.
      all: !!newest && first !== undefined && newest.from < first,
    };
  }, [inThread, messages, inSpan?.given, root?.id]);
  // Written, and not going out until a notice below is answered.
  const waitsHere = !!channel.opened || !!channel.ownerAway || !!channel.signedAsks;
  const unanswered = !!channel.awaitsServer;
  const entries = useMemo<Entry[]>(() => {
    const quoted = (id: number | undefined) => (id === undefined ? undefined : byId(shownAll, id, shownId));
    return [
      // A thread's root stands apart from the replies, as what a gap leaves
      // out does from what is below it.
      ...listing.rows(
        later.listed,
        [waitsHere, online],
        (shown) => ({ shown, ...(shown.message.saving ? { saving: waitsHere ? ("held" as const) : online ? ("sending" as const) : ("waiting" as const) } : {}) }),
        hidden,
        gap ?? null,
        inThread,
        lacks.breaks,
      ),
      ...pending.map((p) => ({
        shown: pendingShown(p, me ?? "", quoted(p.replyTo)),
        ...(p.waits ? { waits: p.waits } : {}),
        state: p.failed ? failureOf(p) : p.waits ? ("queued" as const) : waitsHere ? ("held" as const) : !online ? ("waiting" as const) : unanswered && p.ref ? ("asking" as const) : ("sending" as const),
      })),
    ];
  }, [listing, later, shownAll, pending, me, online, hidden, inThread, gap, lacks.breaks.join(), waitsHere, unanswered]);

  const hand = (o: Own) => {
    deliver(client, o).catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));
  };

  // -- What may be done here ----------------------------------------------------------

  const slowWait = useCountdown(channel.slowWait);
  /// Whether one of this person's goes first, here or in a thread.
  const ahead = !channel.slowmodeExempt && screen.pending.some((p) => p.channel === channel.id && !p.failed && (!p.waits || !(p.waits.files || p.waits.stuck)));
  const self = reportAs === undefined ? undefined : members.get(reportAs);
  const heldBack = self?.unverified ? verification : undefined;
  const verifyWait = useCountdown(heldBack === "wait" ? verifyWaitLeft : 0);
  const [showPins, setShowPins] = useState(false);
  const pins = community?.pins ?? NO_PINS;
  // One sent again since is still the one pinned.
  const pinnedNow = (p: ThreadRef) => {
    const m = pinned(p, all);
    return m === null || m === "changed" ? p.id : m.id;
  };
  const pinnedIds = useMemo(() => new Set(pins.map(pinnedNow)), [pins, all]);
  const mayPin = threaded && community.pins !== null && channel.canManageMessages && !readOnly;
  const pinnedHere = useMemo(() => (forum ? pinnedPosts(pins, all, shownAll) : []), [forum, pins, all, shownAll]);
  const counts = threaded && !root ? folding.counts : undefined;
  const held = peer?.keyChange?.hold === true;
  // A thread whose first message isn't here yet, or can't be named, takes
  // nothing: it would go to the channel.
  const writes = channel.canSend && !readOnly && !held && (rootId === null || !!found?.hash);
  const maySend = writes && !shut;
  const mayAttach = maySend && channel.canAttach;
  // -- A library ------------------------------------------------------------------

  const items = useMemo(() => {
    if (!isLibrary) return [];
    const publishes = (who: string) => channel.publishers?.includes(who) ?? false;
    // An item's page shows it even with no version.
    return itemsOf(shownAll, root?.sender ?? me ?? "", publishes).filter((i) => !blocked.has(i.by));
  }, [isLibrary, shownAll, root?.sender, me, channel.publishers, blocked]);
  const item = root && isLibrary ? items.find((i) => i.root === numberOf(root)) : undefined;
  /// Reports an item or a version as it shows now, as a message in a chat is.
  const reportItem = (id: number, what: string) => {
    const s = shownAll.find((s) => numberOf(s.message) === id);
    if (s) reportMessage(s.current, label(members.get(s.message.sender)), what);
  };
  const ready = screen.ready.includes(channel.id);
  const awaits = screen.awaits[channel.id];
  const settingUp = typeof awaits === "object"
    ? listedToo(awaits.by.map((id) => label(members.get(id))), conversation !== undefined)
    : screen.waiting.includes(channel.id)
    ? "Messages show here once someone else in this chat is online. You can already write."
    : awaits === "ownDevice"
      ? "Open Moose on your other device to see the messages here. You can already write."
      : awaits === "others"
        ? "Someone's app is letting this device in. That can take a minute. You can already write."
        : "Getting this chat ready…";
  /// What an empty channel says: nothing of its start before its name came
  /// or while it has messages that this device can't open yet.
  const nothingHere = (start: string) =>
    !ready
      ? settingUp
      : !title && isLoading(channel.name)
        ? "Loading…"
        : screen.lacking.includes(channel.id)
          ? EARLIER
          : start;
  const [verifying, setVerifying] = useState(false);
  // The bots that read this channel, and the commands they list.
  const everybody = useMemo(() => [...members.values()], [members]);
  const bots = useMemo(() => everybody.filter((m) => m.bot?.reads.includes(channel.id)), [everybody, channel.id]);
  const commands = bots.flatMap((b) =>
    b.bot!.commands.map((c) => ({ name: c.name, description: c.description ?? "", bot: b.id, botName: label(b) })),
  );
  const called = useNamed(everybody);
  const options = useMemo(
    () => mentionOptions(called.filter((m) => !m.former), roles, me, conversation !== undefined || channel.canMentionEveryone),
    [called, roles, me, conversation, channel.canMentionEveryone],
  );
  const roleById = useMemo(() => new Map(roles.map((r) => [r.id, r])), [roles]);
  // Not those that go with a message sent here: the field is for the next one.
  const ownFiles = useOwnFiles();
  const files = screen.uploads.filter((u) => u.channel === channel.id && (u.root ?? null) === rootId && !ownFiles.has(u.id));

  function setPins(next: ThreadRef[]) {
    orSay(client.request({ op: "setPins", channel: channel.id, pins: next }));
  }

  function unpin(id: number) {
    setPins(pins.filter((p) => p.id !== id && pinnedNow(p) !== id));
  }

  function pin(m: ChatMessage) {
    const ref = refOf(m);
    if (!ref) return;
    if (pinnedIds.has(m.id)) unpin(m.id);
    else if (pins.length >= MAX_PINS) say(`A channel holds up to ${MAX_PINS} pinned messages. Unpin one first.`);
    else setPins([ref, ...pins]);
  }
  const callPlace = useMemo(
    () => (conversation && callsTo && readOnly === null ? placeOf(conversation, title ?? channel.name, callsTo, channel, call ?? null) : null),
    [conversation, callsTo, readOnly, title, channel, call],
  );

  // -- Getting about ---------------------------------------------------------------------

  const list = useRef<MessagesHandle>(null);
  const composer = useRef<ComposerHandle>(null);
  const [editing, setEditing] = useState<string | null>(null);
  /// The picture open over the window.
  const [picture, setPicture] = useState<FileRef | null>(null);
  const place = { channel: channel.id, conversation, community: conversation ? undefined : where };
  const thread = rootId ?? undefined;

  // Older and newer messages come a page at a time.
  const asking = useRef(false);
  const ask = (op: "earlier" | "later", around: { from: number; to: number }) => {
    if (asking.current) return;
    asking.current = true;
    quietly(client.request({ op, ...place, thread, around }).finally(() => (asking.current = false)));
  };
  /// What the list of a thread says where its server may have more.
  const notes = ((): ThreadNotes | undefined => {
    if (!inThread) return undefined;
    const asking = inSpan?.asking;
    const is: Fetching = !online || !ready ? "away" : asking === "failed" || asking === "unopened" ? asking : "loading";
    return {
      counted: repliesSaid(folding.repliesTo(root), "Replies"),
      // While all is asked for, the foot says so.
      older: lacks.older && !(lacks.all && is === "loading") ? is : inSpan?.before ? "loading" : null,
      breaks: lacks.breaks,
      between: is,
      more: lacks.more ? is : null,
      onAgain: () => ask("earlier", { from: 0, to: 0 }),
    };
  })();
  const onLatest = useCallback(() => {
    if (span?.gap) quietly(client.request({ op: "latest", channel: channel.id, thread, conversation }));
  }, [span, channel.id, thread, conversation]);

  /// The message gone to, from a search, a pin or a reply: marked, and
  /// brought into view once the list holds it.
  const [focused, setFocused] = useState<number | null>(null);
  const going = useRef<number | null>(null);
  const goTo = (id: number) => {
    going.current = null;
    // One folded away since its post was closed shows.
    if (later.hidden > 0 && !later.listed.some((m) => m.message.id === id)) setUnfolded(postKey);
    // What a thread lists as it opens isn't settled yet.
    // A library's list shows items, not messages: a match opens its item.
    if ((!root || inSpan) && !(isLibrary && !root) && messages.some((m) => m.message.id === id)) {
      setFocused(id);
      list.current?.reveal(id, "middle");
      return;
    }
    const lost = () => say("This device doesn't have that message. It may have been deleted.");
    const awaited = () => {
      going.current = id;
      setFocused(id);
    };
    if (rootId !== null) {
      client
        .request<boolean>({ op: "showFrom", ...place, thread, id })
        .then((shows) => (shows ? awaited() : lost()))
        .catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));
      return;
    }
    const of = community ? client.request<number | null>({ op: "threadOf", channel: channel.id, id }) : Promise.resolve(null);
    of
      .then(async (thread) => {
        if (thread !== null) community!.onThread(thread, id);
        else if (!forum && !isLibrary && (await client.request<boolean>({ op: "showFrom", ...place, id }))) awaited();
        else lost();
      })
      .catch((e: unknown) => say(e instanceof Error ? e.message : String(e)));
  };
  useEffect(() => () => void (going.current = null), []);
  useLayoutEffect(() => {
    const id = going.current;
    if (id !== null && list.current?.reveal(id, "middle")) going.current = null;
  }, [messages, focused]);
  const asked = useRef<Focus | null>(null);
  useEffect(() => {
    // An item's page brings a match into view itself.
    if (!focus || asked.current === focus || (messages.length === 0 && !forum && !isLibrary) || (isLibrary && rootId !== null)) return;
    asked.current = focus;
    goTo(focus.id);
  }, [focus, messages]);

  // Where the messages not yet read start, marked "New" once known: counted
  // back from the newest over the same messages the unread count counts
  // (worker.ts `badges`: others', replies in threads included, not
  // reactions or edits), then marked on the first of those this list shows.
  const [newFrom, setNewFrom] = useState<number | null>(null);
  // As it was when opened: the worker counts it read once it is shown.
  const [unreadAtOpen] = useState(unread);
  const opened = useRef(false);
  /// The newest message read, where those after it weren't all held.
  const [readTo, setReadTo] = useState<number | null>(null);
  const others = (m: ChatMessage) => m.sender !== me && changes(m) === undefined && !m.deleted && !m.was?.read && !blocked.has(m.sender);
  const markNew = (from: number) => {
    const id = messages.find((s) => s.message.id >= from && others(s.message))?.message.id;
    if (id === undefined) return;
    setNewFrom(id);
    if (!focus) list.current?.reveal(id, "third");
  };
  useLayoutEffect(() => {
    if (opened.current || messages.length === 0) return;
    opened.current = true;
    if (forum || isLibrary) return;
    let left = unreadAtOpen;
    for (let i = pages.length - 1; i >= 0 && left > 0; i--) {
      if (!others(pages[i])) continue;
      left -= 1;
      if (left === 0) markNew(pages[i].id);
    }
    if (left === 0 || root) return;
    // They go further back than what is held.
    quietly(
      client.request<number | null>({ op: "lastRead", ...place }).then(async (id) => {
        if (id !== null && (await client.request<boolean>({ op: "showFrom", ...place, id }))) setReadTo(id);
      }),
    );
  }, [messages.length]);
  /// A forum marks each post written in since.
  const [forumRead, setForumRead] = useState<number | null>(null);
  useEffect(() => {
    if (forum) quietly(client.request<number | null>({ op: "lastRead", ...place }).then(setForumRead));
  }, [forum]);
  useLayoutEffect(() => {
    if (readTo === null || !messages.some((m) => m.message.id > readTo)) return;
    markNew(readTo + 1);
    setReadTo(null);
  }, [messages, readTo]);

  useEffect(() => {
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const escape = event.key === "Escape" && !event.altKey && !event.ctrlKey && !event.metaKey;
      const find = (event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "f";
      // Looked for last: that goes through the page, and not at every letter.
      if ((!escape && !find) || document.querySelector("dialog[open]")) return;
      // Esc, as in other chat apps: done with what's new here.
      if (escape) {
        setNewFrom(null);
        list.current?.toEnd();
      }
      // Most of a conversation isn't on the page for the browser to find;
      // pressed again, in the search, it is the browser's.
      if (find && onSearch) {
        event.preventDefault();
        onSearch();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [onSearch]);

  // -- Writing --------------------------------------------------------------------------------

  /// A poll goes as a message of its own, and leaves what is in the field.
  function sendPoll({ question, options, several, lasts }: MadePoll) {
    const endsAt = lasts ? Math.floor(Date.now() / 1000 + (screen.view?.serverAhead ?? 0)) + lasts : null;
    send({ text: question, title: "", tags: [], files: [], clean: true, adding: [], emoji: [], previews: [], replyTo: null, poll: { options, several, endsAt } });
  }

  function send(w: Written) {
    play("messageOut");
    const key = crypto.randomUUID();
    const ref = w.replyTo?.ref;
    const replyTo = ref ? { id: w.replyTo!.id, ref } : undefined;
    const thread = root ? refOf(root) : null;
    list.current?.toEnd();
    hand({
      where,
      pending: {
        key,
        channel: channel.id,
        ...(root ? { thread: numberOf(root) } : {}),
        ...(w.title ? { title: w.title } : {}),
        ...(w.tags.length ? { tags: w.tags } : {}),
        text: w.text,
        at: Math.floor(Date.now() / 1000),
        files: w.files.map((f) => ({ name: f.name, type: f.type, size: f.size, ...(f.room ? { room: f.room } : {}) })),
        ...(replyTo ? { replyTo: replyTo.id } : {}),
        ...(w.poll ? { poll: w.poll } : {}),
        emoji: w.emoji,
        previews: w.previews,
        failed: false,
      },
      request: {
        op: "send",
        key,
        ...place,
        draft: w.draft,
        text: w.text,
        files: w.files.map((f) => f.id),
        ...(thread ? { thread } : {}),
        ...(w.title ? { title: w.title } : {}),
        ...(w.tags.length ? { tags: w.tags } : {}),
        ...(replyTo ? { replyTo } : {}),
        ...(w.poll ? { poll: w.poll } : {}),
        ...(w.emoji.length ? { emoji: w.emoji } : {}),
        ...(w.previews.length ? { previews: w.previews } : {}),
      },
      adding: w.adding,
    });
  }

  /// Puts a message back in the field it was written in, with those of its
  /// files that are here still.
  function backInField(p: PendingMessage, back: TakenBack & { adding?: Adding[] }) {
    // A poll goes back to its dialog, where that field is shown.
    if (p.poll && composer.current && (p.thread ?? null) === rootId) {
      const { options, several, endsAt } = p.poll;
      return composer.current.poll({ question: p.text, options, several, lasts: endsAt === null ? 0 : endsAt - p.at });
    }
    const to = all.find((m) => m.id === p.replyTo);
    const words: Draft = {
      // Elsewhere its options stay as lines under the question.
      text: p.poll ? pollWords(p.text, p.poll.options) : p.text,
      ...(p.title ? { title: p.title } : {}),
      ...(p.tags ? { tags: p.tags } : {}),
      ...(to ? { replyTo: answered(to) } : {}),
      ...(back.files.length < p.files.length ? { files: p.files.length } : {}),
    };
    // One written in a thread goes back to that thread's field.
    const thread = p.thread ?? null;
    if (composer.current && thread === rootId) return composer.current.write(words, back);
    // The person went to another channel meanwhile, or it is another field's.
    const at = draftKey(where, channel.id, thread);
    const { draft, lost } = backTo(keptDraft(at), words);
    keepDraft(at, draft);
    if (lost) say(ANSWERS_ANOTHER);
    // The field there begins as its files say.
    if (back.files.length > 0) orSay(client.request({ op: "cleanUploads", ids: back.files, clean: true }));
    for (const f of back.adding ?? []) f.clean = true;
  }

  function react(m: Shown, emoji: string, custom: CustomEmoji | undefined, remove: boolean) {
    if (!m.message.ref) return;
    orSay(
      client.request({
        op: "react",
        ...place,
        target: m.message.id,
        targetRef: m.message.ref,
        emoji,
        ...(custom ? { custom } : {}),
        remove,
        ...(m.message.thread ? { thread: m.message.thread } : {}),
      }),
    );
  }

  function vote(m: Shown, choices: number[]): Promise<boolean> {
    const { id, ref, thread: its } = m.message;
    if (!ref) return Promise.resolve(false);
    const sent = client.request({ op: "vote", ...place, target: id, targetRef: ref, choices, ...(its ? { thread: its } : {}) });
    orSay(sent);
    return sent.then(
      () => true,
      () => false,
    );
  }

  /// Its editor stays open, with the words, until the edit is taken.
  async function saveEdit(m: Shown, text: string, previews: LinkPreview[], title?: string, tags?: number[]) {
    const ref = m.message.ref;
    // A post's edit always names its title and tags, and goes in the post's own thread,
    // where the server counts it as no reply.
    const post = !!channel.forum && !m.message.thread;
    const thread = m.message.thread ?? (post && m.message.hash ? { id: m.message.id, hash: m.message.hash } : null);
    const retitled = post ? (title ?? m.title) : "";
    const had = tagsShown(m.tags, channel.tags).map((tag) => tag.id);
    const tagged = tags ?? had;
    const retagged = tagged.length !== had.length || tagged.some((id) => !had.includes(id));
    if (ref && (text !== m.text || (post && (retitled !== m.title || retagged)))) {
      // Emoji the message already carried stay usable in its new text.
      const custom = library();
      const usable = [...m.emoji.filter((e) => !custom.some((c) => c.name === e.name)), ...custom];
      await client.request({
        op: "edit",
        ...place,
        target: m.message.id,
        targetRef: ref,
        text,
        emoji: named(text, usable),
        previews,
        ...(thread ? { thread } : {}),
        ...(retitled ? { title: retitled } : {}),
        ...(post ? { tags: tagged } : {}),
      });
    } else if (m.message.unsaved) dropEdit(m.message);
  }

  function dropEdit(m: ChatMessage) {
    orSay(client.request({ op: "dropEdit", ...place, id: m.id }));
  }

  function editLast(): boolean {
    const mine = messages.findLast((m) => m.message.sender === me && ownWords(m.message) && m.text && m.message.ref && !m.message.call && !m.message.poll);
    if (!mine) return false;
    setEditing(rowKey(mine.message));
    list.current?.reveal(mine.message.id, "least");
    return true;
  }

  // Rows hold functions that call the newest of these, through one object
  // that stays the same.
  const latest = useRef<RowActions>(null!);
  latest.current = {
    react,
    vote,
    reply: (m) => composer.current?.reply(m),
    openThread: (id) => {
      setShowPins(false);
      community?.onThread(id);
    },
    edit: setEditing,
    stopEdit: (key, byItself) => {
      // Another message may be the one edited now.
      setEditing((was) => (was === key ? null : was));
      if (!byItself) composer.current?.focus();
    },
    typed: () => {},
    saveEdit,
    dropEdit,
    pin,
    report: (m, name) => reportMessage(m.current, name),
    remove: (m, name, how) =>
      orSay(how === "moderate" ? deleteMessage(m.message, name) : takeBack(client, m.message, where, how === "here")),
    keep: (id) => letBe(where, id),
    person: (id) => onPerson?.(id),
    jump: goTo,
    openPicture: setPicture,
    retry: async (key) => {
      const mine = ownOf(key);
      const row = pending.find((p) => p.key === key);
      if (row?.unsure && !(await sendTwice())) return;
      const lost = row?.filesGone && row;
      if (lost) {
        const to = all.find((m) => m.id === lost.replyTo);
        composer.current?.write({
          text: lost.text,
          ...(lost.title ? { title: lost.title } : {}),
          ...(lost.tags ? { tags: lost.tags } : {}),
          ...(to ? { replyTo: answered(to) } : {}),
        });
        actions.discard(key);
      } else if (mine) hand(mine);
      else orSay(client.request({ op: "sendAgain", key, conversation }));
    },
    // Shown at once each time: of several taken back, the next adds to what
    // the field holds by then.
    takeBack: (key) => {
      const row = pending.find((p) => p.key === key);
      if (!row) return;
      const mine = ownOf(key);
      if (mine?.pending.waits) {
        forget(key);
        flushSync(() => backInField(row, { files: mine.request.files ?? [], adding: mine.adding }));
      } else orSay(client.request<TakenBack>({ op: "takeBack", key, clean: composer.current?.cleans() ?? true, conversation }).then((back) => flushSync(() => backInField(row, back))));
    },
    asIs: (key, files) => orSay(client.request({ op: "sendAsIs", key, files })),
    discard: (key) => {
      forget(key);
      orSay(client.request({ op: "discard", key, conversation }));
    },
    hold: () => {},
    tools: () => {},
  };
  const actions = useMemo(() => {
    const call = (name: keyof RowActions) => (...args: unknown[]) =>
      (latest.current[name] as (...a: unknown[]) => unknown)(...args);
    return Object.fromEntries(Object.keys(latest.current).map((n) => [n, call(n as keyof RowActions)])) as unknown as RowActions;
  }, []);
  const mayThread = threaded && !root && !readOnly;
  const people = !!onPerson;
  const canDelete = channel.canManageMessages;
  const stillThere = canDelete && !conversation ? screen.view?.stillThere : undefined;
  const serverAhead = screen.view?.serverAhead ?? 0;
  // A list that stops short of the newest may lack a poll's votes.
  const partialBelow = inThread && (lacks.more || lacks.breaks.length > 0) ? Infinity : (span?.gap?.before ?? 0);
  const common = useMemo<Common>(
    () => ({
      members,
      roles: roleById,
      webhooks,
      where,
      me,
      online,
      maySend,
      canDelete,
      stillThere,
      takesBack: true,
      reportAs,
      threads: mayThread,
      pins: mayPin,
      people,
      pinned: threaded ? pinnedIds : undefined,
      counts,
      blocked,
      ahead: serverAhead,
      partialBelow,
      actions,
    }),
    [serverAhead, partialBelow, blocked, members, roleById, webhooks, where, me, online, maySend, canDelete, stillThere, reportAs, mayThread, mayPin, people, threaded, pinnedIds, counts, actions],
  );

  // A file dragged anywhere over the window can be dropped here.
  const [dragging, setDragging] = useState(false);
  useEffect(() => {
    if (!mayAttach || isLibrary) return;
    let timer = 0;
    const none = (e: globalThis.DragEvent) => !e.dataTransfer?.types.includes("Files") || !!document.querySelector("dialog[open]");
    const over = (e: globalThis.DragEvent) => {
      if (none(e)) return;
      e.preventDefault();
      setDragging(true);
      // The browser says it every moment it goes on, and not when it ends.
      clearTimeout(timer);
      timer = window.setTimeout(() => setDragging(false), 400);
    };
    const drop = (e: globalThis.DragEvent) => {
      if (none(e)) return;
      e.preventDefault();
      clearTimeout(timer);
      setDragging(false);
      composer.current?.attach([...e.dataTransfer!.files]);
    };
    addEventListener("dragover", over);
    addEventListener("drop", drop);
    return () => {
      clearTimeout(timer);
      removeEventListener("dragover", over);
      removeEventListener("drop", drop);
    };
  }, [mayAttach, isLibrary]);

  const here = title ?? (isUnread(channel.name) ? "this channel" : `#${channel.name}`);
  const libraryPlace = {
    client,
    channel: channel.id,
    me: me ?? "",
    online,
    ready,
    running: (screen.publishing ?? []).filter((p) => p.channel === channel.id),
    nameOf: (id: string) => label(members.get(id)),
  };
  const pinCommon = { ...common, maySend: false, canDelete: false, stillThere: undefined, takesBack: false, threads: threaded && !readOnly, people: false, pins: false, pinned: undefined, blocked: undefined };

  const lock = (
    <span className="lock" title="End-to-end encrypted">
      <LockIcon size={16} />
      <span className="header-word">Encrypted</span>
    </span>
  );

  return (
    <>
      <header className="channel-header">
        <div className="channel-lead">
          {root ? (
            <>
              <button
                type="button"
                className="icon-button back"
                onClick={() => community?.onThread(null)}
                aria-label={`Back to #${channel.name}`}
                title={`Back to #${channel.name}`}
              >
                <ChevronLeftIcon size={20} />
              </button>
              <div className="channel-title">
                <h1>
                  <span className="sigil" aria-hidden="true">
                    <ThreadIcon size={20} />
                  </span>
                  <span className="channel-name">
                    {blocked.has(root.sender) && root.webhook == null ? "Blocked post" : messages[0]?.held && !channel.canManageMessages ? "Hidden post" : messages[0]?.title || root.title || "Thread"}
                  </span>
                </h1>
                <p className="muted">in #{channel.name}</p>
                {lock}
              </div>
            </>
          ) : (
            <>
              <BackButton label={backLabel} onClick={onBack} />
              <div className="channel-title">
                <h1>
                  {!title && (
                    <span className="sigil" aria-hidden="true">
                      {isLibrary ? <LibraryIcon size={20} /> : channel.forum ? <ForumIcon size={20} /> : <HashIcon size={20} />}
                    </span>
                  )}
                  <span className="channel-name">
                    <NameHere name={title ?? channel.name} />
                  </span>
                  {peer && <VerifiedBadge identity={peer.identity} contacts={peer.contacts} />}
                </h1>
                {peer && <PeerStatus member={peer.member} known={peer.known} />}
                {channel.topic && <p className="muted">{channel.topic}</p>}
                {bots.length > 0 && (
                  <span className="channel-bots" title="Bots that can read this channel">
                    <span className="badge">Bot</span>
                    {bots.map((b) => label(b)).join(", ")}
                  </span>
                )}
                {lock}
              </div>
            </>
          )}
        </div>
        <div className="channel-tools">
          {community && !root && !isLibrary && (
            <button
              type="button"
              className="icon-button"
              onClick={() => setShowPins(true)}
              title="Pinned messages"
            >
              <PinIcon size={20} />
              <span className="visually-hidden">Pinned messages </span>
              {pins.length > 0 && <span className="count">{pins.length}</span>}
            </button>
          )}
          {onSearch && (
            <button className="icon-button" onClick={onSearch} aria-label="Search messages" title="Search messages">
              <SearchIcon size={20} />
            </button>
          )}
          {peer && (
            <button
              type="button"
              className="icon-button"
              onClick={() => setVerifying(true)}
              aria-label="Verify"
              title={`Check that this is really ${peer.name}`}
            >
              <ShieldCheckIcon size={20} />
            </button>
          )}
          {onDetails && (
            <button className="icon-button" onClick={onDetails} aria-label="Group details" title="Group details">
              <UsersIcon size={20} />
            </button>
          )}
          {onTimer && (
            <button className="icon-button" onClick={onTimer} aria-label="Conversation details" title="Conversation details">
              <EllipsisIcon size={20} />
            </button>
          )}
          {bell && <PlaceBell target={bell} />}
          {conversation && readOnly !== "removed" && readOnly !== "waiting" && readOnly !== "refused" && readOnly !== "blocked" && <CallButton place={callPlace} where={conversation} channel={channel.id} call={call ?? null} />}
          {onMembers && (
            <button className="icon-button narrow-only" onClick={onMembers} aria-label="Members" title="Members">
              <UsersIcon size={20} />
            </button>
          )}
        </div>
      </header>
      {banners}
      {isLibrary && community ? (
        !root ? (
          <Library place={libraryPlace} name={title ?? channel.name} items={items} span={posts} mayPublish={mayAttach} moderates={canDelete} onOpen={community.onThread} />
        ) : threadGone || !item ? (
          <p className="empty">{threadGone || root.deleted ? THREAD_GONE : THREAD_OPENS}</p>
        ) : (
          <ItemView
            key={item.root}
            place={libraryPlace}
            where={where}
            item={item}
            mayPublish={mayAttach}
            moderates={canDelete}
            loading={!ready || !inSpan || inSpan.asking === "asking" || (!online && item.versions.length === 0)}
            more={lacks.older || lacks.more}
            unseen={lacks.breaks.length > 0 || holdsVersion(all, item.root)}
            focus={focus?.id}
            first={!items.some((i) => i.versions.some((v) => v.by === me))}
            onMore={() => ask(lacks.older ? "earlier" : "later", { from: 0, to: 0 })}
            onDelete={() => orSay(root.sender === me ? takeBack(client, root, where, false) : deleteMessage(root, label(members.get(root.sender))))}
            onReport={reportAs === undefined ? undefined : reportItem}
          />
        )
      ) : forum && community ? (
        <Posts
          key={posts?.sort ?? "activity"}
          forum={channelKey}
          tags={channel.tags}
          name={title ?? channel.name}
          messages={messages}
          pinned={pinnedHere}
          sort={sort}
          onSort={(by) => setForumSort(channelKey, by)}
          changed={pages}
          pending={pending}
          span={posts}
          online={online}
          held={waitsHere}
          unanswered={unanswered}
          actions={actions}
          folding={folding}
          me={me}
          readTo={forumRead}
          nameOf={(m) => label(members.get(m.sender))}
          relayed={(m) => webhookName(m, webhooks)}
          isBlocked={(m) => blocked.has(m.sender) && m.webhook == null}
          reveal={canDelete}
          undone={(m) => !!stillThereOf(stillThere, m)}
          ready={ready}
          empty={nothingHere(`No posts in ${channel.name} yet. Start one below.`)}
          onOpen={community.onThread}
          onMore={() => client.request({ op: "earlier", ...place, around: { from: 0, to: 0 } })}
        />
      ) : (
        <CallBack value={callPlace}>
          <MentionOptions value={options}>
            <ForumTags value={channel.tags}>
            <Messages
              ref={list}
              entries={entries}
              common={common}
              label={`Messages in ${title ?? channel.name}`}
              thread={notes}
              span={span}
              perRow={root ? 1 : Math.max(1, pages.length / Math.max(1, messages.length))}
              newFrom={newFrom}
              focused={focused}
              editing={editing}
              empty={
                <div className="empty">
                  {threadGone ? THREAD_GONE : rootId !== null ? THREAD_OPENS : nothingHere(`This is the start of ${peer ? `your conversation with ${here}` : here}. Say hello!`)}
                </div>
              }
              onAsk={ask}
              onFar={(rank) => client.request<number | null>({ op: "showAt", ...place, thread, rank })}
              onLatest={onLatest}
              onWrite={() => composer.current?.focus()}
              onKeep={(text) => {
                if (text === null) return say("The message you were editing disappears after a time, so your change isn't kept.");
                if (!composer.current) return;
                composer.current.keep(text);
                say("The message you were editing is no longer here. What you wrote is in the message field.");
              }}
              onOpenBlocked={openBlocked}
            />
            </ForumTags>
          </MentionOptions>
        </CallBack>
      )}
      {dragging && (
        <div className="drop-here">
          <p>Drop to add to {here}</p>
        </div>
      )}
      {picture && (
        <Viewer
          at={picture}
          opened={shownAll.find((s) => s.message.id === picture.message)}
          messages={messages.filter((s) => !hidden(s.message))}
          nameOf={(m) => webhookName(m, webhooks) ?? label(members.get(m.sender))}
          where={where}
          onClose={() => setPicture(null)}
        />
      )}
      {peer?.keyChange && <KeyChangeNotice client={client} change={peer.keyChange} />}
      {verifying && peer && (
        <VerifyDialog
          client={client}
          identity={peer.identity}
          name={peer.name}
          contacts={peer.contacts}
          onClose={() => setVerifying(false)}
        />
      )}
      <OpenedNotice client={client} channel={channel} me={me} nameOf={(id) => label(members.get(id))} onAccess={onAccess} onRemove={onRemove} />
      {!channel.opened && !readOnly && (
        <OwnerAwayNotice client={client} conversation={conversation} channel={channel} community={screen.view?.community ?? null} />
      )}
      {community && !conversation && (
        <WhoSends client={client} channel={channel} view={screen.view} unopened={rootId === null ? screen.unopened?.[channel.id] : undefined} onKeep={(keys) => keys.forEach(actions.takeBack)} />
      )}
      <Told notice={screen.notice} />
      {messages.length + pending.length > 0 && (ready ? screen.lacking.includes(channel.id) : channel.id in screen.awaits) && (
        <p className="timer-line muted" role="status">
          {ready ? EARLIER : settingUp}
        </p>
      )}
      <TimerLine place={screen} />
      <NoticeWhileWriting />
      {isPost && (
        <PostStateBar
          closed={!!state?.closed}
          solved={!!state?.solved}
          tags={<TagChips ids={byId(shownAll, root.id, shownId)?.tags ?? []} of={channel.tags} />}
          tagged={tagsShown(byId(shownAll, root.id, shownId)?.tags ?? [], channel.tags).length > 0}
          by={label(members.get(state?.by ?? ""))}
          may={writes && !!root.hash && !!root.ref && (root.sender === me || channel.canManageMessages)}
          hidden={later.hidden}
          onShow={() => setUnfolded(postKey)}
          onSet={(closed, solved) => orSay(client.request({ op: "setPostState", channel: channel.id, post: numberOf(root), closed, solved }))}
        />
      )}
      {!shut && !isLibrary && <MentionOptions value={options}>
        <Part what="the message field">
          <Composer
            ref={composer}
            channel={channel.id}
            where={where}
            conversation={conversation}
            root={rootId}
            forum={forum}
            tags={channel.tags}
            files={files}
            commands={commands}
            maySend={maySend}
            mayAttach={mayAttach}
            wait={slowWait}
            placeholder={
              root && maySend
                ? "Reply in thread"
                : forum && maySend
                  ? "Write a new post"
                  : readOnly === "replaced"
                ? "A new conversation replaced it"
                : readOnly === "removed"
                  ? "You're no longer in this group"
                : readOnly === "waiting" || readOnly === "refused"
                  ? "You haven't joined this group"
                : readOnly === "blocked"
                  ? `You blocked ${title}`
                : readOnly === "gone"
                  ? "Its server is gone"
                  : readOnly === "reading"
                    ? "Its server can't be reached"
                    : held
                      ? "Paused: read the notice above"
                      : threadGone
                        ? "You can't reply here any more"
                        : rootId !== null && !found?.hash
                          ? THREAD_OPENS
                      : channel.canSend
                        ? `Message ${here}`
                        : heldBack === "approval"
                          ? "Waiting for a moderator"
                          : heldBack === "wait" && verifyWait > 0
                            ? `You can send here in ${Math.ceil(verifyWait / 60)} minute${Math.ceil(verifyWait / 60) === 1 ? "" : "s"}.`
                            : "You can't send messages here"
            }
            label={root ? "Reply in thread" : forum ? "New post" : `Message ${here}`}
            nameOf={(m) => webhookName(m, webhooks) ?? label(members.get(m.sender))}
            onSend={send}
            onPoll={forum && rootId === null ? undefined : sendPoll}
            onCommand={(c, args) => {
              list.current?.toEnd();
              play("messageOut");
              return client.request({ op: "command", community: where, channel: channel.id, bot: c.bot, name: c.name, args });
            }}
            onEditLast={editLast}
          />
        </Part>
      </MentionOptions>}
      {showPins && community && (
        <Dialog title={`Pinned in #${channel.name}`} onClose={() => setShowPins(false)}>
          {pins.length === 0 ? (
            <p className="muted">Nothing is pinned here yet.</p>
          ) : (
            <ul className="pins" aria-label="Pinned messages">
              {pins.map((p) => {
                const found = pinned(p, all);
                const m = found === null || found === "changed" ? found : (shownAll.find((x) => x.message === found && !x.gone) ?? null);
                if (found !== null && found !== "changed" && found.deleted && !mayPin) return null;
                return (
                  <li key={p.id}>
                    {m === null ? (
                      <p className="muted">
                        {found
                          ? found !== "changed" && found.disappeared
                            ? DISAPPEARED
                            : "Message deleted"
                          : online && ready
                          ? "This message isn't here any more."
                          : "This message isn't on this device. It shows once you're connected."}
                      </p>
                    ) : m === "changed" ? (
                      <Notice kind="warning" still>This pinned message doesn't match the message the server now has under its id.</Notice>
                    ) : m.message.webhook == null && blocked.has(m.message.sender) ? (
                      <p className="muted">A message from someone you blocked.</p>
                    ) : (
                      <Row what={`pinned message ${p.id}`} reset={m}>
                        <LoneMessage shown={m} common={pinCommon} />
                      </Row>
                    )}
                    <div className="actions">
                      {mayPin && (
                        <button type="button" onClick={() => unpin(p.id)}>
                          Unpin
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={m === null}
                        onClick={() => {
                          setShowPins(false);
                          goTo(pinnedNow(p));
                        }}
                      >
                        Show in channel
                      </button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </Dialog>
      )}
      {heldBack === "approval" && !channel.canSend && (
        <p className="slowmode muted">You can read now, and write once a moderator approves you. They can see that you're waiting.</p>
      )}
      {maySend && !isLibrary && channel.slowmode > 0 && (
        <p className="slowmode muted" role="status">
          {ahead
            ? "Slow mode: your next message goes once those before it have gone."
            : slowWait > 0
            ? `Slow mode: your next message goes in ${slowmodeText(slowWait)}.`
            : `Slow mode is on: one message every ${slowmodeText(channel.slowmode)}.`}
          {!conversation && " While it is on, this server sees who writes here."}
        </p>
      )}
    </>
  );
}

const THREAD_GONE = "This thread's first message isn't here any more.";
const THREAD_OPENS = "Opening the thread…";
export const NO_MESSAGES: ChatMessage[] = [];
const shownId = (s: Shown) => s.message.id;
const NONE_UNHIDDEN: ReadonlySet<string> = new Set();
const NO_PINS: ThreadRef[] = [];
/// Seconds left of a wait the view gave as `seconds`, counting down while
/// shown; restarts whenever the view gives another.
function useCountdown(seconds: number): number {
  const [until, setUntil] = useState(() => Date.now() + seconds * 1000);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = Date.now();
    setUntil(t + seconds * 1000);
    setNow(t);
  }, [seconds]);
  useEffect(() => {
    if (until <= now) return;
    const timer = setTimeout(() => setNow(Date.now()), Math.min(1000, until - now));
    return () => clearTimeout(timer);
  }, [until, now]);
  return Math.max(0, Math.ceil((until - now) / 1000));
}

async function deleteMessage(m: ChatMessage, sender: string) {
  if (!(await ask(deleting(sender)))) return;
  await act(client, { kind: "deleteMessage", channel: m.channel, id: m.id, ...(m.ref ? { ref: m.ref } : {}) });
}

/// A message to show and scroll to. A new one each time a match is picked,
/// so picking the same one again scrolls to it again.
export interface Focus {
  channel: number;
  id: number;
}
