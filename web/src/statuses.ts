// This account's own status, in the worker: what each place is told of it,
// and what goes with it (the home's quiet time, the old line in the
// profile). It goes by the vault's list `status`, which every device of the
// account shares (status.ts).

import type { View } from "./protocol";
import { chosenIn, fits, isAnyway, isDnd, oneLine, type Choice, type Chosen, type OwnStatus, type StatusEntry } from "./status";
import type { Session } from "./wasm/moose_wasm.js";

/// A place with an engine: a community, a conversation, or a connection that
/// only signs in, which has no name.
export interface Place {
  place: string;
  name: string | null;
  /// Its server's name.
  host: string;
  kind: "community" | "direct" | "group" | null;
  session: Session;
  view: View | null;
  /// Read from a copy, which takes nothing.
  copy: boolean;
}

export interface Hands {
  places(): Place[];
  /// The account's own session at its home, which counts its devices in use.
  home(): Session | null;
  list(): StatusEntry[];
  /// Changes the entry `kind` of the list, or takes it off, and keeps that
  /// here and in the vault.
  mark(kind: StatusEntry["kind"], on: boolean, fields: object): void;
  /// Does `act` with the engine at `at`, and sends what it gives.
  act(at: Place, act: (session: Session) => void): void;
  blocked(): Set<string>;
  /// The vault's list may lack what another device chose.
  lacks(): boolean;
  readVault(): void;
  account(method: string, path: string, body?: unknown): Promise<Response>;
  /// The status line in the profile, undefined where it isn't read yet, and
  /// taking it out.
  oldLine(): string | undefined;
  dropOldLine(): Promise<void>;
  /// Leaves the end of a quiet time to the service worker (Unix ms; 0:
  /// until changed; null: there is none).
  keepQuiet(until: number | null): Promise<void>;
  changed(): void;
}

const seconds = (ms: number | null) => (ms === null ? 0 : Math.ceil(ms / 1000));
/// Signing in at many places at once reads the vault once.
const READ_AFTER_MS = 1000;
/// A home that couldn't be told of a quiet time is told again after this.
const TELL_AGAIN_MS = 30_000;
/// How long a push the home let go before it heard may be on its way.
const ON_ITS_WAY_MS = 2 * 60_000;
const LONGEST_TIMER_MS = 2 ** 31 - 1;

export class Statuses {
  /// When each engine signed in, on the connection it has now.
  private since = new WeakMap<Session, number>();
  /// What each was given since it last connected.
  private given = new WeakMap<Session, { wish: string; from: string }>();
  private newest = -1;
  /// When the reading of the vault that last answered began.
  private readAt = -1;
  private reading: ReturnType<typeof setTimeout> | undefined;
  private ending: ReturnType<typeof setTimeout> | undefined;
  private settling = false;
  /// What the home was last known to hold; undefined: not known.
  private home: string | undefined;
  private homeOld = false;
  private telling: Promise<void> = Promise.resolve();
  private tellAgain: ReturnType<typeof setTimeout> | undefined;
  /// What the service worker was left goes by this.
  private covered: string | undefined;
  /// The home answered, or a quiet time was chosen here. Until then what an
  /// earlier run left the service worker stays: at an old home nothing else
  /// keeps the device quiet.
  private mayCover = false;
  private dropping = false;
  /// This device is unused.
  private idle = false;
  /// Some device of the account is in use, as its home says.
  private inUse = true;
  /// What shows changed by itself, and nothing was chosen since.
  private byItself = false;
  /// Which places hold someone blocked, by the view they were found in.
  private met = new WeakMap<View, { of: string; found: boolean }>();

  constructor(private readonly hands: Hands) {}

  private now(): Chosen {
    return chosenIn(this.hands.list(), Date.now());
  }

  isDnd(): boolean {
    return this.now().choice === "dnd";
  }

  // -- What each place is told ----------------------------------------------------

  /// `session` is about to connect: it knows what this device kept.
  begin(session: Session) {
    this.since.delete(session);
    this.given.delete(session);
    session.use_statuses();
    // Only the home is told, no other server.
    if (session === this.hands.home()) session.set_idle(this.idle, Date.now());
    const at = this.hands.places().find((p) => p.session === session);
    this.give(session, this.wishIn(at ?? null), "kept");
  }

  /// `session` signed in. What the vault said before may be old by now.
  signedIn(session: Session) {
    this.newest = performance.now();
    this.since.set(session, this.newest);
    clearTimeout(this.reading);
    this.reading = setTimeout(() => this.readAt < this.newest && this.hands.readVault(), READ_AFTER_MS);
  }

