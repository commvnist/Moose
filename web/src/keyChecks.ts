// Two sources that name different keys for one address: a home server that
// gives a key of its own is found out without anybody comparing numbers
// (decision record 0016). What this account goes by is a friend's key and the
// recovery key named with it (a pin); against it are held a home's answer and
// what somebody says of themselves in a community or conversation, in
// documents their own devices signed.
//
// Only what the person's recovery key signed settles a difference: honest key
// changes stay silent, and one that nothing settles is told of once.

/// A key someone is known by, as the engine compares it (crates/wasm held.rs).
export interface HeldKey {
  key: string;
  recovery: string;
  changes: string[];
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

/// A friend. One from before 0.16 has no `held` until something signed by
/// their key shows it.
export interface Pin {
  identity: string;
  address: string;
  name: string;
  held?: HeldKey;
  /// The servers that were their home before.
  homes?: string[];
}

/// What a friend's app told, until it can be looked at: they (`friend`, by
/// identity) know `member` of the community `root` as `held`.
export interface KeyWord {
  friend: string;
  root: string;
  member: string;
  held: HeldKey;
  at: number;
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
  | { kind: "place"; place: string; root: string; placeName: string; member: string; name: string }
  /// `friend` (identity) told of it: `placeName` shows another key than theirs.
  | { kind: "friend"; friend: string; friendName: string; placeName: string; member: string; name: string };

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
  /// The friends told, and when last.
  told?: Record<string, number>;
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
/// Open ones that one member, or one friend's word, may cause.
const MOST_OPEN_EACH = 3;
const MOST_KEPT = 200;
/// Friends told in a day of what one member claims, and in all.
const TOLD_EACH = 5;
const TOLD_IN_ALL = 25;
const TELL_AGAIN = 7 * DAY;

const domainOf = (address: string) => address.slice(address.lastIndexOf("@") + 1);
/// Whose doing a doubt is, for how many they may cause.
const causeOf = (from: Source) => (from.kind === "home" ? "" : from.kind === "place" ? `${from.root} ${from.member}` : from.friend);

export class KeyChecks {
  /// What was judged, by the two pairs of keys, and until when it holds: a
  /// home may have the statement later.
  private readonly judged = new Map<string, { verdict: Verdict; until: number }>();
  private running: Promise<void> = Promise.resolve();

  constructor(private readonly hooks: Hooks) {}

  /// Whether `held` and `seen` are one person's, by what the servers of
  /// `domains` have of their key changes.
  async judge(held: HeldKey, seen: HeldKey, domains: string[]): Promise<Verdict> {
    const statements: string[] = [];
    const none: string[] = [];
    for (let round = 0; round < MOST_ROUNDS; round++) {
      const compared = this.hooks.compare(held, seen, statements, none);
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
      if (statements.length + none.length === had) return failed ? "unanswered" : "differs";
    }
    return "differs";
  }

  /// Holds what `from` shows for `address` against the friend who has it.
  /// Runs one at a time, and never throws.
  look(address: string, seen: HeldKey, from: Source): Promise<void> {
    return (this.running = this.running.then(() => this.compareWithPin(address, seen, from)).catch((e: unknown) => console.warn("moose: a key wasn't compared:", e)));
  }

  /// What members say who claim a friend's address, found again and again
  /// while the app runs.
  async claims(claims: Claim[]) {
    for (const { address, held, place, root, placeName, member, name } of claims) {
      await this.look(address, held, { kind: "place", place, root, placeName, member, name });
    }
  }

  /// The friend at `address`, unless one there has the key `seen`.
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
    const pin = await this.pinAt(address, seen.key);
    if (!pin) return;
    const pair = JSON.stringify([pin.held, seen]);
    const before = this.judged.get(pair);
    if (before && before.until > now) {
      if (before.verdict === "differs") this.doubt(pin, seen, from, true);
      return;
    }
    const asked = [domainOf(pin.address), ...(pin.homes ?? [])];
    let verdict = await this.judge(pin.held, seen, asked);
    if (verdict === "differs" && from.kind === "home") {
      // The answer may have been read from a cache, from before their change.
      const fresh = await this.hooks.answer(address).then((a) => a.held, () => null);
      if (!fresh) verdict = "unanswered";
      else if (JSON.stringify(fresh) !== JSON.stringify(seen)) {
        seen = fresh;
        verdict = await this.judge(pin.held, fresh, asked);
      }
    }
    // The friend may have been followed to a new key meanwhile.
    const still = this.hooks.pins().find((p) => p.address === address);
    if (still?.identity !== pin.identity) return;
    // The changes that lead from the recovery key kept to a later one.
    if (verdict === "same" && seen.key === pin.identity && seen.changes.length > pin.held.changes.length) this.hooks.learnt(pin.identity, seen);
    this.judged.set(JSON.stringify([pin.held, seen]), { verdict, until: verdict === "same" || verdict === "moved" ? Infinity : now + ASK_AGAIN });
    if (verdict === "same" || verdict === "moved") return this.settled(address, seen);
    this.doubt(pin, seen, from, verdict === "differs");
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
    const here = doubts.filter((d) => d.address === pin.address);
    const same = here.find((d) => d.seen.key === seen.key && d.seen.recovery === seen.recovery && d.held.key === pin.held.key);
    if (same) {
      // Asked again just now, and still no answer after days of asking.
      const shown = sure || now - same.at >= UNANSWERED_FOR;
      if (same.done || same.shown || !shown) return;
      return this.hooks.keep(doubts.map((d) => (d === same ? { ...d, shown } : d)));
    }
    // One at a time for an address; the next comes once that is answered.
    if (here.some((d) => !d.done && (d.shown || !sure))) return;
    const cause = causeOf(from);
    if (cause && doubts.filter((d) => !d.done && causeOf(d.from) === cause).length >= MOST_OPEN_EACH) return;
    // One who was answered for this address, and now shows yet another key.
    if (cause && here.some((d) => d.done && causeOf(d.from) === cause)) return;
    const { address, name, held } = pin;
    const kept = doubts.filter((d) => d.done || d.address !== address);
    this.hooks.keep([...kept, { address, name, held, seen, from, at: now, shown: sure }].slice(-MOST_KEPT));
  }

