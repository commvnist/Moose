// What a feature may call upwards, into worker.ts, which fills this in with
// `join` as it starts. Features load before worker.ts's own body runs, so they
// must not call any of it as they load: until then each throws.

import type { AccountInfo, Vault } from "../shared/pieces";
import type { View } from "../shared/protocol";
import type { Session } from "../wasm/moose_wasm.js";
import type { Conn, Space } from "./conn";

export interface Hub {
  syncInbox: () => Promise<void>;
  viewOf: (session: Session) => View;
  keepChoice: () => Promise<void>;
  syncVault: (item: "blocked" | "verified" | "friends") => Promise<boolean>;
  settleStatuses: () => void;
  wakeAnew: (key: string, s: Space) => unknown;
  api: <T>(path: string, body: unknown) => Promise<T>;
  admissionBody: (admission: { claimToken: string }) => object;
  persist: () => Promise<void>;
  look: (vault: Vault) => Promise<void>;
  push: () => void;
  after: (c: Conn) => void;
  afterSpace: (c: Conn, s: Space) => void;
  authed: (token: string, method: string, path: string, body?: unknown) => Promise<Response>;
  /// The same without a sign-in.
  unsigned: (path: string, body: unknown) => Promise<Response>;
  published: (what: "id" | "account" | "profile", name: string, fresh?: boolean) => Promise<Response>;
  syncList: () => Promise<void>;
  /// This device was taken off the account, or its person deleted it: what it
  /// kept goes.
  removed: (byItself?: boolean) => Promise<void>;
  /// The account's steps go further here than they did `before`.
  accountMoved: (before: AccountInfo, now: AccountInfo) => void;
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
  unsigned: early("unsigned"),
  syncList: early("syncList"),
  removed: early("removed"),
  accountMoved: early("accountMoved"),
  api: early("api"),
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
