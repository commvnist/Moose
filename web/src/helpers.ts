// Getting an account back through trusted friends (docs/adr/0014), in the
// worker: choosing them, helping one, and asking for an account on a device
// that has none. What the home keeps opens nothing without a majority of
// them; what this app must not rely on the home for, it does itself: the
// wait before a share is passed on, the word to the person, and the code.

import { helper_answer, helper_drop_digest, helper_give_back, helper_is_code, helper_pass, helper_request, helper_set, helper_tie, helper_token } from "./wasm/moose_wasm.js";
import { date, full } from "./dates";
import { majorityOf } from "./majority";
import type { FriendEntry } from "./store";

const DAY_MS = 24 * 3600 * 1000;
/// How long a friend's app waits from its own "yes", whatever the home says.
export const HELP_WAIT_MS = 7 * DAY_MS;
/// A request can be answered for 30 days.
const REQUEST_MS = 30 * DAY_MS;
const HELP_KEPT_MS = 31 * DAY_MS;
/// How far ahead of this device's clock a request may have been made. Its
/// time comes from the home, so past that this clock is behind, or the home
/// says a wrong time.
const AHEAD_MS = 10 * 60_000;
/// How many requests are looked through for the one with a code, the newest
/// first: each takes time, and the home says how many there are. An honest
/// one has no more than 55.
const LOOKED_THROUGH = 64;
/// How many parts that don't fit the code a request may be given: each of five
/// friends passes one on. With more the home makes them up, each a guess at
/// the code's word.
const MOST_FALSE = 5;
/// How soon a chat that couldn't be read is tried again, and how long before
/// the friend is asked instead.
const READ_AGAIN_MS = 10_000;
const READ_WITHIN_MS = 60_000;

/// When the friend is told by whichever device is there, if they weren't.
const TELL_AGAIN_MS = 60_000;

/// What the account's devices share of this, as the vault item `helpers`: an
/// entry stands while `addedAt` is later than `removedAt` (Unix ms).
interface Entry {
  id: string;
  addedAt: number;
  removedAt?: number;
}
/// Those chosen, in the order of their slots. The home doesn't know them.
export interface ChosenEntry extends Entry {
  id: "set";
  set: string;
  friends: { identity: string; address: string; name: string }[];
}
/// Those who said yes to a device that was given the account. They are named
/// until the person says that it was them, or chooses again.
export interface GaveEntry extends Entry {
  id: "gave";
  friends: { identity: string; name: string }[];
  /// What of it is noted here, each a set and slot.
  seen: string[];
}
/// One yes this account said to someone: `id` is "for:" and `note`, so that
/// it is another entry than any other yes. Once removed on any device it is
/// over, whatever a device that didn't know writes in it later.
export interface HelpingEntry extends Entry {
  /// Their identity key.
  friend: string;
  address: string;
  name: string;
  set: string;
  slot: number;
  request: string;
  key: string;
  /// What their code ties the request to.
  tie: string;
  /// The key every answer takes.
  answer: string;
  /// When this account said yes (Unix ms).
  yesAt: number;
  /// What the friend wrote since counts against it: since the request was
  /// made, by what its device says, but the yes at the latest; or since what
  /// this account's person knew of when they said yes all the same.
  since: number;
  /// Until when their home takes a share for it.
  endsAt: number;
  /// Their home has the yes.
  confirmed: boolean;
  /// The key of the message that tells them, and when it was sent; 0: not yet.
  note: string;
  toldAt: number;
  /// When a device of theirs wrote though they say they have none; 0: none.
  wroteAt: number;
  /// When this account's person said to go on though the friend wrote; 0:
  /// they didn't.
  sureAt: number;
  /// The other doubts they were told of and went on with. Each counts for
  /// itself alone.
  sureOf: HelpDoubt[];
}
export type HelperEntry = ChosenEntry | GaveEntry | HelpingEntry;

/// Why the person who helps is asked before anything is passed on: the friend
/// wrote meanwhile, or they couldn't be told, or whether they wrote couldn't
/// be read, or this device's lists lack something, which may be that it was
/// taken back.
export type HelpDoubt = "wrote" | "untold" | "unread" | "lists";

/// Why a friend can't be chosen, or can no longer be counted on.
export type HelperTrouble = "unverified" | "changed" | "runs" | "gone";

