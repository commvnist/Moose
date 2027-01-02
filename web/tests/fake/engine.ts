// Stands in for the engine in the app's worker: one that holds the texts it
// is to send, refuses or breaks when a test says so, and knows no one.

interface Text {
  ref: string;
  sendId: string;
  text: string;
  channel: number;
  /// The message it edits, where it is an edit.
  edits?: { target: number; targetRef: string };
  /// The message it deletes, where it is a deletion.
  deletes?: number;
  /// When it was queued, where a test has it say so (`queuedAt`).
  queuedAt?: number;
  disappearsAfter?: number;
  targetTime?: number;
  attachments?: unknown[];
}

/// What one engine takes of a frame. A test sends a list of these down a
/// connection, as JSON in place of a frame.
export interface Part {
  space: string;
  /// What it tells the app.
  events?: unknown[];
  /// This text is refused: no longer queued, and told as failed; with `wait`,
  /// for slow mode alone, for so many seconds, or with `missing` as its files
  /// aren't at the server.
  refuse?: string;
  wait?: number;
  missing?: boolean;
  /// The server has this text: no longer queued.
  takes?: string;
  /// The engine breaks off as it takes this, or as it is asked what to show
  /// of it, as at a Rust panic: it answers nothing from then on.
  breaks?: "taking" | "shown";
  /// What it knows of its server's clock from here on.
  clock?: Partial<Clock>;
  /// The largest file its server takes, and that it deletes by the timer.
  maxFile?: number;
  hubClears?: boolean;
  /// What it has posted sealed, with no session.
  posts?: number;
  /// Another server took over: these channels are to be settled.
  anew?: number[];
  /// What a takeover left open, by id.
  left?: string[];
  /// What its server, gone back to an older state, lacks.
  wentOn?: Record<string, unknown>;
  /// How far the copy of a channel went; null where that isn't known.
  through?: [number, number | null];
  /// What its community is besides.
  community?: Record<string, unknown>;
}

interface Clock {
  serverAhead: number | null;
  newestSent: number;
}

