// The page's side of the worker: requests with replies, and screen updates.

import { apply } from "./changes";
import { cleaners } from "./cleaning";
import type { CallEvent, Draft, Envelope, Profile, Push, ReplyEnvelope, Request, Screen } from "./protocol";
import { NO_PART, NOT_LOADED, NOT_WHOLE, type Given } from "./given";
import { replaced } from "./offline";
import { readCommon } from "./password";
import { askKeyStore, inPhoneApp } from "./system";
import { quietly, say } from "./ui/Notice";
import engineUrl from "./wasm/moose_wasm_bg.wasm?url";
import { sayMaking } from "./phoneMove";

export type Notice = Extract<Push, { type: "notify" | "unnotify" }>;

export class WorkerError extends Error {
  constructor(
    message: string,
    public code?: string,
    /// With `KEYS_DIFFER`: the key it was said of, hex.
    public identity?: string,
  ) {
    super(message);
  }
}

/// The waits before a part of the app is loaded again where it didn't load,
/// as while the connection drops or the computer is busy.
const LOAD_AGAIN_MS = [500, 2_500];
/// The first and the longest wait before the app starts again by itself
/// where that wasn't enough. It starts at once when the connection is back.
const START_AGAIN_MS = 5_000;
const START_AGAIN_MOST_MS = 60_000;
const CANT = { ok: false, message: inPhoneApp ? NOT_WHOLE : NOT_LOADED, code: NO_PART } as const;

/// Opens the page again, but not a second time in this tab before the app
/// has opened: where the old page comes back each time, that wouldn't help.
function reloadOnce(): boolean {
  try {
    if (sessionStorage.getItem(RELOADED)) return false;
    sessionStorage.setItem(RELOADED, "1");
  } catch {
    return false;
  }
  location.reload();
  return true;
}
const RELOADED = "moose.reloaded";
const opened = () => {
  try {
    sessionStorage.removeItem(RELOADED);
  } catch {
    // Nothing was kept there either.
  }
};

export class Client {
  private worker!: Worker;
  /// Whether the worker sent anything yet: its script runs.
  private heard = false;
  /// How often its script didn't load.
  private failed = 0;
  private next = 1;
  /// Requests not answered yet; `again` is null for one that can't be sent twice.
  private waiting = new Map<number, { answer: (reply: ReplyEnvelope["reply"]) => void; again: Envelope | null }>();
  private listeners = new Set<(screen: Screen) => void>();
  private callListeners = new Set<(where: string, event: CallEvent) => void>();
  private removedListeners = new Set<(keysChanged: boolean) => void>();
  /// The newest screen, for components that read it outside the tree.
  private last: Screen | null = null;
  private profileListeners = new Set<(profiles: Record<string, Profile>) => void>();
  /// How far the start is with messages a repair had saved; null before any.
  private puttingBack: number | null = null;
  private puttingListeners = new Set<() => void>();
  private noticeListeners = new Set<(notice: Notice) => void>();
  private emojiListeners = new Set<(used: string[]) => void>();
  private draftListeners = new Set<(drafts: Record<string, Draft>) => void>();
  private clean = cleaners((id, answer) => quietly(this.request({ op: "cleanAnswer", id, answer })), CANT.message);

  constructor() {
    this.start();
  }

  private start() {
    // Named as in given.ts: the build takes nothing but plain text here.
    this.worker = inPhoneApp
      ? new Worker(new URL("./worker.ts", import.meta.url), { type: "module", name: "given" })
      : new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
    if (inPhoneApp) void this.give(this.worker);
    this.worker.onmessage = (event: MessageEvent<ReplyEnvelope | Push>) => {
      this.heard = true;
      const data = event.data;
      if ("type" in data) {
        if (data.type === "call") {
          for (const listener of this.callListeners) listener(data.where, data.event);
        } else if (data.type === "reload") {
          location.reload();
        } else if (data.type === "making") {
          sayMaking("making");
        } else if (data.type === "puttingBack") {
          this.puttingBack = data.part;
          for (const listener of this.puttingListeners) listener();
        } else if (data.type === "system") {
          const { id, call, bytes } = data;
          quietly(askKeyStore(call, bytes).then((answer) => this.request({ op: "systemAnswer", id, answer })));
        } else if (data.type === "clean") {
          this.clean(data);
        } else if (data.type === "removed") {
          for (const listener of this.removedListeners) listener(data.keysChanged);
        } else if (data.type === "profiles") {
          for (const listener of this.profileListeners) listener(data.profiles);
        } else if (data.type === "emoji") {
          for (const l of this.emojiListeners) l(data.used);
        } else if (data.type === "drafts") {
          for (const listener of this.draftListeners) listener(data.drafts);
        } else if (data.type === "notify" || data.type === "unnotify") {
          for (const listener of this.noticeListeners) listener(data);
        } else if (data.type === "screen") {
          this.last = apply(this.last, data.change);
          for (const listener of this.listeners) listener(this.last);
        }
        return;
      }
      this.waiting.get(data.id)?.answer(data.reply);
      this.waiting.delete(data.id);
    };
    // Before the worker's first message, which it sends as soon as it runs,
    // its script itself failed: it is loaded again, and where that doesn't
    // help (an old page after an update, a blocked file) nothing will answer,
    // so say so instead of waiting. After it, one job in it threw, and the
    // rest go on.
    this.worker.onerror = (event) => {
      event.preventDefault();
      if (this.heard) {
        console.error("moose: an error in the worker:", event.message, `${event.filename}:${event.lineno}`);
        return;
      }
      this.worker.terminate();
      const wait = LOAD_AGAIN_MS[this.failed++];
      if (wait === undefined) return this.giveUp(() => true);
      setTimeout(() => {
        this.start();
        this.giveUp(({ again }) => !again);
        for (const { again } of this.waiting.values()) this.worker.postMessage(again);
      }, wait);
    };
  }