export interface HelpersScreen {
  /// Those who can give the account back; null where none can.
  set: {
    /// Which choice of them this is.
    of: string;
    friends: { slot: number; identity: string; name: string; address: string; trouble: HelperTrouble | null; dropsAt: number | null }[];
    needed: number;
    /// When a device had all of it dropped (Unix ms).
    dropsAt: number | null;
  } | null;
  /// Friends were chosen, and what they had opens nothing any more.
  ended: boolean;
  /// Two are enough only for who alone has access to the server, which this
  /// account's person no longer owns, as far as is known here.
  lapsed: boolean;
  /// When a new device is given the account, unless that is stopped (Unix ms).
  givesAt: number | null;
  /// The notices that say another device changed who can.
  changed: number[];
  /// Those that say friends were asked, and nobody waits any more.
  asked: number[];
  /// Those that say a new device got all it needs for the recovery key.
  handed: number[];
  /// Who said yes to that device, as far as this account knows.
  handedBy: string[];
  /// Whether two of three may be chosen.
  ownServer: boolean;
  /// `gave`: they said yes to a device that was given the account.
  candidates: { identity: string; name: string; address: string; trouble: HelperTrouble | null; gave: boolean }[];
  /// Whom this account helps, and from when.
  helping: { identity: string; name: string; givesAt: number; endsAt: number; doubt: HelpDoubt | null }[];
  /// The account came back, and its old keys aren't replaced yet.
  finishing: boolean;
}

/// What a device that asks for an account shows.
export interface Asking {
  address: string;
  code: string;
  yes: number;
  needed: number | null;
  /// Unix ms.
  readyAt: number | null;
  /// Enough friends passed on what they have: only a password is missing.
  given: boolean;
  /// What enough of them passed on didn't open the account.
  failed: boolean;
  /// How many of them sent something that doesn't fit the code.
  bad: number;
  /// Those who were told the code know this person by different keys.
  differ: boolean;
  /// It came from the server and not from friends too often: over.
  isFalse: boolean;
  ended: boolean;
  /// Why the home couldn't be asked just now: `yes` and what follows it say
  /// nothing then.
  trouble: string | null;
}

export type HelpersRequest =
  /// `recovery` empty: the one this device still has.
  | { do: "choose"; friends: string[]; recovery: string; alone: boolean }
  /// `slot` null: all of them. Without a recovery key it takes 7 days.
  /// `set`: the choice (`HelpersScreen.set.of`) the page shows them of.
  | { do: "drop"; set: string; slot: number | null; recovery: string | null }
  | { do: "undo" }
  | { do: "stop" }
  /// Somebody is about to help that friend.
  | { do: "open"; friend: string }
  /// Nobody is chosen again for now.
  | { do: "endSeen" }
  /// Whether the friend wrote since the request for their account that has
  /// `code` was made; null: that can't be read.
  | { do: "look"; friend: string; code: string }
  /// `knows`: when they had written, and this account's person helps them
  /// all the same (Unix ms).
  | { do: "yes"; friend: string; code: string; knows: number | null }
  | { do: "no"; friend: string }
  | { do: "sure"; friend: string; of: HelpDoubt }
  /// The device that was given the account is the person's.
  | { do: "gaveSeen" }
  /// On a device without an account.
  | { do: "ask"; name: string }
  | { do: "asking" }
  | { do: "forget" }
  | { do: "take"; password: string }
  /// The rest of taking an account back, where the app stopped in it.
  | { do: "finish"; password: string };

/// What the worker keeps of a request it made.
interface Request {
  name: string;
  address: string;
  token: string;
  secret: string;
  key: string;
  code: string;
  tie: string;
  asked: number;
  given?: Given;
  /// What was given and didn't open the account: not to be tried again until
  /// another friend adds theirs.
  failed?: Given;
  /// Why: how many of its parts don't fit the code, and whether the others
  /// are for different accounts.
  short?: { bad: number; differ: boolean };
  /// Every part it was given that doesn't fit the code, once.
  falseParts?: string[];
  /// When its 30 days began (Unix ms).
  madeAt: number;
  /// Whether the home took it.
  known?: true;
  ended?: true;
}
interface Given {
  set: string;
  shares: [number, string][];
  boxes: string;
}
interface Asked {
  ended: boolean;
  yes: number;
  needed: number | null;
  ready_at: number | null;
  given: Given | null;
}
interface Found {
  set: string;
  slot: number;
  answer: string;
  requests: { id: string; key: string; asked: number }[];
}
/// `GET /v1/account/helpers`
interface Held {
  set: string | null;
  needed: number;
  slots: [number, number | null][];
  drops_at: number | null;
  gives_at: number | null;
  /// Whose shares a device was given, by the set of then and slot.
  given: { set: string; slots: number[] }[];
}

