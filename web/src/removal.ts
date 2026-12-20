// Removing or banning someone, with what they leave behind: the steps, in
// the order they are taken, and what each needs from the worker.

import type { Action, ChatMessage, Invite, RecentMessages, Removal, View } from "./protocol";

type Kept = Pick<ChatMessage, "id" | "channel" | "sender" | "serverTime" | "reaction" | "edit" | "webhook">;

/// What the steps are taken with.
export interface Hands {
  view(): View | null;
  invites(): Invite[];
  /// Signs `action` and queues it, or throws why it was refused here.
  act(action: Action): void;
  /// Settles once the server answered for all that was queued: with why it
  /// refused something, if it did.
  settled(): Promise<string | null>;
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
  for (const c of hands.view()?.community?.channels ?? []) {
    if (c.kind !== "text" || !c.canView || !c.canManageMessages) continue;
    let before = Number.MAX_SAFE_INTEGER;
    for (let read = 0; read < MOST_READ; ) {
      const { messages, more } = await hands.page(c.id, before);
      const recent = messages.filter((m) => m.serverTime >= since);
      found.push(...recent.filter((m) => m.sender === member && !m.webhook));
      if (!more || recent.length < messages.length || messages.length === 0) break;
      read += messages.length;
      before = Math.min(...messages.map((m) => m.id));
    }
  }
  return found;
}

/// How many messages of `member` could be deleted, by age.
export async function recentOf(hands: Hands, member: string, now: number): Promise<RecentMessages> {
  const messages = (await sentBy(hands, member, now - WEEK)).filter((m) => !m.reaction && !m.edit);
  const since = (age: number) => messages.filter((m) => m.serverTime >= now - age).length;
  return { hour: since(HOUR), day: since(DAY), week: messages.length };
}

/// Takes `removal.member` out, and then what was asked for of what they
/// leave. Throws where they couldn't be taken out, with nothing else done;
/// answers what couldn't be done after it.
export async function remove(
  hands: Hands,
  removal: Removal,
): Promise<{ deleted: number; problem: string | null }> {
  const { member, ban, reason } = removal;
  // Looked up while they are still listed.
  const invites = hands.invites().filter((i) => i.state === "open");
  const cancelled = invites.filter(
    (i) => (removal.invites && i.maker === member) || (removal.cameBy && i.joined.some((j) => j.member === member)),
  );
  const webhooks = removal.webhooks ? (hands.view()?.community?.webhooks ?? []).filter((w) => w.maker === member) : [];
  const sent = removal.since === null ? [] : await sentBy(hands, member, removal.since);

  hands.act(ban ? { kind: "ban", member, reason } : { kind: "kick", member, reason });
  const refused = await hands.settled();
  if (hands.view()?.community?.members.some((m) => m.id === member)) {
    throw new Error(refused ?? "The server hasn't answered, so they may still be a member. Try again in a moment.");
  }

  const problems: string[] = [];
  const attempt = (what: string, actions: Action[]) => {
    let made = 0;
    try {
      for (const action of actions) {
        hands.act(action);
        made += 1;
      }
    } catch (e) {
      problems.push(`${what}: ${(e as Error).message}`);
    }
    return made;
  };
  attempt(
    "Their invite links couldn't all be cancelled",
    cancelled.map((i) => ({ kind: "revokeInvite", invite: i.id })),
  );
  attempt(
    "Their webhooks couldn't all be deleted",
    webhooks.map((w) => ({ kind: "deleteWebhook", webhook: w.id })),
  );
  // Messages before the edits and reactions that only show with one.
  const messages = sent.filter((m) => !m.reaction && !m.edit);
  const others = sent.filter((m) => m.reaction || m.edit);
  const gone = attempt(
    "Their messages couldn't all be deleted",
    [...messages, ...others].slice(0, MOST_DELETED).map((m) => ({ kind: "deleteMessage", channel: m.channel, id: m.id })),
  );
  if (messages.length > MOST_DELETED) {
    problems.push(`Only their newest ${MOST_DELETED} messages were deleted.`);
  }
  const late = await hands.settled();
  if (late) problems.push(late);
  return { deleted: Math.min(gone, messages.length), problem: problems.join(" ") || null };
}
