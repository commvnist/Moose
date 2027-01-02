// Removing or banning someone, with what they leave behind: the steps, in
// the order they are taken, and what each needs from the worker.

import { changes } from "./expiry";
import type { Action, ChatMessage, Invite, RecentMessages, Removal, Removed, View } from "./protocol";

type Kept = Pick<ChatMessage, "id" | "channel" | "sender" | "serverTime" | "reaction" | "edit" | "vote" | "webhook" | "ref">;

/// What the steps are taken with.
export interface Hands {
  view(): View | null;
  invites(): Invite[];
  /// Every key `member` has had, the one they have now first: what they
  /// sent before a change of keys keeps the one it was sent under.
  keysOf(member: string): string[];
  /// Signs `action` and queues it, or throws why it was refused here.
  act(action: Action): void;
  /// Settles once the server answered for all that was queued, or has gone
  /// quiet: with why it refused something, if it did, and whether anything
  /// still waits.
  settled(): Promise<{ refused: string | null; waiting: boolean }>;
  /// What this device has of `channel` before message `before`, newest
  /// first, and whether there is more.
  page(channel: number, before: number): Promise<{ messages: Kept[]; more: boolean }>;
}

export const HOUR = 3600;
export const DAY = 24 * HOUR;
export const WEEK = 7 * DAY;
/// Deletions one removal makes at most: each is an entry of the log, whose
/// server takes a number of them a day.
export const MOST_DELETED = 1000;
/// Messages looked through in a channel at most.
const MOST_READ = 20_000;

/// What `member` sent since `since` (Unix seconds) that this device has, in
/// the channels where this member may delete messages. By the server's
/// times, which the sender doesn't write.
async function sentBy(hands: Hands, member: string, since: number): Promise<Kept[]> {
  const found: Kept[] = [];
  const keys = new Set(hands.keysOf(member));
  for (const c of hands.view()?.community?.channels ?? []) {
    if (c.kind !== "text" || !c.canView || !c.canManageMessages) continue;
    let before = Number.MAX_SAFE_INTEGER;
    for (let read = 0; read < MOST_READ; ) {
      const { messages, more } = await hands.page(c.id, before);
      const recent = messages.filter((m) => m.serverTime >= since);
      found.push(...recent.filter((m) => keys.has(m.sender) && !m.webhook));
      if (!more || recent.length < messages.length || messages.length === 0) break;
      read += messages.length;
      before = Math.min(...messages.map((m) => m.id));
    }
  }
  return found;
}

/// How many messages of `member` could be deleted, by age.
export async function recentOf(hands: Hands, member: string, now: number): Promise<RecentMessages> {
  const messages = (await sentBy(hands, member, now - WEEK)).filter((m) => changes(m) === undefined);
  const since = (age: number) => messages.filter((m) => m.serverTime >= now - age).length;
  return { hour: since(HOUR), day: since(DAY), week: messages.length };
}

const counted = (n: number, one: string, many: string) => (n === 0 ? [] : [`${n} ${n === 1 ? one : many}`]);

/// Takes `removal.member` out, and then what was asked for of what they
/// leave. Throws where they couldn't be taken out, with nothing else done.
/// What counts as done is what the log shows afterwards, so doing it again
/// does what is left.
export async function remove(hands: Hands, removal: Removal): Promise<Removed> {
  const { ban, reason } = removal;
  const suspend = (ban && removal.suspend) || undefined;
  // What an earlier try left on its way lands first: sent twice, the second
  // would be refused, and what waits behind it dropped.
  if ((await hands.settled()).waiting) {
    throw new Error("The server hasn't answered for your last change. Try again once you're connected.");
  }
  // They may have changed keys since the dialog opened.
  const [member] = hands.keysOf(removal.member);
  const community = () => hands.view()?.community;
  const out = () => {
    const c = community();
    // Or while this was being sent, which then took out a key nobody has.
    return !!c && hands.keysOf(member)[0] === member && (ban ? c.bans.some((b) => b.id === member) : !c.members.some((m) => m.id === member));
  };
  const works = (i: Invite) => i.state === "open";
  const links = hands
    .invites()
    .filter(works)
    .filter((i) => (removal.invites && i.maker === member) || (removal.cameBy && i.joined.some((j) => j.member === member)));
  const webhooks = removal.webhooks ? (community()?.webhooks ?? []).filter((w) => w.maker === member) : [];
  const sent = removal.since === null ? [] : await sentBy(hands, member, removal.since);

  if (!out()) {
    hands.act(ban ? { kind: "ban", member, reason, suspend } : { kind: "kick", member, reason });
    const { refused, waiting } = await hands.settled();
    if (!out()) {
      throw new Error(
        refused ??
          (waiting
            ? `The server hasn't answered, so they may not be ${ban ? "banned" : "removed"} yet. Try again once you're connected.`
            : `They changed keys meanwhile, so they aren't ${ban ? "banned" : "removed"} yet. Try again.`),
      );
    }
  }

  let refusedHere: string | null = null;
  const attempt = (actions: Action[]) => {
    try {
      for (const action of actions) hands.act(action);
    } catch (e) {
      refusedHere ??= (e as Error).message;
    }
  };
  const isBanned = (id: string) => !!community()?.bans.some((b) => b.id === id);
  const brought = ban ? removal.brought.flatMap((id) => hands.keysOf(id).slice(0, 1)).filter((id) => !isBanned(id)) : [];
  // First, as they could go on for the one who asked them in. Each by itself:
  // one who may not be banned keeps nobody else in.
  for (const id of brought) attempt([{ kind: "ban", member: id, reason, suspend }]);
  // Those of someone removed or banned ended with that.
  attempt(links.filter((i) => hands.invites().some((now) => now.id === i.id && works(now))).map((i) => ({ kind: "revokeInvite", invite: i.id })));
  attempt(webhooks.map((w) => ({ kind: "deleteWebhook", webhook: w.id })));
  // Messages before the edits and reactions that only show with one.
  const messages = sent.filter((m) => changes(m) === undefined);
  const others = sent.filter((m) => changes(m) !== undefined);
  attempt([...messages, ...others].slice(0, MOST_DELETED).map((m) => ({ kind: "deleteMessage", channel: m.channel, id: m.id, ...(m.ref ? { ref: m.ref } : {}) })));
  const { refused, waiting } = await hands.settled();

  const named = (m: Kept) => `${m.channel}:${m.id}`;
  const kept = new Set(messages.length ? (await sentBy(hands, member, removal.since!)).map(named) : []);
  const left = messages.filter((m) => kept.has(named(m))).length;
  const working = new Set(hands.invites().filter(works).map((i) => i.id));
  const hooks = new Set((community()?.webhooks ?? []).map((w) => w.id));
  const undone = [
    ...counted(brought.filter((id) => !isBanned(id)).length, "other person", "other people"),
    ...counted(links.filter((i) => working.has(i.id)).length, "invite link", "invite links"),
    ...counted(webhooks.filter((w) => hooks.has(w.id)).length, "webhook", "webhooks"),
    ...counted(left, "message", "messages"),
  ];
  const why =
    refused ??
    refusedHere ??
    (waiting
      ? "The server hasn't answered for all of it. Try again once you're connected."
      : messages.length > MOST_DELETED
        ? `At most ${MOST_DELETED} messages are deleted at a time. Do it again for the rest.`
        : undone.length > 0
          ? "Not all of it was done. Try again."
          : null);
  return {
    deleted: messages.length - left,
    problem: undone.length > 0 ? `${why} Not done yet: ${undone.join(", ").replace(/, ([^,]*)$/, " and $1")}.` : why,
  };
}
