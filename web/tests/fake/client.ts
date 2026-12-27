// Stands in for src/client.ts: the page as it is, on a made-up community
// whose history is as long as asked for (`?n=`), read through the worker's
// own window over it (src/reading.ts) and told of what changes as the
// worker tells it (src/changes.ts). It answers only what a conversation
// asks; whoever tests with it drives the rest through `window.fake`.

import { strictOf } from "../../src/strict";
import { apply, Sent, tell } from "../../src/changes";
import type { Action, Channel, ChatMessage, Draft, FileInfo, Member, Push, Request, Screen } from "../../src/protocol";
import { roomFor } from "../../src/pictures";
import { Reading } from "../../src/reading";
import type { History, KeptMessage } from "../../src/store";

const asked = new URLSearchParams(location.search);
const LENGTH = Number(asked.get("n") ?? 300);
/// How many members and channels, for a large community.
const MEMBERS = Number(asked.get("members") ?? 6);
const CHANNELS = Number(asked.get("channels") ?? 2);
/// "plain" for text alone, "every" for messages of every kind.
const KIND = asked.get("kind") ?? "every";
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
} as unknown as History;

// -- The screen -------------------------------------------------------------------

const channel = (id: number, name: string): Channel => ({
  id,
  name,
  topic: "",
  kind: "text",
  forum: false,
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
    1: between(LENGTH - 199, LENGTH).map(shown),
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
  warning: null,
  warningEnds: false,
  repairable: null,
  storageFails: false,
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

const readings = new Map<number, Reading>();
function reading(of: number): Reading {
  let r = readings.get(of);
  if (!r) {
    const list = () => screen.messages[of] ?? [];
    r = new Reading(
      {
        history,
        place: { where: "", root: "" },
        channel: of,
        list,
        setList: (next) => (screen.messages[of] = next),
        add: (m) => {
          const was = list();
          if (was.some((x) => x.id === m.id)) return;
          const at = was.findIndex((x) => x.id > m.id);
          const message = { ...shown(m), channel: of };
          screen.messages[of] = at < 0 ? [...was, message] : [...was.slice(0, at), message, ...was.slice(at)];
        },
        readTo: () => LENGTH - UNREAD,
        live: () => true,
        changed: (span) => {
          screen.spans = { ...screen.spans, [of]: span };
          push();
        },
      },
      list()[0]?.id ?? 1,
    );
    readings.set(of, r);
  }
  return r;
}

const sent = new Sent();
const listeners = new Set<(s: Screen) => void>();
let told: Screen | null = null;
/// As from the worker: later, and as a copy of what changed.
function push() {
  const change = sent.change(screen);
  if (!change) return;
  const copy = structuredClone(change);
  setTimeout(() => {
    told = apply(told, copy);
    tell(listeners, told);
  }, 0);
}

let held: (() => void)[] | null = null;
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
  screen.messages[full.channel] = [...(screen.messages[full.channel] ?? []), { ...shown(full), ...(m.sentKey ? { sentKey: m.sentKey } : {}) }];
  readings.get(full.channel)?.arrived(full);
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
      return reading(of).up(r.around).then(() => null);
    case "later":
      return reading(of).down(r.around).then(() => null);
    case "latest":
      return reading(of).rest().then(() => null);
    case "showAt":
      return reading(of).jump({ rank: r.rank });
    case "showFrom":
      return (await reading(of).jump({ id: r.id })) !== null;
    case "lastRead":
      return LENGTH - UNREAD;
    case "viewing":
      if (r.channel !== null) void reading(r.channel).count();
      return null;
    case "openFile":
      return pictureOf(r.message, r.index);
    case "attach": {
      const id = crypto.randomUUID();
      const { name, type, size } = r.file;
      const room = r.size && roomFor(r.size.width, r.size.height);
      screen.uploads = [...screen.uploads, { id, channel: of, ...(r.root !== undefined ? { root: r.root } : {}), name, type, size, ...(room ? { room } : {}), sent: size, total: size, ready: true, clean: r.clean ?? true }];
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
      const files = screen.uploads.filter((u) => r.files?.includes(u.id)).map(({ name, type, size, room }) => ({ name, type, size, ...(room ? { room } : {}) }));
      screen.uploads = screen.uploads.filter((u) => !r.files?.includes(u.id));
      const pending = { key: r.key, channel: of, text: r.text, at: Math.floor(Date.now() / 1000), files, ...(r.thread ? { thread: r.thread.id } : {}), failed: false };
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
          });
        }, 30);
      };
      again.set(r.key, go);
      go();
      return null;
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
    if (request.op === "letBe") fake.left.push(`${request.host} ${request.id}`);
    if (request.op === "sendAgain") fake.again.push(request.key);
    if (request.op === "warningSeen") fake.warned.push(request.warning);
    const why = lost[request.op];
    if (why) return Promise.reject(new WorkerError(why));
    return serve(request) as Promise<T>;
  }
  open = <T,>(request: Request) => this.request<T>(request);
  onScreen(listener: (s: Screen) => void) {
    listeners.add(listener);
    return () => void listeners.delete(listener);
  }
  subscribeScreen = (listener: (s: Screen) => void) => this.onScreen(listener);
  screen = () => told;
  whilePuttingBack = { subscribe: () => () => {}, part: () => null };
  onNotice = (listener: (notice: Notice) => void) => {
    noticed.add(listener);
    return () => void noticed.delete(listener);
  };
  onRemoved = () => () => {};
  /// Those the device kept, by the address: `drafts=` as JSON.
  onDrafts(listener: (drafts: Record<string, Draft>) => void) {
    const kept = asked.get("drafts");
    if (kept) listener(JSON.parse(kept) as Record<string, Draft>);
    return () => {};
  }
  onEmoji = () => () => {};
  onProfiles = () => () => {};
  onCall = () => () => {};
}

/// The drafts the page had stored, with when it did.
const stored: { at: number; drafts: Record<string, Draft | null> }[] = [];

const fake = {
  /// Tells the page what the worker would.
  notice: (notice: Notice) => noticed.forEach((listener) => listener(notice)),
  /// How often the page had the worker open the account.
  starts: 0,
  /// What the page asked to change in the community.
  acted: [] as Action[],
  /// What the person left as it is, by host and id.
  left: [] as string[],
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
    screen.messages[1] = screen.messages[1].filter((m) => m.id !== id);
    screen.goneThread = `1:${id}`;
    reading(1).forget(id);
    push();
  },
  /// Holds every send, edit and report from here on until `release`, as a busy worker does.
  hold: () => (held = []),
  release() {
    const all = held ?? [];
    held = null;
    for (const go of all) go();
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
