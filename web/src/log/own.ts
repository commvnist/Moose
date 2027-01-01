// The messages this page drew as they were written, before the worker has
// them. They belong to the page and not to the conversation shown, so one
// that won't go is still there, with its words, after looking elsewhere. The
// worker keeps those through a restart.

import { useMemo, useSyncExternalStore } from "react";
import { type Client, WorkerError } from "../client";
import { keptDraft } from "../drafts";
import { FILES_GONE, type PendingMessage, type Request, type UploadChip } from "../shared/protocol";

/// A file chosen and not yet among the uploads.
export interface Adding extends Pick<UploadChip, "id" | "name" | "type" | "size"> {
  /// Whether its hidden data is taken out, once its message was sent; until
  /// then that is as the field says.
  clean?: boolean;
  taken: Promise<unknown>;
}

export interface Own {
  /// The server or conversation it goes to, as for its files.
  where: string;
  pending: PendingMessage;
  request: Extract<Request, { op: "send" }>;
  /// Its files that the worker didn't have yet as it was written: `taken`
  /// rejects where one isn't taken.
  adding: Adding[];
}

let all: Own[] = [];
const listeners = new Set<() => void>();
const set = (next: Own[]) => {
  all = next;
  for (const l of listeners) l();
};
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

// Another tab, or this one's worker, tells the key of one not sent that it
// sends again or has removed (worker.ts `claim`).
new BroadcastChannel("moose-unsent").onmessage = ({ data: key }: MessageEvent<string>) => {
  if (ownOf(key)?.pending.failed) forget(key);
};

const NO_FILES: ReadonlySet<string> = new Set();
/// The files that go with these messages, by their upload.
export function useOwnFiles(): ReadonlySet<string> {
  const now = useSyncExternalStore(subscribe, () => all);
  return useMemo(() => (now.length === 0 ? NO_FILES : new Set(now.flatMap((o) => o.request.files ?? []))), [now]);
}

export function useOwn(where: string): PendingMessage[] {
  const now = useSyncExternalStore(subscribe, () => all);
  return useMemo(() => now.filter((o) => o.where === where).map((o) => o.pending), [now, where]);
}

/// Hands `o` to the worker, again where it was refused. It is here until
/// the worker answers that it has it; only a message from the server ever
/// shows one as sent.
export async function deliver(client: Client, o: Own): Promise<void> {
  const { key } = o.pending;
  const { waits: _, ...pending } = o.pending;
  const as = (failed: boolean): Own => ({ ...o, pending: { ...pending, failed } });
  // Another draft may be under its key by the time it is sent again.
  const { draft, ...again } = o.request;
  const others = all.filter((x) => x.pending.key !== key);
  let refused: unknown = null;
  if (o.adding.length > 0) {
    set([...others, { ...o, pending: { ...pending, failed: false, waits: { files: { sent: 0, total: 0 } } } }]);
    for (const each of await Promise.allSettled(o.adding.map((f) => f.taken))) if (each.status === "rejected") refused ??= each.reason;
    // Taken back meanwhile.
    if (!ownOf(key)) return;
  }
  set([...all.filter((x) => x.pending.key !== key), as(false)]);
  try {
    // What was typed since is another draft, kept under the same key. One of
    // its files refused, the worker keeps it as not sent.
    await client.request(draft && keptDraft(draft) ? again : o.request);
    forget(key);
  } catch (e) {
    // Another tab has it by now: its row here is no message any more.
    if (e instanceof WorkerError && e.code === "ELSEWHERE") forget(key);
    else {
      const now: Own = { ...as(true), request: again, adding: [] };
      if (refused || (e instanceof WorkerError && e.code === FILES_GONE)) now.pending.filesGone = true;
      set(all.map((x) => (x.pending.key === key ? now : x)));
    }
    throw refused ?? e;
  }
}

export const ownOf = (key: string) => all.find((o) => o.pending.key === key);
export const forget = (key: string) => set(all.filter((o) => o.pending.key !== key));
