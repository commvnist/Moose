// Getting an account back through trusted friends (docs/adr/0014), in the
// worker: choosing them, helping one, and asking for an account on a device
// that has none. What the home keeps opens nothing without a majority of
// them; what this app must not rely on the home for, it does itself: the
// wait before a share is passed on, the word to the person, and the code.

import { helper_answer, helper_drop_digest, helper_give_back, helper_is_code, helper_pass, helper_request, helper_set, helper_token } from "./wasm/moose_wasm.js";
import type { FriendEntry } from "./store";

const DAY_MS = 24 * 3600 * 1000;
/// How long a friend's app waits from its own "yes", whatever the home says.
export const HELP_WAIT_MS = 7 * DAY_MS;
/// A request can be answered for 30 days.
const HELP_KEPT_MS = 31 * DAY_MS;

export const enough = (friends: number) => Math.floor(friends / 2) + 1;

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
/// Someone this account says yes to: `id` is "for:" and their identity key.
export interface HelpingEntry extends Entry {
  address: string;
  name: string;
  set: string;
  slot: number;
  request: string;
  key: string;
  /// The key every answer takes.
  answer: string;
  /// When this account said yes (Unix ms).
  yesAt: number;
  /// When a device of theirs wrote though they say they have none; 0: none.
  wroteAt: number;
  /// The person said to go on all the same.
  sure: boolean;
}
export type HelperEntry = ChosenEntry | HelpingEntry;

/// Why a friend can't be chosen, or can no longer be counted on.
export type HelperTrouble = "unverified" | "changed" | "runs" | "gone";

export interface HelpersScreen {
  /// Those who can give the account back; null where none can.
  set: {
    friends: { identity: string; name: string; address: string; trouble: HelperTrouble | null; dropsAt: number | null }[];
    needed: number;
    /// When a device had all of it dropped (Unix ms).
    dropsAt: number | null;
  } | null;
  /// Friends were chosen, and what they had opens nothing any more.
  ended: boolean;
  /// Two are enough only for who alone has access to the server, which this
  /// account's person no longer owns.
  lapsed: boolean;
  /// When a new device is given the account, unless that is stopped (Unix ms).
  givesAt: number | null;
  /// The notices that say another device changed who can.
  changed: number[];
  /// Those that say friends were asked, and nobody waits any more.
  asked: number[];
  /// Whether two of three may be chosen.
  ownServer: boolean;
  candidates: { identity: string; name: string; address: string; trouble: HelperTrouble | null }[];
  /// Whom this account helps: from when, and whether they wrote meanwhile.
  helping: { identity: string; name: string; givesAt: number; wrote: boolean }[];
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
  ended: boolean;
}

export type HelpersRequest =
  /// `recovery` empty: the one this device still has.
  | { do: "choose"; friends: string[]; recovery: string; alone: boolean }
  /// `slot` null: all of them. Without a recovery key it takes 7 days.
  | { do: "drop"; slot: number | null; recovery: string | null }
  | { do: "undo" }
  | { do: "stop" }
  /// Nobody is chosen again for now.
  | { do: "endSeen" }
  /// Whether `code` is of a request for the friend's account.
  | { do: "look"; friend: string; code: string }
  | { do: "yes"; friend: string; code: string }
  | { do: "no"; friend: string }
  | { do: "sure"; friend: string }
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
  asked: number;
  given?: Given;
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
  ownServer(): boolean;
  /// Whether the friend wrote to this account after `since` (Unix ms).
  wroteSince(friend: FriendEntry, since: number): Promise<boolean>;
  /// Writes `text` to the friend; false where the two have no conversation.
  write(friend: FriendEntry, text: string): Promise<boolean>;
  /// The unanswered notices of that kind.
  notices(kind: "friends" | "friends-changed"): number[];
  loadRequest(): Promise<unknown>;
  saveRequest(request: unknown): Promise<void>;
  nameHere(typed: string): string;
  signIn(name: string, recovery: string, password: string): Promise<void>;
  /// Replaces the recovery key, then the account's keys. Answers the new
  /// recovery key where this device can't keep it.
  replaceKeys(password: string): Promise<string | null>;
  finishing(): boolean;
  push(): void;
  problem(message: string): Error;
}

const standing = (e: Entry) => e.addedAt > (e.removedAt ?? 0);
const FOR = "for:";
const ms = (seconds: number | null) => (seconds === null ? null : seconds * 1000);

export class Helpers {
  private readonly host: HelpersHost;
  /// What the home last said; null before.
  private held: Held | null = null;
  private request: Request | null | undefined;
  private tending = false;
  /// The last step of an account that came back is under way.
  private replacing = false;

  constructor(host: HelpersHost) {
    this.host = host;
    setInterval(() => void this.tend(), 10 * 60_000);
  }

  private chosen(): ChosenEntry | undefined {
    return this.host.list().find((e): e is ChosenEntry => e.id === "set" && standing(e));
  }

  private helping(): HelpingEntry[] {
    return this.host.list().filter((e): e is HelpingEntry => e.id.startsWith(FOR) && standing(e));
  }