/// What this needs of the worker.
export interface HelpersHost {
  /// The account's keys and address here; null where it is signed out.
  me(): { seed: string; identity: string; address: string } | null;
  list(): HelperEntry[];
  /// Makes or ends an entry, on every device.
  mark(id: string, on: boolean, fields: object): Promise<void>;
  account(method: string, path: string, body?: unknown): Promise<Response>;
  refusal(response: Response): Promise<void>;
  /// Posts to the server of `domain`; null: the one this page is of.
  post(domain: string | null, path: string, body: unknown): Promise<Response>;
  /// The recovery key's signature on `digest`, for this session.
  order(recovery: string, order: "helpers" | "drop-helpers", digest: string): string;
  /// The recovery key this device can show.
  unsaved(): string | null;
  friends(): FriendEntry[];
  trouble(friend: FriendEntry): HelperTrouble | null;
  /// Has a friend whose keys changed followed to the new ones now, where
  /// this device waits to ask their home again.
  follow(friend: string): Promise<void>;
  /// Null: not known until the server's community is here.
  ownServer(): boolean | null;
  /// Whether this device has what the account's others last said of `list`:
  /// false where that can't be asked now, null where some of it is lost.
  settled(): Promise<boolean | null>;
  /// Whether the friend wrote to this account after `since` (Unix ms); null
  /// where that can't be read now.
  wroteSince(friend: string, since: number): Promise<boolean | null>;
  /// Writes `text` to the friend, once for each `key`. Answers whether their
  /// server took it.
  write(friend: string, text: string, key: string): Promise<boolean>;
  /// The unanswered notices of that kind.
  notices(kind: "friends" | "friends-changed" | "friends-given"): number[];
  /// What time it is at the server this page is of (Unix seconds). Fails
  /// where it doesn't answer.
  homeTime(): Promise<number>;
  loadRequest(): Promise<unknown>;
  saveRequest(request: unknown): Promise<void>;
  /// Runs `change` while no other tab changes the request.
  alone<T>(change: () => Promise<T>): Promise<T>;
  nameHere(typed: string): string;
  /// Fails where the account isn't the one of `identity`.
  signIn(name: string, recovery: string, password: string, identity: string): Promise<void>;
  /// Whether `error`, of `signIn`, says that the recovery key isn't the
  /// account's.
  isOtherKey(error: unknown): boolean;
  /// Replaces the recovery key, then the account's keys. Answers the new
  /// recovery key where this device can't keep it.
  replaceKeys(password: string): Promise<string | null>;
  finishing(): boolean;
  push(): void;
  problem(message: string): Error;
}

const standing = (e: Entry) => e.addedAt > (e.removedAt ?? 0);
const FOR = "for:";
/// From when an entry's share may be passed on: the friend has the whole wait
/// from being told, unless this account's person, asked once it was over,
/// said to go on.
const givesAt = (e: HelpingEntry) => (isSure(e, "untold") ? e.yesAt : Math.max(e.yesAt, e.toldAt)) + HELP_WAIT_MS;
const isSure = (e: HelpingEntry, of: HelpDoubt) => e.sureOf.includes(of);
/// Whether a friend's home says that a request is over. A status alone
/// doesn't: a home that runs an older version for a while answers with one.
const isOver = async (response: Response) =>
  response.status === 404 && ((await response.clone().json().catch(() => null)) as { code?: unknown } | null)?.code === "NOT_FOUND";
const isSame = (one: Given, other: Given | undefined) => JSON.stringify(one) === JSON.stringify(other);
const ms = (seconds: number | null) => (seconds === null ? null : seconds * 1000);

/// What the home gave as passed on: the account's recovery key and identity
/// key, or the slots of the parts that fit the request's code.
function opened({ tie, secret, address }: Request, { set, shares, boxes }: Given): { recovery: string; identity: string } | { opened: number[]; differ: boolean } {
  try {
    return JSON.parse(helper_give_back(tie, secret, address, set, JSON.stringify(shares), boxes)) as ReturnType<typeof opened>;
  } catch {
    // Not in the form of what friends pass on.
    return { opened: [], differ: false };
  }
}

export class Helpers {
  private readonly host: HelpersHost;
  /// What the home last said; null before.
  private held: Held | null = null;
  private tending = false;
  /// The last step of an account that came back is under way.
  private replacing = false;
  /// What can't be read that says whether a share may be passed on, and since
  /// when, by the entry's id.
  private unread = new Map<string, { what: "unread" | "lists"; since: number }>();

  constructor(host: HelpersHost) {
    this.host = host;
    setInterval(() => void this.tend(), 10 * 60_000);
  }

  private chosen(): ChosenEntry | undefined {
    return this.host.list().find((e): e is ChosenEntry => e.id === "set" && standing(e));
  }

  private gave(): GaveEntry | undefined {
    return this.host.list().find((e): e is GaveEntry => e.id === "gave");
  }

  /// Keeps who said yes to a device that was given the account, as the home
  /// forgets it with the recovery key, and the lists with the next set.
  private async noteGiven() {
    if (this.host.finishing()) return;
    const before = this.gave();
    const chosen = this.host.list().find((e): e is ChosenEntry => e.id === "set");
    const seen = new Set(before?.seen);
    const friends = new Map((before && standing(before) ? before.friends : []).map((f) => [f.identity, f]));
    const known = seen.size;
    for (const { set, slots } of this.held?.given ?? []) {
      if (set !== chosen?.set) continue;
      for (const slot of slots) {
        const f = chosen.friends[slot];
        if (!f || seen.has(`${set} ${slot}`)) continue;
        seen.add(`${set} ${slot}`);
        friends.set(f.identity, { identity: f.identity, name: f.name });
      }
    }
    if (seen.size > known) await this.host.mark("gave", true, { friends: [...friends.values()], seen: [...seen] });
  }