  /// Answers the requests `which` names that nothing will.
  private giveUp(which: (asked: { again: Envelope | null }) => boolean) {
    for (const [id, asked] of [...this.waiting]) {
      if (!which(asked)) continue;
      this.waiting.delete(id);
      asked.answer(CANT);
    }
  }

  /// Hands `worker` its files. It holds every request until then.
  private async give(worker: Worker) {
    let given: Given = { missing: true };
    const read = async () => {
      const response = await fetch(engineUrl, { cache: "no-store" });
      if (!response.ok) throw new Error(`${engineUrl}: ${response.status}`);
      return response.arrayBuffer();
    };
    for (const wait of [...LOAD_AGAIN_MS, null]) {
      try {
        const [engine, common] = await Promise.all([read(), readCommon()]);
        given = { engine, common };
        break;
      } catch (error) {
        console.warn("moose: the app's own files:", error);
        if (wait !== null) await new Promise((done) => setTimeout(done, wait));
      }
    }
    worker.postMessage(given, "engine" in given ? [given.engine] : []);
  }

  /// Starts the app with `request`, for as long as a part of it isn't there:
  /// `onMissing` is told each time, and a worker started anew tries again. A
  /// part gone with its release comes with the page of the next one.
  async open<T>(request: Request, onMissing: (error: Error) => void): Promise<T> {
    for (let wait = START_AGAIN_MS; ; wait = Math.min(2 * wait, START_AGAIN_MOST_MS)) {
      try {
        const reply = await this.request<T>(request);
        opened();
        return reply;
      } catch (error) {
        if (!(error instanceof WorkerError) || error.code !== NO_PART) throw error;
        if ((await replaced()) && reloadOnce()) return new Promise(() => {});
        onMissing(error);
      }
      await new Promise<void>((done) => {
        const go = () => {
          clearTimeout(timer);
          removeEventListener("online", go);
          done();
        };
        const timer = setTimeout(go, wait);
        addEventListener("online", go);
      });
      this.worker.terminate();
      this.giveUp(() => true);
      this.failed = 0;
      this.heard = false;
      this.last = null;
      this.start();
    }
  }

  /// Sends `request`, handing the worker `transfer` (a message port).
  request<T = unknown>(request: Request, transfer: Transferable[] = []): Promise<T> {
    const envelope: Envelope = { id: this.next++, request, on: this.last?.host };
    return new Promise<T>((resolve, reject) => {
      const answer = (reply: ReplyEnvelope["reply"]) => {
        if (reply.ok) resolve(reply.value as T);
        else {
          // Whatever asked is gone from the screen with its community.
          if (reply.code === "MEANWHILE") say(reply.message);
          reject(new WorkerError(reply.message, reply.code, reply.identity));
        }
      };
      if (!this.heard && this.failed > LOAD_AGAIN_MS.length) return answer(CANT);
      this.waiting.set(envelope.id, { answer, again: transfer.length > 0 ? null : envelope });
      this.worker.postMessage(envelope, transfer);
    });
  }

  onScreen(listener: (screen: Screen) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  /// For `useSyncExternalStore`: the newest screen and its changes.
  subscribeScreen = (listener: () => void) => this.onScreen(listener);
  screen = () => this.last;

  readonly whilePuttingBack = {
    subscribe: (listener: () => void) => {
      this.puttingListeners.add(listener);
      return () => void this.puttingListeners.delete(listener);
    },
    part: () => this.puttingBack,
  };

  onNotice(listener: (notice: Notice) => void): () => void {
    this.noticeListeners.add(listener);
    return () => this.noticeListeners.delete(listener);
  }

  onDrafts(listener: (drafts: Record<string, Draft>) => void): () => void {
    this.draftListeners.add(listener);
    return () => this.draftListeners.delete(listener);
  }

  onEmoji(listener: (used: string[]) => void): () => void {
    this.emojiListeners.add(listener);
    return () => this.emojiListeners.delete(listener);
  }

  onRemoved(listener: (keysChanged: boolean) => void): () => void {
    this.removedListeners.add(listener);
    return () => this.removedListeners.delete(listener);
  }

  onProfiles(listener: (profiles: Record<string, Profile>) => void): () => void {
    this.profileListeners.add(listener);
    return () => this.profileListeners.delete(listener);
  }

  onCall(listener: (where: string, event: CallEvent) => void): () => void {
    this.callListeners.add(listener);
    return () => this.callListeners.delete(listener);
  }
}
