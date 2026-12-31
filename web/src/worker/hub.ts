// What a feature may call upwards, into worker.ts, which fills this in with
// `join` as it starts. Features load before worker.ts's own body runs, so they
// must not call any of it as they load: until then each throws.

import type { View } from "../shared/protocol";
import type { Conn, Space } from "./conn";

export interface Hub {
  persist: () => Promise<void>;
  push: () => void;
  after: (c: Conn) => void;
  afterSpace: (c: Conn, s: Space) => void;
  flush: (c: Conn) => void;
  moveConversation: (key: string, to: string, placement?: boolean) => Promise<void>;
  callHolds: (view: View | null) => boolean;
}

const early = (name: keyof Hub) => (): never => {
  throw new Error(`hub.${name} was called before join`);
};

export const hub: Hub = {
  persist: early("persist"),
  push: early("push"),
  after: early("after"),
  afterSpace: early("afterSpace"),
  flush: early("flush"),
  moveConversation: early("moveConversation"),
  callHolds: early("callHolds"),
};

let joined = false;

/// Fills the hub, once.
export function join(parts: Hub) {
  if (joined) throw new Error("hub.join was called twice");
  joined = true;
  Object.assign(hub, parts);
}
