// The messages of a channel, a conversation or a thread: what each row
// shows, where the keyboard is among them, and which row's tools are out.
// How they are laid out and drawn is the Log's.

import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent,
  type FocusEvent,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
  type Ref,
} from "react";
import { BlockedMessages } from "../Blocking";
import { fileName } from "../shared/clean";
import { day, full } from "../shared/dates";
import { ErrorBoundary } from "../ErrorBoundary";
import { DeletedRow } from "../Deleting";
import { ArrowDownIcon } from "../icons/index";
import { plain } from "../shared/markdown";
import { mentionNames } from "../mentions";
import { editsLeftIn, leaveEdit, leftEdit, writeEdit } from "../drafts";
import type { ChatMessage, Member, PendingMessage, Role, Span, StillThere, Webhook } from "../shared/protocol";
import type { Counts } from "../folding";
import { repliesSaid } from "../shared/threads";
import type { Shown } from "../shared/rich";
import { changes, Made, patched, placeOf, Places } from "../shared/sorted";
import { Log, type LogHandle } from "./Log";
import { joined, MAY, MessageRow, removalOf, type Going, type RowActions, type State, wasNotSent } from "./MessageRow";
import { stillThereOf } from "../TakenOver";
import { countVotes } from "../shared/polls";
import { useToday } from "../ui/today";
import { nameOf } from "../unnamed";
import { dayOf, groupedWith, rowKey } from "./rows";

/// A row: a message, and how it stands where it is on its way.
export interface Entry {
  shown: Shown;
  state?: State;
  waits?: PendingMessage["waits"];
  /// How its edit on its way stands.
  saving?: Going;
  /// Stands for these messages in a row, from people blocked: it is the
  /// first of them.
  blocked?: number[];
}

export interface MessagesHandle {
  /// Scrolls to the newest message, and stays with it.
  toEnd(): void;
  /// Brings message `id` into view; false where it isn't held.
  reveal(id: number, where: "middle" | "third" | "least"): boolean;
  /// Gives the newest message the keyboard.
  focus(): void;
}

/// Where messages may be missing that the server has: they are being fetched,
/// the server didn't answer, it can't be asked now, or it gave many that this
/// device can't open.
export type Fetching = "loading" | "failed" | "away" | "unopened";

/// What a thread's list says between its messages.
export interface ThreadNotes {
  /// How many replies there are, in words.
  counted: string;
  /// Replies may be missing between the first message and those listed,
  older: Fetching | null;
  /// right before each of messages `breaks`,
  breaks: readonly number[];
  between: Fetching;
  /// or after all of them.
  more: Fetching | null;
  onAgain: () => void;
}

interface FetchesProps {
  is: Fetching;
  what: string;
  onAgain: () => void;
  /// The button went while it had the focus.
  onLeft: () => void;
}

export function Fetches({ is, what, onAgain, onLeft }: FetchesProps) {
  // Once there, the button stays while it is tried again, and the focus on it.
  const offered = useRef<"Try again" | "Look further back" | null>(null);
  if (is !== "loading") offered.current = is === "failed" ? "Try again" : is === "unopened" ? "Look further back" : null;
  return (
    <span role={is === "loading" ? undefined : "status"}>
      {is === "loading"
        ? `Loading ${what}…`
        : is === "failed"
          ? `Couldn't load ${what}.`
          : is === "away"
            ? `Any ${what} load once you're connected.`
            : `Found no ${what} so far that this device can open.`}
      {offered.current && (
        <>
          {" "}
          <Again busy={is === "loading"} onAgain={onAgain} onLeft={onLeft}>
            {offered.current}
          </Again>
        </>
      )}
    </span>
  );
}

function Again({ busy, onAgain, onLeft, children }: { busy: boolean; onAgain: () => void; onLeft: () => void; children: ReactNode }) {
  const button = useRef<HTMLButtonElement>(null);
  const left = useRef(onLeft);
  left.current = onLeft;
  useLayoutEffect(() => {
    const el = button.current;
    return () => {
      if (el && el === document.activeElement) left.current();
    };
  }, []);
  return (
    <button ref={button} type="button" className="link" aria-disabled={busy || undefined} aria-busy={busy || undefined} onClick={() => !busy && onAgain()}>
      {children}
    </button>
  );
}

/// How long it takes until something still being fetched is spoken of at the
/// foot of a list, in milliseconds: most of it is there before.
const SPOKEN_OF = 1000;

