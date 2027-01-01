// Two sources that name different keys for one address: a home server that
// gives a key of its own is found out without anybody comparing numbers
// (decision record 0016). What this account goes by is the key of a friend, of
// the other person in a direct chat or of someone being verified, and the
// recovery key named with it (a pin); against it are held a home's answer and
// what somebody says of themselves in a community or conversation, in
// documents their own devices signed. Nobody is told what was found.
//
// Only what the person's recovery key signed settles a difference: honest key
// changes stay silent, and one that nothing settles is told of once.

/// A key someone is known by, as the engine compares it (crates/wasm held.rs).
export interface HeldKey {
  key: string;
  recovery: string;
  /// The signed changes of recovery key that led to `recovery`. Left out where
  /// what named the key says nothing of them, as a member's texts do: their
  /// home's document has them.
  changes?: string[];
}

/// What a member of a place says of themselves.
export interface Claim {
  /// The key they are a member there by, hex.
  member: string;
  address: string;
  name: string;
  held: HeldKey;
  /// The place's key here, its founding entry's hash and its name.
  place: string;
  root: string;
  placeName: string;
}

/// Someone this account goes by a key of. A friend from before 0.16 has no
/// `held` until something signed by their key shows it.
export interface Pin {
  identity: string;
  address: string;
  name: string;
  held?: HeldKey;
  /// The servers that were their home before.
  homes?: string[];
  /// Of a direct chat, or being verified, and no friend.
  notFriend?: true;
}

/// What the engine says of two keys; `keys` are those whose replacement
/// would tell.
export type Compared = { is: "same" | "moved" | "differs" } | { is: "unsettled"; keys: string[] };

/// What an answer for an address goes against: the words for it, and whether
/// every server that would tell has no word of a change.
export interface Against {
  shows: string;
  sure: boolean;
  each: { held: HeldKey; from: Source }[];
}

/// Who says otherwise than the pin.
export type Source =
  | { kind: "home" }
  | { kind: "place"; place: string; root: string; placeName: string; member: string; name: string };

/// One difference nothing settled. Kept once answered, so it isn't told of
/// again.
export interface KeyDoubt {
  address: string;
  name: string;
  held: HeldKey;
  seen: HeldKey;
  from: Source;
  /// When it was found (Unix ms).
  at: number;
  /// Whether the person is told: not while the statement that would settle it
  /// couldn't be asked for.
  shown: boolean;
  done?: true;
}

export type Verdict =
  /// One person, and the pin has their newest key.
  | "same"
  /// One person, whose newer key is the one seen.
  | "moved"
  | "differs"
  /// A home that would tell gave no answer.
  | "unanswered";

export interface Hooks {
  now(): number;
  compare(held: HeldKey, seen: HeldKey, statements: string[], none: string[]): Compared;
  /// The statement that replaced identity key `key`, from `domain`; null
  /// where it has none. Throws where it gives no answer.
  statement(domain: string, key: string): Promise<string | null>;
  /// What `address`'s home answers now, past every cache. Throws where it
  /// gives no answer.
  answer(address: string): Promise<{ held: HeldKey }>;
  pins(): Pin[];
  learnt(identity: string, held: HeldKey): void;
  doubts(): KeyDoubt[];
  keep(doubts: KeyDoubt[]): void;
}

const DAY = 86_400_000;
/// How long a home may give no answer before the difference is told of all the
/// same: it can't keep the check quiet by failing.
export const UNANSWERED_FOR = 3 * DAY;
const ASK_AGAIN = 3_600_000;
/// A row of key changes is followed key by key; the engine ends it sooner.
const MOST_ROUNDS = 20;
/// Open ones that one member may cause.
const MOST_OPEN_EACH = 3;
const MOST_KEPT = 200;

const domainOf = (address: string) => address.slice(address.lastIndexOf("@") + 1);
/// Whose doing a doubt is, for how many they may cause.
const causeOf = (from: Source) => (from.kind === "home" ? "" : `${from.root} ${from.member}`);
const byHome = (d: Pick<KeyDoubt, "from">) => d.from.kind === "home";

export class KeyChecks {
  /// What was judged, by the two pairs of keys, and until when it holds: a
  /// home may have the statement later.
  private readonly judged = new Map<string, { verdict: Verdict; until: number }>();
  private running: Promise<void> = Promise.resolve();

