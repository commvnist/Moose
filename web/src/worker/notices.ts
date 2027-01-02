// Notifications: levels by place, what notifies a device, unread and mention
// badges' source levels, and the tags this device is woken by while the app is
// closed. It owns the place-choice cache, those tags with the names they are
// shown by, which the service worker reads, and the threads written in or
// looked up. It reads state.ts and the features it needs, calls upwards through the
// hub, and never depends on the page.

import { APP } from "../shared/name";
import { serverName } from "../shared/links";
import { plain } from "../shared/markdown";
import { FOR_GOOD, isMuted, levelIn, threadPlace, wakeChoice, type PlaceEntry } from "../shared/levels";
import { type Push, type Screen, type ThreadRef, type WakeLevel } from "../shared/protocol";
import { keepPushTags, keptPushTags, type KeptMessage, type PushTag, type SavedNotify } from "../shared/store";
import { WakeAsks } from "../shared/wakeAsks";
import { blockedIn } from "./blocking";
import { serverNow, type Conn, type Keeper } from "./conn";
import { hub } from "./hub";
import { blocked, conversationTitle, formerly, formerOf, strict } from "./people";
import { allSpaces, conn, connAt, history, placeOf, saved, store } from "./state";

/// What the notices service asks of the worker around it: what is the
/// worker's own, beside what it calls through the hub.
export interface NoticesHost {
  dnd(): boolean;
}

/// Messages older than this when they arrive (history after a time
/// offline) notify nothing while the app runs: a push told of them.
const NOTIFY_FRESH_SECONDS = 120;

/// How often the tags are worked out though nothing changed: they are for some
/// weeks each.
const ANEW_MS = 12 * 3600 * 1000;

/// A tag as the engine gives it (`wake_tags`).
type WantedTag = Pick<PushTag, "needs" | "urgent" | "period" | "until"> & { tag: string };

/// Threads remembered as written in, and library items as made.
const IN_THREADS = 500;

/// How many messages of one number are looked through for the one a thread is
/// under.
const STARTS_LOOKED = 20;

export class NoticesService {
  private placesKept: { list: PlaceEntry[] | undefined; map: Map<string, PlaceEntry> } = { list: undefined, map: new Map() };
  /// The tags this device is to be woken by, by place: also of conversations
  /// that weren't opened since the app began, as they were kept then.
  private tags: Map<string, PushTag[]> | null = null;
  private reading: Promise<Map<string, PushTag[]>> | null = null;
  /// What each session was last given to leave.
  private readonly left = new WeakMap<object, string>();
  /// The server took none of them.
  private refused = false;
  private workedOutAt = Date.now();
  /// Who started threads whose root isn't loaded, once looked up among the
  /// kept messages; undefined while that is under way.
  readonly threadStarters = new Map<string, string | null | undefined>();
  private readonly workOut = new WakeAsks<Keeper>();
  private readonly leaves = new WakeAsks<Conn>();

  constructor(private readonly host: NoticesHost) {}

