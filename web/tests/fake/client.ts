// Stands in for src/client.ts: the page as it is, on a made-up community
// whose history is as long as asked for (`?n=`), read through the worker's
// own window over it (src/reading.ts) and told of what changes as the
// worker tells it (src/changes.ts). It answers only what a conversation
// asks; whoever tests with it drives the rest through `window.fake`.

import { strictOf } from "../../src/shared/strict";
import { apply, Sent, tell } from "../../src/shared/changes";
import type { Action, Channel, ChatMessage, Draft, FileInfo, Member, PendingMessage, Push, Request, Screen, UploadChip } from "../../src/shared/protocol";
import { roomFor } from "../../src/pictures";
import { ForumReading, type Answer } from "../../src/forum";
import { entryOf, PostIndex, threadOf, type Cursor } from "../../src/shared/postIndex";
import { Reading } from "../../src/shared/reading";
import type { History, KeptMessage, KeptReplies } from "../../src/shared/store";
import { ThreadReading, type ThreadAnswer } from "../../src/thread";

const asked = new URLSearchParams(location.search);
const LENGTH = Number(asked.get("n") ?? 300);
/// How many members and channels, for a large community.
const MEMBERS = Number(asked.get("members") ?? 6);
const CHANNELS = Number(asked.get("channels") ?? 2);
/// "plain" for text alone, "every" for messages of every kind, "forum" for a
/// forum of as many posts, the later ones with replies this device never had.
const KIND = asked.get("kind") ?? "every";
const FORUM = KIND === "forum";
const UNREAD = Number(asked.get("unread") ?? 0);
const START = Math.floor(Date.now() / 1000) - (LENGTH + 5) * 60;

const who = (n: number) => n.toString(16).padStart(64, "0");
const ME = who(1);
const NAMES = ["Alex Reyes", "Maren Holt", "Jun", "Priya Raman", "Bartholomew Featherstonehaugh-Cholmondeley", "أميرة حداد"];
const members: Member[] = Array.from({ length: MEMBERS }, (_, i) => NAMES[i] ?? `Member ${i + 1}`).map((name, i) => ({
  id: who(i + 1),
  identity: who(i + 1),
  memberKey: false,
  name,
  address: `member${i + 1}@example.com`,
  nickname: "",
  owner: i === 0,
  roles: [],
  timeoutUntil: 0,
  online: i < NAMES.length || i % 3 === 0,
  joinedAt: 1,
  unverified: false,
  bot: null,
}));

// -- The messages --------------------------------------------------------------

const WORDS = "the quick brown fox jumps over a lazy dog while seven wizards mix pale juice and argue about calls maps trains rain music".split(" ");
const CODE = "```ts\nexport function total(items: Item[]): number {\n  // A long line, which scrolls by itself: it is never broken over two, whatever the width of the window\n  return items.reduce((sum, item) => sum + item.price, 0);\n}\n```";

/// A number from 0 to 1 that belongs to message `id`, the same each time.
function chance(id: number, salt: number): number {
  let x = (id * 2654435761 + salt * 40503) >>> 0;
  x = Math.imul(x ^ (x >>> 15), 2246822519) >>> 0;
  x = Math.imul(x ^ (x >>> 13), 3266489917) >>> 0;
  return ((x ^ (x >>> 16)) >>> 0) / 2 ** 32;
}

function words(id: number, count: number): string {
  return Array.from({ length: count }, (_, i) => WORDS[Math.floor(chance(id, i + 10) * WORDS.length)]).join(" ");
}

type Kept = KeptMessage;
const file = (name: string, type: string, size: number, width?: number, height?: number): Kept["attachments"][number] => {
  const room = roomFor(width, height);
  return { blob: "", name, type, size, readSecret: "", key: "", ...(room ? { room } : {}) };
};