  /// The vault answered what was asked of it at `began`, and its lists are
  /// taken in.
  read(began: number) {
    this.readAt = Math.max(this.readAt, began);
    if (this.homeOld) this.home = undefined;
    this.tellHome();
    this.dropLine();
    this.settle();
  }

  /// Gives each place what it is to show, once what is at hand is done.
  settle() {
    this.wait();
    if (this.settling) return;
    this.settling = true;
    queueMicrotask(() => {
      this.settling = false;
      for (const at of this.hands.places()) {
        const signedIn = this.since.get(at.session);
        const read = signedIn !== undefined && this.readAt >= signedIn && !this.hands.lacks();
        const [wish, from] = [this.wishIn(at), read ? "read" : "kept"] as const;
        const given = this.given.get(at.session);
        if (given?.wish === wish && (given.from === from || given.from === "chosen")) continue;
        this.hands.act(at, (session) => this.give(session, wish, from));
      }
    });
  }

  private give(session: Session, wish: string, from: "chosen" | "read" | "kept") {
    session.set_status(wish, from, Date.now());
    this.given.set(session, { wish, from });
  }

  private wishIn(at: Place | null): string {
    const { choice, until, emoji, text, textUntil, ownText, changedAt } = this.now();
    const met = at !== null && this.meets(at);
    // Only what shows as online changes by itself.
    if (choice !== "online") this.byItself = false;
    const state = choice === "offline" ? "online" : choice === "online" && !this.inUse ? "away" : choice;
    return JSON.stringify({
      status:
        met && (at.kind === "direct" || !isAnyway(this.hands.list(), at.place))
          ? null
          : { changedAt, state, stateUntil: seconds(until), emoji, text, textUntil: seconds(textUntil), ownText },
      hidden: choice === "offline" || (met && at.kind === "direct"),
      automatic: this.byItself,
    });
  }

  /// Whether someone blocked is at `at`, by the keys known of them.
  private meets({ view }: Place): boolean {
    const blocked = this.hands.blocked();
    if (blocked.size === 0 || !view?.community) return false;
    const of = [...blocked].join();
    const known = this.met.get(view);
    if (known?.of === of) return known.found;
    const found = view.community.members.some((m) => m.id !== view.me && (blocked.has(m.id) || blocked.has(m.identity)));
    this.met.set(view, { of, found });
    return found;
  }

  /// Shows an end when it comes.
  private wait() {
    clearTimeout(this.ending);
    const { ends } = this.now();
    if (ends !== null) {
      this.ending = setTimeout(() => {
        this.settle();
        this.hands.changed();
      }, Math.min(ends - Date.now() + 50, LONGEST_TIMER_MS));
    }
    this.cover();
  }

  /// Leaves the service worker how long to be quiet: while pushes may still
  /// be on their way, as the home holds back the rest and hears when another
  /// device ends it; to the end where the home is too old. `again`: from now.
  private cover(again = false) {
    const { choice, until } = this.now();
    const dnd = choice === "dnd";
    if (dnd && !this.mayCover) return;
    const covered = dnd ? `${until} ${this.homeOld}` : "none";
    if (covered === this.covered && !(again && dnd)) return;
    this.covered = covered;
    const soon = Date.now() + ON_ITS_WAY_MS;
    const quiet = !dnd ? null : this.homeOld ? (until ?? 0) : Math.min(until ?? soon, soon);
    this.hands.keepQuiet(quiet).catch(() => (this.covered = undefined));
  }

  // -- In use, or not --------------------------------------------------------------

  /// Whether this device is unused, which the home is told.
  setIdle(idle: boolean) {
    if (idle === this.idle) return;
    this.idle = idle;
    const session = this.hands.home();
    const at = this.hands.places().find((p) => p.session === session);
    if (at) this.hands.act(at, (home) => home.set_idle(idle, Date.now()));
    // One in use is enough: no need to hear it from the home.
    if (!idle) this.setInUse(true);
  }

  /// Whether any device of the account is in use, as the home says.
  setInUse(inUse: boolean) {
    // It may have said so before it heard of this device.
    if (inUse === this.inUse || (!inUse && !this.idle)) return;
    this.inUse = inUse;
    this.byItself = true;
    this.settle();
    this.hands.changed();
  }

  // -- Choosing ----------------------------------------------------------------------

  choose(choice: Choice, until: number | null) {
    this.keepOldLine();
    this.hands.mark("state", true, { state: choice, until });
    this.byItself = false;
    this.mayCover = true;
    this.tellHome(true);
    this.chosen();
  }

  /// Whether it fits, and so was taken.
  say(emoji: string, text: string, until: number | null): boolean {
    const said = oneLine(text);
    if (!fits(emoji, said)) return false;
    this.hands.mark("message", !!(emoji || said), { emoji, text: said, until });
    this.chosen();
    return true;
  }

