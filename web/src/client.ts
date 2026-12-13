// The page's side of the worker: requests with replies, and screen updates.

import type { CallEvent, Envelope, Push, ReplyEnvelope, Request, Screen } from "./protocol";

export class WorkerError extends Error {
  constructor(
    message: string,
    public code?: string,
  ) {
    super(message);
  }
}

export class Client {
  private worker = new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
  private next = 1;
  private waiting = new Map<number, (reply: ReplyEnvelope["reply"]) => void>();
  private listeners = new Set<(screen: Screen) => void>();
  private callListeners = new Set<(where: string, event: CallEvent) => void>();
  private removedListeners = new Set<(keysChanged: boolean) => void>();

  constructor() {
    this.worker.onmessage = (event: MessageEvent<ReplyEnvelope | Push>) => {
      const data = event.data;
      if ("type" in data) {
        if (data.type === "call") {
          for (const listener of this.callListeners) listener(data.where, data.event);
        } else if (data.type === "removed") {
          for (const listener of this.removedListeners) listener(data.keysChanged);
        } else {
          for (const listener of this.listeners) listener(data.screen);
        }
        return;
      }
      this.waiting.get(data.id)?.(data.reply);
      this.waiting.delete(data.id);
    };
    // The worker's script itself failed (an old page after an update, a
    // blocked file): nothing will answer, so say so instead of waiting.
    this.worker.onerror = (event) => {
      event.preventDefault();
      for (const answer of this.waiting.values()) {
        answer({ ok: false, message: "The app couldn't start. Reload the page to try again." });
      }
      this.waiting.clear();
    };
  }

  /// Sends `request`, handing the worker `transfer` (a message port).
  request<T = unknown>(request: Request, transfer: Transferable[] = []): Promise<T> {
    const id = this.next++;
    return new Promise<T>((resolve, reject) => {
      this.waiting.set(id, (reply) => {
        if (reply.ok) resolve(reply.value as T);
        else reject(new WorkerError(reply.message, reply.code));
      });
      this.worker.postMessage({ id, request } satisfies Envelope, transfer);
    });
  }

  onScreen(listener: (screen: Screen) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  onRemoved(listener: (keysChanged: boolean) => void): () => void {
    this.removedListeners.add(listener);
    return () => this.removedListeners.delete(listener);
  }

  onCall(listener: (where: string, event: CallEvent) => void): () => void {
    this.callListeners.add(listener);
    return () => this.callListeners.delete(listener);
  }
}