  /// What `claims` and the friends at `address` show, where the answer `seen`
  /// for it is another person's, as far as anyone can tell; null where it
  /// goes against nothing.
  async against(address: string, seen: HeldKey, claims: Claim[]): Promise<Against | null> {
    const each: Against["each"] = [];
    const words: string[] = [];
    let sure = true;
    const hold = async (held: HeldKey, from: Source, shows: string, homes: string[] = []) => {
      const verdict = await this.judge(held, seen, [domainOf(address), ...homes]);
      if (verdict === "same" || verdict === "moved") return;
      each.push({ held, from });
      words.push(shows);
      if (verdict === "unanswered") sure = false;
    };
    const pin = await this.pinAt(address, seen.key);
    if (pin) await hold(pin.held, { kind: "home" }, `the one you know your friend ${pin.name} by`, pin.homes);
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
    const verdict = await this.judge(pin.held, seen, [domainOf(pin.address), ...(pin.homes ?? [])]);
    if (verdict === "same" || verdict === "moved") return true;
    if (theirHome) this.doubt(pin, seen, { kind: "home" }, verdict === "differs");
    return false;
  }

  /// The doubt about `address` that waits for an answer.
  open(address: string): KeyDoubt | undefined {
    return this.hooks.doubts().find((d) => d.address === address && d.shown && !d.done);
  }

  /// Whether what a friend told of holds here: `theirs` is what their app
  /// knows, `claim` what the place they share shows. Answers false where that
  /// can't be told yet.
  async told(friend: { identity: string; name: string }, theirs: HeldKey, claim: Claim): Promise<boolean> {
    const verdict = await this.judge(theirs, claim.held, [domainOf(claim.address)]);
    if (verdict !== "differs") return verdict !== "unanswered";
    const now = this.hooks.now();
    const doubts = this.hooks.doubts();
    // One's own check says so already, or this was answered.
    if (doubts.some((d) => d.address === claim.address && (!d.done || causeOf(d.from) === friend.identity))) return true;
    if (doubts.filter((d) => !d.done && causeOf(d.from) === friend.identity).length >= MOST_OPEN_EACH) return true;
    const { address, name, held, member, placeName } = claim;
    const from: Source = { kind: "friend", friend: friend.identity, friendName: friend.name, placeName, member, name };
    this.hooks.keep([...doubts, { address, name, held: theirs, seen: held, from, at: now, shown: true }].slice(-MOST_KEPT) as KeyDoubt[]);
    return true;
  }

  /// Answers the doubt about `address`.
  done(address: string) {
    this.hooks.keep(this.hooks.doubts().map((d) => (d.address === address && d.shown ? { ...d, done: true as const } : d)));
  }

  /// Tells the friends who share the place where the person shows another key.
  /// `sharing` are those, but for the one it is about; `tell` answers whether
  /// it is on its way. Those that can't be told yet are tried again as long as
  /// the difference stands.
  tell(sharing: (doubt: KeyDoubt & { from: { kind: "place" } }) => string[], tell: (friend: string, doubt: KeyDoubt & { from: { kind: "place" } }) => boolean) {
    const now = this.hooks.now();
    let changed = false;
    const all = this.hooks.doubts().map((d) => ({ ...d }));
    const lately = (list: KeyDoubt[]) => list.flatMap((d) => Object.values(d.told ?? {})).filter((at) => now - at < DAY).length;
    for (const doubt of all) {
      if (!doubt.shown || doubt.from.kind !== "place" || now - doubt.at > 30 * DAY) continue;
      const cause = causeOf(doubt.from);
      const about = doubt as KeyDoubt & { from: { kind: "place" } };
      for (const friend of sharing(about)) {
        const at = doubt.told?.[friend];
        // Once more after a week, as an app closed too soon loses it.
        if (at !== undefined && (now - at < TELL_AGAIN || at - doubt.at >= TELL_AGAIN)) continue;
        if (lately(all.filter((d) => causeOf(d.from) === cause)) >= TOLD_EACH || lately(all) >= TOLD_IN_ALL) break;
        if (!tell(friend, about)) continue;
        doubt.told = { ...doubt.told, [friend]: now };
        changed = true;
      }
    }
    if (changed) this.hooks.keep(all);
  }
}