  constructor(private readonly hooks: Hooks) {}

  /// Whether `held` and `seen`, both known at `address`, are one person's, by
  /// what the servers of `domains` have of their key changes.
  async judge(address: string, held: HeldKey, seen: HeldKey, domains: string[]): Promise<Verdict> {
    const statements: string[] = [];
    const none: string[] = [];
    let unanswered = false;
    if ((!held.changes || !seen.changes) && !this.settles(held, seen)) {
      const home = await this.hooks.answer(address).then((a) => a.held, () => null);
      // One that names a third key says nothing of the changes these two had.
      unanswered = !home || (home.key !== held.key && home.key !== seen.key);
      // Only the document of that very key, which it signed, speaks for it.
      const whole = (one: HeldKey) => (one.changes || home?.key !== one.key ? one : { ...one, changes: home.changes });
      [held, seen] = [whole(held), whole(seen)];
    }
    for (let round = 0; round < MOST_ROUNDS; round++) {
      const compared = this.hooks.compare(held, seen, statements, none);
      if (compared.is === "differs" && unanswered) return "unanswered";
      if (compared.is !== "unsettled") return compared.is;
      let failed = false;
      const had = statements.length + none.length;
      for (const key of compared.keys) {
        const answers = await Promise.all([...new Set(domains)].map((domain) => this.hooks.statement(domain, key).catch(() => undefined)));
        const found = answers.filter((a) => typeof a === "string" && !statements.includes(a)) as string[];
        statements.push(...found);
        if (found.length > 0) continue;
        if (answers.includes(undefined)) failed = true;
        else none.push(key);
      }
      // One that is no statement of theirs leaves the same key wanted.
      if (statements.length + none.length === had) return failed || unanswered ? "unanswered" : "differs";
    }
    return "differs";
  }

  /// Whether the two are one person's by themselves.
  private settles(held: HeldKey, seen: HeldKey): boolean {
    const { is } = this.hooks.compare(held, seen, [], []);
    return is === "same" || is === "moved";
  }

  /// Holds what `from` shows for `address` against the one known there.
  /// Runs one at a time, and never throws.
  look(address: string, seen: HeldKey, from: Source): Promise<void> {
    return (this.running = this.running.then(() => this.compareWithPin(address, seen, from)).catch((e: unknown) => console.warn("moose: a key wasn't compared:", e)));
  }

  /// What members say who claim an address known here, found again and again
  /// while the app runs.
  async claims(claims: Claim[]) {
    for (const { address, held, place, root, placeName, member, name } of claims) {
      await this.look(address, held, { kind: "place", place, root, placeName, member, name });
    }
  }

  /// Looks again at what waits for a home's answer, whatever that home or
  /// anybody shows meanwhile: a home that keeps the statement back, or names
  /// another key each time, is told of in the end.
  again(): Promise<void> {
    return (this.running = this.running.then(() => this.lookAgain()).catch((e: unknown) => console.warn("moose: a key wasn't looked at again:", e)));
  }

  private async lookAgain() {
    for (const { address, held, seen, from } of this.hooks.doubts().filter((d) => !d.done && !d.shown)) {
      const known = () => this.hooks.pins().find((p) => p.address === address);
      const pin = known();
      // Their chat may not be open yet.
      if (!pin) continue;
      // Known by another key meanwhile.
      const still = () => known()?.identity === held.key;
      if (!still()) {
        this.settled(address, seen);
        continue;
      }
      const pair = JSON.stringify([held, seen]);
      const before = this.judged.get(pair);
      const fresh = before && before.until > this.hooks.now();
      const verdict = fresh ? before.verdict : await this.judge(address, held, seen, [domainOf(address), ...(pin.homes ?? [])]);
      if (!fresh) this.judged.set(pair, { verdict, until: this.hooks.now() + ASK_AGAIN });
      if (!still() || verdict === "same" || verdict === "moved") this.settled(address, seen);
      else this.doubt({ ...pin, held }, seen, from, verdict === "differs");
    }
  }