  private async forgetGave() {
    const entry = this.gave();
    if (entry && standing(entry)) await this.host.mark("gave", false, { friends: entry.friends, seen: entry.seen });
  }

  private helping(): HelpingEntry[] {
    return this.host.list().filter((e): e is HelpingEntry => e.id.startsWith(FOR) && !e.removedAt);
  }

  private friend(identity: string): FriendEntry {
    const friend = this.host.friends().find((f) => f.identity === identity);
    if (!friend) throw this.host.problem("They aren't your friend any more.");
    return friend;
  }

  /// Another account, or none, is on this device now.
  reset() {
    this.held = null;
    this.unread.clear();
  }

  screen(): HelpersScreen {
    const { held, host } = this;
    const last = this.chosen();
    // The home may know of newer ones before the account's lists do.
    const chosen = last?.set === held?.set ? last : undefined;
    const live = !!held?.set;
    const friends = host.friends();
    const ownServer = host.ownServer();
    const slots = held?.slots ?? [];
    const noted = this.gave();
    const gave = noted && standing(noted) ? noted.friends : [];
    return {
      set: live
        ? {
            of: held.set!,
            friends: slots.map(([slot, dropsAt]) => {
              const f = chosen?.friends[slot] ?? { identity: "", name: "A friend", address: "" };
              const now = friends.find((x) => x.identity === f.identity);
              const trouble = !chosen ? null : now ? host.trouble(now) : "gone";
              return { ...f, slot, name: now?.name ?? f.name, trouble, dropsAt: ms(dropsAt) };
            }),
            needed: held.needed,
            dropsAt: ms(held.drops_at),
          }
        : null,
      // Not before the home said so.
      ended: !!held && !live && !!last,
      lapsed: live && (chosen ? majorityOf(chosen.friends.length) : held.needed) === 2 && ownServer === false,
      givesAt: ms(held?.gives_at ?? null),
      changed: host.notices("friends-changed"),
      // Not of this device itself, which was given the account just now.
      handed: host.finishing() ? [] : host.notices("friends-given"),
      handedBy: gave.map((g) => friends.find((f) => f.identity === g.identity)?.name ?? g.name),
      asked: held?.gives_at === null ? host.notices("friends") : [],
      ownServer: ownServer === true,
      candidates: friends.map((f) => ({ identity: f.identity, name: f.name, address: f.address, trouble: host.trouble(f), gave: gave.some((g) => g.identity === f.identity) })),
      // Of two devices that each said yes without the other's, the last.
      helping: this.helping().filter((e) => this.entryFor(e.friend) === e).map((e) => ({
        identity: e.friend,
        name: e.name,
        givesAt: givesAt(e),
        endsAt: e.endsAt,
        doubt: this.doubt(e),
      })),
      finishing: host.finishing() && !this.replacing,
    };
  }

  /// Reads what the home has: at each sign-in, and when it says that
  /// something of the account's changed. One from before 0.16 has none.
  async read() {
    if (!this.host.me()) return;
    // What a device without an account had asked for is had, also where the
    // app ended before it could forget that.
    if (await this.asked()) await this.forget();
    try {
      const response = await this.host.account("GET", "/v1/account/helpers");
      if (!response.ok) return;
      this.held = (await response.json()) as Held;
      await this.noteGiven();
      this.host.push();
    } catch (error) {
      console.warn("moose: who can give the account back wasn't read:", error);
    }
    void this.tend();
  }

  async handle(request: HelpersRequest): Promise<unknown> {
    switch (request.do) {
      case "choose":
        return this.choose(request.friends, request.recovery, request.alone);
      case "drop":
        return this.drop(request.set, request.slot, request.recovery);
      case "undo":
      case "stop":
        await this.host.refusal(await this.host.account("POST", `/v1/account/helpers/${request.do}`));
        return this.read();
      case "endSeen":
        return this.host.mark("set", false, {});
      case "open":
        return this.host.follow(request.friend);
      case "look": {
        const { asked, identity } = await this.find(request.friend, request.code);
        const at = Date.now();
        return { wrote: await this.host.wroteSince(identity, asked), at };
      }
      case "yes":
        return this.yes(request.friend, request.code, request.knows);
      case "no":
        return this.no(request.friend);
      case "sure": {
        const entry = this.entryFor(request.friend);
        // Only a message that was read is answered for by when it came.
        if (entry) await this.note(entry.id, request.of === "wrote" ? { sureAt: Date.now() } : { sureOf: [...entry.sureOf, request.of] });
        return this.tend();
      }
      case "gaveSeen":
        await this.forgetGave();
        return this.host.push();
      case "ask":
        return this.ask(request.name);
      case "asking":
        return this.asking();
      case "forget":
        return this.forget();
      case "take":
        return this.whileReplacing(() => this.take(request.password));
      case "finish":
        return this.whileReplacing(() => this.replaceKeys(request.password));
    }
  }