/// Message `id`, made from its number alone, so a history of any length
/// takes no room until it is read.
function made(id: number): Kept {
  const kind = id % 24;
  const m: Kept = {
    id,
    channel: 1,
    sender: who(1 + Math.floor(chance(Math.floor(id / 3), 1) * NAMES.length)),
    sentAt: START + id * 60,
    serverTime: START + id * 60,
    text: words(id, 3 + Math.floor(chance(id, 2) ** 2 * 40)),
    attachments: [],
    ref: `ref${id}`,
    hash: `hash${id}`,
  };
  if (FORUM) {
    m.title = words(id + 7, 2 + (id % 6));
    if (id % 3 === 0) Object.assign(m, { replies: 1 + (id % 7), lastReplyAt: m.serverTime + 30, lastReply: 0 });
    return m;
  }
  if (KIND === "plain") return m;
  if (kind === 2) m.text = Array.from({ length: 6 }, (_, i) => words(id + i, 60)).join("\n\n");
  else if (kind === 4) m.text = `${words(id, 6)}\n${CODE}`;
  else if (kind === 6) {
    m.text = "";
    m.attachments = [file(`photo-${id}.png`, "image/png", 90_000, 800 + (id % 7) * 200, 600 + (id % 5) * 300)];
  } else if (kind === 8) m.attachments = [file(`minutes of the meeting about the long and winding road, final version ${id}.pdf`, "application/pdf", 482_133)];
  else if (kind === 9) {
    m.replyTo = id - 5;
    m.targetRef = `ref${id - 5}`;
  } else if (kind === 11 || kind === 12) {
    m.text = "";
    m.reaction = { target: id - (kind === 11 ? 4 : 5), emoji: "👍", remove: false };
    m.targetRef = `ref${m.reaction.target}`;
  } else if (kind === 14) m.text = "مرحبا، هل يمكننا الحديث عن الموعد غدا؟ أظن أن الساعة العاشرة مناسبة للجميع.";
  else if (kind === 15) m.text = "🎉🎉👩🏽‍🚀";
  else if (kind === 17) m.thread = { id: id - 1, hash: `hash${id - 1}`, time: START + (id - 1) * 60 } as ChatMessage["thread"];
  else if (kind === 19) m.text = `> ${words(id, 8)}\n**${words(id, 3)}** and \`code\`, see https://example.com/${id}\n- one\n- two`;
  else if (kind === 21) m.attachments = [file(`unmeasured-${id}.png`, "image/png", 120_000)];
  else if (kind === 22) m.attachments = [file(`voice-${id}.mp3`, "audio/mpeg", 220_000)];
  return m;
}

/// Messages since, and those changed or gone.
const later: Kept[] = [];
const gone = new Set<number>();
const last = () => later.at(-1)?.id ?? LENGTH;
const kept = (id: number): Kept | null => (id < 1 || gone.has(id) ? null : id <= LENGTH ? made(id) : (later[id - LENGTH - 1] ?? null));
const between = (from: number, to: number) => {
  const out: Kept[] = [];
  for (let id = Math.max(from, 1); id <= Math.min(to, last()); id++) {
    const m = kept(id);
    if (m) out.push(m);
  }
  return out;
};
/// What store.ts answers, from the numbers above.
const history = {
  earlier: async (_p: unknown, _c: number, before: number, count: number) => {
    const to = Math.min(before - 1, last());
    return { messages: between(to - count + 1, to), more: to - count >= 1 };
  },
  later: async (_p: unknown, _c: number, after: number, before: number, count: number) => {
    const to = Math.min(after + count, before - 1, last());
    return { messages: between(after + 1, to), more: to < Math.min(before - 1, last()) };
  },
  some: async (_p: unknown, _c: number, ids: number[]) => ids.map(kept).filter((m) => m !== null),
  count: async (_p: unknown, _c: number, before: number, after = 0) => Math.max(0, Math.min(before - 1, last()) - Math.max(after, 0)),
  idAt: async (_p: unknown, _c: number, rank: number) => (rank < last() ? Math.max(1, rank + 1) : null),
  /// The forum as the store lists it (postIndex.ts), from memory.
  posts: async (_p: unknown, _c: number, after: Cursor | null, count: number, newest?: boolean) => {
    const { posts, more } = await (await forum()).page(after, count, newest);
    return { ...(await somePosts(posts.map(([, id]) => id))), next: more ? posts.at(-1)! : null, partial: false };
  },
  somePosts: async (_p: unknown, _c: number, ids: number[]) => somePosts(ids),
  told: async () => [],
  inThread: (_p: unknown, _c: number, root: { id: number; hash: string }): KeptReplies => {
    const thread = threadOf(root);
    const page = async (after: number, before: number, count: number, last: boolean) => {
      const { ids, more } = await (await forum()).replies(thread, after, before, count, last);
      const changes = await (await forum()).changesOf(ids);
      return { messages: ids.map((id) => kept(id)!), changes: changes.map((id) => kept(id)!), more };
    };
    return {
      some: async (_, __, ids) => ids.map(kept).filter((m) => m !== null),
      earlier: (_, __, before, count) => page(0, before, count, true),
      later: (_, __, after, before, count) => page(after, before, count, false),
      count: async (_, __, before, after = 0) => (await forum()).count(thread, after, before),
      through: async () => {},
      idAt: async (_, __, rank) => (await page(0, Infinity, rank + 1, false)).messages[rank]?.id ?? null,
    };
  },
} as unknown as History;

