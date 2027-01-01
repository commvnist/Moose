// Notifications: levels by place, what notifies a device, unread and mention
// badges' source levels, and the push subscription each place asks its server
// for. It owns the place-choice cache, the set of wakes refused and the push
// names it keeps for the service worker, with the threads written in or looked
// up. It reads state.ts and the features it needs, calls upwards through the
// hub, and never depends on the page.

import { APP } from "../shared/name";
import { b64, unb64 } from "../shared/bytes";
import { serverName } from "../shared/links";
import { plain } from "../shared/markdown";
import { shownName } from "../shared/names";
import { numberOf } from "../shared/rich";
import { FOR_GOOD, isMuted, levelIn, NO_PLACES, threadPlace, wakePlaces, type PlaceEntry } from "../shared/levels";
import { type Push, type Screen, type ThreadRef, type WakeLevel } from "../shared/protocol";
import { changePushNames, type SavedNotify, type KeptMessage } from "../shared/store";
import { WakeAsks } from "../shared/wakeAsks";
import { blockedIn } from "./blocking";
import { serverNow, type Keeper } from "./conn";
import { hub } from "./hub";
import { blocked, conversationTitle, formerly, formerOf, relayedAs, strict } from "./people";
import { allConns, conns, history, placeOf, saved, sessionIn, store } from "./state";

/// What the notices service asks of the worker around it: what is the
/// worker's own, beside what it calls through the hub.
export interface NoticesHost {
  dnd(): boolean;
  authed(token: string, method: string, path: string): Promise<Response>;
}

/// Messages older than this when they arrive (history after a time
/// offline) notify nothing while the app runs: a push told of them.
const NOTIFY_FRESH_SECONDS = 120;

/// How often a wake refused for a move that hasn't landed yet is asked again.
const WAKE_TRIES = 7;

