// The page's side of the worker: requests with replies, and screen updates.

import { apply } from "./changes";
import type { CallEvent, Draft, Envelope, Profile, Push, ReplyEnvelope, Request, Screen } from "./protocol";
import type { Given } from "./given";
import { readCommon } from "./password";
import { askKeyStore, inPhoneApp } from "./system";
import { say } from "./ui/Notice";
import engineUrl from "./wasm/moose_wasm_bg.wasm?url";

export type Notice = Extract<Push, { type: "notify" | "unnotify" }>;

export class WorkerError extends Error {
  constructor(
    message: string,
    public code?: string,
  ) {
    super(message);
  }
}

export class Client {
  // Named as in given.ts: the build takes nothing but plain text here.
  private worker = inPhoneApp
    ? new Worker(new URL("./worker.ts", import.meta.url), { type: "module", name: "given" })
    : new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
  /// Whether the worker sent anything yet: its script runs.
  private heard = false;
  private next = 1;
  private waiting = new Map<number, (reply: ReplyEnvelope["reply"]) => void>();
  private listeners = new Set<(screen: Screen) => void>();
  private callListeners = new Set<(where: string, event: CallEvent) => void>();
  private removedListeners = new Set<(keysChanged: boolean) => void>();
  /// The newest screen, for components that read it outside the tree.
  private last: Screen | null = null;
  private profileListeners = new Set<(profiles: Record<string, Profile>) => void>();
  private makingListeners = new Set<(name: string) => void>();
  private noticeListeners = new Set<(notice: Notice) => void>();
  private emojiListeners = new Set<(used: string[]) => void>();
  private draftListeners = new Set<(drafts: Record<string, Draft>) => void>();

  constructor() {
    if (inPhoneApp) void this.give();
    this.worker.onmessage = (event: MessageEvent<ReplyEnvelope | Push>) => {
      this.heard = true;
      const data = event.data;
      if ("type" in data) {
        if (data.type === "call") {
          for (const listener of this.callListeners) listener(data.where, data.event);
        } else if (data.type === "reload") {
          location.reload();
        } else if (data.type === "system") {
          const { id, call, bytes } = data;
          void askKeyStore(call, bytes).then((answer) => this.request({ op: "systemAnswer", id, answer }));
        } else if (data.type === "removed") {
          for (const listener of this.removedListeners) listener(data.keysChanged);
        } else if (data.type === "making") {
          for (const listener of this.makingListeners) listener(data.name);
        } else if (data.type === "profiles") {
          for (const listener of this.profileListeners) listener(data.profiles);
        } else if (data.type === "emoji") {
          for (const l of this.emojiListeners) l(data.used);
        } else if (data.type === "drafts") {
          for (const listener of this.draftListeners) listener(data.drafts);
        } else if (data.type === "notify" || data.type === "unnotify") {
          for (const listener of this.noticeListeners) listener(data);
        } else {
          this.last = apply(this.last, data.change);
          for (const listener of this.listeners) listener(this.last);
        }
        return;
      }
      this.waiting.get(data.id)?.(data.reply);
      this.waiting.delete(data.id);
    };
    // Before the worker's first message, its script itself failed (an old
    // page after an update, a blocked file): nothing will answer, so say so
    // instead of waiting. After it, one job in it threw, and the rest go on.
    this.worker.onerror = (event) => {
      event.preventDefault();
      if (this.heard) {
        console.error("moose: an error in the worker:", event.message, `${event.filename}:${event.lineno}`);
        return;
      }
      for (const answer of this.waiting.values()) {
        answer({ ok: false, message: "The app couldn't start. Reload the page to try again." });
      }
      this.waiting.clear();
    };
  }

  /// Hands the worker its files. It holds every request until then.
  private async give() {
    let given: Given = { missing: true };
    try {
      const read = async () => {
        const response = await fetch(engineUrl, { cache: "no-store" });
        if (!response.ok) throw new Error(`${engineUrl}: ${response.status}`);
        return response.arrayBuffer();
      };
      const [engine, common] = await Promise.all([read(), readCommon()]);
      given = { engine, common };
    } catch (error) {
      console.error("moose: the app's own files:", error);
    }
    this.worker.postMessage(given, "engine" in given ? [given.engine] : []);
  }

  /// Sends `request`, handing the worker `transfer` (a message port).
  request<T = unknown>(request: Request, transfer: Transferable[] = []): Promise<T> {
    const id = this.next++;
    return new Promise<T>((resolve, reject) => {
      this.waiting.set(id, (reply) => {
        if (reply.ok) resolve(reply.value as T);
        else {
          // Whatever asked is gone from the screen with its community.
          if (reply.code === "MEANWHILE") say(reply.message);
          reject(new WorkerError(reply.message, reply.code));
        }
      });
      this.worker.postMessage({ id, request, on: this.last?.host } satisfies Envelope, transfer);
    });
  }

  onScreen(listener: (screen: Screen) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  /// For `useSyncExternalStore`: the newest screen and its changes.
  subscribeScreen = (listener: () => void) => this.onScreen(listener);
  screen = () => this.last;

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

  onMaking(listener: (name: string) => void): () => void {
    this.makingListeners.add(listener);
    return () => this.makingListeners.delete(listener);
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
