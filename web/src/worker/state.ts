// The account as this device holds it, and its connections: what the worker
// and its features all read. A `let` is set only through its setter. Nothing
// runs as this loads.

import type { History, Saved, Store } from "../shared/store";
import type { Conn } from "./conn";

export let store: Store | null = null;
export function setStore(to: Store | null) {
  store = to;
}

/// The messages this device keeps; null while the app flag is off.
export let history: History | null = null;
export function setHistory(to: History | null) {
  history = to;
}

export let saved: Saved | null = null;
export function setSaved(to: Saved | null) {
  saved = to;
}

/// Communities' connections, by host.
export const conns = new Map<string, Conn>();

/// Connections signed in with the identity, for conversations hosted on a
/// server whose community this account takes part in under a member key:
/// that community's connection, in `conns`, signs in with the member key,
/// so the server never sees the two keys on one connection.
export const identityConns = new Map<string, Conn>();

/// Connections signed in with a community's member key at another server
/// than the community's own: its hub once it moved, or a server keeping a
/// copy, asked for it or read while the hub can't be reached. By
/// `memberConnKey`. Such a server sees the member key, never the identity.
export const memberConns = new Map<string, Conn>();
