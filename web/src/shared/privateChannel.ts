// Creating a channel that is closed from its first entry in the log on: a
// private one to who sees it, a library to who publishes in it.
//
// A channel's own permissions can only be set once it is there, and until
// then everyone could read and write in it. One made in a category starts
// with the category's. So it is made in a category closed beforehand, which
// is taken away again, once the channel has those permissions as its own. Whatever stops this halfway, a server that takes no more
// changes too, there is no channel yet or a closed one.

import { P } from "./permissions";
import type { Action, Category, Channel, Overwrite } from "./protocol";
import type { Hands } from "./removal";

export interface NewChannel {
  name: string;
  voice: boolean;
  forum: boolean;
  category: number | null;
  /// Set for a library: the roles that publish there, and whether only they,
  /// its maker, the owner and administrators see it.
  library?: { publishers: number[]; private: boolean };
}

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

/// What the channel `wanted` is to have of its own, `category` being what it
/// is made in: @everyone's last. `self`: whom a private one also lets in.
function overwritesOf({ library }: NewChannel, category: Pick<Category, "overwrites"> | undefined, everyone: number, self: string | null): Overwrite[] {
  const own = new Map<string, Overwrite>();
  /// Adds `allow` and `deny` to what `who` has, and takes `drop` from what
  /// they are allowed.
  const put = (who: Pick<Overwrite, "role" | "member">, allow: bigint, deny: bigint, drop = 0n) => {
    const key = who.role !== undefined ? `r${who.role}` : `m${who.member}`;
    const had = own.get(key);
    own.set(key, {
      ...who,
      allow: Number((BigInt(had?.allow ?? 0) & ~(deny | drop)) | allow),
      deny: Number((BigInt(had?.deny ?? 0) & ~allow) | deny),
    });
  };
  const view = !library || library.private ? P.viewChannel : 0n;
  if (library) {
    // Its category's go on in it; only the roles picked publish.
    for (const o of category?.overwrites ?? []) put(o.role !== undefined ? { role: o.role } : { member: o.member }, BigInt(o.allow) & ~P.sendMessages, BigInt(o.deny));
    for (const role of library.publishers) put({ role }, P.sendMessages | P.attachFiles | view, 0n);
  }
  if (self && view) put({ member: self }, view, 0n);
  put({ role: everyone }, 0n, view | (library ? P.sendMessages : 0n));
  return [...own.values()].sort((a, b) => Number(a.role === everyone) - Number(b.role === everyone));
}

/// Whether `has` holds `wanted` as it is.
const holds = ({ overwrites }: Pick<Category, "overwrites">, wanted: Overwrite) =>
  overwrites.some((o) => (o.role ?? null) === (wanted.role ?? null) && (o.member ?? null) === (wanted.member ?? null) && o.allow === wanted.allow && o.deny === wanted.deny);

/// Makes the channel `wanted`: a private one, which only this member, the
/// owner and administrators see, or a library, which only the roles picked
/// publish in. Throws why it wasn't made; answers what is left to do by hand
/// where it was, or null.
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
  const { library, voice, forum, category } = wanted;
  const own = overwritesOf(wanted, community().categories.find((k) => k.id === category), everyone, self);
  const hidden = !library || library.private;
  const [what, how] = hidden ? ["channel", "private"] : ["library", "closed to publishing"];

  /// Has `action` answered for: what `done` finds then, or it throws.
  const step = async <T>(action: Action, done: () => T | undefined): Promise<T> => {
    hands.act(action);
    const { refused, waiting } = await hands.settled();
    const found = done();
    if (found === undefined) {
      const unanswered = `The server hasn't answered, so the ${what} may not be there yet. Look again once you're connected.`;
      throw new Error(refused ?? (waiting ? unanswered : `The ${what} couldn't be made ${how}, so it wasn't made. Try again.`));
    }
    return found;
  };

  // Whoever manages channels sees the category for a moment, and the log
  // keeps its name, so it says nothing of the channel. Its end tells it from
  // one somebody else makes at the same time.
  const name = `New ${hidden ? "private " : ""}channel ${crypto.randomUUID().slice(0, 4)}`;
  const room = await step({ kind: "createCategory", name }, () => community().categories.find((k) => k.name === name)?.id);
  const inRoom = () => community().categories.find((k) => k.id === room);
  let made: Channel | undefined;
  try {
    for (const o of own) {
      await step({ kind: "setOverwrite", category: room, ...o }, () => {
        const k = inRoom();
        return k && holds(k, o) ? true : undefined;
      });
    }
    const make: Action = { kind: "createChannel", name: wanted.name, voice, forum, ...(library ? { library: true } : {}), category: room };
    made = await step(make, () => community().channels.find((c) => c.category === room));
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
    await step({ kind: "setOverwrite", channel: id, ...own.at(-1)! }, () => {
      const c = its();
      return c && !c.synced && own.every((o) => holds(c, o)) ? true : undefined;
    });
    await step({ kind: "deleteCategory", category: room }, () => (inRoom() ? undefined : true));
    if (category !== null && community().categories.some((k) => k.id === category)) {
      await step({ kind: "editChannel", channel: id, category }, () => (its()?.category === category ? true : undefined));
    }
  } catch {
    return `The ${what} is there and ${how}, but not yet where you wanted it. ${inRoom() ? `Delete the category “${name}”: the ${what} stays.` : "Its settings have the category."}`;
  }
  return null;
}