  notifySettings(): SavedNotify | null {
    if (!saved) return null;
    return (saved.notify ??= { on: false, text: true, levels: {}, push: null });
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
  /// the next one comes.
  private keepThread(place: string, channel: number, root: number) {
    const key = threadPlace(place, channel, root);
    const list = saved!.inThreads ?? [];
    if (list.at(-1) === key) return;
    saved!.inThreads = [...list.filter((other) => other !== key), key].slice(-IN_THREADS);
    const c = connAt(place);
    if (c) this.wakeDue(c.host, c, false);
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
    const start = loaded.find((m) => m.id === root.id && m.hash === root.hash);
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
      if (m.thread) this.keepThread(place, m.channel, m.thread.id);
      // A library's item is followed by who made it, also with the app closed.
      else if (channel?.library) this.keepThread(place, m.channel, m.id);
    }
    if (this.host.dnd()) return;
    if (!notify?.on || !view || m.sender === view.me || m.held || blocked().has(m.sender)) return;
    if (serverNow(k) - m.serverTime > NOTIFY_FRESH_SECONDS) return;
    const level = levelIn((p) => this.placesNow().get(p), place, m.channel, this.levelOf(place, conversation), Date.now());
    if (level === "none") return;
    const mention = k.session?.mentions_me(m.channel, m.sender, m.text, Date.now()) ?? false;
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
    if (strict("hidePush")) {
      postMessage({ type: "notify", title: APP, body: "Something new arrived.", tag: place, place, conversation, message: m.id } satisfies Push);
      return;
    }
    const community = view.community;
    const members = new Map((community?.members ?? []).map((x) => [x.id, x]));
    const who = members.get(m.sender) ?? formerOf(k, m.sender);
    const sender = who ? formerly(who).name : "Someone";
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
        return `@${x ? formerly(x).name : "someone"}`;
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

  /// Something changed at `place`, and with it perhaps what wakes this device:
  /// worked out again soon.
  wakeDue(place: string, k: Keeper, conversation: boolean) {
    if (this.pushes()) this.workOut.soon(k, () => void this.wake(place, k, conversation));
  }

  /// The server didn't take the tags.
  wakeFailed() {
    this.refused = true;
  }

  isRefused(): boolean {
    return this.refused;
  }

  /// Whether pushes are on here.
  private pushes(): boolean {
    return !!saved?.notify?.on && !!saved.notify.push?.on;
  }

  /// Whether the server is to wake this device for anything.
  isWoken(): boolean {
    return this.pushes() && [...(this.tags?.values() ?? [])].some((tags) => tags.length > 0);
  }

  private async tagsNow(): Promise<Map<string, PushTag[]>> {
    this.reading ??= keptPushTags().catch((error: unknown) => {
      console.error("moose: what pushes show can't be read:", error);
      return new Map<string, PushTag[]>();
    });
    return (this.tags ??= await this.reading);
  }

  /// Works out which tags wake this device for `place` (a community's host or a
  /// conversation's key) at its level, with the channels and threads chosen
  /// there, once push is on, and leaves them with the server; none with
  /// notifications off, or where nothing is to notify.
  async wake(place: string, k: Keeper, conversation: boolean) {
    const tags = await this.tagsNow();
    const account = saved;
    if (!account?.notify || !k.session || !k.screen.view) return;
    let wanted: WantedTag[] = [];
    if (this.pushes() && !k.screen.view.removed) {
      const libraries = new Set(k.screen.view.community?.channels.filter((c) => c.library).map((c) => c.id));
      const choice = wakeChoice(account.places ?? [], account.inThreads ?? [], libraries, place, this.levelOf(place, conversation), Date.now());
      const all = k.session.wake_tags(JSON.stringify(choice), Date.now());
      // Not known yet: what was left before stays.
      if (all === undefined) return;
      wanted = JSON.parse(all) as WantedTag[];
    }
    const name = this.hidesNames() ? null : this.wakeNameOf(place, k, conversation);
    await this.keepTags(tags, place, wanted.map(({ tag, needs, urgent, period, until }) => ({ id: tag, name, place, conversation, until, needs, urgent, period })));
  }

  /// Keeps `now` as the tags of `place`, where the service worker reads them (it
  /// has no other way to know what a push is of), and then leaves them.
  private async keepTags(tags: Map<string, PushTag[]>, place: string, now: PushTag[]) {
    if (JSON.stringify(tags.get(place) ?? []) !== JSON.stringify(now)) {
      if (now.length > 0) tags.set(place, now);
      else tags.delete(place);
      await keepPushTags(place, now).catch((error: unknown) => console.error("moose: what pushes show wasn't kept:", error));
    }
    const c = conn;
    if (!c?.session) return;
    // Turned off, or given for the first time, they don't wait.
    if (!this.pushes() || !this.left.has(c.session)) this.leave(c);
    else this.leaves.soon(c, () => this.leave(c));
  }

  /// Leaves the tags of all places with the server.
  private leave(c: Conn) {
    if (!saved?.notify || !c.session || !this.tags) return;
    const all = this.pushes() ? [...this.tags.values()].flat() : null;
    const told = JSON.stringify(all?.map(({ id, needs, urgent, period }) => ({ tag: id, needs, urgent, period })) ?? null);
    if (this.left.get(c.session) === told) return;
    this.left.set(c.session, told);
    this.refused = false;
    c.session.leave_tags(all ? told : undefined, Date.now());
    hub.after(c);
  }

  /// `place` is gone from here: nothing of it wakes this device.
  async forgetPlace(place: string) {
    const tags = await this.tagsNow();
    if (tags.has(place)) await this.keepTags(tags, place, []);
  }

  /// What a push from `place` calls it.
  wakeNameOf(place: string, k: Keeper, conversation: boolean): string {
    if (!conversation) return k.screen.view?.community?.name ?? serverName(place);
    return conversationTitle(place) ?? "a conversation";
  }

  /// The page goes out of sight, and may be closed: whoever is to hear of what
  /// was just sent is woken now.
  wakeOthersNow() {
    const c = conn;
    if (!c) return;
    c.session?.wake_now(Date.now());
    hub.after(c);
    for (const s of [...c.spaces.values()]) {
      s.session?.wake_now(Date.now());
      hub.afterSpace(c, s);
    }
  }

  /// Whether the account shares a community or a group with the person `hex`, as
  /// far as this device knows. A request of anyone else stays with the home,
  /// unseen, while strangers may not ask: it shows once they may, or once they
  /// are met.
  isMet(hex: string): boolean {
    const views = [conn?.screen.view, ...allSpaces().map((s) => s.screen.view)];
    return views.some((v) => v?.member && v.community?.members.some((m) => !m.former && m.id === hex));
  }

  /// Whether no name may be kept for the service worker.
  hidesNames(): boolean {
    return strict("hidePush") || (!!store?.isLockSet() && !saved?.notify?.text);
  }

  /// Takes the names out of what is kept for the service worker, also of places
  /// that aren't connected now.
  private async forgetNames() {
    const tags = await this.tagsNow();
    for (const [place, kept] of tags) {
      if (kept.every((tag) => tag.name === null)) continue;
      const nameless = kept.map((tag) => ({ ...tag, name: null }));
      tags.set(place, nameless);
      await keepPushTags(place, nameless).catch((error: unknown) => console.error("moose: the names push notifications show weren't deleted:", error));
    }
  }

  /// What wakes this device, for every place again: after a change of settings or
  /// of push.
  async wakeAll() {
    this.workedOutAt = Date.now();
    if (this.hidesNames()) await this.forgetNames();
    if (!this.pushes()) for (const place of [...(await this.tagsNow()).keys()]) await this.forgetPlace(place);
    if (conn) void this.wake(conn.host, conn, false);
    for (const s of allSpaces()) void this.wake(s.key, s, true);
  }

  /// Looks whether it is time for the tags of the next weeks.
  wakeInTime() {
    if (this.pushes() && Date.now() - this.workedOutAt > ANEW_MS) void this.wakeAll();
  }
}