/// The same under a list, about its end or no one place in it. The list gives
/// way for it at its foot, as to `.jump-present`, so it lies over no message.
export function Foot({ is, ...props }: Omit<FetchesProps, "is"> & { is: Fetching | null }) {
  const [late, setLate] = useState(false);
  const stuck = is === "failed" || is === "unopened";
  useEffect(() => {
    if (is === null || stuck) return setLate(stuck);
    const timer = setTimeout(() => setLate(true), SPOKEN_OF);
    return () => clearTimeout(timer);
  }, [is, stuck]);
  if (is === null || !(stuck || late)) return null;
  return (
    <div className="log-foot">
      <Fetches is={is} {...props} />
    </div>
  );
}

/// What is the same for every message of the list.
export interface Common {
  members: Map<string, Member>;
  roles: Map<number, Role>;
  webhooks: Webhook[];
  where: string;
  me: string | undefined;
  online: boolean;
  /// Whether messages can be written here, and so replied and reacted to.
  maySend: boolean;
  /// May delete others' messages.
  canDelete: boolean;
  /// Whether this member's own messages can be deleted here, and any taken
  /// off this device.
  takesBack: boolean;
  /// This member, who may report others' messages; unset where nothing is
  /// reported (a conversation).
  reportAs?: string;
  /// Whether messages open threads, can be pinned, and their senders' cards.
  threads: boolean;
  pins: boolean;
  people: boolean;
  /// The ids of the channel's pinned messages.
  pinned?: Set<number>;
  /// Replies under each root, by id; none in a thread.
  counts?: Counts;
  /// Those a moderator had deleted that are there again.
  stillThere?: StillThere[];
  /// Who is blocked; unset where no one can be from here.
  blocked?: ReadonlySet<string>;
  /// Seconds the server's clock is ahead of this one.
  ahead: number;
  /// Polls with a number below this may have votes that aren't loaded.
  partialBelow: number;
  actions: RowActions;
}

const nameIn = (members: Map<string, Member>, id: string) => {
  const m = members.get(id);
  return m ? nameOf(m) : "Someone";
};

type Relayed = Pick<ChatMessage, "webhook" | "webhookGone">;

/// Whether `message` is its sender's own words, not what a webhook posted, or
/// what they said one did.
export const ownWords = (message: Relayed) => message.webhook == null && !message.webhookGone;

/// Who a message that a webhook posted shows under; undefined for its sender.
export function webhookName(message: Relayed | undefined, webhooks: Webhook[]): string | undefined {
  if (!message || ownWords(message)) return undefined;
  return webhooks.find((w) => w.id === message.webhook)?.name ?? "A webhook that was removed";
}

/// What a message's row shows of it, whatever list it is in.
export function rowOf({ shown, state, waits, saving }: Entry, common: Common) {
  const message = shown.message;
  const { members, webhooks } = common;
  const sender = members.get(message.sender);
  const name = nameIn(members, message.sender);
  const hook = webhookName(message, webhooks);
  const bot = message.commandFor ? members.get(message.commandFor) : undefined;
  // One that stands for a call is no one's words to act on.
  const canAct = common.maySend && !!message.ref && !message.call;
  const again = shown.gone || message.deleting || state ? undefined : stillThereOf(common.stillThere, message);
  const mine = message.sender === common.me;
  const replied = shown.replied && typeof shown.replied === "object" ? shown.replied.message : undefined;
  let may = 0;
  if (shown.gone || message.deleting) {
    if (common.threads && message.hash && !message.thread) may |= MAY.thread;
  } else if (!state) {
    if (canAct) may |= MAY.react | MAY.reply;
    if (canAct && mine && ownWords(message) && shown.text && !message.poll) may |= MAY.edit;
    if (common.threads && message.hash && !message.thread && !message.call) may |= MAY.thread;
    if (common.pins && message.hash && !message.call) may |= MAY.pin;
    if (common.reportAs !== undefined && !mine) may |= MAY.report;
    if (common.canDelete) may |= MAY.remove;
    if (common.takesBack && message.ref) may |= mine && ownWords(message) ? MAY.own | MAY.here : MAY.here;
    if (common.blocked && !mine && !hook && !common.blocked.has(message.sender)) may |= MAY.block;
  }
  if (!shown.gone && common.people && sender && !sender.former && !hook) may |= MAY.person;
  return {
    k: rowKey(message),
    shown,
    state,
    waits,
    online: common.online,
    saving,
    name: hook ?? name,
    address: hook ? undefined : sender?.address,
    alike: !hook && sender?.alike === true,
    mark: hook ? ("webhook" as const) : sender?.bot ? ("bot" as const) : sender?.former ? ("former" as const) : undefined,
    relayedBy: hook ? name : undefined,
    commandFor: message.commandFor ? (bot ? nameIn(members, message.commandFor) : "a bot") : undefined,
    repliedName: replied ? (webhookName(replied, webhooks) ?? nameIn(members, replied.sender)) : undefined,
    who: joined(shown.reactions.map((r) => reactors(r.who, members))),
    mentioned: joined(mentionNames(shown.text, members, common.roles)),
    voters: shown.votes ? joined(countVotes(message, shown.votes, common.me, 0).voters.map((who) => reactors(who, members))) : "",
    me: message.poll ? common.me : undefined,
    ahead: common.ahead,
    partial: !!message.poll && message.id < common.partialBelow,
    callMine: mine,
    where: common.where,
    may,
    replies: repliesSaid(common.counts?.get(message.id), "See replies"),
    pinned: common.pinned?.has(message.id) ?? false,
    stillThere: again?.id,
    deletedBy: again?.by ? nameIn(members, again.by) : undefined,
    actions: common.actions,
  };
}