  private async replaceKeys(password: string): Promise<string | null> {
    const left = await this.host.replaceKeys(password);
    await this.forgetGave();
    return left;
  }

  /// Runs `work`, during which nobody is asked to finish what goes on already.
  private async whileReplacing<T>(work: () => Promise<T>): Promise<T> {
    if (this.replacing) throw this.host.problem("That's under way. Wait a moment.");
    this.replacing = true;
    try {
      return await work();
    } finally {
      this.replacing = false;
      this.host.push();
    }
  }

  // -- The account's own person ------------------------------------------------

  private async choose(identities: string[], typed: string, alone: boolean) {
    const { host } = this;
    const me = host.me();
    if (!me) throw host.problem("Sign in again on this device first.");
    const friends = identities.map((identity) => this.friend(identity));
    if (friends.some((f) => host.trouble(f))) throw host.problem("Choose only friends you verified, and nobody who runs your server.");
    if (friends.length < 3 || friends.length > 5) throw host.problem("Choose 3 to 5 friends.");
    if (host.ownServer() === null) throw host.problem("Who runs your server isn't known yet. Wait until its community has opened, then try again.");
    if (friends.length === 3 && !(alone && host.ownServer())) throw host.problem("Choose at least 4 friends.");
    const recovery = typed.trim() || host.unsaved();
    if (!recovery) throw host.problem("Enter your recovery key.");
    let made: { set: string; digest: string; slots: unknown[]; boxes: string };
    let order: string;
    try {
      made = JSON.parse(helper_set(me.seed, me.address, JSON.stringify(identities), recovery)) as typeof made;
      order = host.order(recovery, "helpers", made.digest);
    } catch (error) {
      throw host.problem((error as Error).message);
    }
    const { digest: _, ...set } = made;
    const response = await host.account("PUT", "/v1/account/helpers", { ...set, order });
    if (response.status === 404 || response.status === 405) throw host.problem("Your server can't do this yet. Whoever runs it needs to update it.");
    await host.refusal(response);
    await host.mark("set", true, {
      set: made.set,
      friends: friends.map(({ identity, address, name }) => ({ identity, address, name })),
    });
    await this.forgetGave();
    await this.read();
  }

  private async drop(set: string, slot: number | null, recovery: string | null) {
    const { host, held } = this;
    if (!held?.set) return this.read();
    // Another device chose anew: that place is somebody else's now.
    if (held.set !== set) throw host.problem("The friends who can help were just chosen anew. Close this and look again.");
    let order: string | undefined;
    if (recovery !== null) {
      const key = recovery.trim() || host.unsaved();
      if (!key) throw host.problem("Enter your recovery key.");
      try {
        order = host.order(key, "drop-helpers", helper_drop_digest(held.set, slot ?? undefined));
      } catch (error) {
        throw host.problem((error as Error).message);
      }
    }
    await host.refusal(await host.account("POST", "/v1/account/helpers/drop", { set: held.set, slot, order }));
    await this.read();
    // Dropped by the person themself, it isn't told of as ended.
    if (!this.held?.set) await host.mark("set", false, {});
  }

  // -- Someone who helps a friend ------------------------------------------------

  private entry(id: string) {
    return this.helping().find((e) => e.id === id);
  }

  private entryFor(friend: string) {
    return this.helping().findLast((e) => e.friend === friend);
  }

  /// Takes back what was said of that friend, on every device.
  private async end(friend: string) {
    for (const e of this.helping()) if (e.friend === friend) await this.host.mark(e.id, false, {});
  }

  private async post(address: string, what: string, body: object): Promise<Response> {
    const at = address.lastIndexOf("@");
    return this.host.post(address.slice(at + 1), `/v1/helpers/${what}`, { name: address.slice(0, at), ...body });
  }

