// Notifications: levels by place, what notifies a device, unread and mention
// badges' source levels, and the push subscription each place asks its server
// for. It owns the place-choice cache, the set of wakes refused and the push
// names it keeps for the service worker, with the threads written in or looked
// up. It may depend on the pure level rules and the shared protocol, never on
// the page.

import { APP } from "../shared/name";
import { b64, unb64 } from "../shared/bytes";
import { plain } from "../shared/markdown";
import { numberOf } from "../shared/rich";
import { FOR_GOOD, isMuted, levelIn, threadPlace, type PlaceEntry } from "../shared/levels";
import { type Former, type Member, type Screen, type ThreadRef, type View, type WakeLevel } from "../shared/protocol";
import type { Saved, SavedNotify, Store, KeptMessage, ConversationEntry } from "../shared/store";
import type { StrictChoice } from "../shared/strict";
import type { Session } from "../wasm/moose_wasm.js";
import type { Conn, Keeper, Space } from "./conn";
import { hub } from "./hub";
import { history, placeOf, saved } from "./state";

/// What the notices service asks of the worker around it.
export interface NoticesHost {
  saved(): Saved | null;
  store(): Store | null;
  strict(choice: StrictChoice): boolean;
  dnd(): boolean;
  blocked(): Set<string>;
  serverNow(k: Keeper): number;
  sessionIn(k: Keeper): Session | null;
  formerOf(k: Keeper, id: string): Former | undefined;
  formerly<T extends Former>(who: T): T;
  relayedAs(view: View | null, m: KeptMessage): string | null;
  conversationTitle(where: string): string | null;
  connName(where: string): string | null | undefined;
  serverName(host: string): string;
  shownName(who: Pick<Member, "name" | "nickname" | "keysChanged" | "keysTold">): string;
  blockedIn(entry: ConversationEntry): unknown;
  allConns(): Conn[];
  after(c: Conn): void;
  afterSpace(c: Conn, s: Space): void;
  persist(): Promise<void>;
  authed(token: string, method: string, path: string, body?: unknown, headers?: Record<string, string>): Promise<Response>;
  changePushNames(change: (names: IDBObjectStore) => void): Promise<void>;
  post(message: unknown): void;
}

/// Messages older than this when they arrive (history after a time
/// offline) notify nothing while the app runs: a push told of them.
const NOTIFY_FRESH_SECONDS = 120;

/// How often a wake refused for a move that hasn't landed yet is asked again.
const WAKE_TRIES = 7;

/// Threads remembered as written in.
const IN_THREADS = 500;

/// How many messages of one number are looked through for the one a thread is
/// under.
const STARTS_LOOKED = 20;

/// What a push calls the place `token` is for.
export const pushId = (token: string) => b64(unb64(token).slice(0, 8));

export class NoticesService {
  private placesKept: { list: PlaceEntry[] | undefined; map: Map<string, PlaceEntry> } = { list: undefined, map: new Map() };
  /// Places whose server refused this device's latest wake (an older
  /// server, say): they push nothing, and Settings says so.
  private readonly wakeRefused = new Set<string>();
  /// Who started threads whose root isn't loaded, once looked up among the
  /// kept messages; undefined while that is under way.
  readonly threadStarters = new Map<string, string | null | undefined>();

  constructor(private readonly host: NoticesHost) {}

  notifySettings(): SavedNotify | null {
    const saved = this.host.saved();
    if (!saved) return null;
    return (saved.notify ??= { on: false, text: true, levels: {}, push: null, tokens: {} });
  }

  /// Every choice that stands, by place: the same map until one changes.
  placesNow(): Map<string, PlaceEntry> {
    const list = this.host.saved()?.places;
    if (this.placesKept.list !== list) {
      const present = <T extends { addedAt: number; removedAt?: number }>(all: T[]): T[] => all.filter((e) => e.addedAt > (e.removedAt ?? 0));
      this.placesKept = { list, map: new Map(present(list ?? []).map((e) => [e.place, e])) };
    }
    return this.placesKept.map;
  }