let index: Promise<PostIndex> | null = null;
const forum = () =>
  (index ??= (async () => {
    const made = PostIndex.inMemory();
    await made.change(new Map(between(1, last()).map((m) => [m.id, { entry: entryOf(m) }])));
    return made;
  })());
async function somePosts(ids: number[]) {
  const all = await forum();
  const posts = (await Promise.all(ids.map((id) => all.listed(id)))).flatMap((l) => (l ? [{ ...kept(l.id)!, replies: l.replies, lastReplyAt: l.lastReplyAt, lastReply: l.lastReply, here: l.here }] : []));
  return { posts, changes: [], total: await all.total() };
}

// -- The screen -------------------------------------------------------------------

const channel = (id: number, name: string): Channel => ({
  id,
  name,
  topic: "",
  kind: "text",
  forum: FORUM && id === 1,
  category: null,
  position: id,
  canView: true,
  canSend: true,
  canMentionEveryone: true,
  canAttach: true,
  canManageMessages: true,
  canConnect: true,
  canSpeak: true,
  canVideo: true,
  canShareScreen: true,
  slowmode: 0,
  slowmodeExempt: true,
  slowWait: 0,
  voice: [],
  callStarted: null,
  overwrites: [],
  synced: true,
  viewers: null,
});

const shown = (m: Kept): ChatMessage => ({
  ...m,
  attachments: m.attachments.map(({ readSecret: _, key: __, ...f }): FileInfo => f),
});