  /// The request that has the code `typed`, at the friend's home, and the key
  /// they have by now. `asked`: when it was made (Unix ms), by its device's
  /// word, which the code covers. Whoever holds the device may lie, so it is
  /// never later than now by this device's own clock.
  private async find(friend: string, typed: string) {
    const { host } = this;
    const me = host.me();
    if (!me) throw host.problem("Sign in again on this device first.");
    const { address, name } = this.friend(friend);
    if (!helper_is_code(typed)) throw host.problem("That isn't the whole code: it has 6 groups of 4 letters and digits.");
    const lookFor = async (identity: string) => {
      const response = await this.post(address, "look", { token: helper_token(me.seed, identity, address) });
      if (response.status === 404 || response.status === 405) throw host.problem(`${name}'s server can't do this yet.`);
      await host.refusal(response);
      return ((await response.json()) as { found: Found | null }).found;
    };
    let identity = friend;
    let found = await lookFor(identity);
    if (!found) {
      // Chosen with keys they have since, maybe.
      await host.follow(friend);
      identity = host.friends().find((f) => f.address === address)?.identity ?? friend;
      if (identity !== friend) found = await lookFor(identity);
    }
    if (!found) throw host.problem(`${name} didn't choose you for this, or it was taken back since. If you were chosen just now, try again in a few minutes.`);
    let tie: string | undefined;
    let open: Found["requests"][number] | undefined;
    const requests = [...found.requests].sort((a, b) => b.asked - a.asked);
    for (const r of requests.slice(0, LOOKED_THROUGH)) {
      tie = helper_tie(typed, address, r.id, r.key, r.asked);
      if (tie) open = r;
      if (open) break;
      // It is slow on purpose: others have their turn in between.
      await new Promise((done) => setTimeout(done));
    }
    if (!open || !tie) {
      throw host.problem(
        requests.length > LOOKED_THROUGH
          ? `So many devices ask for ${name}'s account that the app didn't look at all of them. Someone may be doing that on purpose. Ask ${name} to press “Stop asking”, start again and read you the new code.`
          : `No device asks with that code. Ask ${name} to open the page that shows it, and to read it to you again. If it still doesn't fit then, someone may be in between: stop here.`,
      );
    }
    const now = Date.now();
    const says = `This device says it is ${full(Math.floor(now / 1000))}.`;
    if (open.asked * 1000 > now + AHEAD_MS) {
      throw host.problem(`${name}'s device began to ask on ${full(open.asked)}, which is still to come here. ${says} If that is wrong, set its clock and try again. If it is right, stop here.`);
    }
    const asked = Math.min(open.asked * 1000, now);
    const endsAt = asked + REQUEST_MS;
    if (now + HELP_WAIT_MS >= endsAt) {
      throw host.problem(
        `This code is too old: it ends on ${date(Math.floor(endsAt / 1000))}, before your 7 days would be over. ${says} If that is wrong, set its clock and try again. Else ask ${name} to press “Stop asking”, start again and read you the new code.`,
      );
    }
    return { me, identity, address, name, found, open, tie, asked, endsAt };
  }

  private async yes(friend: string, typed: string, knows: number | null) {
    const { host } = this;
    const { me, identity, address, name, found, open, tie, asked, endsAt } = await this.find(friend, typed);
    let answer: string;
    try {
      answer = helper_answer(me.seed, address, found.set, found.slot, found.answer);
    } catch {
      throw host.problem(`What ${name}'s server gave doesn't open. Tell ${name} that.`);
    }
    // Before the home hears of it, so the wait begins with what is kept.
    const note = crypto.randomUUID();
    const id = FOR + note;
    const entry = { friend: identity, address, name, set: found.set, slot: found.slot, request: open.id, key: open.key, tie, answer };
    const yesAt = Date.now();
    await this.end(identity);
    await host.mark(id, true, { ...entry, yesAt, since: Math.min(yesAt, Math.max(asked, knows ?? 0)), endsAt, confirmed: false, note, toldAt: 0, wroteAt: 0, sureAt: 0, sureOf: [] });
    await this.confirm(id, true);
    await this.tell(id);
    host.push();
    const kept = this.entry(id);
    return { givesAt: kept ? givesAt(kept) : null, told: !!kept?.toldAt };
  }

  /// Has the friend's home hear of a yes it may not have. Only its word that
  /// the request is over takes the yes back: an answer lost on the way may
  /// have been one that everybody else goes by, and a home may run an older
  /// version for a while. A yes said just now (`asked`) ends with any other
  /// refusal too, of which its person is told.
  private async confirm(id: string, asked = false) {
    const entry = this.entry(id);
    if (!entry || entry.confirmed) return;
    const { address, request, answer } = entry;
    const response = await this.post(address, "yes", { request, answer }).catch(() => null);
    if (response?.ok) return this.note(id, { confirmed: true });
    if (!response || (!(await isOver(response)) && (!asked || response.status >= 500 || [404, 405, 408, 429].includes(response.status)))) return;
    await this.host.mark(id, false, {});
    if (asked) await this.host.refusal(response);
  }

  /// Tells the friend, who may have a device after all, in the chat of the two.
  private async tell(id: string) {
    const entry = this.entry(id);
    if (!entry || entry.toldAt) return;
    const text = "Someone who says they're you asked me for help to get your account back. If that isn't you, call me.";
    if (await this.host.write(entry.friend, text, entry.note)) await this.note(id, { toldAt: Date.now() });
  }

  /// Changes the entry as it is by now, unless it ended meanwhile.
  private async note(id: string, fields: Partial<HelpingEntry>) {
    const entry = this.entry(id);
    if (entry) await this.host.mark(id, true, { ...entry, ...fields });
  }