  /// What notifies at `place` as a whole: what was chosen for it, else every
  /// message of a conversation, and mentions in a community. Nothing of one
  /// muted for good, or with someone blocked.
  levelOf(place: string, conversation: boolean): WakeLevel {
    const saved = this.host.saved();
    const own = this.placesNow().get(place);
    if (own?.until === FOR_GOOD) return "none";
    if (!conversation) return own?.level ?? saved?.notify?.levels[place] ?? "mentions";
    const entry = saved?.conversations.find((e) => e.conversation === place);
    return entry && this.host.blockedIn(entry) ? "none" : (own?.level ?? "all");
  }

  placeChoices(): Screen["places"] {
    const now = Date.now();
    return Object.fromEntries(
      [...this.placesNow().values()].map((e) => [e.place, { level: e.level ?? null, muted: isMuted(e, now) ? e.until! : null }]),
    );
  }

  /// Keeps that this account wrote in `m`'s thread: the reply itself may be
  /// too far back to be loaded when the next one comes.
  private wroteIn(place: string, m: KeptMessage) {
    const key = threadPlace(place, m.channel, m.thread!.id);
    const list = saved!.inThreads ?? [];
    if (!list.includes(key)) saved!.inThreads = [...list, key].slice(-IN_THREADS);
  }

  /// Whether replies in the thread `root` count as mentions: as chosen for
  /// it, else where this account started it or wrote in it. Not known at
  /// once for one whose start isn't loaded: that shows once it is.
  follows(place: string, k: Keeper & { screen: { loaded?: Screen["loaded"] } }, channel: number, root: ThreadRef): boolean {
    const me = k.screen.view?.me;
    const key = threadPlace(place, channel, root.id);
    const chosen = this.placesNow().get(key)?.level;
    if (chosen) return chosen !== "none";
    if (saved?.inThreads?.includes(key)) return true;
    const loaded = [...(k.screen.messages[channel] ?? []), ...(k.screen.loaded?.[channel] ?? [])];
    // Another may have its number since a failover, and it one beside that.
    const start = loaded.find((m) => numberOf(m) === root.id && m.hash === root.hash);
    if (start) return start.sender === me;
    if (!this.threadStarters.has(key)) void this.threadStarter(place, k, channel, root).then((who) => who === me && hub.push());
    return this.threadStarters.get(key) === me;
  }

  private async threadStarter(place: string, k: Keeper, channel: number, root: ThreadRef): Promise<string | null> {
    const key = threadPlace(place, channel, root.id);
    const known = this.threadStarters.get(key);
    if (known !== undefined) return known;
    this.threadStarters.set(key, undefined);
    const kept = placeOf(place, k);
    const its = (kept && (await history!.between(kept, channel, root.id, root.id + 1, STARTS_LOOKED).catch(() => null))) || [];
    const who = its.find((m) => m.hash === root.hash)?.sender ?? null;
    this.threadStarters.set(key, who);
    return who;
  }