  /// The one known at `address`, unless one there has the key `seen`.
  private async pinAt(address: string, seen: string): Promise<(Pin & { held: HeldKey }) | null> {
    const pins = this.hooks.pins().filter((p) => p.address === address);
    const [pin] = pins;
    // Removed and added again, or added all the same: both are known.
    if (!pin || pins.some((p) => p.identity === seen)) return null;
    if (pin.held) return { ...pin, held: pin.held };
    // From before pins had one: from an answer that still names their key.
    // Until there is one, nothing here could tell a change from a lie.
    const known = this.judged.get(pin.identity);
    if (known && known.until > this.hooks.now()) return null;
    const { held } = await this.hooks.answer(address).catch(() => ({ held: null }));
    if (held?.key !== pin.identity) {
      this.judged.set(pin.identity, { verdict: "unanswered", until: this.hooks.now() + ASK_AGAIN });
      return null;
    }
    this.hooks.learnt(pin.identity, held);
    return { ...pin, held };
  }

  private async compareWithPin(address: string, seen: HeldKey, from: Source) {
    const now = this.hooks.now();
    const own = this.hooks.pins().find((p) => p.address === address && p.identity === seen.key);
    if (own) return this.learn(own, seen);
    const pin = await this.pinAt(address, seen.key);
    if (!pin) return;
    const pair = JSON.stringify([pin.held, seen]);
    const before = this.judged.get(pair);
    if (before && before.until > now) {
      if (before.verdict === "differs") this.doubt(pin, seen, from, true);
      return;
    }
    const asked = [domainOf(pin.address), ...(pin.homes ?? [])];
    let verdict = await this.judge(pin.address, pin.held, seen, asked);
    if (verdict === "differs" && from.kind === "home") {
      // The answer may have been read from a cache, from before their change.
      const fresh = await this.hooks.answer(address).then((a) => a.held, () => null);
      if (!fresh) verdict = "unanswered";
      else if (JSON.stringify(fresh) !== JSON.stringify(seen)) {
        seen = fresh;
        verdict = await this.judge(pin.address, pin.held, fresh, asked);
      }
    }
    // The friend may have been followed to a new key meanwhile.
    const still = this.hooks.pins().find((p) => p.address === address);
    if (still?.identity !== pin.identity) return;
    this.judged.set(JSON.stringify([pin.held, seen]), { verdict, until: verdict === "same" || verdict === "moved" ? Infinity : now + ASK_AGAIN });
    if (verdict === "same" || verdict === "moved") return this.settled(address, seen);
    this.doubt(pin, seen, from, verdict === "differs");
  }

  /// `seen` names the key the pin has. Kept with it are the first recovery key
  /// named so, and then the changes that lead from there to a later one.
  private learn({ identity, held }: Pin, seen: HeldKey) {
    const later = held && (seen.changes?.length ?? 0) > (held.changes?.length ?? 0) && this.hooks.compare(held, seen, [], []).is === "same";
    if (!held || later) this.hooks.learnt(identity, seen);
  }

  /// What was seen is settled: an honest change the home was late with.
  private settled(address: string, seen: HeldKey) {
    const doubts = this.hooks.doubts();
    const left = doubts.filter((d) => d.done || d.address !== address || d.seen.key !== seen.key);
    if (left.length < doubts.length) this.hooks.keep(left);
  }