/// Names said with a reaction; past them, how many more there are.
const MOST_NAMES = 50;

function reactors(who: string[], members: Parameters<typeof nameIn>[0]): string {
  // Where it would say "1 others", that one's name.
  const shown = who.length > MOST_NAMES + 1 ? who.slice(0, MOST_NAMES) : who;
  const names = shown.map((id) => nameIn(members, id)).join(", ");
  return shown === who ? names : `${names} and ${who.length - shown.length} others`;
}

/// Shown in place of a message whose row couldn't be made.
function rowFailed() {
  return (
    <div className="message unshown" role="note">
      <p className="muted">This message can't be shown.</p>
    </div>
  );
}

/// Rows whose props are kept: a few times as many as are drawn.
const MOST_TOLD = 500;

const idOf = (e: Entry) => e.shown.message.id;
/// The entries that `pass`, kept from one list to the next.
const sifted = (pass: (e: Entry) => boolean) => {
  const made = new Made<Entry, Entry>(idOf, idOf);
  return (list: Entry[]) => made.take(list, [], (part) => part.filter(pass));
};

/// What a press was meant for, where it wasn't the row itself.
const CONTROL = "a, button, input, textarea, audio, video, .spoiler, .popover";

export function Messages({
  ref,
  entries,
  common,
  label,
  thread,
  span,
  perRow,
  newFrom,
  focused,
  editing,
  empty,
  foot,
  onAsk,
  onFar,
  onLatest,
  onWrite,
  onKeep,
  onOpenBlocked,
  onDrag,
}: {
  ref?: Ref<MessagesHandle>;
  /// Oldest first; with `thread`, a root and then its replies.
  entries: Entry[];
  common: Common;
  label: string;
  thread?: ThreadNotes;
  /// What the list leaves out of what this device keeps.
  span: Span | null;
  /// Messages held for each row: a reaction or an edit is none of its own.
  perRow: number;
  /// The first message not yet read when the list opened, marked "New".
  newFrom: number | null;
  /// The message gone to from a search, a pin or a reply.
  focused: number | null;
  /// The row of the message being edited.
  editing: string | null;
  empty: ReactNode;
  foot?: ReactNode;
  onAsk: (op: "earlier" | "later", around: { from: number; to: number }) => void;
  onFar: (rank: number) => Promise<number | null>;
  /// The reader went back to the newest messages.
  onLatest: () => void;
  /// A key was typed among the messages that belongs in the composer.
  onWrite: () => void;
  /// A message went while it was edited: the message field takes these words,
  /// and the focus stays where it is. Null where they went too, as it was one
  /// that disappears.
  onKeep: (text: string | null) => void;
  /// Shows messages from people blocked after all.
  onOpenBlocked: (ids: number[]) => void;
  onDrag?: { onDragOver: (e: React.DragEvent<HTMLElement>) => void; onDrop: (e: React.DragEvent<HTMLElement>) => void };
}) {
  useToday();
  const { actions } = common;
  const log = useRef<LogHandle>(null);

  // The rows' names, the same list while they are the same.
  const last = useRef<{ entries: Entry[]; keys: string[] }>({ entries: [], keys: [] });
  const places = useMemo(() => new Places(), []);
  const keys = useMemo(() => {
    const { entries: was, keys } = last.current;
    const parts = changes(was, entries, idOf);
    last.current = { entries, keys: patched(keys, parts.map((p) => ({ from: p.from, to: p.was, by: entries.slice(p.at, p.now).map((e) => rowKey(e.shown.message)) }))) };
    places.take(last.current.keys);
    return last.current.keys;
  }, [entries, places]);
  // Those the server gave an id: the ones on their way come after them.
  const arrived = useMemo(() => {
    let n = entries.length;
    while (n > 0 && idOf(entries[n - 1]) === 0) n -= 1;
    return n === entries.length ? entries : entries.slice(0, n);
  }, [entries]);
  const unsavedOf = useMemo(() => sifted((e) => !!e.shown.message.unsaved), []);
  const callsOf = useMemo(() => sifted((e) => !!e.shown.message.call && !e.blocked), []);
  const unsaved = unsavedOf(arrived);
  const idAt = (i: number) => {
    // One on its way has no id yet: it is newer than any that has.
    for (let j = Math.min(i, entries.length - 1); j >= 0; j--) if (entries[j].shown.message.id) return entries[j].shown.message.id;
    return 0;
  };
  const keyOf = (id: number) => {
    const m = entries.find((e) => e.shown.message.id === id || e.blocked?.includes(id));
    return m ? rowKey(m.shown.message) : null;
  };

  /// Where more of a thread is to come from its server between those listed.
  const parts = useMemo(() => {
    const at = (thread?.breaks ?? []).map((b) => placeOf(arrived, b, idOf));
    return new Set(at.filter((i) => i > 1 && i < arrived.length));
  }, [arrived, thread?.breaks]);
  const older = thread?.older === "loading" || (!!thread && !!span?.before && entries.length < 2);
  const missing = useMemo(() => {
    const first = thread ? 1 : 0;
    const before = span?.before ?? 0;
    const holes = thread && before > 0 && entries.length > 1 ? [{ index: 1, count: before }] : [];
    const gap = span?.gap;
    if (gap) {
      const index = placeOf(arrived, gap.before, idOf);
      if (index > first && index < entries.length) holes.push({ index, count: gap.count });
    }
    return { above: thread ? 0 : before, older, first, holes, perRow };
  }, [entries, arrived, span, older, !thread, perRow]);

  // -- Away from the newest -----------------------------------------------------

  const [away, setAway] = useState(false);
  /// The newest message when the reader left it.
  const seen = useRef<string | undefined>(undefined);
  if (!away) seen.current = keys.at(-1);
  const at = seen.current === undefined ? -1 : places.indexOf(seen.current);
  let unseen = 0;
  if (away && at >= 0) for (let i = at + 1; i < entries.length; i++) if (!entries[i].blocked) unseen += 1;
  const toEnd = useCallback(() => {
    log.current?.toEnd();
    onLatest();
  }, [onLatest]);

  // -- The keyboard, and the row in use -------------------------------------------

  /// The row the Tab key comes to: the one last used, else the newest.
  const [cursor, setCursor] = useState<string | null>(null);
  /// Whether focus is among the messages, and its row's place.
  const [inside, setInside] = useState<string | null>(null);
  const place = useRef(0);
  const [pointed, setPointed] = useState<string | null>(null);
  const [tapped, setTapped] = useState<{ key: string; open?: "react" | "delete" } | null>(null);
  const [holding, setHolding] = useState<string | null>(null);
  /// Reached with the keyboard, not by a press.
  const [keyed, setKeyed] = useState(false);
  const stop = cursor !== null && places.has(cursor) ? cursor : keys.at(-1);
  if (inside !== null) {
    const i = places.indexOf(inside);
    if (i >= 0) place.current = i;
  }
  const tools = holding ?? pointed ?? tapped?.key ?? (keyed ? inside : null);

  /// The open editors by row: what is written there and not yet saved, null
  /// while that is what the message says, and whether the message disappears.
  const edits = useRef(new Map<string, { message: ChatMessage; text: string | null; title?: string; began: number; timed: boolean }>());
  /// Opened again, as its channel was left with it open.
  const isLeft = ({ message, text, title }: Shown) => leftEdit(common.where, message, text, title) !== undefined;
  const forgetEdit = (key: string) => {
    const edit = edits.current.get(key);
    if (edit) leaveEdit(common.where, edit.message, null);
    edits.current.delete(key);
  };
  /// The focus came from an editor that went with its row: what is typed on was
  /// meant for that, until the person goes to a message or presses something.
  const typing = useRef(false);

  const mine = useMemo<RowActions>(
    () => ({
      ...actions,
      hold: (key) => {
        setHolding(key);
        // What a key opened was closed: the same key opens it again.
        if (key === null) setTapped((was) => (was?.open ? { key: was.key } : was));
      },
      edit: (key) => {
        log.current?.hold(key);
        actions.edit(key);
      },
      typed: (key, text, message, began, title) => {
        edits.current.set(key, { message, text, title, began, timed: !!message.disappearsAfter });
        writeEdit(common.where, message, text, began, title);
      },
      stopEdit: (key) => {
        forgetEdit(key);
        actions.stopEdit(key);
      },
      turn: (key, more) => {
        // It grows downwards, from where it is read. What is folded again may
        // end far above: its beginning comes into view.
        if (more) log.current?.hold(key);
        else log.current?.focus(key);
      },
      tools: (key) => {
        log.current?.hold(key);
        setTapped({ key });
        requestAnimationFrame(() => log.current?.row(key)?.querySelector<HTMLElement>(".message-action")?.focus());
      },
    }),
    [actions, common.where],
  );

  // Under a finger its tools stand below a message, and a field is taller
  // than the text it edits: the row grows downwards, again as the one takes
  // the other's place, and is followed by as
  // little as shows its end. One right below that wasn't sent is shown to its
  // end too, or its buttons go under the field from where a finger was going.
  const grown = editing ?? tapped?.key ?? null;
  useLayoutEffect(() => {
    if (grown === null || !log.current?.row(grown)) return;
    const below = entries[places.indexOf(grown) + 1];
    log.current.reveal(wasNotSent(below?.state) ? rowKey(below.shown.message) : grown, "end");
  }, [grown, editing]);

  /// Whether nothing of a message, or only its place, is there any more.
  const isGone = (key: string) => {
    const entry = entries[places.indexOf(key)];
    return !entry || entry.shown.gone || !!entry.shown.message.deleting;
  };

  // A row that went with focus on it hands it to the one in its place, and
  // one whose editor went with the message keeps it.
  useLayoutEffect(() => {
    if (inside === null || keys.length === 0) return;
    const edited = inside === editing || edits.current.has(inside);
    const stays = places.has(inside);
    if (stays && !(edited && isGone(inside))) return;
    const next = stays ? inside : keys[Math.min(place.current, keys.length - 1)];
    if (!stays) setCursor(next);
    if (document.activeElement !== document.body) return;
    typing.current = edited;
    log.current?.focus(next);
  }, [entries, inside]);

  // One that went while it was edited leaves the words to the message field,
  // which can take them once all of the page has changed. Those of one that
  // disappears go with it: they began as its own, and may stay no longer.
  useEffect(() => {
    for (const [key, edit] of edits.current) {
      if (!isGone(key)) {
        const { message } = entries[places.indexOf(key)].shown;
        if (message.ref === edit.message.ref) {
          if (message.disappearsAfter && !edit.timed) {
            edit.timed = true;
            writeEdit(common.where, message, null);
          }
          continue;
        }
        // Its number names another message now, which these words aren't for.
        if (inside === key) {
          typing.current = true;
          log.current?.focus(key);
        }
        actions.stopEdit(key, true);
      }
      forgetEdit(key);
      if (edit.text !== null) onKeep(edit.timed ? null : [edit.title, edit.text].filter(Boolean).join("\n"));
    }
    // Those left before whose message is no longer the one they were for, or
    // says the same by now.
    const left = entries.length > 0 ? editsLeftIn(common.where, entries[0].shown.message.channel) : [];
    for (const id of left) {
      const entry = entries.find(({ shown }) => shown.message.id === id);
      if (!entry || edits.current.has(rowKey(entry.shown.message))) continue;
      if (isGone(rowKey(entry.shown.message)) || !isLeft(entry.shown)) leaveEdit(common.where, entry.shown.message, null);
    }
  }, [entries]);

  // Another message's editor closes the one before, and its words are given up.
  const edited = useRef(editing);
  useEffect(() => {
    const was = edited.current;
    edited.current = editing;
    if (was === null || was === editing || isGone(was)) return;
    const { shown } = entries[places.indexOf(was)];
    if (!shown.message.unsaved && !isLeft(shown)) forgetEdit(was);
  }, [editing]);

  // The channel is left: what is being edited waits for the person here.
  useEffect(
    () => () => {
      for (const { message, text, title, began, timed } of edits.current.values()) {
        leaveEdit(common.where, message, timed ? null : text, began, title);
        if (text !== null && timed) onKeep(null);
      }
    },
    [],
  );

  const rowAt = (target: EventTarget) => (target as Element).closest<HTMLElement>("[data-key]")?.dataset.key ?? null;
  const go = (i: number) => {
    const key = keys[Math.max(0, Math.min(i, keys.length - 1))];
    if (key === undefined) return;
    setCursor(key);
    setKeyed(true);
    log.current?.focus(key);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    const target = e.target as HTMLElement;
    const key = rowAt(target);
    if (e.defaultPrevented || key === null || target.closest(".popover, input, textarea, audio, video")) return;
    const row = target.closest<HTMLElement>(".message");
    const on = target === row;
    const i = keys.indexOf(key);
    const controls = () =>
      [...(row?.querySelectorAll<HTMLElement>("a[href], button:not(.visually-hidden, [aria-hidden], :disabled), .spoiler:not(.shown), pre") ?? [])];
    const plainKey = !e.ctrlKey && !e.metaKey && !e.altKey;
    const take = () => e.preventDefault();
    if (typing.current && plainKey) {
      if (e.key.length === 1 || ["Enter", "Backspace", "Delete", "ArrowLeft", "ArrowRight", "Escape"].includes(e.key)) take();
      if (["ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown", "Tab", "Escape"].includes(e.key)) typing.current = false;
      if (e.defaultPrevented) return;
    }
    if (e.key === "ArrowUp" && plainKey) {
      take();
      return go(i - 1);
    }
    if (e.key === "ArrowDown" && plainKey) {
      take();
      return go(i + 1);
    }
    if (on && (e.key === "Home" || e.key === "End") && plainKey) {
      take();
      if (e.key === "End") toEnd();
      return go(e.key === "Home" ? 0 : keys.length - 1);
    }
    if (on && plainKey && (e.key === "Enter" || e.key === "ArrowRight")) {
      take();
      return controls()[0]?.focus();
    }
    if (!on && plainKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
      if (target.matches("pre") && target.scrollWidth > target.clientWidth) return;
      take();
      const all = controls();
      const to = all.indexOf(target) + (e.key === "ArrowRight" ? 1 : -1);
      return to < 0 ? go(i) : all[Math.min(to, all.length - 1)]?.focus();
    }
    if (!on && e.key === "Escape") {
      take();
      return go(i);
    }
    if (on && e.key === "Escape") {
      take();
      return onWrite();
    }
    if (e.key === "Delete" && plainKey && i >= 0) {
      const { shown } = entries[i];
      const { may, name } = rowOf(entries[i], common);
      const how = removalOf(may);
      if (how) take();
      if (how === "choose") setTapped({ key, open: "delete" });
      else if (how) actions.remove(shown, name, how);
      return;
    }
    if (!plainKey || e.key.length !== 1 || !on) return;
    // Letters act on the message the keyboard is on; any other key, and one
    // typed after a press, is the start of a message.
    if (keyed && i >= 0 && !entries[i].blocked) {
      const entry = entries[i];
      const { may } = rowOf(entry, common);
      const letter = e.key.toLowerCase();
      if (letter === "r" && may & MAY.reply) return take(), actions.reply(entry.shown);
      if (letter === "t" && may & MAY.thread) return take(), actions.openThread(entry.shown.message.id);
      if (letter === "e" && may & MAY.edit) return take(), actions.edit(key);
      if (e.key === "+" && may & MAY.react) return take(), setTapped({ key, open: "react" });
      if (e.key === " ") return;
    }
    onWrite();
  };

  const onFocus = (e: FocusEvent<HTMLElement>) => {
    const key = rowAt(e.target);
    if (key === null) return;
    setInside(key);
    setCursor(key);
    if ((e.target as Element).matches(":focus-visible")) setKeyed(true);
  };
  const onBlur = (e: FocusEvent<HTMLElement>) => {
    if (e.relatedTarget && e.currentTarget.contains(e.relatedTarget as Node)) return;
    // Still among them while a menu of theirs has it.
    if ((e.relatedTarget as Element | null)?.closest(".popover")) return;
    if (!e.relatedTarget && document.hasFocus() === false) return;
    const gone = !(e.target as Element).isConnected;
    if (!gone) {
      setInside(null);
      typing.current = false;
    }
    setKeyed(false);
    setTapped(null);
  };
  const onPointerOver = (e: PointerEvent<HTMLElement>) => {
    if (e.pointerType !== "mouse") return;
    const key = rowAt(e.target);
    if (key !== pointed) setPointed(key);
  };
  // With a finger, a tap on a message shows what can be done with it, and
  // another tap puts that away. What pressed says whether it was one: WebKit
  // may call the click after a finger a mouse's.
  const pressed = useRef("");
  const onPointerDown = (e: PointerEvent<HTMLElement>) => {
    pressed.current = e.pointerType;
    typing.current = false;
  };
  const onClick = (e: MouseEvent<HTMLElement>) => {
    if (pressed.current === "mouse" || (e.target as Element).closest(CONTROL)) return;
    if (!getSelection()?.isCollapsed) return;
    const key = rowAt(e.target);
    if (key !== null) log.current?.hold(key);
    setTapped(key === null || tapped?.key === key ? null : { key });
  };

  // -- Selecting across rows --------------------------------------------------------

  const [selected, setSelected] = useState<[string, string] | null>(null);
  useEffect(() => {
    const changed = () => {
      const s = getSelection();
      const el = log.current?.element();
      const end = (node: Node | null) =>
        node && el?.contains(node) ? ((node instanceof Element ? node : node.parentElement)?.closest<HTMLElement>("[data-key]")?.dataset.key ?? null) : null;
      const a = s && !s.isCollapsed ? end(s.anchorNode) : null;
      const b = s && !s.isCollapsed ? end(s.focusNode) : null;
      setSelected((was) => (a === null || b === null ? null : was && was[0] === a && was[1] === b ? was : [a, b]));
    };
    document.addEventListener("selectionchange", changed);
    return () => document.removeEventListener("selectionchange", changed);
  }, []);

  const keep = useMemo(() => {
    const out = new Set<string>();
    if (stop !== undefined) out.add(stop);
    if (inside !== null) out.add(inside);
    if (editing !== null) out.add(editing);
    for (const e of unsaved) out.add(rowKey(e.shown.message));
    for (const key of edits.current.keys()) out.add(key);
    if (selected) {
      const [a, b] = selected.map((k) => places.indexOf(k)).sort((x, y) => x - y);
      if (a >= 0) for (let i = a; i <= b; i++) out.add(keys[i]);
    }
    return [...out];
  }, [stop, inside, editing, selected, keys, places, unsaved]);

  /// Several messages are copied as a conversation reads: who, when, what.
  const onCopy = (e: ClipboardEvent<HTMLElement>) => {
    const s = getSelection();
    if (!s || s.rangeCount === 0) return;
    const range = s.getRangeAt(0);
    const parts: string[] = [];
    const rows = [...e.currentTarget.querySelectorAll<HTMLElement>("[data-key]")].filter((r) => range.intersectsNode(r));
    if (rows.length < 2) return;
    rows.forEach((row, n) => {
      const entry = entries[keys.indexOf(row.dataset.key!)];
      const said = row.querySelector<HTMLElement>(".said");
      if (!entry || !said || !range.intersectsNode(said)) return;
      const part = document.createRange();
      part.selectNodeContents(said);
      if (n === 0 && range.compareBoundaryPoints(Range.START_TO_START, part) > 0) part.setStart(range.startContainer, range.startOffset);
      if (n === rows.length - 1 && range.compareBoundaryPoints(Range.END_TO_END, part) < 0) part.setEnd(range.endContainer, range.endOffset);
      const held = document.createElement("div");
      held.className = "copying";
      held.append(part.cloneContents());
      for (const b of held.querySelectorAll("button")) b.remove();
      document.body.append(held);
      const text = held.innerText.trim();
      held.remove();
      const files = entry.shown.message.attachments.map((f) => fileName(f.name));
      const { name } = rowOf(entry, common);
      parts.push(`${name}, ${full(entry.shown.message.serverTime)}\n${[text, ...files.filter((f) => !text.includes(f))].filter(Boolean).join("\n")}`);
    });
    if (parts.length === 0) return;
    e.preventDefault();
    e.clipboardData.setData("text/plain", parts.join("\n\n"));
  };

  // -- What is said aloud ---------------------------------------------------------------

  const [heard, setHeard] = useState("");
  const newest = useRef<number | null>(null);
  useEffect(() => {
    const entry = entries.findLast((e) => e.shown.message.id && !e.blocked);
    const message = entry?.shown.message;
    const before = newest.current;
    newest.current = message?.id ?? before;
    if (!entry || !message || before === null || message.id <= before || message.sender === common.me || entry.shown.gone) return;
    const { name } = rowOf(entry, common);
    setHeard(`${name}: ${entry.shown.held ? "a hidden message" : plain(entry.shown.text).slice(0, 200) || "a file"}`);
  }, [entries]);

  useImperativeHandle(ref, () => ({
    toEnd,
    reveal(id, where) {
      const key = keyOf(id);
      return key !== null && log.current!.reveal(key, where);
    },
    focus: () => go(keys.length - 1),
  }));

  const common_ = useMemo(() => ({ ...common, actions: mine }), [common, mine]);
  // What each message's row shows, kept while neither it nor what is the
  // same for all of them changes: a scroll draws many rows many times.
  const told = useMemo(() => new Map<Shown, ReturnType<typeof rowOf>>(), [common_]);
  const rowFor = (entry: Entry) => {
    let props = told.get(entry.shown);
    if (!props || props.state !== entry.state || props.waits !== entry.waits || props.saving !== entry.saving) {
      // Those of rows long out of view aren't kept.
      if (told.size >= MOST_TOLD) told.clear();
      told.set(entry.shown, (props = rowOf(entry, common_)));
    }
    return props;
  };
  /// What had the focus beside a message goes: that message has it, or the last
  /// one drawn. The list stays where it is.
  const refocus = (key?: string) =>
    queueMicrotask(() => {
      if (document.activeElement !== document.body) return;
      const row = (key !== undefined && log.current?.row(key)) || [...(log.current?.element()?.querySelectorAll("[data-key]") ?? [])].at(-1);
      row?.querySelector<HTMLElement>(".message")?.focus({ preventScroll: true });
    });
  const lastCall = callsOf(arrived).at(-1)?.shown.message.id;
  const row = (i: number) => {
    const entry = entries[i];
    const message = entry.shown.message;
    const above = entries[i - 1]?.shown.message;
    const blocked = entry.blocked;
    const part = thread && parts.has(i) ? thread.between : null;
    const parted = !!part || missing.holes.some((h) => h.index === i);
    // The day of a thread's first reply stands there whatever is still to come
    // before it.
    const newDay = !above || parted || (!!thread && i === 1) || dayOf(above.serverTime) !== dayOf(message.serverTime);
    const isNew = message.id !== 0 && message.id === newFrom;
    const grouped = !!above && !parted && !isNew && !(thread !== undefined && i === 1) && !blocked && !entries[i - 1].blocked && groupedWith(above, entry.shown);
    const key = keys[i];
    return (
      <div key={key} data-key={key} className={grouped ? "log-row" : "log-row first"}>
        {part && (
          <div className="thread-divider" data-before>
            <Fetches is={part} what="missing replies" onAgain={thread!.onAgain} onLeft={() => refocus(key)} />
          </div>
        )}
        {newDay && (
          <div className="day-divider" data-before role="separator" aria-label={day(message.serverTime)}>
            <span aria-hidden="true">{day(message.serverTime)}</span>
          </div>
        )}
        {isNew && (
          <div className="new-divider" data-before role="separator" aria-label="New messages">
            <span aria-hidden="true">New</span>
          </div>
        )}
        {blocked ? (
          <BlockedMessages
            count={blocked.length}
            stop={key === stop}
            onShow={() => {
              onOpenBlocked(blocked);
              // The button goes; its row, then the first of them, has focus.
              requestAnimationFrame(() => log.current?.focus(key));
            }}
          />
        ) : (
          <ErrorBoundary what={`message ${message.id}`} fallback={rowFailed} reset={entry.shown}>
            {entry.shown.gone || message.deleting ? (
              <DeletedRow
                k={key}
                id={message.id}
                waiting={!entry.shown.gone}
                disappeared={message.disappeared}
                replies={rowFor(entry).may & MAY.thread ? rowFor(entry).replies : ""}
                stop={key === stop}
                onThread={actions.openThread}
              />
            ) : (
              <MessageRow
                {...rowFor(entry)}
                grouped={grouped}
                callLast={message.id === lastCall}
                focused={message.id !== 0 && message.id === focused}
                stop={key === stop}
                tools={key === tools && ((tapped?.key === key && tapped.open) || true)}
                editing={key === editing}
                reopened={!!entry.shown.message.unsaved || isLeft(entry.shown)}
              />
            )}
          </ErrorBoundary>
        )}
        {/* Always there and of one height, so nothing below it moves. */}
        {thread && i === 0 && (thread.older || entries.length > 1) && (
          <div className="thread-divider">{thread.older ? <Fetches is={thread.older} what="older replies" onAgain={thread.onAgain} onLeft={() => refocus(key)} /> : thread.counted}</div>
        )}
      </div>
    );
  };

  return (
    <div className="log">
      <Log
        ref={log}
        keys={keys}
        places={places}
        row={row}
        missing={missing}
        keep={keep}
        label={label}
        className="messages"
        empty={empty}
        foot={foot}
        onAway={setAway}
        onAsk={(side, { from, to }) => onAsk(side === "below" ? "later" : "earlier", { from: idAt(from), to: idAt(to) })}
        onFar={async (rank) => {
          const id = await onFar(rank);
          return id === null ? null : String(id);
        }}
        onKeyDown={onKeyDown}
        onFocus={onFocus}
        onBlur={onBlur}
        onPointerDown={onPointerDown}
        onPointerOver={onPointerOver}
        onPointerLeave={() => setPointed(null)}
        onClick={onClick}
        onCopy={onCopy}
        {...onDrag}
      />
      {thread && <Foot is={thread.more} what="more replies" onAgain={thread.onAgain} onLeft={() => refocus()} />}
      {away && (
        <div className="jump-present">
          <button type="button" onClick={toEnd}>
            <ArrowDownIcon size={16} />
            {unseen > 0 && `${unseen} new ${unseen === 1 ? "message" : "messages"} · `}
            Jump to present
          </button>
        </div>
      )}
      <p className="visually-hidden" aria-live="polite">
        {heard}
      </p>
    </div>
  );
}

/// A message as it stands apart from its conversation, as a pin.
export function LoneMessage({ shown, common }: { shown: Shown; common: Common }) {
  const [tools, setTools] = useState(false);
  const today = useToday();
  const actions = useMemo(() => ({ ...common.actions, tools: () => setTools(true) }), [common.actions]);
  return (
    <MessageRow {...rowOf({ shown }, { ...common, actions })} grouped={false} dated={today} focused={false} stop tools={tools} editing={false} />
  );
}