  /// Asks the page to show a notification for message `m` at `place`, when
  /// notifications are on, the message is new and from someone else, and
  /// the place's level asks for it (`levelOf`). A message automod holds back,
  /// or from someone blocked, notifies no one: it shows hidden. The page
  /// shows it only while it isn't looked at.
  notifyOf(place: string, k: Keeper, m: KeptMessage, conversation: boolean) {
    const saved = this.host.saved();
    const notify = saved?.notify;
    const view = k.screen.view;
    if (view && m.sender === view.me && m.thread) this.wroteIn(place, m);
    if (this.host.dnd()) return;
    if (!notify?.on || !view || m.sender === view.me || m.held || this.host.blocked().has(m.sender)) return;
    if (this.host.serverNow(k) - m.serverTime > NOTIFY_FRESH_SECONDS) return;
    const level = levelIn((p) => this.placesNow().get(p), place, m.channel, this.levelOf(place, conversation), Date.now());
    if (level === "none") return;
    const mention = this.host.sessionIn(k)?.mentions_me(m.channel, m.sender, m.text, Date.now()) ?? false;
    const answer = !mention && !!m.thread && this.follows(place, k, m.channel, m.thread);
    if (!mention && !answer && m.thread) {
      const key = threadPlace(place, m.channel, m.thread.id);
      // Turned off in this thread, its replies notify of nothing more.
      if (this.placesNow().get(key)?.level === "none") return;
      if (this.threadStarters.has(key) && this.threadStarters.get(key) === undefined) {
        void this.threadStarter(place, k, m.channel, m.thread).then(() => this.notifyOf(place, k, m, conversation));
        return;
      }
    }
    if (level === "mentions" && !mention && !answer) return;
    if (this.host.strict("hidePush")) {
      this.host.post({ type: "notify", title: APP, body: "Something new arrived.", tag: place, place, conversation, message: m.id });
      return;
    }
    const community = view.community;
    const members = new Map((community?.members ?? []).map((x) => [x.id, x]));
    const who = members.get(m.sender) ?? this.host.formerOf(k, m.sender);
    const sender = this.host.relayedAs(view, m) ?? (who ? this.host.shownName(this.host.formerly(who)) : "Someone");
    let heading: string;
    if (conversation) {
      const name = this.host.conversationTitle(place) ?? sender;
      heading = name === sender ? sender : `${sender} in ${name}`;
    } else {
      const channel = community?.channels.find((c) => c.id === m.channel)?.name ?? "a channel";
      heading = `${sender} in #${channel} (${community?.name ?? this.host.serverName(place)})`;
    }
    const roles = new Map((community?.roles ?? []).map((r) => [r.id, r]));
    // As it reads, without marks and with spoilers kept hidden.
    const text = plain(m.text, true)
      .replace(/<@&(\d+)>/g, (_, id: string) => `@${roles.get(Number(id))?.name ?? "role"}`)
      .replace(/<@([0-9a-f]{64})>/g, (_, id: string) => {
        const x = members.get(id) ?? this.host.formerOf(k, id);
        return `@${x ? this.host.shownName(this.host.formerly(x)) : "someone"}`;
      });
    const files = m.attachments.length;
    // Nothing takes a notification back once the system has ended the app, so
    // what is to disappear isn't shown in one.
    const body = !notify.text || m.disappearsAfter
      ? mention
        ? "Mentioned you"
        : answer
          ? "Answered in a thread"
          : "New message"
      : text.slice(0, 200) || (files ? `Sent ${files === 1 ? "a file" : `${files} files`}` : "New message");
    this.host.post({ type: "notify", title: heading, body, tag: place, place, conversation, message: m.id });
  }

  /// Asks for the wake of `place` as soon as its server would grant one: at
  /// the sign-in, or when the log lists this device, after a join, a founding
  /// or a link. Keeps the place's name up to date from then on.
  wakeDue(place: string, k: Keeper, conversation: boolean) {
    const named = k.wakeName !== undefined && k.wakeName !== this.wakeNameOf(place, k, conversation);
    // Once the events at hand are dealt with, as it goes through the session.
    if (k.wakeAsked === "due" || named) queueMicrotask(() => void this.wake(place, k, conversation));
  }

  /// Signed in: the wake is to be asked for.
  wakeAgain(k: Keeper) {
    k.wakeAsked = "due";
    k.wakeTries = 0;
  }

  /// The server of `place` refused this device's wake: for good, or `again`,
  /// as a move there hasn't landed yet, which takes seconds. Then it is asked
  /// again after 1 s, 2 s and so on, for about two minutes.
  wakeFailed(place: string, k: Keeper, conversation: boolean, again: boolean) {
    k.wakeAsked = "failed";
    const tries = (k.wakeTries = (k.wakeTries ?? 0) + 1);
    if (!again || tries > WAKE_TRIES) {
      this.wakeRefused.add(place);
      return;
    }
    setTimeout(
      () => {
        if (k.wakeAsked === "failed") void this.wake(place, k, conversation);
      },
      1000 * 2 ** (tries - 1),
    );
  }