  private async no(identity: string) {
    const entry = this.entryFor(identity);
    if (!entry) return;
    // It is passed on by nobody from here on, whether or not the home hears.
    await this.end(identity);
    this.host.push();
    const response = await this.post(entry.address, "no", { request: entry.request, answer: entry.answer });
    if (response.status !== 404 && response.status !== 405) await this.host.refusal(response);
  }

  /// `sender` (an identity key) wrote: who has a device isn't locked out.
  wrote(sender: string, at: number) {
    const entry = this.entryFor(sender);
    const when = Math.min(at, Date.now());
    if (!entry || when <= Math.max(entry.wroteAt, entry.sureAt) || when <= entry.since) return;
    void this.note(entry.id, { wroteAt: when }).then(() => this.host.push());
  }

  /// What the person has to say first, of an entry; null: nothing.
  private doubt(e: HelpingEntry): HelpDoubt | null {
    if (e.wroteAt > e.sureAt) return "wrote";
    if (Date.now() < e.yesAt + HELP_WAIT_MS) return null;
    if (!e.toldAt && !isSure(e, "untold")) return "untold";
    const unread = this.unread.get(e.id);
    return unread && !isSure(e, unread.what) && Date.now() - unread.since >= READ_WITHIN_MS ? unread.what : null;
  }

  /// Passes on what this account has for those it said yes to, once it is
  /// time here and at their home.
  async tend() {
    if (this.tending || !this.host.me()) return;
    this.tending = true;
    try {
      for (const { id, yesAt } of this.helping()) {
        if (Date.now() - yesAt > HELP_KEPT_MS) await this.host.mark(id, false, {});
        else await this.goOn(id).catch((e: unknown) => console.warn("moose: a share wasn't passed on:", e));
      }
    } finally {
      this.tending = false;
      this.host.push();
    }
  }

  private async goOn(id: string) {
    const entry = this.entry(id);
    if (!entry) return;
    // Whoever said yes just now is telling them already, maybe on another
    // device.
    const tells = !entry.toldAt && Date.now() - entry.yesAt >= TELL_AGAIN_MS;
    if (entry.confirmed && !tells && Date.now() < givesAt(entry)) return;
    // Taken back on another device while this one was away: that is read
    // before anything is said or passed on.
    const settled = await this.host.settled();
    if (settled === false) return;
    await this.confirm(id);
    if (tells) await this.tell(id);
    const due = () => {
      const entry = this.entry(id);
      return entry && Date.now() >= givesAt(entry) && !(entry.wroteAt > entry.sureAt) && (entry.toldAt || isSure(entry, "untold")) ? entry : null;
    };
    const first = due();
    if (!first) return;
    if (settled === null && !isSure(first, "lists")) return this.cannotRead(id, "lists");
    const wrote = await this.host.wroteSince(first.friend, Math.max(first.since, first.sureAt));
    if (wrote) return this.note(id, { wroteAt: Math.max(Date.now(), first.sureAt + 1) });
    if (wrote === null && !isSure(first, "unread")) return this.cannotRead(id, "unread");
    this.unread.delete(id);
    const now = due();
    if (now) await this.pass(now, due);
  }

  /// Tries again soon, as a server may only be slow, and then has the person
  /// asked (`doubt`).
  private cannotRead(id: string, what: "unread" | "lists") {
    if (this.unread.get(id)?.what !== what) this.unread.set(id, { what, since: Date.now() });
    setTimeout(() => void this.tend(), READ_AGAIN_MS);
  }

  private async pass(entry: HelpingEntry, due: () => HelpingEntry | null) {
    const me = this.host.me();
    if (!me) return;
    const { id, request, answer, tie, key } = entry;
    const given = await this.post(entry.address, "share", { request, answer });
    // Stopped, or over.
    if (await isOver(given)) return this.host.mark(id, false, {});
    if (!given.ok) return;
    const { share } = (await given.json()) as { share: string };
    const sealed = helper_pass(me.seed, entry.friend, entry.address, entry.set, entry.slot, share, tie, key);
    // Taken back, or a message came, while this waited.
    if (due()?.request !== request) return;
    const passed = await this.post(entry.address, "pass", { request, answer, sealed });
    if (passed.ok || (await isOver(passed))) await this.host.mark(id, false, {});
  }

  // -- A device that asks ---------------------------------------------------------

  /// As it is kept by now: another tab may have changed or stopped it.
  private async asked(): Promise<Request | null> {
    return ((await this.host.loadRequest()) as Request | null) ?? null;
  }

  private async forget() {
    await this.host.alone(() => this.host.saveRequest(null));
  }