const screen: Screen = {
  status: null,
  blocked: { keys: [], people: [] },
  places: {},
  strict: strictOf([]),
  host: location.host,
  servers: [
    { host: location.host, name: "Perf", connection: "online", unread: false, mentions: 0, home: true, member: true, out: null, confirmed: true },
  ] as unknown as Screen["servers"],
  connection: "online",
  view: {
    me: ME,
    member: true,
    removed: false,
    reading: false, hubClears: true, serverAhead: 0, newestSent: 0,
    community: {
      name: "Perf",
      root: "root",
      namesKey: null,
      channels: [channel(1, "general"), channel(2, "design"), ...Array.from({ length: CHANNELS - 2 }, (_, i) => channel(i + 3, `room-${i + 3}`))],
      categories: [],
      members,
      roles: [{ id: 1, name: "everyone", color: 0, permissions: 0x70060, everyone: true, hoist: false, mentionable: true }],
      bans: [],
      invited: [],
      replicasOnHomes: true,
      replicaServers: [],
      verification: "none",
      automod: [],
      verifyWait: 0,
      moderates: false,
      revealingInvites: 0, messageTimer: 0, mayChangeTimer: false,
      offeredTo: null,
      permissions: 0x70060,
      webhooks: [],
    },
  },
  messages: {
    1: FORUM ? [] : between(LENGTH - 199, LENGTH).map(shown),
    2: KIND === "none" ? [] : between(LENGTH - 60, LENGTH).map((m) => ({ ...shown(m), channel: 2 })),
  },
  badges: UNREAD ? { 1: { count: UNREAD, mentions: 0 } } : {},
  former: {},
  loaded: {},
  goneThread: null,
  pins: { 1: [], 2: [] },
  pending: [],
  uploads: [],
  ready: [1, 2],
  waiting: [],
  awaits: {},
    lacking: [],
  earlier: [],
  spans: {},
  inviteLink: null,
  callCheck: false,
  recovery: null,
  recoveryUntil: 0,
    recoveryState: "held",
    wrote: true,
    recoveryCopied: null,
  vaultLocked: "unknown",
  renamed: null,
  stuckIn: [],
  keyTakenIn: [],
  warning: null,
  warningEnds: false,
  repairable: null,
  storageFails: null,
  signIn: null,
  startedOver: false,
  notice: null,
  halted: null,
  joinWaits: null,
    joinsAgain: false,
  moveWaits: {},
  failures: 0,
  reports: null,
  closedReports: [],
  atHome: false,
  contacts: { verified: [], changed: [] },
  home: null,
  notify: null,
  copies: null,
  moved: false,
};

/// What the server says of a forum's posts from `before` on; null while it
/// doesn't answer.
let askPosts: (before: number) => Promise<Answer | null> = async () => (asked.has("unanswered") ? null : { next: 0, posts: [] });
/// And of the messages of the open thread.
let askThread: (before: number) => Promise<ThreadAnswer | null> = async () => ({ next: 0, ids: [], had: [] });
let thread: ThreadReading | null = null;
function openThread(of: number, id: number) {
  const root = { id, hash: kept(id)!.hash! };
  reading(of).open(id);
  const mine = (list: ChatMessage[]) => {
    const replies = new Set(list.filter((m) => m.thread?.id === id).map((m) => m.id));
    return (m: ChatMessage) => replies.has(m.id) || replies.has(m.reaction?.target ?? m.vote?.target ?? m.edit?.target ?? -1);
  };
  const shelf = shelfOf(of);
  const opened: ThreadReading = new ThreadReading({
    ...shelf,
    root,
    history: history.inThread(shelf.place, of, root),
    list: () => shelf.list().filter(mine(shelf.list())),
    setList: (next) => {
      const its = mine(shelf.list());
      shelf.setList([...shelf.list().filter((m) => !its(m)), ...next].sort((a, b) => a.id - b.id));
    },
    live: () => thread === opened,
    changed: (span) => {
      screen.threadSpan = span;
      push();
    },
    ask: (before) => askThread(before),
    again: () => {},
  });
  thread = opened;
  void opened.start();
}
const readings = new Map<number, Reading | ForumReading>();
const shelfOf = (of: number) => {
    const list = () => screen.messages[of] ?? [];
    return {
        history,
        place: { where: "", root: "" },
        channel: of,
        list,
        setList: (next: ChatMessage[]) => void (screen.messages[of] = next),
        add: (m: Kept) => {
          const was = list();
          if (was.some((x) => x.id === m.id)) return;
          const at = was.findIndex((x) => x.id > m.id);
          const message = { ...shown(m), channel: of };
          screen.messages[of] = at < 0 ? [...was, message] : [...was.slice(0, at), message, ...was.slice(at)];
        },
        readTo: () => LENGTH - UNREAD,
        live: () => true,
        changed: (span: Screen["spans"][number]) => {
          screen.spans = { ...screen.spans, [of]: span };
          push();
        },
    };
};
function reading(of: number): Reading | ForumReading {
  let r = readings.get(of);
  if (!r) {
    const shelf = shelfOf(of);
    r = FORUM && of === 1 ? new ForumReading({ ...shelf, ask: (before) => askPosts(before), fetch: () => {}, headlines: () => {} }) : new Reading(shelf, shelf.list()[0]?.id ?? 1);
    readings.set(of, r);
  }
  return r;
}