  anyway(place: string, on: boolean) {
    this.hands.mark(`anyway/${place}`, on, {});
    this.chosen();
  }

  private chosen() {
    for (const at of this.hands.places()) this.hands.act(at, (session) => this.give(session, this.wishIn(at), "chosen"));
    this.dropLine();
    this.settle();
    this.hands.changed();
  }

  // -- The profile's old line ------------------------------------------------------------

  /// The first change takes the line out of the profile: it goes on as the
  /// status' own.
  private keepOldLine() {
    const line = oneLine(this.hands.oldLine() ?? "");
    if (line && fits("", line) && !this.now().ownText) this.hands.mark("message", true, { emoji: "", text: line, until: null });
  }

  /// Once the account has words of its own, the profile holds none, also
  /// where an older app wrote some again.
  private dropLine() {
    if (this.dropping || !this.now().ownText || !this.hands.oldLine()) return;
    this.dropping = true;
    this.hands
      .dropOldLine()
      .catch((error: unknown) => console.warn("moose: the profile's old status line is still there:", error))
      .finally(() => (this.dropping = false));
  }

  // -- The home's quiet time ---------------------------------------------------------------

  /// Has the home hold back pushes while nothing may notify, as chosen: just
  /// `now`, or as the vault said. Tried again until the home has it.
  private tellHome(now = false) {
    this.telling = this.telling.then(async () => {
      clearTimeout(this.tellAgain);
      if (!now && this.hands.lacks()) return;
      // Out of reach is one way of not having it.
      await this.tell(now).catch(() => undefined);
      if (this.home === undefined) this.tellAgain = setTimeout(() => this.tellHome(now), TELL_AGAIN_MS);
    });
  }

  /// Leaves `home` undefined where the home may not have it.
  private async tell(now: boolean) {
    const { choice, until } = this.now();
    const wanted = choice === "dnd" ? String(seconds(until)) : "none";
    if (wanted === this.home) return;
    this.home = undefined;
    if (!now) {
      const me = await this.hands.account("GET", "/v1/account/me");
      if (!me.ok) return;
      const { quiet } = (await me.json()) as { quiet?: { until: number | null } | null };
      const past = !!quiet?.until && quiet.until * 1000 <= Date.now();
      const held = quiet && !past ? String(quiet.until ?? 0) : "none";
      if (wanted === held) {
        this.home = held;
        if (choice === "dnd") this.answered(false);
        return;
      }
    }
    const told =
      choice === "dnd"
        ? await this.hands.account("PUT", "/v1/account/quiet", { until: until === null ? null : seconds(until) })
        : await this.hands.account("DELETE", "/v1/account/quiet");
    const old = told.status === 404 || told.status === 405;
    if (!told.ok && !old) return;
    this.home = wanted;
    this.answered(old);
  }

  /// The home said whether it holds back pushes: one that is `old` doesn't.
  private answered(old: boolean) {
    this.mayCover = true;
    const changed = old !== this.homeOld;
    this.homeOld = old;
    this.cover(true);
    if (changed) this.hands.changed();
  }

  // -- For the page ----------------------------------------------------------------------

  own(): OwnStatus {
    const { choice, until, emoji, text, textUntil, ownText } = this.now();
    const line = ownText ? { emoji, text } : { emoji: "", text: this.hands.oldLine() ?? "" };
    const own: OwnStatus = {
      choice,
      until,
      away: choice === "online" && !this.inUse,
      line: line.emoji || line.text ? { ...line, until: ownText ? seconds(textUntil) : 0 } : null,
      ownText,
      old: [],
      withheld: [],
      homeOld: false,
    };
    const says = own.line !== null || choice === "away" || choice === "dnd";
    own.homeOld = this.homeOld && isDnd(own);
    if (!says && choice !== "offline") return own;
    const list = this.hands.list();
    const hosts = new Set<string>();
    for (const at of this.hands.places()) {
      if (at.kind === null || at.copy || !at.view?.member || !this.since.has(at.session)) continue;
      const name = at.name ?? at.host;
      if (!(JSON.parse(at.session.status_kept()) as { served: boolean }).served) {
        if (at.kind === "community" && choice !== "offline") own.old.push(name);
        else hosts.add(at.host);
      } else if (says && choice !== "offline" && at.kind !== "direct" && this.meets(at)) {
        own.withheld.push({ place: at.place, name, anyway: isAnyway(list, at.place) });
      }
    }
    own.old.push(...[...hosts].map((host) => (choice === "offline" ? host : `your chats on ${host}`)));
    return own;
  }
}