  private friend(identity: string): FriendEntry {
    const friend = this.host.friends().find((f) => f.identity === identity);
    if (!friend) throw this.host.problem("They aren't your friend any more.");
    return friend;
  }

  /// Another account, or none, is on this device now.
  reset() {
    this.held = null;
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
    return {
      set: live
        ? {
            friends: slots.map(([slot, dropsAt]) => {
              const f = chosen?.friends[slot] ?? { identity: "", name: "A friend", address: "" };
              const now = friends.find((x) => x.identity === f.identity);
              const trouble = !chosen ? null : now ? host.trouble(now) : "gone";
              return { ...f, name: now?.name ?? f.name, trouble, dropsAt: ms(dropsAt) };
            }),
            needed: held.needed,
            dropsAt: ms(held.drops_at),
          }
        : null,
      // Not before the home said so.
      ended: !!held && !live && !!last,
      lapsed: live && (chosen ? enough(chosen.friends.length) : held.needed) === 2 && !ownServer,
      givesAt: ms(held?.gives_at ?? null),
      changed: host.notices("friends-changed"),
      asked: held?.gives_at === null ? host.notices("friends") : [],
      ownServer,
      candidates: friends.map((f) => ({ identity: f.identity, name: f.name, address: f.address, trouble: host.trouble(f) })),
      helping: this.helping().map((e) => ({
        identity: e.id.slice(FOR.length),
        name: e.name,
        givesAt: e.yesAt + HELP_WAIT_MS,
        wrote: !!e.wroteAt && !e.sure,
      })),
      finishing: host.finishing() && !this.replacing,
    };
  }

  /// Reads what the home has: at each sign-in, and when it says that
  /// something of the account's changed. One from before 0.16 has none.
  async read() {
    if (!this.host.me()) return;
    // What a device without an account had asked for is had.
    if (this.request) await this.forget();
    try {
      const response = await this.host.account("GET", "/v1/account/helpers");
      if (!response.ok) return;
      this.held = (await response.json()) as Held;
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
        return this.drop(request.slot, request.recovery);
      case "undo":
      case "stop":
        await this.host.refusal(await this.host.account("POST", `/v1/account/helpers/${request.do}`));
        return this.read();
      case "endSeen":
        return this.host.mark("set", false, {});
      case "look": {
        const { open } = await this.find(request.friend, request.code);
        return { wrote: await this.host.wroteSince(this.friend(request.friend), open.asked * 1000) };
      }
      case "yes":
        return this.yes(request.friend, request.code);
      case "no":
        return this.no(request.friend);
      case "sure": {
        const entry = this.entryFor(request.friend);
        if (entry) await this.host.mark(entry.id, true, { ...entry, sure: true });
        return this.tend();
      }
      case "ask":
        return this.ask(request.name);
      case "asking":
        return this.asking();
      case "forget":
        return this.forget();
      case "take":
        return this.take(request.password);
      case "finish":
        return this.replaceKeys(request.password);
    }
  }