const sent = new Sent();
const listeners = new Set<(s: Screen) => void>();
let told: Screen | null = null;
/// Once the page has heard all that was pushed.
let heard = Promise.resolve();
/// As from the worker: later, and as a copy of what changed.
function push() {
  const change = sent.change(screen);
  if (!change) return;
  const copy = structuredClone(change);
  heard = new Promise((done) =>
    setTimeout(() => {
      told = apply(told, copy);
      tell(listeners, told);
      done();
    }, 0),
  );
}

let held: (() => void)[] | null = null;
/// What each message sent waits for, and those that do.
let waits: PendingMessage["waits"];
let taking: ((why?: string) => void)[] | null = null;
const waiting = new Map<string, { uploads: UploadChip[]; go: () => void }>();
/// The server refuses what is sent.
let failing = false;
/// Why the worker takes nothing to send.
let refused = "";
/// What the worker answers to requests this doesn't know.
let answers: Partial<Record<Request["op"], unknown>> = {};
/// The requests that come to no answer, each with what is said of it.
let lost: Partial<Record<Request["op"], string>> = {};
const again = new Map<string, () => void>();
function arrive(m: Partial<Kept>) {
  const id = last() + 1;
  const now = Math.floor(Date.now() / 1000);
  const full: Kept = { id, channel: 1, sender: who(2), sentAt: now, serverTime: now, text: "", attachments: [], ref: `ref${id}`, hash: `hash${id}`, ...m };
  later.push(full);
  index = null;
  screen.messages[full.channel] = [...(screen.messages[full.channel] ?? []), { ...shown(full), ...(m.sentKey ? { sentKey: m.sentKey } : {}) }];
  readings.get(full.channel)?.arrived(full);
  thread?.arrived(full);
  push();
  return id;
}

/// Half a second of a tone.
function sound(): Blob {
  const rate = 8000;
  const wave = new DataView(new ArrayBuffer(44 + rate));
  [0x52494646, 0, 0x57415645, 0x666d7420].forEach((n, i) => wave.setUint32(i * 4, n));
  wave.setUint32(4, 36 + rate, true);
  wave.setUint32(16, 16, true);
  wave.setUint16(20, 1, true);
  wave.setUint16(22, 1, true);
  wave.setUint32(24, rate, true);
  wave.setUint32(28, rate * 2, true);
  wave.setUint16(32, 2, true);
  wave.setUint16(34, 16, true);
  wave.setUint32(36, 0x64617461);
  wave.setUint32(40, rate, true);
  for (let i = 0; i < rate / 2; i++) wave.setInt16(44 + i * 2, Math.sin(i / 3) * 3000, true);
  return new Blob([wave.buffer], { type: "audio/mpeg" });
}

async function pictureOf(id: number, index: number): Promise<Blob> {
  const f = kept(id)!.attachments[index];
  const own = fake.files[f.name];
  if (own) return new Blob([Uint8Array.from(atob(own), (c) => c.charCodeAt(0))], { type: f.type });
  if (f.type.startsWith("audio/")) return sound();
  const canvas = new OffscreenCanvas(f.room?.width ?? 400, f.room?.height ?? 900);
  const c = canvas.getContext("2d")!;
  c.fillStyle = `hsl(${(id * 47) % 360} 60% 45%)`;
  c.fillRect(0, 0, canvas.width, canvas.height);
  c.fillStyle = "white";
  c.font = "32px sans-serif";
  c.fillText(String(id), 16, 48);
  return canvas.convertToBlob({ type: "image/png" });
}

export type Notice = Extract<Push, { type: "notify" | "unnotify" }>;

