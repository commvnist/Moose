// The page's side of the worker: requests with replies, and screen updates.

import { apply, tell } from "./shared/changes";
import { cleaners } from "./shared/cleaning";
import type { CallEvent, Draft, Envelope, GraveKind, Profile, Push, ReplyEnvelope, Request, Screen, WayIn } from "./shared/protocol";
import { NO_PART, NOT_LOADED, NOT_WHOLE, type Given } from "./shared/given";
import { forgetHadAccount } from "./keep";
import { replaced } from "./offline";
import { ANEW, ANEW_NOW, RELOADED } from "./shared/storageNames";
import type { Leaves } from "./shared/store";
import { readCommon } from "./password";
import { leavingHere } from "./shared/leaving";
import { askKeyStore } from "./system";
import { platform } from "./platform";
const inPhoneApp = platform.inPhoneApp;
import { quietly, say } from "./ui/Notice";
import engineUrl from "./wasm/moose_wasm_bg.wasm?url";

export type Notice = Extract<Push, { type: "notify" | "unnotify" }>;

/// What the worker asks a way into the account for; `times` grows each time.
export interface WayAsked {
  id: string;
  kind: GraveKind;
  /// Why the last answer won't do.
  wrong: string | null;
  times: number;
}

export class WorkerError extends Error {
  constructor(
    message: string,
    public code?: string,
    /// With `OTHER_ACCOUNT`: the account it was said of, hex.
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

/// How long another worker may take to store what this one can't, and how soon
/// after the last time the page starts anew for that at the earliest: a disk
/// that is full over and over isn't to have it do so each time.
const STORE_FOR_MS = 40_000;
const ANEW_AGAIN_MS = 300_000;
/// For that it waits until nothing was written for this long, and how often it
/// has all stored again where something was written meanwhile. After that it
/// is left for the next time.
const PAUSE_MS = 1_000;
const PAUSE_FOR_MS = 15_000;
const STORED_MOST = 5;
const NOT_NOW = "a call began meanwhile, or something is written that no draft keeps";
/// Fields that hold a choice or a search, which nobody misses.
const NO_WORDS: ReadonlySet<string> = new Set(["checkbox", "radio", "range", "color", "search"]);
/// What a person writes: these requests hand it to the worker.
const WRITES: ReadonlySet<Request["op"]> = new Set(["keepDrafts", "send", "edit"]);
/// Whether this page was loaded as `Client.anew` had it, told once.
export const cameAnew = (() => {
  try {
    const is = sessionStorage.getItem(ANEW_NOW) !== null;
    sessionStorage.removeItem(ANEW_NOW);
    return is;
  } catch {
    return false;
  }
})();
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
  private removedListeners = new Set<(copy: boolean) => void>();
  /// What is said of an account that left and isn't deleted yet.
  private leaving: { says: string | null; stay: boolean } = { says: null, stay: false };
  private leavingListeners = new Set<() => void>();
  /// The newest screen, for components that read it outside the tree.
  private last: Screen | null = null;
  private profileListeners = new Set<(profiles: Record<string, Profile>) => void>();
  /// How far the start is with messages a repair had saved; null before any.
  private puttingBack: number | null = null;
  /// The app still looks at what is stored here, before it is opened.
  private checking = false;
  private puttingListeners = new Set<() => void>();
  private asksWay: WayAsked | null = null;
  private wayListeners = new Set<() => void>();
  private noticeListeners = new Set<(notice: Notice) => void>();
  private emojiListeners = new Set<(used: string[]) => void>();
  private draftListeners = new Set<(drafts: Record<string, Draft>) => void>();
  private clean = cleaners((id, answer) => quietly(this.request({ op: "cleanAnswer", id, answer })), CANT.message);

  /// How often something was written on this page, in whatever field, and when
  /// last.
  private written = { times: 0, at: -Infinity };
  private wrote = () => (this.written = { times: this.written.times + 1, at: performance.now() });
  /// What stood in a field before anybody wrote in it.
  private stood = new WeakMap<EventTarget, string>();
  private entered = ({ target }: Event) => {
    if ((target instanceof HTMLTextAreaElement || target instanceof HTMLInputElement) && !this.fields.has(target)) this.stood.set(target, target.value);
  };
  private typed = ({ target }: Event) => {
    this.wrote();
    if (target instanceof HTMLTextAreaElement || (target instanceof HTMLInputElement && !NO_WORDS.has(target.type))) this.fields.add(target);
  };
  /// The fields somebody wrote in. What is in them is nowhere else, but for
  /// those in a `data-kept`, whose words are with the drafts or saved.
  private fields = new Set<HTMLInputElement | HTMLTextAreaElement>();
  private isWriting(): boolean {
    for (const field of this.fields) {
      if (!field.isConnected) this.fields.delete(field);
      else if (field.value.trim() && field.value !== this.stood.get(field) && !field.closest("[data-kept]")) return true;
    }
    return false;
  }

  constructor() {
    globalThis.document?.addEventListener("focusin", this.entered, true);
    globalThis.document?.addEventListener("input", this.typed, true);
    this.start();
  }

  private made(): Worker {
    // Named as in given.ts: the build takes nothing but plain text here.
    const worker = inPhoneApp
      ? new Worker(new URL("./worker.ts", import.meta.url), { type: "module", name: "given" })
      : new Worker(new URL("./worker.ts", import.meta.url), { type: "module" });
    if (inPhoneApp) void this.give(worker);
    return worker;
  }

  /// Asked before the page starts anew by itself: false while it may not. What
  /// is typed is to be with the worker then.
  mayStartAnew: () => boolean = () => true;
  private startingAnew = false;
  private mayLeavePage = () => !this.isWriting() && this.mayStartAnew();

  /// Has a second worker store what this one no longer can, and then loads the
  /// page anew. Where that fails all stays as it is, and the worker asks again.
  private async anew() {
    const last = () => {
      try {
        return Number(sessionStorage.getItem(ANEW));
      } catch {
        return Date.now();
      }
    };
    const before = last();
    const ago = Date.now() - before;
    // One still to come is from before the clock was set back.
    if (this.startingAnew || (ago >= 0 && ago < ANEW_AGAIN_MS) || !this.mayLeavePage()) return;
    this.startingAnew = true;
    try {
      for (let times = 1; ; times++) {
        const until = performance.now() + PAUSE_FOR_MS;
        while (performance.now() - this.written.at < PAUSE_MS && performance.now() < until) await new Promise((done) => setTimeout(done, PAUSE_MS / 10));
        if (!this.mayLeavePage()) throw new Error(NOT_NOW);
        const at = this.written.times;
        await this.storedByAnother();
        if (!this.mayLeavePage()) throw new Error(NOT_NOW);
        // What came since is only here.
        if (this.written.times === at) break;
        if (times === STORED_MOST) throw new Error("something was written all the while");
      }
      sessionStorage.setItem(ANEW, String(Date.now()));
      sessionStorage.setItem(ANEW_NOW, "1");
      location.reload();
    } catch (error) {
      // Another tab changed the lock or the keys: nothing here can be stored.
      if (error instanceof WorkerError && error.code === "STALE" && this.mayLeavePage()) return location.reload();
      console.warn("moose: what isn't stored couldn't be by another worker:", error);
      this.startingAnew = false;
    }
  }

  private async storedByAnother() {
    let other: Worker | null = null;
    try {
      // Straight from one to the other: it holds the account.
      const { port1, port2 } = new MessageChannel();
      const stored = new Promise<Leaves>((resolve, reject) => {
        setTimeout(() => reject(new Error("it took too long")), STORE_FOR_MS);
        other = this.made();
        other.onerror = () => reject(new Error("the second worker didn't load"));
        other.onmessage = ({ data }: MessageEvent<ReplyEnvelope | Push>) => {
          if ("reply" in data) data.reply.ok ? resolve(data.reply.value as Leaves) : reject(new WorkerError(data.reply.message, data.reply.code));
        };
        other.postMessage({ id: 0, request: { op: "saveFor", from: port2 } } satisfies Envelope, [port2]);
      });
      stored.catch(() => undefined);
      if (await this.request<boolean>({ op: "handOver", to: port1 }, [port1])) await this.request({ op: "savedBy", marks: await stored });
    } finally {
      (other as Worker | null)?.terminate();
    }
  }

  private start() {
    this.worker = this.made();
    this.worker.onmessage = (event: MessageEvent<ReplyEnvelope | Push>) => {
      this.heard = true;
      const data = event.data;
      if ("type" in data) {
        if (data.type === "call") {
          for (const listener of this.callListeners) listener(data.where, data.event);
        } else if (data.type === "reload") {
          location.reload();
        } else if (data.type === "anew") {
          void this.anew();
        } else if (data.type === "puttingBack") {
          this.puttingBack = data.part;
          for (const listener of this.puttingListeners) listener();
        } else if (data.type === "checking") {
          this.checking = data.is;
          for (const listener of this.puttingListeners) listener();
        } else if (data.type === "system") {
          const { id, call, bytes } = data;
          quietly((call.startsWith("leaving") ? Promise.resolve(leavingHere(call)) : askKeyStore(call, bytes)).then((answer) => this.request({ op: "systemAnswer", id, answer })));
        } else if (data.type === "clean") {
          this.clean(data);
        } else if (data.type === "way") {
          this.asksWay = data.asks && { id: data.id, ...data.asks, times: (this.asksWay?.times ?? 0) + 1 };
          for (const listener of this.wayListeners) listener();
        } else if (data.type === "removed") {
          for (const listener of this.removedListeners) listener(data.copy);
        } else if (data.type === "leaving") {
          this.leaves(data.says, !!data.stay);
        } else if (data.type === "left") {
          forgetHadAccount();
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
          tell(this.listeners, this.last);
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
      this.leaves(null, false);
      this.start();
    }
  }

  /// Sends `request`, handing the worker `transfer` (a message port).
  request<T = unknown>(request: Request, transfer: Transferable[] = []): Promise<T> {
    if (WRITES.has(request.op)) this.wrote();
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
    part: () => (this.checking ? ("checking" as const) : this.puttingBack),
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

  readonly whileLeaving = {
    subscribe: (listener: () => void) => {
      this.leavingListeners.add(listener);
      return () => void this.leavingListeners.delete(listener);
    },
    says: () => this.leaving.says,
    stay: () => this.leaving.stay,
  };

  /// What the worker asks the person's password or recovery key for.
  readonly wayAsked = {
    subscribe: (listener: () => void) => {
      this.wayListeners.add(listener);
      return () => void this.wayListeners.delete(listener);
    },
    now: () => this.asksWay,
  };

  /// Answers that; null: the person won't.
  answerWay(id: string, way: WayIn | null) {
    quietly(this.request({ op: "way", id, way }));
  }

  private leaves(says: string | null, stay: boolean) {
    this.leaving = { says, stay };
    for (const listener of this.leavingListeners) listener();
  }

  onRemoved(listener: (copy: boolean) => void): () => void {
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
