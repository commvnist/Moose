// The worker that holds this browser's keys and runs the client engine.
//
// The page asks it to make an account and to send messages; it answers
// with a description of the screen. Keys, the vault key and the engine's
// state never leave it, except encrypted into the browser's storage.

import init, {
  PasswordRegistration,
  Session,
  new_identity,
  suggest_name,
  vault_key,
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
  View,
} from "./protocol";
import { Store, type Saved } from "./store";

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

async function api<T>(path: string, body: unknown): Promise<T> {
  let response: Response;
  try {
    response = await fetch(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    });
  } catch {
    throw new Problem("Can't reach the server. Check your connection and try again.");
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

// -- State ------------------------------------------------------------------

let store: Store | null = null;
let saved: Saved | null = null;
let session: Session | null = null;
/// Whether `session` came from a snapshot, so signs in only.
let restored = false;
let socket: WebSocket | null = null;
let backoff = 1000;
let wakeTimer: ReturnType<typeof setTimeout> | null = null;
let saving: Promise<void> = Promise.resolve();
let pendingKey = 0;

const screen: Screen = {
  connection: "connecting",
  view: null,
  messages: {},
  pending: [],
  ready: [],
  inviteLink: null,
  recovery: null,
  notice: null,
  banner: null,
  failures: 0,
};

/// An account being made with a passkey, between the two halves.
let passkeyCeremony: {
  ceremony: string;
  name: string;
  displayName: string;
  admission: Admission;
  communityName?: string;
} | null = null;

function push() {
  screen.inviteLink = saved?.inviteLink ?? null;
  screen.recovery = saved?.recovery ?? null;
  postMessage({ type: "screen", screen });
}

// -- The engine -------------------------------------------------------------

function socketUrl(): string {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  return `${scheme}://${location.host}/v1/gateway`;
}

function setConnection(connection: Connection) {
  screen.connection = connection;
  push();
}

function connect() {
  if (!session) return;
  setConnection("connecting");
  const ws = new WebSocket(socketUrl());
  ws.binaryType = "arraybuffer";
  ws.onopen = () => {
    backoff = 1000;
  };
  ws.onmessage = (event) => {
    if (!session || socket !== ws) return;
    try {
      session.receive(new Uint8Array(event.data as ArrayBuffer), Date.now());
    } catch (error) {
      console.warn("comvoip: closing the connection after a bad frame:", error);
      ws.close();
      return;
    }
    after();
  };
  ws.onclose = () => {
    if (socket !== ws) return;
    socket = null;
    session?.disconnected();
    setConnection("offline");
    // Back off, with jitter, so a restarted server isn't met by every
    // client at once.
    const wait = backoff * (0.5 + Math.random());
    backoff = Math.min(backoff * 2, 30_000);
    setTimeout(connect, wait);
  };
  socket = ws;
}

/// Runs after every call that can change the engine: saves its state
/// before sending what it produced, so a reload never loses a commit or
/// key package the server has seen; then shows its events.
function after() {
  if (!session) return;
  const { frames, events } = session.take() as { frames: Uint8Array<ArrayBuffer>[]; events: string };
  const ws = socket;
  if (frames.length > 0) {
    const snapshot = b64(session.snapshot());
    saving = saving
      .then(async () => {
        if (!saved || !store) return;
        saved.snapshot = snapshot;
        await store.save(saved);
      })
      .then(
        () => {
          if (ws && ws === socket && ws.readyState === WebSocket.OPEN) {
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
  handle(JSON.parse(events) as EngineEvent[]);
  schedule();
}

function schedule() {
  if (wakeTimer) clearTimeout(wakeTimer);
  wakeTimer = null;
  const at = session?.next_wakeup();
  if (at === undefined || at === null) return;
  wakeTimer = setTimeout(() => {
    session?.tick(Date.now());
    after();
  }, Math.max(0, at - Date.now()));
}

type EngineEvent =
  | { type: "signedIn"; member: boolean }
  | { type: "changed" }
  | { type: "ready"; channel: number }
  | ({ type: "message"; history: boolean } & ChatMessage)
  | { type: "failed"; channel: number | null; message: string }
  | { type: "deleted"; channel: number; id: number }
  | { type: "notice"; notice: "hidingChanges" }
  | { type: "notice"; notice: "invalidState"; channel: number; id: number }
  | { type: "notice"; notice: "equivocated"; identity: string }
  | { type: "notice"; notice: "trust"; trust: "fine" | "warn" | "paused" };

function handle(events: EngineEvent[]) {
  let changed = false;
  for (const event of events) {
    switch (event.type) {
      case "signedIn":
        screen.connection = "online";
        if (!event.member && restored && saved?.intent) {
          // A restored session only signs in; join again with the intent
          // that brought this device here.
          restart(saved.intent);
          return;
        }
        if (event.member && saved?.intent) {
          saved.intent = null;
          void persist();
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
        addMessage(event);
        changed = true;
        break;
      case "deleted": {
        const list = screen.messages[event.channel];
        if (list) screen.messages[event.channel] = list.filter((m) => m.id !== event.id);
        changed = true;
        break;
      }
      case "failed":
        screen.notice = event.message;
        screen.failures += 1;
        if (event.channel !== null) {
          for (const p of screen.pending) if (p.channel === event.channel) p.failed = true;
        }
        changed = true;
        break;
      case "notice":
        notice(event);
        changed = true;
        break;
    }
  }
  if (changed) {
    screen.view = JSON.parse(session!.view(Date.now())) as View;
    push();
  }
}

function notice(event: Extract<EngineEvent, { type: "notice" }>) {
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

function addMessage(m: ChatMessage) {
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

function start(newSession: Session, fromSnapshot = false) {
  session = newSession;
  restored = fromSnapshot;
  screen.messages = {};
  screen.ready = [];
  screen.view = JSON.parse(session.view(Date.now())) as View;
  if (socket) {
    const old = socket;
    socket = null;
    old.close();
  }
  connect();
}

function restart(intent: string) {
  if (!saved) return;
  session?.free();
  start(new Session(saved.identity, saved.server, intent));
}

async function persist() {
  saving = saving.then(async () => {
    if (saved && store) await store.save(saved);
  });
  await saving;
}

// -- Making an account ------------------------------------------------------

function admissionBody(admission: Admission) {
  return "claimToken" in admission
    ? { claim_token: admission.claimToken }
    : { invite_code: admission.inviteCode };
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
  const host = location.hostname;
  const identityJson = new_identity(displayName, name, host, Date.now());
  const identity = JSON.parse(identityJson) as NewIdentity;
  const vaultKey = vault_key();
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
      ciphertext: vault_seal(vaultKey, "servers", encode([{ server: host, addedAt: Date.now() }])),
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
    intent = { join: { inviteCode: admission.inviteCode } };
  }
  const keys = {
    identitySeed: identity.identitySeed,
    deviceSeed: identity.deviceSeed,
    document: identity.document,
    certificate: identity.certificate,
  };
  const state: Saved = {
    server: host,
    identity: JSON.stringify(keys),
    snapshot: null,
    intent: JSON.stringify(intent),
    recovery: identity.recovery,
    recoveryMadeAt: Date.now(),
    inviteLink,
  };
  return { identity, vaultKey, items, state };
}

async function finishAccount(state: Saved) {
  saved = state;
  await persist();
  start(new Session(state.identity, state.server, state.intent ?? "{}"));
}

// -- Requests from the page ---------------------------------------------------

async function serve(request: Request): Promise<unknown> {
  await ready;
  switch (request.op) {
    case "init": {
      store = await Store.open();
      saved = await store.load();
      if (!saved) {
        push();
        return { account: false };
      }
      if (saved.recovery && Date.now() - saved.recoveryMadeAt > RECOVERY_KEPT_MS) {
        saved.recovery = null;
        await persist();
      }
      if (saved.snapshot) {
        start(Session.restore(unb64(saved.snapshot), saved.server), true);
      } else {
        start(new Session(saved.identity, saved.server, saved.intent ?? "{}"));
      }
      return { account: true };
    }
    case "preview":
      return api("/v1/invite", { invite_code: request.inviteCode });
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
      await api("/v1/account/passkey/register/finish", {
        ceremony: c.ceremony,
        credential: request.credential,
        account: { identity_document: made.identity.document, vault: made.items },
      });
      await finishAccount(made.state);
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
        await api("/v1/account/password/register/finish", {
          ceremony: started.ceremony,
          upload: finished.upload,
          account: { identity_document: made.identity.document, vault: made.items },
        });
        await finishAccount(made.state);
      } finally {
        registration.free();
      }
      return null;
    }
    case "send": {
      if (!session) throw new Problem("Not connected yet.");
      const text = request.text.trim();
      if (!text) return null;
      const pending: PendingMessage = { key: ++pendingKey, channel: request.channel, text, failed: false };
      screen.pending.push(pending);
      screen.notice = null;
      session.send_text(request.channel, text, Date.now());
      after();
      push();
      return null;
    }
    case "act": {
      if (!session) throw new Problem("Not connected yet.");
      screen.notice = null;
      session.act(JSON.stringify(request.action), Date.now());
      after();
      push();
      return null;
    }
    case "createInvite": {
      if (!session) throw new Problem("Not connected yet.");
      screen.notice = null;
      let code: string | null = null;
      try {
        code = session.create_invite(request.hours, request.maxUses, Date.now());
      } catch {
        // Refused: the engine says why in a failed event, handled below.
      }
      after();
      push();
      if (code === null) throw new Problem(screen.notice ?? "The invite couldn't be made.");
      return `${location.origin}/invite#${code}`;
    }
    case "audit": {
      if (!session) throw new Problem("Not connected yet.");
      return JSON.parse(session.audit()) as unknown;
    }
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