export class WorkerError extends Error {
  constructor(
    message: string,
    public code?: string,
  ) {
    super(message);
  }
}

const read = (r: { channel: number; thread?: number }) => (r.thread === undefined ? reading(r.channel) : thread!);

async function serve(r: Request): Promise<unknown> {
  const of = "channel" in r && typeof r.channel === "number" ? r.channel : 1;
  if (refused && ["edit", "command", "report", "react", "setPins"].includes(r.op)) throw new WorkerError(refused);
  if (held && (r.op === "edit" || r.op === "report")) await new Promise<void>((done) => held!.push(done));
  switch (r.op) {
    case "init":
      fake.starts++;
      setTimeout(push);
      return { account: true };
    case "lockState":
      return { pin: false, passkey: null, idle: null, remote: false, remoteOffered: false };
    case "earlier":
      return read(r).up(r.around).then(() => null);
    case "later":
      return read(r).down(r.around).then(() => null);
    case "latest":
      return read(r).rest().then(() => null);
    case "sortPosts":
      return (read(r) as ForumReading).sort(r.by === "newest").then(() => null);
    case "showAt":
      return read(r).jump({ rank: r.rank });
    case "showFrom":
      return (await read(r).jump({ id: r.id })) !== null;
    case "threadOf": {
      const m = kept(r.id);
      return m?.thread?.id ?? (FORUM && of === 1 ? (m?.id ?? null) : null);
    }
    case "openThread":
      openThread(of, r.root);
      return null;
    case "lastRead":
      return LENGTH - UNREAD;
    case "viewing":
      if (r.channel !== null) void reading(r.channel).count();
      return null;
    case "openFile":
      return pictureOf(r.message, r.index);
    case "attach": {
      const id = r.id ?? crypto.randomUUID();
      if (taking) await new Promise<void>((done, failed) => taking!.push((why) => (why ? failed(new WorkerError(why)) : done())));
      const { name, type, size } = r.file;
      const room = r.size && roomFor(r.size.width, r.size.height);
      screen.uploads = [...screen.uploads, { id, channel: of, ...(r.root !== undefined ? { root: r.root } : {}), name, type, size, ...(room ? { room } : {}), sent: waits ? 0 : size, total: size, ready: !waits, clean: r.clean ?? true }];
      push();
      return id;
    }
    case "unattach":
      screen.uploads = screen.uploads.filter((u) => u.id !== r.id);
      push();
      return null;
    case "send": {
      if (r.draft) stored.push({ at: performance.now(), drafts: { [r.draft]: null } });
      if (refused) throw new WorkerError(refused);
      if (held) await new Promise<void>((done) => held!.push(done));
      const uploads = screen.uploads.filter((u) => r.files?.includes(u.id));
      const files = uploads.map(({ name, type, size, room }) => ({ name, type, size, ...(room ? { room } : {}) }));
      screen.uploads = screen.uploads.filter((u) => !r.files?.includes(u.id));
      const pending = { key: r.key, channel: of, text: r.text, at: Math.floor(Date.now() / 1000), files, ...(r.thread ? { thread: r.thread.id } : {}), ...(r.title ? { title: r.title } : {}), ...(r.replyTo ? { replyTo: r.replyTo.id } : {}), ...(r.poll ? { poll: r.poll } : {}), failed: false };
      const go = () => {
        screen.pending = [...screen.pending.filter((p) => p.key !== r.key), pending];
        push();
        setTimeout(() => {
          if (failing) {
            screen.pending = screen.pending.map((p) => (p.key === r.key ? { ...p, failed: true } : p));
            return push();
          }
          screen.pending = screen.pending.filter((p) => p.key !== r.key);
          arrive({
            channel: of,
            sender: ME,
            text: r.text,
            sentKey: r.key,
            attachments: files.map((f) => ({ ...f, blob: "", readSecret: "", key: "" })),
            ...(r.thread ? { thread: r.thread } : {}),
            ...(r.replyTo ? { replyTo: r.replyTo.id, targetRef: r.replyTo.ref } : {}),
            ...(r.poll ? { poll: r.poll } : {}),
          });
        }, 30);
      };
      again.set(r.key, go);
      if (waits) {
        waiting.set(r.key, { uploads, go });
        screen.pending = [...screen.pending.filter((p) => p.key !== r.key), { ...pending, waits }];
        push();
        return null;
      }
      go();
      return null;
    }
    case "takeBack": {
      const uploads = waiting.get(r.key)?.uploads ?? [];
      waiting.delete(r.key);
      screen.pending = screen.pending.filter((p) => p.key !== r.key);
      screen.uploads = [...screen.uploads, ...uploads];
      push();
      return { files: uploads.map((u) => u.id) };
    }
    case "sendAgain":
      again.get(r.key)?.();
      return null;
    case "discard":
      screen.pending = screen.pending.filter((p) => p.key !== r.key);
      push();
      return null;
    case "setPins":
      screen.pins = { ...screen.pins, [of]: r.pins };
      push();
      return null;
    case "keepDrafts":
      stored.push({ at: performance.now(), drafts: r.drafts });
      return null;
    case "act":
      if (!refused) return true;
      screen.notice = refused;
      screen.failures += 1;
      push();
      return false;
    case "react":
      arrive({ channel: of, sender: ME, reaction: { target: r.target, emoji: r.emoji, remove: r.remove }, targetRef: r.targetRef });
      return null;
    case "vote":
      arrive({ channel: of, sender: ME, vote: { target: r.target, choices: r.choices }, targetRef: r.targetRef, ...(r.thread ? { thread: r.thread } : {}) });
      return null;
    case "edit":
      arrive({ channel: of, sender: ME, text: r.text, edit: { target: r.target }, targetRef: r.targetRef } as Partial<Kept>);
      return null;
    default:
      return answers[r.op] ?? null;
  }
}

