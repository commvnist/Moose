// Creating a channel that is private from its first entry in the log on.
//
// A channel's own permissions can only be set once it is there, and until
// then everyone could read and write in it. One made in a category starts
// with the category's. So it is made in a category closed beforehand, which
// is taken away again, once the channel has those permissions as its own. Whatever stops this halfway, a server that takes no more
// changes too, there is no channel yet or a closed one.

import { P } from "./permissions";
import type { Action, Category, Channel } from "./protocol";
import type { Hands } from "./removal";

export interface NewChannel {
  name: string;
  voice: boolean;
  forum: boolean;
  category: number | null;
}

const NOT_ANSWERED = "The server hasn't answered, so the channel may not be there yet. Look again once you're connected.";

/// Whether @everyone is refused to see what `overwrites` apply to, and
/// `member` allowed to.
const closedBut = ({ overwrites }: Pick<Category, "overwrites">, everyone: number, member: string | null) =>
  overwrites.some((o) => o.role === everyone && (BigInt(o.deny) & P.viewChannel) !== 0n) &&
  (member === null || overwrites.some((o) => o.member === member && (BigInt(o.allow) & P.viewChannel) !== 0n));

/// Before `action` moves a channel that others can't see through its category
/// alone: gives it that denial as its own, or it would take the access of
/// where it goes, everyone's if that is nowhere. Throws why it can't be moved.
export async function keepClosed(hands: Pick<Hands, "view" | "act" | "settled">, action: Action): Promise<void> {
  if (action.kind !== "editChannel" || action.category === undefined) return;
  const its = () => hands.view()?.community?.channels.find((c) => c.id === action.channel);
  const everyone = hands.view()?.community?.roles.find((r) => r.everyone)?.id;
  const inherited = () => {
    const c = its();
    if (!c?.synced || c.category === action.category) return undefined;
    return c.overwrites.find((o) => o.role === everyone && (BigInt(o.deny) & P.viewChannel) !== 0n);
  };
  if (!inherited()) return;
  // What waits already lands first, so that the answer is this one's.
  await hands.settled();
  const denial = inherited();
  if (!denial) return;
  hands.act({ kind: "setOverwrite", channel: action.channel, role: everyone, allow: denial.allow, deny: denial.deny });
  const { refused, waiting } = await hands.settled();
  if (refused || waiting || its()?.synced) {
    throw new Error(refused ?? "The server hasn't answered, so the channel wasn't moved: others might have seen it. Try again once you're connected.");
  }
}

/// Makes the channel `wanted`, which only this member, the owner and
/// administrators see. Throws why it wasn't made; answers what is left to do
/// by hand where it was, or null.
export async function createPrivate(hands: Pick<Hands, "view" | "act" | "settled">, wanted: NewChannel): Promise<string | null> {
  const community = () => {
    const c = hands.view()?.community;
    if (!c) throw new Error("This community can't be reached right now. Try again in a moment.");
    return c;
  };
  if ((await hands.settled()).waiting) {
    throw new Error("The server hasn't answered for your last change. Try again once you're connected.");
  }
  const me = hands.view()!.me;
  const everyone = community().roles.find((r) => r.everyone)!.id;
  // Whoever could see it anyway needs no entry of their own.
  const self = (BigInt(community().permissions) & P.administrator) === 0n ? me : null;
  const view = Number(P.viewChannel);

  /// Has `action` answered for: what `done` finds then, or it throws.
  const step = async <T>(action: Action, done: () => T | undefined): Promise<T> => {
    hands.act(action);
    const { refused, waiting } = await hands.settled();
    const found = done();
    if (found === undefined) throw new Error(refused ?? (waiting ? NOT_ANSWERED : "The channel couldn't be made private, so it wasn't made. Try again."));
    return found;
  };

  // Whoever manages channels sees the category for a moment, and the log
  // keeps its name, so it says nothing of the channel. Its end tells it from
  // one somebody else makes at the same time.
  const name = `New private channel ${crypto.randomUUID().slice(0, 4)}`;
  const room = await step({ kind: "createCategory", name }, () => community().categories.find((k) => k.name === name)?.id);
  const inRoom = () => community().categories.find((k) => k.id === room);
  let made: Channel | undefined;
  try {
    if (self) await step({ kind: "setOverwrite", category: room, member: self, allow: view, deny: 0 }, () => inRoom()?.overwrites.find((o) => o.member === self));
    await step({ kind: "setOverwrite", category: room, role: everyone, allow: 0, deny: view }, () => {
      const k = inRoom();
      return k && closedBut(k, everyone, self) ? true : undefined;
    });
    const { voice, forum } = wanted;
    made = await step({ kind: "createChannel", name: wanted.name, voice, forum, category: room }, () => community().channels.find((c) => c.category === room));
  } catch (error) {
    // Closed or not, it holds nothing.
    try {
      hands.act({ kind: "deleteCategory", category: room });
      await hands.settled();
    } catch {
      // The first reason is the one to tell.
    }
    throw error;
  }
  const { id } = made;
  const its = () => community().channels.find((c) => c.id === id);
  try {
    // Its own from here on: moved out by hand, it stays closed.
    await step({ kind: "setOverwrite", channel: id, role: everyone, allow: 0, deny: view }, () => {
      const c = its();
      return c && !c.synced && closedBut(c, everyone, self) ? true : undefined;
    });
    await step({ kind: "deleteCategory", category: room }, () => (inRoom() ? undefined : true));
    const { category } = wanted;
    if (category !== null && community().categories.some((k) => k.id === category)) {
      await step({ kind: "editChannel", channel: id, category }, () => (its()?.category === category ? true : undefined));
    }
  } catch {
    return `The channel is there and private, but not yet where you wanted it. ${inRoom() ? `Delete the category “${name}”: the channel stays.` : "Its settings have the category."}`;
  }
  return null;
}