const bytes = (value: unknown) => new TextEncoder().encode(JSON.stringify(value));
const read = <T>(from: Uint8Array) => JSON.parse(new TextDecoder().decode(from)) as T;
const b64 = (from: Uint8Array) =>
  btoa(String.fromCharCode(...from)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");

/// A text as the engine has the app keep it (client.proto, `QueuedSince`);
/// all but its send id is JSON, in the place of its body.
function kept(text: Text, done = false): Uint8Array {
  const number = (n: number): number[] => (n < 128 ? [n] : [(n % 128) + 128, ...number(Math.floor(n / 128))]);
  const field = (at: number, of: Uint8Array) => [at * 8 + 2, ...number(of.length), ...of];
  const id = Uint8Array.from(atob(text.sendId.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));
  return Uint8Array.from([8, ...number(text.channel), ...field(2, Uint8Array.from([...field(1, bytes(text)), ...field(2, id), ...(text.queuedAt ? [40, ...number(text.queuedAt)] : [])])), ...(done ? [24, 1] : [])]);
}
/// What `kept` was given.
function textIn(from: Uint8Array): { text: Text; done: boolean } {
  let at = 0;
  // The number of the field that starts here.
  const number = () => {
    at += 1;
    for (let value = 0, unit = 1; ; unit *= 128) {
      const byte = from[at++];
      value += (byte & 127) * unit;
      if (byte < 128) return value;
    }
  };
  number();
  const length = number();
  const end = at + length;
  const json = number();
  return { text: read<Text>(from.subarray(at, at + json)), done: end < from.length };
}

class Engine {
  texts: Text[] = [];
  events: unknown[] = [];
  fresh: Uint8Array[] = [];
  keep = "nothing";
  broken = false;
  /// What it is to send the server, besides texts.
  out: Uint8Array[] = [];

  clock: Clock = { serverAhead: null, newestSent: 0 };
  server: Pick<Part, "maxFile" | "hubClears"> = {};
  community: Record<string, unknown> = {};

  constructor(readonly space: string) {}

  /// The server gives the number a test has it give (`spaceGiven`).
  create_space() {
    this.events.push({ type: "spaceCreated", space: (globalThis as { spaceGiven?: string }).spaceGiven ?? "50" });
  }
  resume_setup() {}

  changes_waiting() {
    return 0;
  }

  snapshot() {
    return bytes({ space: this.space, texts: this.texts, unsettled: this.unsettled, era: this.era, leftOpen: this.leftOpen });
  }
  queue_again(text: Uint8Array) {
    const its = textIn(text);
    this.texts = this.texts.filter((t) => t.sendId !== its.text.sendId);
    if (!its.done) this.texts.push(its.text);
  }
  take_over(text: Uint8Array) {
    const its = textIn(text).text;
    if (this.texts.some((t) => t.sendId === its.sendId)) return true;
    this.texts.push(its);
    this.fresh.push(kept(its));
    this.keep = "queued";
    return true;
  }
  forget_queued(id: Uint8Array) {
    const held = this.texts.find((t) => t.sendId === b64(id));
    this.texts = this.texts.filter((t) => t !== held);
    return held && kept(held, true);
  }
  take_back(id: Uint8Array) {
    return this.forget_queued(id);
  }
  queued() {
    return JSON.stringify(
      this.texts.filter((t) => !t.edits && !t.deletes).map((t) => ({ ...t, queuedAt: t.queuedAt ?? 1, thread: null, title: "", tags: [], attachments: t.attachments ?? [], replyTo: null, targetRef: null, emoji: [], previews: [] })),
    );
  }
  former() {
    return "{}";
  }
  /// The messages its log says were deleted, as a test has it.
  deleted_by_log() {
    return JSON.stringify((globalThis as { deletedByLog?: [number, number][] }).deletedByLog ?? []);
  }
  /// From which message on it asked again for the deletions of a channel.
  heardAgain: [number, number][] = [];
  hear_deletions_again(channel: number, after: number) {
    this.heardAgain.push([channel, after]);
  }
  /// What failovers left unsettled: the channels, and how many there were.
  /// `anew` in what it is given begins one of these channels, `through` tells
  /// how far the copy went. Both are in its snapshot.
  unsettled: Record<number, number | null> = {};
  era = 0;
  /// Counted where the worker can read it.
  settles: number[] = [];
  unsettled_channels() {
    return JSON.stringify(Object.keys(this.unsettled).map(Number));
  }
  times_read_anew() {
    return this.era;
  }
  copied_through_kept(channel: number) {
    if (this.unsettled[channel] == null) return;
    this.settles.push(channel);
    delete this.unsettled[channel];
    this.keep = "soon";
  }
  deletions_queued() {
    return JSON.stringify(this.texts.flatMap((t) => (t.deletes ? [[t.channel, t.deletes]] : [])));
  }
  /// The edits of it that wait go with it.
  delete_message(channel: number, named: string) {
    const [{ id, ref }] = JSON.parse(named);
    this.texts = this.texts.filter((t) => t.edits?.targetRef !== ref);
    this.texts.push({ ref: `gone ${ref}`, sendId: b64(crypto.getRandomValues(new Uint8Array(16))), text: `delete ${id}`, channel, deletes: id });
  }
  edits_queued() {
    return JSON.stringify(this.texts.flatMap(({ channel, text, edits, sendId, queuedAt }) => (edits ? [{ channel, text, ...edits, sendId, queuedAt, emoji: [], previews: [] }] : [])));
  }
  audit() {
    return "[]";
  }
  /// What its log tells of its community, newest first.
  log: unknown[] = [];
  audit_log() {
    return JSON.stringify({ entries: this.log });
  }
  name_of(): string | undefined {
    return undefined;
  }
  act(action: string) {
    this.out.push(bytes({ acts: JSON.parse(action) }));
  }
  set_document() {}
  set_sealed_sending() {}
  set_profile_key() {}
  set_member_profile() {}
  settle_doubt(member: string, held: string, other: string, newer: boolean) {
    const members = (this.community.members ?? []) as { id: string; identity: string; keysChanged?: string | null; doubt?: { held: { key: string }; seen: { key: string }[] } | null; was?: string[] }[];
    const them = members.find((m) => m.id === member);
    // It was judged against somebody who counts no more.
    if (them?.doubt?.held.key !== held) return false;
    const as = newer ? them.doubt.seen.find((s) => s.key === other) : undefined;
    const left = them.doubt.seen.filter((s) => s.key !== other);
    if (left.length === them.doubt.seen.length) return false;
    const raw = atob(other.replaceAll("-", "+").replaceAll("_", "/"));
    const key = [...raw].map((c) => c.charCodeAt(0).toString(16).padStart(2, "0")).join("");
    const still = left.length > 0;
    Object.assign(them, { keysChanged: still ? "doubted" : null, doubt: still ? { ...them.doubt, held: as ?? them.doubt.held, seen: left } : null, ...(newer ? { was: [them.identity], identity: key } : { was: [key] }) });
    this.events.push({ type: "changed" });
    return true;
  }
  /// The channel said to be open last, and how often the machine's state was
  /// asked for.
  open: number | null = null;
  set_open_channel(channel?: number) {
    this.open = channel ?? null;
  }
  hostWishes: boolean[] = [];
  ask_host(update: boolean) {
    this.hostWishes.push(update);
  }
  hostAsked = 0;
  fetch_host_state() {
    this.hostAsked += 1;
  }
  /// What it was told of this device's use.
  idles: boolean[] = [];
  set_idle(idle: boolean) {
    this.idles.push(idle);
  }
  use_statuses() {}
  stop_while_away() {}
  /// What it was told of its person's status, in order, with where from.
  wishes: { wish: Record<string, any>; from: string }[] = [];
  set_status(wish: string, from: string) {
    this.wishes.push({ wish: JSON.parse(wish), from });
  }
  statuses() {
    return "{}";
  }
  status_kept() {
    return JSON.stringify({ served: true, hidden: null });
  }
  sign_in_only() {}
  /// Nobody here shows an address asked about.
  claims() {
    return "[]";
  }
  disconnected() {}
  open_space() {}
  tick() {}
  read_at() {}
  /// The keys it had, and those handed to it.
  epoch_keys() {
    return `{"of":"${this.space}"}`;
  }
  inherit_keys(keys: string) {
    ((globalThis as { inherited?: string[] }).inherited ??= []).push(keys);
  }
  names_keys() {
    return `["${this.space}"]`;
  }
  inherit_names_keys(keys: string) {
    this.inherit_keys(keys);
  }
  root_hash() {
    return `root ${this.space}`;
  }
  /// The threads asked for, by their first message, each time.
  threads: number[] = [];
  load_thread(_channel: number, root: number, before: number) {
    if (before === 0) this.threads.push(root);
  }
  /// The messages asked for by id, each time.
  asked: number[][] = [];
  load_messages(_channel: number, ids: string) {
    this.asked.push(JSON.parse(ids));
  }
  /// The sizes, sealed, that room was asked for.
  roomAsked: number[] = [];
  create_upload(_channel: number, sealed: number) {
    this.roomAsked.push(sealed);
    const handle = this.roomAsked.length;
    // Each its own where a test keeps what is uploaded (`files`).
    const blob = (globalThis as { files?: unknown }).files ? crypto.getRandomValues(new Uint8Array(16)) : new Uint8Array(16).fill(7);
    this.events.push({ type: "uploadReady", handle, blob: b64(blob), token: "t", attachSecret: "YQ" });
    return handle;
  }
  /// Counted where the worker can read it.
  remove_upload(blob: string) {
    const g = globalThis as { givenUp?: number; files?: { remove(blob: string): void } };
    g.givenUp = (g.givenUp ?? 0) + 1;
    g.files?.remove(blob);
  }
  join_call() {
    this.out.push(bytes({ joins: this.space }));
  }
  leave_call() {
    this.out.push(bytes({ leaves: this.space }));
  }
  ask_replica() {}
  set_replica_servers(add: string[], remove: string[]) {
    this.out.push(bytes({ names: add, drops: remove }));
    return true;
  }
  /// Whether its log lists this device, as a test has it, and the wakes it
  /// was told of since.
  listed = false;
  wakes: { token: string; level: string; places: unknown }[] = [];
  lists_this_device() {
    return this.listed;
  }
  set_wake(token: string, level: string, places: string) {
    this.wakes.push({ token, level, places: JSON.parse(places) });
  }
  /// It knows no one, so no one mentions its person.
  mentions_me() {
    return false;
  }
  /// wasm-bindgen's release of the engine's memory.
  free() {}
  /// Automod holds back nothing.
  held(): string | undefined {
    return undefined;
  }
  /// Nothing it shows changes on its own, so its view waits for events.
  view_pending() {
    return false;
  }
  /// What a takeover left open, as the view names it.
  leftOpen: { id: string }[] = [];
  let_be(id: string) {
    this.leftOpen = this.leftOpen.filter((l) => l.id !== id);
    this.events.push({ type: "changed" });
    this.keep = "state";
  }
  /// One named "refused" the community doesn't take, one named "asked" is on its
  /// way there, and what one named "invite" is about only an invite brings back.
  take_again(id: string) {
    if (id === "asked" || id === "invite") return id === "asked";
    if (id === "refused") this.events.push({ type: "failed", message: "You may not do that here." });
    if (id === "refused" || !this.leftOpen.some((l) => l.id === id)) return false;
    this.let_be(id);
    return true;
  }
  /// What a server that went back lacks, as the view names it, until the
  /// person goes on.
  wentOn: { id?: string } | null = null;
  go_on(id: string) {
    if (!this.wentOn || this.wentOn.id !== id) return false;
    this.wentOn = null;
    this.events.push({ type: "changed" });
    this.keep = "state";
    return true;
  }
  awaits_much() {
    return false;
  }
  call_room_unseen() {}
  /// It wakes for nothing.
  next_wakeup(): number | undefined {
    return undefined;
  }
  /// Its server isn't private.
  door(): string | undefined {
    return undefined;
  }
  /// Counted, by space, where the worker can read it (`keptOpen`).
  keep_open() {
    const kept = ((globalThis as { keptOpen?: string[] }).keptOpen ??= []);
    kept.push(this.space);
    this.out.push(bytes("keep open"));
  }
  /// Seconds, by channel, where the worker can read them (`slowFor`), or since
  /// when they count and how many, for the engine's own sum. Its own time stands
  /// still where it is given none.
  slow_wait(channel: number, now?: number) {
    this.slowNow ??= Date.now();
    const slow = (globalThis as { slowFor?: Record<number, number | { last: number; seconds: number }> }).slowFor?.[channel] ?? 0;
    return typeof slow === "number" ? slow : Math.max(0, slow.last + slow.seconds - Math.floor((now ?? this.slowNow) / 1000));
  }
  private slowNow?: number;
  send_content(channel: number, json: string) {
    const { kind, target, targetRef, disappearsAfter, targetTime, attachments, text = "", sendId = b64(crypto.getRandomValues(new Uint8Array(16))) } = JSON.parse(json);
    const made = { ref: sendId, sendId, text, ...(attachments?.length ? { attachments } : {}), channel, disappearsAfter, targetTime, queuedAt: (globalThis as { queuedAt?: number }).queuedAt, ...(kind === "edit" ? { edits: { target, targetRef } } : {}) };
    this.texts.push(made);
    this.fresh.push(kept(made));
    this.keep = "queued";
    return made.ref;
  }
  receive(data: Uint8Array) {
    const part = read<Part[]>(data).find((p) => p.space === this.space);
    if (!part) return;
    if (part.breaks === "taking") this.breakOff();
    if (part.breaks === "shown") {
      this.view = () => this.breakOff();
      this.events.push({ type: "changed" });
    }
    if (part.clock) {
      Object.assign(this.clock, part.clock);
      this.events.push({ type: "changed" });
    }
    const { maxFile = this.server.maxFile, hubClears = this.server.hubClears } = part;
    this.server = { maxFile, hubClears };
    Object.assign(this.community, part.community);
    if (part.anew) {
      this.era = Math.max(this.era + 1, Math.floor(Date.now() / 1000));
      for (const channel of part.anew) this.unsettled[channel] = null;
      this.events.push({ type: "readAnew" });
    }
    if (part.through) {
      const [channel, id] = part.through;
      // Said once where nobody can tell.
      if (id === null) delete this.unsettled[channel];
      else this.unsettled[channel] = id;
      this.events.push({ type: "copiedThrough", channel, id, refused: false });
    }
    if (part.posts) this.sealed.push({ id: part.posts, frame: bytes("sealed") });
    if (part.left) this.leftOpen = part.left.map((id) => ({ id }));
    if (part.wentOn) this.wentOn = part.wentOn;
    if (part.maxFile || part.community || part.left || part.wentOn) this.events.push({ type: "changed" });
    this.events.push(...(part.events ?? []));
    const done = (was: Text[]) => this.fresh.push(...was.map((t) => kept(t, true)));
    done(this.texts.filter((t) => t.text === part.takes));
    this.texts = this.texts.filter((t) => t.text !== part.takes);
    const refused = (JSON.parse(this.queued()) as Text[]).find((t) => t.text === part.refuse);
    if (refused) {
      this.texts = this.texts.filter((t) => t.ref !== refused.ref);
      done([refused]);
      this.events.push({ type: "failed", channel: refused.channel, message: "Refused.", unsent: { ...refused, ...(part.wait ? { wait: part.wait } : {}), ...(part.missing ? { filesMissing: true } : {}) } });
    }
    this.keep = "soon";
  }
  sealed: { id: number; frame: Uint8Array }[] = [];
  /// Counted where the worker can read it.
  sealed_unposted() {
    const g = globalThis as { unposted?: number };
    g.unposted = (g.unposted ?? 0) + 1;
  }
  take() {
    const taken = { frames: this.out.splice(0), sealed: this.sealed.splice(0), events: JSON.stringify(this.events), keep: this.keep, queued: this.fresh, logMoved: false };
    [this.events, this.fresh, this.keep] = [[], [], "nothing"];
    return taken;
  }
  breakOff(): never {
    this.broken = true;
    throw new Error("unreachable");
  }
  view() {
    const none = { channels: [], categories: [], members: [], roles: [], bans: [], invited: [], replicaServers: [], automod: [] };
    // Those a test has its person out of (`outOf`, by space).
    const member = !(globalThis as { outOf?: string[] }).outOf?.includes(this.space);
    return JSON.stringify({ me: "me", member, removed: false, reading: false, ...this.clock, ...this.server, leftOpen: this.leftOpen, wentOn: this.wentOn, community: { name: "", messageTimer: 0, root: `root ${this.space}`, permissions: "0", ...none, ...this.community } });
  }
}

/// The engine as the worker calls it. A call `Engine` doesn't have fails
/// where it is made, so a test meets the gap rather than what an answer of
/// nothing breaks later; one that broke answers no call.
function session(space: string, engine = new Engine(space)): Session {
  return new Proxy(engine, {
    get(_, name) {
      if (name === "texts" || name === "heardAgain" || name === "settles" || name === "idles" || name === "asked" || name === "threads" || name === "roomAsked" || name === "open" || name === "hostAsked" || name === "hostWishes" || name === "wakes") return engine[name];
      const call = (engine as unknown as Record<PropertyKey, unknown>)[name];
      return (...args: unknown[]) => {
        if (engine.broken) throw new Error("recursive use of an object detected");
        if (typeof call !== "function") throw new Error(`the stand-in has no ${String(name)}`);
        return (call as (...args: unknown[]) => unknown).apply(engine, args);
      };
    },
  }) as unknown as Session;
}

export class Session {
  declare private readonly engine: unknown;
  constructor() {
    return session("");
  }
  static in_space(_keys: string, _host: string, space: string) {
    return session(space);
  }
  static restore(snapshot: Uint8Array) {
    const kept = read<{ space: string; texts: Text[]; unsettled?: Engine["unsettled"]; era?: number; leftOpen?: { id: string }[] }>(snapshot);
    const engine = new Engine(kept.space);
    engine.texts.push(...kept.texts);
    engine.era = kept.era ?? 0;
    engine.leftOpen = kept.leftOpen ?? [];
    // What is still to be settled is told again.
    engine.unsettled = kept.unsettled ?? {};
    const channels = Object.entries(engine.unsettled);
    if (channels.length > 0) engine.events.push({ type: "readAnew" });
    for (const [channel, id] of channels) if (id !== null) engine.events.push({ type: "copiedThrough", channel: Number(channel), id, refused: false });
    return session(kept.space, engine);
  }
}

/// What a device keeps of a conversation in `space` with nothing to send.
export const snapshotOf = (space: string) => b64(bytes({ space, texts: [] }));

/// Fails as many times as a test has it, as where the network is gone.
export default async () => {
  const at = globalThis as { engineCut?: number };
  if ((at.engineCut ?? 0) > 0) {
    at.engineCut! -= 1;
    throw new TypeError("Failed to fetch");
  }
};
/// The document after a key change, which isn't empty, is another identity's:
/// the one a test names (`published`), with what else it says; or it is of
/// whom a test says (`people`, by its text).
export const identity_of = (document?: Uint8Array) => {
  const person = (globalThis as { people?: Record<string, object> }).people?.[new TextDecoder().decode(document)];
  if (person) return JSON.stringify(person);
  const identity = document?.length ? "me, new keys" : "me";
  return JSON.stringify({ identity, hex: identity, ...(document?.length ? (globalThis as { published?: object }).published : {}) });
};
/// Says what a test has the document say (`documents`, by its text), and
/// counts itself (`documentsRead`), both where the worker's code can reach.
export const document_info = (document = "") => {
  const g = globalThis as { documentsRead?: number; documents?: Record<string, object> };
  g.documentsRead = (g.documentsRead ?? 0) + 1;
  return JSON.stringify({ identity: "me", version: 1, displayName: "Ada", address: "ada@here.example", devices: [], revoked: [], recovery: "", ...g.documents?.[document] });
};
/// A file is sealed by 16 bytes more in each chunk, which say its place.
const CHUNK = 65_536;
export const attachment_chunk = () => [CHUNK, CHUNK + 16];
export const attachment_seal_chunk = (_key: string, index: number, _last: boolean, chunk: Uint8Array) => {
  const sealed = new Uint8Array(chunk.length + 16).fill(index);
  sealed.set(chunk);
  return sealed;
};
export const attachment_open_chunk = (_key: string, index: number, _last: boolean, sealed: Uint8Array) => {
  if (sealed.at(-1) !== index) throw new Error("not sealed so");
  return sealed.slice(0, -16);
};
export const attachment_keys = () => JSON.stringify({ key: "its key", secret: "s", readHash: "h" });
export const attachment_padme = (size: number) => size;
export const attachment_sealed_len = (size: number) => size + 16 * Math.max(1, Math.ceil(size / CHUNK));
export const attachment_fetch_len = (size: number) => size + 16 * Math.max(1, Math.ceil(size / CHUNK));
export const member_identity = () => JSON.stringify({ document: "", profile: "BB" });
export const public_key_of = () => "device";
export const without_device = () => "AA";
/// A PIN's secret says the PIN, and is as quickly had.
export const lock_pin_cost = () => [8, 1, 1];
export const lock_pin_secret = (pin: string, salt: Uint8Array) => {
  const secret = new Uint8Array(32).fill(7);
  [...new TextEncoder().encode(pin), ...salt].forEach((byte, n) => (secret[n % 32] = (31 * secret[n % 32] + byte) % 256));
  return secret;
};
/// Where a test has this device show its key (`proves`).
export const session_proof = () => {
  if (!(globalThis as { proves?: boolean }).proves) throw new Error("this test shows no key");
  return "proof";
};
/// One with a "?" in it is mistyped.
export const recovery_public = (key: string) => {
  if (key.includes("?")) throw new Error("not a recovery key");
  return `public of ${key}`;
};
/// What is sealed can be read by a test, and by the worker again.
const readable = (of: unknown) => btoa(unescape(encodeURIComponent(JSON.stringify(of)))).replace(/=+$/, "").replaceAll("+", "-").replaceAll("/", "_");
const readAgain = (text: string) => JSON.parse(decodeURIComponent(escape(atob(text.replaceAll("-", "+").replaceAll("_", "/")))));
export const vault_seal = (_key: string, _item: string, text: Uint8Array) => readable(new TextDecoder().decode(text));
export const vault_open = (_key: string, _item: string, sealed: string) => new TextEncoder().encode(readAgain(sealed));
/// Each item is one piece here.
export const vault_cut = (_key: string, items: string) =>
  JSON.stringify((JSON.parse(items) as { item: string; text: string }[]).map(({ item, text }) => [{ name: readable(`${item} ${crypto.randomUUID()}`), sealed: readable({ item, text }) }]));
export const vault_join = (_key: string, pieces: string) => {
  const given = JSON.parse(pieces) as { name: string; sealed: string }[];
  return JSON.stringify({ items: given.map(({ name, sealed }) => ({ ...(readAgain(sealed) as object), pieces: [name] })), unopened: [] });
};
export const open_inbox_item = (_identity: string, item: string) => JSON.stringify(readAgain(item));
export const inbox_item = (_identity: string, id: string, recipient: string, _now: number, kind: string, door?: string) =>
  readable({ id, recipient, kind: JSON.parse(kind), door: door ?? null });
/// A card is its own JSON.
export const server_card = (card: Uint8Array) => new TextDecoder().decode(card);
export const merge_servers = (list: string) => list;
export const mark_server = (list: string, server: string, present: boolean, now: number) =>
  JSON.stringify([...JSON.parse(list).filter((e: { server: string }) => e.server !== server), { server, addedAt: now, ...(present ? {} : { left: true }) }]);
export const invite_id = (code: string) => `id of ${code}`;
/// Only where a test has it (`marks`): one needs it to fail.
export const mark_entry = (list: string, key: string, id: string, present: boolean, now: number, extra: string) => {
  if (!(globalThis as { marks?: boolean }).marks) throw new Error("mark_entry: not in the stand-in");
  return JSON.stringify([
    ...JSON.parse(list).filter((e: Record<string, unknown>) => e[key] !== id),
    { [key]: id, [present ? "addedAt" : "removedAt"]: now || 2, ...JSON.parse(extra) },
  ]);
};
/// The entry last changed wins.
export const merge_entries = (one: string, other: string, key: string) => {
  const all = new Map<unknown, Record<string, any>>();
  const at = (e?: Record<string, any>) => (e ? Math.max(e.addedAt ?? 0, e.removedAt ?? 0) : -1);
  for (const e of [...JSON.parse(one), ...JSON.parse(other)]) if (at(e) > at(all.get(e[key]))) all.set(e[key], e);
  return JSON.stringify([...all.values()]);
};

export const names_meant = (typed: string) => JSON.stringify([typed]);
export const new_device = () => JSON.stringify({ deviceSeed: "seed", deviceKey: "device" });
export class PasswordRegistration {
  request = "a request";
  finish() {
    return JSON.stringify({ upload: "an upload", exportKey: "an export key" });
  }
  free() {}
}
export const recovery_order = () => "an order";
export const wrap_for_password = () => "AAAA";
export const account_code = () => "0000-0000-0000-0000";
export const user_name = (typed: string) => typed.toLowerCase();
export const vault_key = () => "a vault key";
export const new_identity = () => JSON.stringify({ identitySeed: "seed", deviceSeed: "seed", recovery: "my key", document: "", certificate: "c", secrets: "1" });
/// An account's secrets are only the number of the newest here.
export const secrets_number = (secrets = "1") => Number(secrets);
export const renewed_secrets = (secrets: string) => String(Number(secrets) + 1);
export const secrets_go_on = (was: string, is: string) => Number(is) >= Number(was);
export const open_as_device = () => undefined;
export const new_recovery_key = () => "key fresh";
/// The document "BQ" is the one with a new recovery key.
export const with_recovery = () => "BQ";
export const wrap_for_recovery = () => "AAAA";
export const unwrap_for_recovery = () => "a vault key";
export const recovery_account = (key: string, home: string, name: string, identity: string, number: number) =>
  readable({ by: key, home, name, identity, number });
export const recovery_account_read = (key: string, said: string) => {
  const { by, forged, ...account } = readAgain(said);
  if (forged) throw new Error("nobody said so");
  return JSON.stringify(by === key ? account : null);
};

/// Whether `statement` proves a change of keys: those a test says of do.
export const rotated_away = (_document: string, statement: string) => ((globalThis as { proven?: string[] }).proven ?? []).includes(statement);
/// What a test has two keys be to each other (`compares`), else two people's.
export const compare_keys = (held: string, seen: string, statements: string, none: string) => {
  const { compares } = globalThis as { compares?: (...said: unknown[]) => unknown };
  return JSON.stringify(compares?.(...[held, seen, statements, none].map((said) => JSON.parse(said))) ?? { is: "differs" });
};
