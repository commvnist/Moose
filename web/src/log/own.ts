// The messages this page drew as they were written, before the worker has
// them. They belong to the page and not to the conversation shown, so one
// that won't go is still there, with its words, after looking elsewhere. The
// worker keeps those through a restart.

import { useMemo, useSyncExternalStore } from "react";
import { type Client, WorkerError } from "../client";
import type { PendingMessage, Request } from "../protocol";

export interface Own {
  /// The server or conversation it goes to, as for its files.
  where: string;
  pending: PendingMessage;
  request: Extract<Request, { op: "send" }>;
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
new BroadcastChannel("comvoip-unsent").onmessage = ({ data: key }: MessageEvent<string>) => {
  if (ownOf(key)?.pending.failed) forget(key);
};

export function useOwn(where: string): PendingMessage[] {
  const now = useSyncExternalStore(subscribe, () => all);
  return useMemo(() => now.filter((o) => o.where === where).map((o) => o.pending), [now, where]);
}

/// Hands `o` to the worker, again where it was refused. It is here until
/// the worker answers that it has it; only a message from the server ever
/// shows one as sent.
export async function deliver(client: Client, o: Own): Promise<void> {
  const { key } = o.pending;
  const as = (failed: boolean): Own => ({ ...o, pending: { ...o.pending, failed } });
  // Another draft may be under its key by the time it is sent again.
  const { draft: _, ...again } = o.request;
  set([...all.filter((x) => x.pending.key !== key), as(false)]);
  try {
    await client.request(o.request);
    forget(key);
  } catch (e) {
    // Another tab has it by now: its row here is no message any more.
    if (e instanceof WorkerError && e.code === "ELSEWHERE") forget(key);
    else set(all.map((x) => (x.pending.key === key ? { ...as(true), request: again } : x)));
    throw e;
  }
}

export const ownOf = (key: string) => all.find((o) => o.pending.key === key);
export const forget = (key: string) => set(all.filter((o) => o.pending.key !== key));