/// Threads remembered as started or written in.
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
  /// Asks for a wake whose list of places alone changed.
  private readonly listAsks = new WakeAsks<Keeper>();

  constructor(private readonly host: NoticesHost) {}

  notifySettings(): SavedNotify | null {
    if (!saved) return null;
    return (saved.notify ??= { on: false, text: true, levels: {}, push: null, tokens: {} });
  }

  /// Every choice that stands, by place: the same map until one changes.
  placesNow(): Map<string, PlaceEntry> {
    const list = saved?.places;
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
    const own = this.placesNow().get(place);
    if (own?.until === FOR_GOOD) return "none";
    if (!conversation) return own?.level ?? saved?.notify?.levels[place] ?? "mentions";
    const entry = saved?.conversations.find((e) => e.conversation === place);
    return entry && blockedIn(entry) ? "none" : (own?.level ?? "all");
  }

  placeChoices(): Screen["places"] {
    const now = Date.now();
    return Object.fromEntries(
      [...this.placesNow().values()].map((e) => [e.place, { level: e.level ?? null, muted: isMuted(e, now) ? e.until! : null }]),
    );
  }

  /// Keeps that this account started or wrote in the thread under message
  /// `root`: the reply, or the start, may be too far back to be loaded when
  /// the next one comes, and with the app closed the server goes by this.
  /// `wrote`: it did just now, which keeps it the longest.
  private keepThread(place: string, channel: number, root: number, wrote: boolean) {
    const key = threadPlace(place, channel, root);
    const list = saved!.inThreads ?? [];
    if (list.at(-1) === key || (!wrote && list.includes(key))) return;
    saved!.inThreads = [...list.filter((other) => other !== key), key].slice(-IN_THREADS);
    const c = conns.get(place);
    // Once the events at hand are dealt with, as it goes through the session.
    if (c) queueMicrotask(() => void this.wake(c.host, c.community ?? c, false));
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
    const notify = saved?.notify;
    const view = k.screen.view;
    if (view && !conversation && m.sender === view.me) {
      const channel = view.community?.channels.find((c) => c.id === m.channel);
      if (m.thread) this.keepThread(place, m.channel, m.thread.id, true);
      // A forum's post and a library's item are followed by who made them.
      else if (channel?.forum || channel?.library) this.keepThread(place, m.channel, numberOf(m), true);
    }
    if (this.host.dnd()) return;
    if (!notify?.on || !view || m.sender === view.me || m.held || blocked().has(m.sender)) return;
    if (serverNow(k) - m.serverTime > NOTIFY_FRESH_SECONDS) return;
    const level = levelIn((p) => this.placesNow().get(p), place, m.channel, this.levelOf(place, conversation), Date.now());
    if (level === "none") return;
    const mention = sessionIn(k)?.mentions_me(m.channel, m.sender, m.text, Date.now()) ?? false;
    const answer = !mention && !!m.thread && this.follows(place, k, m.channel, m.thread);
    // Also one followed as this account started it, which nothing else keeps.
    if (answer) this.keepThread(place, m.channel, m.thread!.id, false);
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
    if (strict("hidePush")) {
      postMessage({ type: "notify", title: APP, body: "Something new arrived.", tag: place, place, conversation, message: m.id } satisfies Push);
      return;
    }
    const community = view.community;
    const members = new Map((community?.members ?? []).map((x) => [x.id, x]));
    const who = members.get(m.sender) ?? formerOf(k, m.sender);
    const sender = relayedAs(view, m) ?? (who ? shownName(formerly(who)) : "Someone");
    let heading: string;
    if (conversation) {
      const name = conversationTitle(place) ?? sender;
      heading = name === sender ? sender : `${sender} in ${name}`;
    } else {
      const channel = community?.channels.find((c) => c.id === m.channel)?.name ?? "a channel";
      heading = `${sender} in #${channel} (${community?.name ?? serverName(place)})`;
    }
    const roles = new Map((community?.roles ?? []).map((r) => [r.id, r]));
    // As it reads, without marks and with spoilers kept hidden.
    const text = plain(m.text, true)
      .replace(/<@&(\d+)>/g, (_, id: string) => `@${roles.get(Number(id))?.name ?? "role"}`)
      .replace(/<@([0-9a-f]{64})>/g, (_, id: string) => {
        const x = members.get(id) ?? formerOf(k, id);
        return `@${x ? shownName(formerly(x)) : "someone"}`;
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
    postMessage({ type: "notify", title: heading, body, tag: place, place, conversation, message: m.id } satisfies Push);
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
  /// key) this device's wake at its level, with the channels and threads
  /// chosen there, once push is on; with notifications off, or nothing to
  /// notify of, takes it away. Asks once per sign-in and change, and for a
  /// change of the chosen places alone at most every 10 seconds (`gathered`:
  /// that wait is over). A token is made once per place and kept, so a
  /// reconnection renews the same one.
  async wake(place: string, k: Keeper, conversation: boolean, gathered = false) {
    const account = saved;
    const notify = account?.notify;
    const session = k.session;
    if (!notify || !account?.token || !session?.lists_this_device()) return;
    const on = notify.on && !!notify.push?.on;
    const level = on ? this.levelOf(place, conversation) : "none";
    // Nothing of it leaves the device while no push would come of it.
    const places = on && !conversation ? wakePlaces(account.places ?? [], account.inThreads ?? [], place, Date.now()) : NO_PLACES;
    // A wake at "none" stands only for channels that notify by a level of their own.
    const wanted = level !== "none" || places.channels.some((c) => c.level !== "none");
    const told = wanted ? { level, places: JSON.stringify(places) } : { level: "off", places: JSON.stringify(NO_PLACES) };
    const before = k.wakeTold;
    const again = k.wakeAsked === "due" || k.wakeAsked === "failed";
    let asks = k.wakeAsked !== undefined && (again || before?.level !== told.level || before.places !== told.places);
    if (asks && !again && !gathered && before?.level === told.level) {
      this.listAsks.soon(k, () => void this.wake(place, k, conversation, true));
      asks = false;
    }
    // What is set there, by which the worker knows whether one is: "mentions"
    // also stands for a wake of some channels alone.
    const set = wanted ? (level === "none" ? "mentions" : level) : "none";
    if (asks) {
      k.wakeAsked = set;
      k.wakeTold = told;
      this.listAsks.asked(k);
    }
    if (!wanted) {
      this.wakeRefused.delete(place);
      if (!asks || !notify.tokens[place]) return;
      session.set_wake("", "none", told.places, Date.now());
    } else {
      if (!notify.tokens[place]) {
        // The first to ask makes the token.
        if (!asks) return;
        const r = await this.host.authed(account.token, "POST", "/v1/push/tokens").catch(() => null);
        if (!r?.ok) {
          if (k.wakeTold === told) k.wakeAsked = "failed";
          return;
        }
        const made = (await r.json()) as { id: string; token: string };
        notify.tokens[place] ??= made.token;
        void hub.persist();
      }
      // The account or the place went meanwhile, and what names it with it.
      if (!saved || !notify.tokens[place]) return;
      const token = notify.tokens[place];
      await this.nameToken(token, place, k, conversation);
      if (!asks || k.session !== session || k.wakeTold !== told || k.wakeAsked !== set) return;
      // The notice shows only the latest answer.
      this.wakeRefused.delete(place);
      session.set_wake(token, level, told.places, Date.now());
    }
    const c = allConns().find((c) => c === k);
    if (c) hub.after(c);
    for (const at of allConns()) for (const s of [...at.spaces.values()]) if (s === k) hub.afterSpace(at, s);
  }

  /// What a push from `place` calls it.
  wakeNameOf(place: string, k: Keeper, conversation: boolean): string {
    if (!conversation) return k.screen.view?.community?.name ?? serverName(place);
    return conversationTitle(place) ?? "a conversation";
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
    await changePushNames((names) => names.put({ id, name: hidden ? null : name, place, conversation, until })).catch(() => {});
  }

  /// Whether the account shares a community or a group with the person `hex`, as
  /// far as this device knows. A request of anyone else stays with the home,
  /// unseen, while strangers may not ask: it shows once they may, or once they
  /// are met.
  isMet(hex: string): boolean {
    const views = allConns().flatMap((c) => [c.screen.view, ...[...c.spaces.values()].map((s) => s.screen.view)]);
    return views.some((v) => v?.member && v.community?.members.some((m) => !m.former && (m.identity === hex || m.id === hex)));
  }

  /// Whether no name may be kept for the service worker.
  hidesNames(): boolean {
    return strict("hidePush") || (!!store?.isLockSet() && !saved?.notify?.text);
  }

  /// Takes the names out of what is kept for the service worker, also of places
  /// that aren't connected now, which `nameToken` comes to only later.
  forgetNames() {
    void changePushNames((names) => {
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
      const title = conversationTitle(place);
      if (title !== null) return title;
      return conns.get(place)?.screen.view?.community?.name ?? serverName(place);
    });
  }

  /// Every place's wake, again: after a change of settings or of push.
  wakeAll() {
    if (this.hidesNames() && Object.keys(saved?.notify?.tokens ?? {}).length > 0) this.forgetNames();
    for (const c of allConns()) {
      void this.wake(c.host, c.community ?? c, false);
      for (const s of c.spaces.values()) if (s.of === null) void this.wake(s.key, s, true);
    }
  }
}
