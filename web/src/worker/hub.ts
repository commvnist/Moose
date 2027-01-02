// What a feature may call upwards, into worker.ts, which fills this in with
// `join` as it starts. Features load before worker.ts's own body runs, so they
// must not call any of it as they load: until then each throws.

import type { Vault } from "../shared/pieces";
import type { View } from "../shared/protocol";
import type { Session } from "../wasm/moose_wasm.js";
import type { Conn, Space } from "./conn";

export interface Hub {
  tellFriends: () => Promise<unknown>;
  syncInbox: () => Promise<void>;
  viewOf: (session: Session) => View;
  keepChoice: () => Promise<void>;
  syncVault: (item: "blocked" | "verified" | "friends") => Promise<boolean>;
  settleStatuses: () => void;
  wakeAnew: (key: string, s: Space) => unknown;
  api: <T>(path: string, body: unknown) => Promise<T>;
  admissionBody: (admission: { claimToken: string }, name: string) => object;
  persist: () => Promise<void>;
  look: (vault: Vault) => Promise<void>;
  push: () => void;
  after: (c: Conn) => void;
  afterSpace: (c: Conn, s: Space) => void;
  authed: (token: string, method: string, path: string, body?: unknown) => Promise<Response>;
  published: (domain: string, what: "id" | "profile" | "rotation", name: string, fresh?: boolean) => Promise<Response | null>;
}

const early = (name: keyof Hub) => (): never => {
  throw new Error(`hub.${name} was called before join`);
};

export const hub: Hub = {
  persist: early("persist"),
  look: early("look"),
  push: early("push"),
  after: early("after"),
  afterSpace: early("afterSpace"),
  published: early("published"),
  authed: early("authed"),
  api: early("api"),
  tellFriends: early("tellFriends"),
  syncInbox: early("syncInbox"),
  viewOf: early("viewOf"),
  keepChoice: early("keepChoice"),
  syncVault: early("syncVault"),
  settleStatuses: early("settleStatuses"),
  wakeAnew: early("wakeAnew"),
  admissionBody: early("admissionBody"),
};

let joined = false;

/// Fills the hub, once.
export function join(parts: Hub) {
  if (joined) throw new Error("hub.join was called twice");
  joined = true;
  Object.assign(hub, parts);
}
