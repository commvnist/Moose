// The worker that holds this browser's keys and runs the client engine.
//
// The page asks it to make an account and to send messages; it answers
// with a description of the screen. Keys, the vault key and the engine's
// state never leave it, except encrypted into the browser's storage.

import init, {
  PasswordRegistration,
  Session,
  mark_server,
  merge_servers,
  new_identity,
  suggest_name,
  vault_key,
  vault_open,
  vault_seal,
  wrap_for_passkey,
  wrap_for_password,
} from "./wasm/comvoip_wasm.js";
import wasmUrl from "./wasm/comvoip_wasm_bg.wasm?url";
import type {
  Admission,
  ChatMessage,
  Connection,
  Envelope,
  PendingMessage,
  ReplyEnvelope,
  Request,
  Screen,
  ServerTab,
  View,
} from "./protocol";
import { originOf, parseHost, serverName } from "./links";
import { Store, upgrade, type ListEntry, type Saved } from "./store";

const RECOVERY_KEPT_MS = 7 * 24 * 3600 * 1000;
const ready = init({ module_or_path: wasmUrl });

// -- Small helpers ----------------------------------------------------------

function b64(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function unb64(text: string): Uint8Array {
  const s = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(s, (c) => c.charCodeAt(0));
}

async function hexDigest(bytes: Uint8Array): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes as BufferSource));
  return Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
}

/// An error a person can read, with the server's code when it gave one.
class Problem extends Error {
  constructor(
    message: string,
    public code?: string,
    public status?: number,
  ) {
    super(message);
  }
}