  private async replaceKeys(password: string): Promise<string | null> {
    if (this.replacing) throw this.host.problem("That's under way. Wait a moment.");
    this.replacing = true;
    try {
      return await this.host.replaceKeys(password);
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
    await this.read();
  }

  private async drop(slot: number | null, recovery: string | null) {
    const { host, held } = this;
    if (!held?.set) return this.read();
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

  private entryFor(friend: string) {
    return this.helping().find((e) => e.id === FOR + friend);
  }

  private async post(address: string, what: string, body: object): Promise<Response> {
    const at = address.lastIndexOf("@");
    return this.host.post(address.slice(at + 1), `/v1/helpers/${what}`, { name: address.slice(0, at), ...body });
  }

  /// The request that has the code `typed`, at the friend's home.
  private async find(identity: string, typed: string) {
    const { host } = this;
    const me = host.me();
    if (!me) throw host.problem("Sign in again on this device first.");
    const { address, name } = this.friend(identity);
    const response = await this.post(address, "look", { token: helper_token(me.seed, identity, address) });
    if (response.status === 404 || response.status === 405) throw host.problem(`${name}'s server can't do this yet.`);
    await host.refusal(response);
    const { found } = (await response.json()) as { found: Found | null };
    if (!found) throw host.problem(`${name} didn't choose you for this, or it was taken back since.`);
    const open = found.requests.find((r) => helper_is_code(typed, address, r.id, r.key));
    if (!open) throw host.problem("No device asks with that code. Have it read to you again. If it still doesn't fit, someone may be in between: stop here.");
    return { me, address, name, found, open };
  }

  private async yes(identity: string, typed: string) {
    const { host } = this;
    const { me, address, name, found, open } = await this.find(identity, typed);
    let answer: string;
    try {
      answer = helper_answer(me.seed, address, found.set, found.slot, found.answer);
    } catch {
      throw host.problem(`What ${name}'s server gave doesn't open. Tell ${name} that.`);
    }
    // Before the home hears of it, so the wait begins with what is kept.
    const entry = { address, name, set: found.set, slot: found.slot, request: open.id, key: open.key, answer, yesAt: Date.now(), wroteAt: 0, sure: false };
    await host.mark(FOR + identity, true, entry);
    const response = await this.post(address, "yes", { request: open.id, answer });
    if (!response.ok) {
      await host.mark(FOR + identity, false, {});
      await host.refusal(response);
    }
    const told = await host.write(
      this.friend(identity),
      "Someone who says they're you asked me for help to get your account back. If that isn't you, call me.",
    );
    host.push();
    return { givesAt: entry.yesAt + HELP_WAIT_MS, told };
  }

  private async no(identity: string) {
    const entry = this.entryFor(identity);
    if (!entry) return;
    // It is passed on by nobody from here on, whether or not the home hears.
    await this.host.mark(entry.id, false, {});
    this.host.push();
    const response = await this.post(entry.address, "no", { request: entry.request, answer: entry.answer });
    if (response.status !== 404) await this.host.refusal(response);
  }

  /// `sender` (an identity key) wrote: who has a device isn't locked out.
  wrote(sender: string, at: number) {
    const entry = this.entryFor(sender);
    if (!entry || entry.wroteAt || at < entry.yesAt) return;
    void this.host.mark(entry.id, true, { ...entry, wroteAt: at }).then(() => this.host.push());
  }

  /// Passes on what this account has for those it said yes to, once it is
  /// time here and at their home.
  async tend() {
    if (this.tending || !this.host.me()) return;
    this.tending = true;
    try {
      for (const entry of this.helping()) {
        const age = Date.now() - entry.yesAt;
        if (age > HELP_KEPT_MS) await this.host.mark(entry.id, false, {});
        else if (age >= HELP_WAIT_MS && (!entry.wroteAt || entry.sure)) await this.pass(entry).catch((e: unknown) => console.warn("moose: a share wasn't passed on:", e));
      }
    } finally {
      this.tending = false;
      this.host.push();
    }
  }

  private async pass(entry: HelpingEntry) {
    const me = this.host.me();
    if (!me) return;
    const { request, answer } = entry;
    const given = await this.post(entry.address, "share", { request, answer });
    // Stopped, or over.
    if (given.status === 404) return this.host.mark(entry.id, false, {});
    if (!given.ok) return;
    const { share } = (await given.json()) as { share: string };
    const sealed = helper_pass(me.seed, entry.address, entry.set, entry.slot, share, request, entry.key);
    // Taken back while this waited.
    if (!this.entryFor(entry.id.slice(FOR.length))) return;
    const passed = await this.post(entry.address, "pass", { request, answer, sealed });
    if (passed.ok || passed.status === 404) await this.host.mark(entry.id, false, {});
  }

  // -- A device that asks ---------------------------------------------------------

  private async forget() {
    this.request = null;
    await this.host.saveRequest(null);
  }

  private async ask(typed: string): Promise<Asking> {
    const name = this.host.nameHere(typed);
    const address = `${name}@${location.hostname}`;
    const made = JSON.parse(helper_request(address)) as Pick<Request, "token" | "secret" | "key" | "code">;
    const request: Request = { name, address, ...made, asked: Math.floor(Date.now() / 1000) };
    await this.host.saveRequest(request);
    this.request = request;
    return (await this.asking())!;
  }

  /// What came of this device's request, put again where the home had to
  /// forget it; null where it has made none.
  private async asking(): Promise<Asking | null> {
    if (this.request === undefined) this.request = ((await this.host.loadRequest()) as Request | null) ?? null;
    const { request } = this;
    if (!request) return null;
    const { address, code, name, token, key, asked } = request;
    let said: Asked = { ended: !!request.ended, yes: 0, needed: null, ready_at: null, given: null };
    if (!request.given && !request.ended) {
      const response = await this.host.post(null, "/v1/helpers/ask", { name, token, key, asked });
      if (response.status === 404 || response.status === 405) throw this.host.problem("This server can't do this yet. Whoever runs it needs to update it.");
      await this.host.refusal(response);
      said = (await response.json()) as Asked;
      if (said.given || said.ended) {
        if (said.given) request.given = said.given;
        else request.ended = true;
        await this.host.saveRequest(request);
      }
    }
    return { address, code, yes: said.yes, needed: said.needed, readyAt: ms(said.ready_at), given: !!request.given, ended: said.ended };
  }

  /// Answers whether all of it is done; what is left goes on in the app.
  private async take(password: string): Promise<{ done: boolean; left: string | null }> {
    const { request, host } = this;
    if (!request?.given) throw host.problem("Your friends haven't given enough yet.");
    const { token, secret, address, name, given } = request;
    let recovery: string;
    try {
      recovery = helper_give_back(token, secret, address, given.set, JSON.stringify(given.shares), given.boxes);
    } catch {
      throw host.problem("What your friends passed on doesn't open your account. Ask them again.");
    }
    await host.signIn(name, recovery, password);
    await this.forget();
    try {
      return { done: true, left: await this.replaceKeys(password) };
    } catch (error) {
      console.error("moose: the old keys of an account that came back aren't replaced yet:", error);
      return { done: false, left: null };
    }
  }
}