  private async ask(typed: string): Promise<Asking | null> {
    // Friends may have said yes to this one: another would start over.
    if (await this.asked()) return this.asking();
    const name = this.host.nameHere(typed);
    const address = `${name}@${location.hostname}`;
    // By the home's clock, as it takes none made before one that was stopped,
    // none too old and none from the future: this device's may be wrong.
    const asked = await this.host.homeTime();
    const made = JSON.parse(helper_request(address, asked)) as Pick<Request, "token" | "secret" | "key" | "code" | "tie">;
    // This device's clock may be behind, and be set right before the 30 days
    // are over.
    const request: Request = { name, address, ...made, asked, madeAt: Math.max(Date.now(), asked * 1000) };
    await this.host.alone(async () => {
      if (!(await this.asked())) await this.host.saveRequest(request);
    });
    const asking = await this.asking();
    if (!asking || asking.trouble === null) return asking;
    // One the home never took is none, unless another tab made it or was
    // answered: its code may have been read to friends.
    const none = await this.host.alone(async () => {
      const now = await this.asked();
      if (now?.token !== request.token || now.known) return false;
      await this.host.saveRequest(null);
      return true;
    });
    if (!none) return asking;
    throw this.host.problem(asking.trouble);
  }

  /// What came of this device's request, put again where the home had to
  /// forget it; null where it has made none. It stands though the home
  /// doesn't answer (`trouble`).
  private async asking(): Promise<Asking | null> {
    let request = await this.asked();
    if (!request) return null;
    const { address, code, name, token, key, asked } = request;
    const isFalse = (r: Request) => (r.falseParts?.length ?? 0) > MOST_FALSE;
    // The home may not say that it is over.
    const isOver = (r: Request) => !r.given && (!!r.ended || isFalse(r) || Date.now() > r.madeAt + REQUEST_MS);
    let said: Asked = { ended: isOver(request), yes: 0, needed: null, ready_at: null, given: null };
    let trouble: string | null = null;
    if (!request.given && !said.ended) {
      try {
        const response = await this.host.post(null, "/v1/helpers/ask", { name, token, key, asked });
        if (response.status === 404 || response.status === 405) throw this.host.problem("This server can't do this yet. Whoever runs it needs to update it.");
        await this.host.refusal(response);
        said = (await response.json()) as Asked;
      } catch (error) {
        trouble = (error as Error).message;
      }
      // Every tab counts the parts that don't fit together with the others:
      // each would give the home as many guesses again.
      const now = await this.host.alone(async () => {
        const now = await this.asked();
        if (now?.token !== token) return now;
        if (trouble === null && !now.known) await this.host.saveRequest(Object.assign(now, { known: true }));
        await this.heard(now, said, isOver);
        return now;
      });
      if (now?.token !== token) return this.asking();
      request = now;
      said.ended = isOver(request);
    }
    const { bad, differ } = request.short ?? { bad: 0, differ: false };
    return { address, code, yes: said.yes, needed: said.needed, readyAt: ms(said.ready_at), given: !!request.given, failed: !!request.failed, bad, differ, isFalse: isFalse(request), ended: said.ended, trouble };
  }

  /// Notes in `request` what the home said of it.
  private async heard(request: Request, { ended, given }: Asked, isOver: (r: Request) => boolean) {
    if (request.given || isOver(request)) return;
    if (ended) request.ended = true;
    else if (given && !isSame(given, request.failed)) {
      // Looked at before the person is asked for anything.
      const back = opened(request, given);
      if ("recovery" in back) request.given = given;
      else {
        request.failed = given;
        const bad = given.shares.filter(([slot]) => !back.opened.includes(slot));
        request.short = { bad: bad.length, differ: back.differ };
        request.falseParts = [...new Set([...(request.falseParts ?? []), ...bad.map(String)])];
      }
    } else return;
    await this.host.saveRequest(request);
  }

  /// Signs in and replaces the keys, as one: from the sign-in on, the account
  /// counts as unfinished. Answers whether all of it is done, or that what the
  /// friends passed on isn't the account's (`failed`); what is left goes on in
  /// the app.
  private async take(password: string): Promise<{ done: boolean; left: string | null; failed?: true }> {
    const { host } = this;
    const request = await this.asked();
    if (!request?.given) throw host.problem("Your friends haven't given enough yet.");
    const { name, given } = request;
    const back = opened(request, given);
    if (!("recovery" in back)) throw host.problem("Your friends haven't given enough yet.");
    try {
      await host.signIn(name, back.recovery, password, back.identity);
    } catch (error) {
      if (!host.isOtherKey(error)) throw error;
      // Replaced since, or never the account's: the home is asked again, so
      // that another friend can help.
      await host.alone(async () => {
        const now = await this.asked();
        if (now?.token !== request.token) return;
        now.failed = given;
        delete now.short;
        delete now.given;
        await host.saveRequest(now);
      });
      return { done: false, left: null, failed: true };
    }
    await this.forget();
    try {
      return { done: true, left: await this.replaceKeys(password) };
    } catch (error) {
      console.error("moose: the old keys of an account that came back aren't replaced yet:", error);
      return { done: false, left: null };
    }
  }
}