/// Who hears what the worker tells the page.
const noticed = new Set<(notice: Notice) => void>();

export class Client {
  requests: Request[] = [];
  request<T = unknown>(request: Request): Promise<T> {
    this.requests.push(request);
    if (request.op === "act") fake.acted.push(request.action);
    if (request.op === "takeAgain") fake.taken.push(`${request.host} ${request.id}`);
    if (request.op === "goOn") fake.wentOn.push(`${request.where} ${request.id}`);
    if (request.op === "letBe") fake.left.push(`${request.host} ${request.id}`);
    if (request.op === "sendAgain") fake.again.push(request.key);
    if (request.op === "warningSeen") fake.warned.push(request.warning);
    const why = lost[request.op];
    if (why) return Promise.reject(new WorkerError(why));
    // As from the worker: an answer never comes before the screen it speaks of.
    return serve(request).finally(() => heard) as Promise<T>;
  }
  open = <T,>(request: Request) => this.request<T>(request);
  onScreen(listener: (s: Screen) => void) {
    listeners.add(listener);
    return () => void listeners.delete(listener);
  }
  subscribeScreen = (listener: (s: Screen) => void) => this.onScreen(listener);
  screen = () => told;
  whilePuttingBack = { subscribe: () => () => {}, part: () => null };
  whileLeaving = { subscribe: () => () => {}, says: () => null, stay: () => false };
  onNotice = (listener: (notice: Notice) => void) => {
    noticed.add(listener);
    return () => void noticed.delete(listener);
  };
  onRemoved = () => () => {};
  /// Those the device kept, by the address: `drafts=` as JSON.
  onDrafts(listener: (drafts: Record<string, Draft>) => void) {
    hearsDrafts = listener;
    const kept = asked.get("drafts");
    if (kept) listener(JSON.parse(kept) as Record<string, Draft>);
    return () => {};
  }
  onEmoji = () => () => {};
  onProfiles = () => () => {};
  onCall = () => () => {};
}

let hearsDrafts: (drafts: Record<string, Draft>) => void = () => {};
/// The drafts the page had stored, with when it did.
const stored: { at: number; drafts: Record<string, Draft | null> }[] = [];