async function api<T>(
  path: string,
  body: unknown,
  unreachable = "Can't reach the server. Check your connection and try again.",
): Promise<T> {
  let response: Response;
  try {
    response = await fetch(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
  } catch {
    throw new Problem(unreachable);
  }
  const text = await response.text();
  let parsed: unknown = null;
  try {
    parsed = text ? JSON.parse(text) : null;
  } catch {
    // Not JSON: reported below.
  }
  if (!response.ok) {
    const error = parsed as { code?: string; message?: string } | null;
    throw new Problem(error?.message ?? `The server answered ${response.status}.`, error?.code, response.status);
  }
  return parsed as T;
}

// -- Servers ------------------------------------------------------------------

function socketUrl(host: string): string {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  return `${scheme}://${host}/v1/gateway`;
}

// -- State ------------------------------------------------------------------

let store: Store | null = null;
let saved: Saved | null = null;
let saving: Promise<void> = Promise.resolve();
let pendingKey = 0;

function emptyScreen(host: string): Screen {
  return {
    host,
    servers: [],
    connection: "connecting",
    view: null,
    messages: {},
    pending: [],
    ready: [],
    inviteLink: null,
    recovery: null,
    warning: null,
    notice: null,
    halted: null,
    banner: null,
    failures: 0,
  };
}

/// One server's session and connection.
interface Conn {
  host: string;
  session: Session | null;
  /// Whether `session` came from a snapshot, so signs in only.
  restored: boolean;
  socket: WebSocket | null;
  backoff: number;
  wakeTimer: ReturnType<typeof setTimeout> | null;
  retryTimer: ReturnType<typeof setTimeout> | null;
  screen: Screen;
  unread: boolean;
  /// Dropped: nothing reconnects it.
  closed: boolean;
  /// Kept in the rail with its reason shown, but not reconnected.
  halted: boolean;
  /// A Leave was sent; once it lands the server is forgotten.
  leaving: boolean;
  /// A join waiting to settle: answered once a member, or on failure.
  joining: { resolve: () => void; reject: (e: Problem) => void } | null;
  /// Signed in at least once: the server may hold this device's join, so
  /// a lost connection no longer means the join never started.
  reached: boolean;
}

const conns = new Map<string, Conn>();
/// The server shown.
let active = location.host;

/// An account being made with a passkey, between the two halves.
let passkeyCeremony: {
  ceremony: string;
  name: string;
  displayName: string;
  admission: Admission;
  communityName?: string;
} | null = null;

function tabs(): ServerTab[] {
  if (!saved) return [];
  const listed = new Map(saved.list.map((e, i) => [e.server, i]));
  const order = (host: string) => (host === saved!.home ? -1 : (listed.get(host) ?? Infinity));
  return [...conns.values()]
    .filter((c) => !c.closed)
    .sort((a, b) => order(a.host) - order(b.host))
    .map((c) => ({
      host: c.host,
      name: c.screen.view?.community?.name ?? null,
      connection: c.screen.connection,
      unread: c.unread,
      home: c.host === saved!.home,
    }));
}

function push() {
  const c = conns.get(active);
  const screen = c?.screen ?? emptyScreen(active);
  postMessage({
    type: "screen",
    screen: {
      ...screen,
      host: active,
      servers: tabs(),
      inviteLink: saved?.servers[active]?.inviteLink ?? null,
      recovery: saved?.recovery ?? null,
      warning: listWarning,
    },
  });
}

// -- The engine -------------------------------------------------------------

function setConnection(c: Conn, connection: Connection) {
  c.screen.connection = connection;
  push();
}

function connect(c: Conn) {
  if (!c.session || c.closed) return;
  c.retryTimer = null;
  setConnection(c, "connecting");
  const ws = new WebSocket(socketUrl(c.host));
  ws.binaryType = "arraybuffer";
  ws.onopen = () => {
    c.backoff = 1000;
  };
  ws.onmessage = (event) => {
    if (!c.session || c.socket !== ws) return;
    try {
      c.session.receive(new Uint8Array(event.data as ArrayBuffer), Date.now());
    } catch (error) {
      console.warn(`comvoip: closing the connection to ${c.host} after a bad frame:`, error);
      ws.close();
      return;
    }
    after(c);
  };
  ws.onclose = () => {
    if (c.socket !== ws) return;
    c.socket = null;
    c.session?.disconnected();
    if (c.joining && !c.reached) {
      // Never reached: nothing is kept of a join that didn't start.
      fail(c, `${serverName(c.host)} can't be reached right now. Try again later.`);
      return;
    }
    setConnection(c, "offline");
    if (c.closed || c.halted) return;
    // Back off, with jitter, so a restarted server isn't met by every
    // client at once.
    const wait = c.backoff * (0.5 + Math.random());
    c.backoff = Math.min(c.backoff * 2, 30_000);
    c.retryTimer = setTimeout(() => connect(c), wait);
  };
  c.socket = ws;
}

/// Runs after every call that can change an engine: saves its state
/// before sending what it produced, so a reload never loses a commit or
/// key package the server has seen; then shows its events.
function after(c: Conn) {
  const session = c.session;
  if (!session) return;
  const { frames, events } = session.take() as { frames: Uint8Array<ArrayBuffer>[]; events: string };
  const ws = c.socket;
  if (frames.length > 0) {
    const snapshot = b64(session.snapshot());
    saving = saving
      .then(async () => {
        const kept = saved?.servers[c.host];
        if (!saved || !store || !kept) return;
        kept.snapshot = snapshot;
        await store.save(saved);
      })
      .then(
        () => {
          if (ws && ws === c.socket && ws.readyState === WebSocket.OPEN) {
            for (const frame of frames) ws.send(frame);
          }
        },
        (error) => {
          // Sending without a saved state could lock this device out of a
          // channel after a reload; reconnecting retries from a clean state.
          console.error("comvoip: couldn't save; reconnecting instead of sending:", error);
          ws?.close();
        },
      );
  }
  handle(c, JSON.parse(events) as EngineEvent[]);
  schedule(c);
}

function schedule(c: Conn) {
  if (c.wakeTimer) clearTimeout(c.wakeTimer);
  c.wakeTimer = null;
  const at = c.session?.next_wakeup();
  if (at === undefined || at === null || c.closed) return;
  c.wakeTimer = setTimeout(
    () => {
      c.session?.tick(Date.now());
      after(c);
    },
    Math.max(0, at - Date.now()),
  );
}

type EngineEvent =
  | { type: "signedIn"; member: boolean }
  | { type: "changed" }
  | { type: "ready"; channel: number }
  | ({ type: "message"; history: boolean } & ChatMessage)
  | { type: "failed"; channel: number | null; message: string }
  | { type: "admissionRefused"; message: string }
  | { type: "deleted"; channel: number; id: number }
  | { type: "notice"; notice: "hidingChanges" }
  | { type: "notice"; notice: "invalidState"; channel: number; id: number }
  | { type: "notice"; notice: "equivocated"; identity: string }
  | { type: "notice"; notice: "trust"; trust: "fine" | "warn" | "paused" };

function handle(c: Conn, events: EngineEvent[]) {
  const screen = c.screen;
  const kept = saved?.servers[c.host];
  let changed = false;
  for (const event of events) {
    switch (event.type) {
      case "signedIn":
        screen.connection = "online";
        c.reached = true;
        if (!event.member && c.restored && kept?.intent) {
          // A restored session only signs in; join again with the intent
          // that brought this device here.
          restart(c, kept.intent);
          return;
        }
        changed = true;
        break;
      case "changed":
        changed = true;
        break;
      case "ready":
        if (!screen.ready.includes(event.channel)) screen.ready.push(event.channel);
        changed = true;
        break;
      case "message":
        addMessage(screen, event);
        if (!event.history && c.host !== active && event.sender !== screen.view?.me) c.unread = true;
        changed = true;
        break;
      case "deleted": {
        const list = screen.messages[event.channel];
        if (list) screen.messages[event.channel] = list.filter((m) => m.id !== event.id);
        changed = true;
        break;
      }
      case "admissionRefused":
        if (c.host !== saved?.home && (c.joining || kept?.intent?.includes('"join"'))) {
          // A join refused outright: nothing of this server is kept.
          fail(c, event.message);
          return;
        }
        if (c.host !== saved?.home) {
          // Opened from the saved list, and not the community it names:
          // say so here, and stop rather than reconnect to it.
          c.halted = true;
          c.screen.halted =
            "This server is now serving a different community from the one you joined there, so ComVOIP stopped connecting to it. It may have been reset, or someone may be impersonating it.";
          const ws = c.socket;
          c.socket = null;
          ws?.close();
          setConnection(c, "offline");
        }
        screen.notice = event.message;
        screen.failures += 1;
        changed = true;
        break;
      case "failed":
        if (c.joining && !c.reached) {
          // The server refused the sign-in itself (a limit, a ban): say
          // what it said, and keep nothing.
          fail(c, event.message);
          return;
        }
        screen.notice = event.message;
        screen.failures += 1;
        if (event.channel !== null) {
          for (const p of screen.pending) if (p.channel === event.channel) p.failed = true;
        }
        changed = true;
        break;
      case "notice":
        notice(screen, event);
        changed = true;
        break;
    }
  }
  if (!changed || !c.session) return;
  screen.view = JSON.parse(c.session.view(Date.now())) as View;
  if (screen.view.member && kept?.intent) {
    kept.intent = null;
    void persist();
  }
  const root = screen.view.community?.root;
  if (root && kept?.inviteLink && !new URL(kept.inviteLink).hash.includes(".")) {
    // The founding invite was made before the community had a root.
    kept.inviteLink = `${kept.inviteLink}.${root}`;
    void persist();
  }
  if (screen.view.member && c.joining) {
    const joined = c.joining;
    c.joining = null;
    addToList(c.host, screen.view.community?.root);
    joined.resolve();
  }
  if (c.leaving && screen.view.removed) {
    forget(c.host);
    return;
  }
  push();
}

function notice(screen: Screen, event: Extract<EngineEvent, { type: "notice" }>) {
  switch (event.notice) {
    case "hidingChanges":
      screen.notice =
        "This server may be hiding changes, so sending is paused. Reconnect later, or ask the server's owner.";
      for (const p of screen.pending) p.failed = true;
      break;
    case "invalidState": {
      const m = screen.messages[event.channel]?.find((x) => x.id === event.id);
      if (m) m.invalidState = true;
      break;
    }
    case "trust":
      screen.banner =
        event.trust === "fine"
          ? null
          : event.trust === "warn"
            ? "This server hasn't shown recent activity from a moderator."
            : "This server hasn't shown activity from a moderator for a week, so sending is paused in private channels until one is online.";
      break;
    case "equivocated": {
      const who = screen.view?.community?.members.find((x) => x.id === event.identity);
      screen.notice = `${who?.name ?? "A member"} signed two different versions of one change; this server's version is kept.`;
      break;
    }
  }
}

function addMessage(screen: Screen, m: ChatMessage) {
  const list = (screen.messages[m.channel] ??= []);
  if (list.some((x) => x.id === m.id)) return;
  const message: ChatMessage = {
    id: m.id,
    channel: m.channel,
    sender: m.sender,
    sentAt: m.sentAt,
    serverTime: m.serverTime,
    text: m.text,
  };
  // Messages mostly arrive in order; insert the rare late one in place.
  let i = list.length;
  while (i > 0 && list[i - 1].id > m.id) i--;
  list.splice(i, 0, message);
  if (screen.view && m.sender === screen.view.me) {
    const p = screen.pending.findIndex((x) => x.channel === m.channel && x.text === m.text);
    if (p >= 0) screen.pending.splice(p, 1);
  }
}

/// A connection to `host`, started from its saved state.
function open(host: string): Conn {
  const c: Conn = {
    host,
    session: null,
    restored: false,
    socket: null,
    backoff: 1000,
    wakeTimer: null,
    retryTimer: null,
    screen: emptyScreen(host),
    unread: false,
    closed: false,
    halted: false,
    leaving: false,
    joining: null,
    reached: false,
  };
  conns.set(host, c);
  const kept = saved!.servers[host];
  if (kept.snapshot) {
    start(c, Session.restore(unb64(kept.snapshot), serverName(host)), true);
  } else {
    start(c, new Session(saved!.identity, serverName(host), kept.intent ?? "{}"));
  }
  return c;
}

function start(c: Conn, session: Session, fromSnapshot = false) {
  c.session = session;
  c.restored = fromSnapshot;
  c.screen.messages = {};
  c.screen.ready = [];
  c.screen.view = JSON.parse(session.view(Date.now())) as View;
  if (c.socket) {
    const old = c.socket;
    c.socket = null;
    old.close();
  }
  connect(c);
}

function restart(c: Conn, intent: string) {
  if (!saved) return;
  c.session?.free();
  start(c, new Session(saved.identity, serverName(c.host), intent));
}

/// Stops `c` for good.
function close(c: Conn) {
  c.closed = true;
  if (c.wakeTimer) clearTimeout(c.wakeTimer);
  if (c.retryTimer) clearTimeout(c.retryTimer);
  const ws = c.socket;
  c.socket = null;
  ws?.close();
  c.session?.free();
  c.session = null;
  conns.delete(c.host);
  if (active === c.host && saved) active = saved.home;
}

/// A join that won't happen: nothing of it is kept.
function fail(c: Conn, message: string) {
  const joined = c.joining;
  c.joining = null;
  close(c);
  if (saved) delete saved.servers[c.host];
  void persist();
  joined?.reject(new Problem(message));
  push();
}

/// Drops `host` here and, through the shared list, on every device. The
/// home server stays: the account lives there.
function forget(host: string) {
  if (!saved || host === saved.home) return;
  const c = conns.get(host);
  if (c) close(c);
  delete saved.servers[host];
  saved.list = JSON.parse(mark_server(JSON.stringify(saved.list), host, false, Date.now(), undefined)) as ListEntry[];
  void persist();
  void syncList();
  push();
}

function addToList(host: string, root?: string) {
  if (!saved) return;
  saved.list = JSON.parse(mark_server(JSON.stringify(saved.list), host, true, Date.now(), root)) as ListEntry[];
  void persist();
  void syncList();
}

async function persist() {
  saving = saving.then(async () => {
    if (saved && store) await store.save(saved);
  });
  await saving;
}

// -- The shared server list ---------------------------------------------------

let syncing: Promise<void> = Promise.resolve();
/// Why the list isn't reaching the account: this device holds no session
/// for the account API, or it lapsed. Signing in on a device (S11's
/// device sign-in) gives a new one.
let listWarning: string | null = null;
const LIST_UNSAVED =
  "Your server list can't be saved to your account from this device right now, so your other devices won't see changes to it.";

/// Merges this device's server list with the vault's, saves the merge to
/// both, and starts or stops servers another device added or left. Runs
/// one at a time; failures leave the local list to merge next time.
function syncList(): Promise<void> {
  syncing = syncing.then(() =>
    syncOnce().catch((error: unknown) => console.warn("comvoip: the server list didn't sync:", error)),
  );
  return syncing;
}

async function syncOnce() {
  if (!saved) return;
  if (!saved.vaultKey || !saved.token) {
    listWarning = LIST_UNSAVED;
    push();
    return;
  }
  const { vaultKey, token } = saved;
  const call = (method: string, path: string, body?: unknown) =>
    fetch(path, {
      method,
      headers: { authorization: `Bearer ${token}`, ...(body ? { "content-type": "application/json" } : {}) },
      body: body ? JSON.stringify(body) : undefined,
    });
  type Item = { item: string; ciphertext: string; version: number };
  const listed = await call("GET", "/v1/account/vault");
  if (listed.status === 401) {
    // The session lapsed after 30 days unused: only signing in renews it.
    listWarning = LIST_UNSAVED;
    push();
    return;
  }
  if (!listed.ok) throw new Error(`listing the vault answered ${listed.status}`);
  listWarning = null;
  let current = ((await listed.json()) as { items: Item[] }).items.find((i) => i.item === "servers") ?? null;
  for (let attempt = 0; attempt < 3; attempt++) {
    const remote = current
      ? new TextDecoder().decode(vault_open(vaultKey, "servers", current.ciphertext))
      : "[]";
    const merged = merge_servers(JSON.stringify(saved.list), remote);
    apply(JSON.parse(merged) as ListEntry[]);
    if (merged === merge_servers(remote, "[]")) return;
    const put = await call("PUT", "/v1/account/vault/servers", {
      ciphertext: vault_seal(vaultKey, "servers", new TextEncoder().encode(merged)),
      version: current?.version ?? 0,
    });
    if (put.ok) return;
    if (put.status !== 409) throw new Error(`saving the server list answered ${put.status}`);
    // Changed on another device meanwhile: merge with that and try again.
    current = ((await put.json()) as { current: Item | null }).current;
  }
}

/// Takes `list` as this device's, opening servers it adds and closing
/// those it removes.
function apply(list: ListEntry[]) {
  if (!saved) return;
  saved.list = list;
  for (const e of list) {
    const present = e.addedAt > (e.removedAt ?? 0);
    if (e.server === saved.home || parseHost(e.server) !== e.server) continue;
    const c = conns.get(e.server);
    if (present && !saved.servers[e.server]) {
      // Signed in only, and only to the community the list names.
      const intent = e.root ? JSON.stringify({ root: e.root }) : null;
      saved.servers[e.server] = { snapshot: null, intent, inviteLink: null };
      open(e.server);
    } else if (!present && saved.servers[e.server] && !saved.servers[e.server].intent && !c?.joining) {
      if (c) close(c);
      delete saved.servers[e.server];
    }
  }
  void persist();
  push();
}

// -- Making an account ------------------------------------------------------

/// An invite link's secret: its code, then after a dot the community's
/// root (its founding entry's hash), which links made before roots were
/// pinned don't carry. A root is 32 bytes in unpadded base64url: 43
/// characters, the last of which leaves its two spare bits zero.
function splitInvite(secret: string): { code: string; root: string | null } {
  const [code, root, ...rest] = secret.split(".");
  if (!code || rest.length > 0 || (root !== undefined && !/^[\w-]{42}[AEIMQUYcgkosw048]$/.test(root))) {
    throw new Problem("That invite link is incomplete. Copy the whole link and try again.");
  }
  return { code, root: root ?? null };
}

/// The intent that joins with `secret`, pinned to its root when it names
/// one.
function joinIntent(secret: string) {
  const { code, root } = splitInvite(secret);
  return { join: { inviteCode: code }, ...(root ? { root } : {}) };
}

function admissionBody(admission: Admission) {
  return "claimToken" in admission
    ? { claim_token: admission.claimToken }
    : { invite_code: splitInvite(admission.inviteCode).code };
}

/// Tries `start` with the name suggested from `displayName`, then with
/// numbered variants while the name is taken.
async function withFreeName<T>(displayName: string, start: (name: string) => Promise<T>): Promise<[string, T]> {
  const base = suggest_name(displayName).slice(0, 26).replace(/[._-]+$/, "") || "user";
  for (let attempt = 0; attempt < 6; attempt++) {
    const name = attempt === 0 ? base : `${base}${Math.floor(1000 + Math.random() * 9000)}`;
    try {
      return [name, await start(name)];
    } catch (error) {
      // 409 is a taken name; the same code with 403 is an invite that no
      // longer works, which no other name fixes.
      if (!(error instanceof Problem) || error.status !== 409) throw error;
    }
  }
  throw new Problem("Couldn't find a free user name. Try a different name.");
}

interface NewIdentity {
  identitySeed: string;
  deviceSeed: string;
  recovery: string;
  document: string;
  certificate: string;
}

/// The identity, its first vault items and the saved state for a new
/// account named `name`.
async function newAccount(displayName: string, name: string, admission: Admission, communityName?: string) {
  const host = location.host;
  const identityJson = new_identity(displayName, name, location.hostname, Date.now());
  const identity = JSON.parse(identityJson) as NewIdentity;
  const vaultKey = vault_key();
  const addedAt = Date.now();
  const encode = (value: unknown) => new TextEncoder().encode(JSON.stringify(value));
  const items = [
    {
      item: "identity",
      ciphertext: vault_seal(
        vaultKey,
        "identity",
        encode({ identitySeed: identity.identitySeed, document: identity.document }),
      ),
    },
    {
      item: "servers",
      ciphertext: vault_seal(vaultKey, "servers", encode([{ server: host, addedAt }])),
    },
  ];
  let intent: unknown;
  let inviteLink: string | null = null;
  if ("claimToken" in admission) {
    const code = b64(crypto.getRandomValues(new Uint8Array(16)));
    intent = {
      found: { claimToken: admission.claimToken, name: communityName || "My community", inviteCode: code },
    };
    inviteLink = `${location.origin}/invite#${code}`;
  } else {
    intent = joinIntent(admission.inviteCode);
  }
  const keys = {
    identitySeed: identity.identitySeed,
    deviceSeed: identity.deviceSeed,
    document: identity.document,
    certificate: identity.certificate,
  };
  const state: Saved = {
    home: host,
    identity: JSON.stringify(keys),
    servers: { [host]: { snapshot: null, intent: JSON.stringify(intent), inviteLink } },
    list: [{ server: host, addedAt }],
    vaultKey,
    token: null,
    recovery: identity.recovery,
    recoveryMadeAt: Date.now(),
  };
  return { identity, vaultKey, items, state };
}

async function finishAccount(state: Saved, session: { token: string }) {
  state.token = session.token;
  saved = state;
  await persist();
  active = state.home;
  open(state.home);
}

// -- Requests from the page ---------------------------------------------------

/// The shown server's connection, once it has a session.
function shown(): Conn {
  const c = conns.get(active);
  if (!c?.session) throw new Problem("Not connected yet.");
  return c;
}

async function serve(request: Request): Promise<unknown> {
  await ready;
  switch (request.op) {
    case "init": {
      store = await Store.open();
      const raw = await store.load();
      if (!raw) {
        push();
        return { account: false };
      }
      saved = upgrade(raw, location.host);
      if (saved.recovery && Date.now() - saved.recoveryMadeAt > RECOVERY_KEPT_MS) saved.recovery = null;
      await persist();
      active = saved.home;
      for (const host of Object.keys(saved.servers)) open(host);
      void syncList();
      return { account: true };
    }
    case "preview": {
      const host = request.host ? parseHost(request.host) : location.host;
      if (!host) throw new Problem("That isn't an invite link.");
      return api(
        `${originOf(host)}/v1/invite`,
        { invite_code: splitInvite(request.inviteCode).code },
        `${serverName(host)} can't be reached right now. Check the link, or try again later.`,
      );
    }
    case "join": {
      if (!saved) throw new Problem("Make an account first.");
      const host = parseHost(request.host);
      if (!host) throw new Problem("That isn't an invite link.");
      active = host;
      if (saved.servers[host]) {
        // Already here, or already joining: show it.
        conns.get(host)!.unread = false;
        push();
        return null;
      }
      saved.servers[host] = {
        snapshot: null,
        intent: JSON.stringify(joinIntent(request.inviteCode)),
        inviteLink: null,
      };
      await persist();
      const c = open(host);
      await new Promise<void>((resolve, reject) => {
        c.joining = { resolve, reject };
      });
      return null;
    }
    case "switch": {
      const c = conns.get(request.host);
      if (!c) throw new Problem("That server isn't in your list.");
      active = c.host;
      c.unread = false;
      push();
      return null;
    }
    case "leave": {
      const c = conns.get(active);
      if (!c?.session) throw new Problem("Not connected yet.");
      c.screen.notice = null;
      const failures = c.screen.failures;
      c.leaving = true;
      c.session.act(JSON.stringify({ kind: "leave" }), Date.now());
      after(c);
      // Refused here (an owner can't leave): say why and stay.
      if (c.screen.failures !== failures) c.leaving = false;
      push();
      return null;
    }
    case "forget":
      forget(request.host);
      return null;
    case "passkeyStart": {
      const [name, started] = await withFreeName(request.displayName, (name) =>
        api<{ ceremony: string; options: unknown }>("/v1/account/passkey/register/start", {
          name,
          display_name: request.displayName,
          ...admissionBody(request.admission),
        }),
      );
      passkeyCeremony = {
        ceremony: started.ceremony,
        name,
        displayName: request.displayName,
        admission: request.admission,
        communityName: request.communityName,
      };
      return started.options;
    }
    case "passkeyFinish": {
      const c = passkeyCeremony;
      if (!c) throw new Problem("Start again: the sign-up was interrupted.");
      passkeyCeremony = null;
      const made = await newAccount(c.displayName, c.name, c.admission, c.communityName);
      const credentialId = unb64(request.credentialId);
      made.items.push({
        item: `wrap/passkey/${(await hexDigest(credentialId)).slice(0, 32)}`,
        ciphertext: wrap_for_passkey(made.vaultKey, request.prfOutput, request.credentialId),
      });
      const signedIn = await api<{ token: string }>("/v1/account/passkey/register/finish", {
        ceremony: c.ceremony,
        credential: request.credential,
        account: { identity_document: made.identity.document, vault: made.items },
      });
      await finishAccount(made.state, signedIn);
      return null;
    }
    case "passwordRegister": {
      const registration = new PasswordRegistration(request.password);
      try {
        const [name, started] = await withFreeName(request.displayName, (name) =>
          api<{ ceremony: string; response: string }>("/v1/account/password/register/start", {
            name,
            request: registration.request,
            ...admissionBody(request.admission),
          }),
        );
        const finished = JSON.parse(registration.finish(request.password, started.response)) as {
          upload: string;
          exportKey: string;
        };
        const made = await newAccount(request.displayName, name, request.admission, request.communityName);
        made.items.push({
          item: "wrap/password",
          ciphertext: wrap_for_password(made.vaultKey, finished.exportKey),
        });
        const signedIn = await api<{ token: string }>("/v1/account/password/register/finish", {
          ceremony: started.ceremony,
          upload: finished.upload,
          account: { identity_document: made.identity.document, vault: made.items },
        });
        await finishAccount(made.state, signedIn);
      } finally {
        registration.free();
      }
      return null;
    }
    case "send": {
      const c = shown();
      const text = request.text.trim();
      if (!text) return null;
      const pending: PendingMessage = { key: ++pendingKey, channel: request.channel, text, failed: false };
      c.screen.pending.push(pending);
      c.screen.notice = null;
      c.session!.send_text(request.channel, text, Date.now());
      after(c);
      push();
      return null;
    }
    case "act": {
      const c = shown();
      c.screen.notice = null;
      c.session!.act(JSON.stringify(request.action), Date.now());
      after(c);
      push();
      return null;
    }
    case "createInvite": {
      const c = shown();
      c.screen.notice = null;
      let code: string | null = null;
      try {
        code = c.session!.create_invite(request.hours, request.maxUses, Date.now());
      } catch {
        // Refused: the engine says why in a failed event, handled below.
      }
      after(c);
      push();
      if (code === null) throw new Problem(c.screen.notice ?? "The invite couldn't be made.");
      const root = c.screen.view?.community?.root;
      return `${originOf(c.host)}/invite#${code}${root ? `.${root}` : ""}`;
    }
    case "audit":
      return JSON.parse(shown().session!.audit()) as unknown;
    case "recoverySaved": {
      if (saved) {
        saved.recovery = null;
        await persist();
      }
      push();
      return null;
    }
  }
}

onmessage = async (event: MessageEvent<Envelope>) => {
  const { id, request } = event.data;
  let reply: ReplyEnvelope["reply"];
  try {
    reply = { ok: true, value: await serve(request) };
  } catch (error) {
    if (error instanceof Problem) {
      reply = { ok: false, message: error.message, code: error.code };
    } else {
      console.error("comvoip worker:", error);
      reply = { ok: false, message: error instanceof Error ? error.message : String(error) };
    }
  }
  postMessage({ id, reply } satisfies ReplyEnvelope);
};