  /// `sure`: every server that would tell has no word of a change.
  private doubt(pin: Pin & { held: HeldKey }, seen: HeldKey, from: Source, sure: boolean) {
    const now = this.hooks.now();
    const doubts = this.hooks.doubts();
    const home = from.kind === "home";
    const cause = causeOf(from);
    const { address, name, held } = pin;
    const here = doubts.filter((d) => d.address === address);
    // What was answered of a member's word says nothing of the home's.
    const covers = (d: KeyDoubt) => !home || !d.done || byHome(d);
    const same = here.find((d) => d.seen.key === seen.key && d.seen.recovery === seen.recovery && d.held.key === held.key && covers(d));
    if (same?.done) return;
    if (same?.shown) {
      if (home && !byHome(same)) this.hooks.keep(doubts.map((d) => (d === same ? { ...d, from } : d)));
      return;
    }
    // One who was answered for this address, and now shows yet another key.
    if (cause && here.some((d) => d.done && causeOf(d.from) === cause)) return;
    // What waits already for the same source's sake, whatever key it named.
    const waiting = here.filter((d) => !d.done && !d.shown && (d === same || causeOf(d.from) === cause));
    const others = here.filter((d) => !d.done && !waiting.includes(d));
    // One at a time for an address, and beside it what is asked of its home;
    // the next comes once that is answered.
    if (!home && others.some((d) => d.shown || (!sure && !byHome(d)))) return;
    if (waiting.length === 0) {
      // Someone in a direct chat who takes on one address after another.
      if (doubts.some((d) => !d.done && d.held.key === held.key && d.address !== address)) return;
      if (cause && doubts.filter((d) => !d.done && causeOf(d.from) === cause).length >= MOST_OPEN_EACH) return;
    }
    const at = Math.min(now, ...waiting.map((d) => d.at));
    const due = sure || now - at >= UNANSWERED_FOR;
    // What their home says weighs more than what a member does.
    const shown = due && !others.some((d) => d.shown && !(sure && !byHome(d)));
    const [was] = waiting;
    if (was && waiting.length === 1 && was === same && was.shown === shown && was.from.kind === from.kind) return;
    const left = doubts.filter((d) => !waiting.includes(d) && !(shown && others.includes(d) && (home || !byHome(d))));
    this.hooks.keep([...left, { address, name, held, seen, from, at, shown }].slice(-MOST_KEPT));
  }

  /// What `claims` and the friends at `address` show, where the answer `seen`
  /// for it is another person's, as far as anyone can tell; null where it
  /// goes against nothing.
  async against(address: string, seen: HeldKey, claims: Claim[]): Promise<Against | null> {
    const each: Against["each"] = [];
    const words: string[] = [];
    let sure = true;
    const hold = async (held: HeldKey, from: Source, shows: string, homes: string[] = []) => {
      const verdict = await this.judge(address, held, seen, [domainOf(address), ...homes]);
      if (verdict === "same" || verdict === "moved") return;
      each.push({ held, from });
      words.push(shows);
      if (verdict === "unanswered") sure = false;
    };
    const pin = await this.pinAt(address, seen.key);
    // Any other shows in `claims`.
    if (pin && !pin.notFriend) await hold(pin.held, { kind: "home" }, `the one you know your friend ${pin.name} by`, pin.homes);
    for (const { held, place, root, placeName, member, name } of claims) {
      if (held.key === seen.key) continue;
      await hold(held, { kind: "place", place, root, placeName, member, name }, `someone called ${name} in ${placeName} shows`);
    }
    return each.length > 0 ? { shows: words[0], sure, each } : null;
  }

  /// The person added `who` knowing what goes `against` it: that is told of
  /// no more.
  goneOn(who: { address: string; name: string; held: HeldKey }, against: Against) {
    const { address, name } = who;
    const settled = against.each.map(({ held, from }): KeyDoubt => {
      const both = from.kind === "home" ? { held, seen: who.held } : { held: who.held, seen: held };
      return { address, name, ...both, from, at: this.hooks.now(), shown: true, done: true };
    });
    const others = this.hooks.doubts().filter((d) => d.address !== address || d.done);
    this.hooks.keep([...others, ...settled].slice(-MOST_KEPT));
  }

  /// Whether the friend at `address`, known as `held`, may be followed to the
  /// key their community and their home name now: only where their recovery
  /// key signed for it. Where it didn't, the person is told, if the home they
  /// are known at (`theirHome`) says so.
  async followable(pin: Pin & { held: HeldKey }, seen: HeldKey, theirHome = true): Promise<boolean> {
    const verdict = await this.judge(pin.address, pin.held, seen, [domainOf(pin.address), ...(pin.homes ?? [])]);
    if (verdict === "same" || verdict === "moved") return true;
    if (theirHome) this.doubt(pin, seen, { kind: "home" }, verdict === "differs");
    return false;
  }

  /// The doubt about `address` that waits for an answer.
  open(address: string): KeyDoubt | undefined {
    return this.hooks.doubts().find((d) => d.address === address && d.shown && !d.done);
  }

  /// Answers the doubt about `address`, where it is still about the keys
  /// `held` and `seen`.
  done(address: string, held = this.open(address)?.held.key, seen = this.open(address)?.seen.key) {
    this.hooks.keep(
      this.hooks.doubts().map((d) => (d.address === address && d.shown && d.held.key === held && d.seen.key === seen ? { ...d, done: true as const } : d)),
    );
  }
}