const fake = {
  /// Files a test made itself, as base64 by name.
  files: {} as Record<string, string>,
  /// Tells the page what the worker would.
  notice: (notice: Notice) => noticed.forEach((listener) => listener(notice)),
  /// Hands the page drafts the device kept, after its screen.
  drafts: (kept: Record<string, Draft>) => hearsDrafts(kept),
  /// How often the page had the worker open the account.
  starts: 0,
  /// What the page asked to change in the community.
  acted: [] as Action[],
  /// What the person left as it is, by host and id.
  left: [] as string[],
  /// Where the person went on with an older state.
  wentOn: [] as string[],
  /// What the person took away again, by the same.
  taken: [] as string[],
  /// The messages the page asked to send again.
  again: [] as string[],
  /// The warnings the page said were on screen.
  warned: [] as string[],
  arrive,
  stored,
  screen,
  /// Changes the screen as the worker would.
  set(part: Partial<Screen>) {
    Object.assign(screen, part);
    push();
  },
  /// Nobody may write here from now on but who manages it.
  readOnly() {
    for (const c of screen.view!.community!.channels) c.canSend = false;
    push();
  },
  remove(id: number) {
    gone.add(id);
    index = null;
    screen.messages[1] = screen.messages[1].filter((m) => m.id !== id);
    screen.goneThread = `1:${id}`;
    reading(1).forget(id);
    thread?.forget(id);
    push();
  },
  /// Messages `ids` aren't on this device, as if they never came; `give` has
  /// them arrive.
  withhold(ids: number[]) {
    for (const id of ids) gone.add(id);
    index = null;
    screen.messages[1] = screen.messages[1].filter((m) => !gone.has(m.id));
    push();
  },
  give(ids: number[]) {
    const came = ids.filter((id) => gone.delete(id)).map((id) => kept(id)!);
    if (came.length > 0) index = null;
    for (const m of came) {
      shelfOf(1).add(m);
      readings.get(1)?.arrived(m);
      thread?.arrived(m);
    }
    push();
  },
  /// Holds every send, edit and report from here on until `release`, as a busy worker does.
  hold: () => (held = []),
  release() {
    const all = held ?? [];
    held = null;
    for (const go of all) go();
  },
  /// What the server says of a forum's posts from here on.
  posts: (ask: typeof askPosts) => {
    askPosts = ask;
    const r = reading(1);
    if (r instanceof ForumReading) r.connected();
  },
  /// What the server says of the open thread from here on.
  replies: (ask: typeof askThread) => {
    askThread = ask;
    thread?.connected();
  },
  /// The connection was another meanwhile.
  reconnect: () => thread?.connected(),
  /// What the messages sent from here on wait for; those that did go once
  /// it is nothing.
  wait(what: typeof waits) {
    waits = what;
    if (what) return;
    for (const { go } of waiting.values()) go();
    waiting.clear();
  },
  /// Has the files chosen from here on wait to be taken; then takes those that
  /// did, or refuses them for `why`.
  slowFiles(on: boolean, why?: string) {
    const all = taking ?? [];
    taking = on ? [] : null;
    for (const go of all) go(why);
  },
  /// Whether the server refuses what is sent from here on.
  fail: (is: boolean) => void (failing = is),
  /// Why the worker takes nothing the person sends from here on; "" to take it again.
  refuse: (why: string) => void (refused = why),
  /// The requests that fail from here on, each with why.
  lose: (which: typeof lost) => void (lost = which),
  /// What the requests this doesn't know are answered from here on.
  answer: (which: typeof answers) => void (answers = which),
  held: () => screen.messages[1].length,
  /// How many on the page hear of each change to the screen.
  listeners: () => listeners.size,
};
/// Whether the app started anew by itself, as it says at its start.
export const cameAnew = false;

export type Fake = typeof fake;
(window as unknown as { fake: Fake }).fake = fake;