  /// Gives the server of `place` (a community's host or a conversation's
  /// key) this device's wake at its level, once push is on; with
  /// notifications off or the level "none", takes it away. Asks once per
  /// sign-in and level. A token is made once per place and kept, so a
  /// reconnection renews the same one.
  async wake(place: string, k: Keeper, conversation: boolean) {
    const saved = this.host.saved();
    const notify = saved?.notify;
    const session = k.session;
    if (!notify || !saved?.token || !session?.lists_this_device()) return;
    const level = !notify.on || !notify.push?.on ? "none" : this.levelOf(place, conversation);
    const asks = k.wakeAsked !== undefined && k.wakeAsked !== level;
    if (asks) k.wakeAsked = level;
    if (level === "none") {
      this.wakeRefused.delete(place);
      if (!asks || !notify.tokens[place]) return;
      session.set_wake("", "none", Date.now());
    } else {
      if (!notify.tokens[place]) {
        // The first to ask makes the token.
        if (!asks) return;
        const r = await this.host.authed(saved.token, "POST", "/v1/push/tokens").catch(() => null);
        if (!r?.ok) {
          if (k.wakeAsked === level) k.wakeAsked = "failed";
          return;
        }
        const made = (await r.json()) as { id: string; token: string };
        notify.tokens[place] ??= made.token;
        void this.host.persist();
      }
      // The account or the place went meanwhile, and what names it with it.
      if (!this.host.saved() || !notify.tokens[place]) return;
      const token = notify.tokens[place];
      await this.nameToken(token, place, k, conversation);
      if (!asks || k.session !== session || k.wakeAsked !== level) return;
      // The notice shows only the latest answer.
      this.wakeRefused.delete(place);
      session.set_wake(token, level, Date.now());
    }
    const c = this.host.allConns().find((c) => c === k);
    if (c) this.host.after(c);
    for (const at of this.host.allConns()) for (const s of [...at.spaces.values()]) if (s === k) this.host.afterSpace(at, s);
  }

  /// What a push from `place` calls it.
  wakeNameOf(place: string, k: Keeper, conversation: boolean): string {
    if (!conversation) return k.screen.view?.community?.name ?? this.host.serverName(place);
    return this.host.conversationTitle(place) ?? "a conversation";
  }

  /// What a push with `token`'s id shows: the place's name, kept where the
  /// service worker reads it (it has no other way to know). Where the person
  /// hides what notifications say, or the app is locked and message text is
  /// off, no name is kept, so a locked phone shows none.
  async nameToken(token: string, place: string, k: Keeper, conversation: boolean) {
    const name = (k.wakeName = this.wakeNameOf(place, k, conversation));
    const hidden = this.hidesNames();
    const id = pushId(token);
    // While a mute lasts, the service worker shows its pushes without a sound.
    const until = this.placesNow().get(place)?.until ?? null;
    await this.host.changePushNames((names) => names.put({ id, name: hidden ? null : name, place, conversation, until })).catch(() => {});
  }

  /// Whether the account shares a community or a group with the person `hex`, as
  /// far as this device knows. A request of anyone else stays with the home,
  /// unseen, while strangers may not ask: it shows once they may, or once they
  /// are met.
  isMet(hex: string): boolean {
    const views = this.host.allConns().flatMap((c) => [c.screen.view, ...[...c.spaces.values()].map((s) => s.screen.view)]);
    return views.some((v) => v?.member && v.community?.members.some((m) => !m.former && (m.identity === hex || m.id === hex)));
  }

  /// Whether no name may be kept for the service worker.
  hidesNames(): boolean {
    return this.host.strict("hidePush") || (!!this.host.store()?.isLockSet() && !this.host.saved()?.notify?.text);
  }

  /// Takes the names out of what is kept for the service worker, also of places
  /// that aren't connected now, which `nameToken` comes to only later.
  forgetNames() {
    void this.host
      .changePushNames((names) => {
        const rows = names.openCursor();
        rows.onsuccess = () => {
          const row = rows.result;
          if (!row) return;
          const kept = row.value as { name?: string | null };
          if (kept.name) row.update({ ...kept, name: null });
          row.continue();
        };
      })
      .catch((error: unknown) => console.error("moose: the names push notifications show weren't deleted:", error));
  }

  refusedNames(): string[] {
    return [...this.wakeRefused].map((place) => {
      const title = this.host.conversationTitle(place);
      if (title !== null) return title;
      return this.host.connName(place) ?? this.host.serverName(place);
    });
  }

  /// Every place's wake, again: after a change of settings or of push.
  wakeAll() {
    if (this.hidesNames() && Object.keys(this.host.saved()?.notify?.tokens ?? {}).length > 0) this.forgetNames();
    for (const c of this.host.allConns()) {
      void this.wake(c.host, c.community ?? c, false);
      for (const s of c.spaces.values()) if (s.of === null) void this.wake(s.key, s, true);
    }
  }
}
