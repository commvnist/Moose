// Settings kept on this device only, in its browser's storage, shared by
// every tab of the app.

import { useSyncExternalStore } from "react";

export interface LocalSettings<T> {
  get(): T;
  set(change: Partial<T>): void;
  /// Stores `value` whole, in place of what was there.
  replace(value: T): void;
  /// The current settings, for a React component: it renders again on a
  /// change, from this tab or another.
  use(): T;
  /// Calls `listener` on every change, until the returned function is called.
  subscribe(listener: () => void): () => void;
}

/// Settings stored under `key`. `parse` makes a whole value from what is
/// stored (anything, or null when nothing is), keeping each field that is
/// valid and taking the default for the rest.
export function localSettings<T>(key: string, parse: (saved: unknown) => T): LocalSettings<T> {
  const read = (): T => {
    try {
      return parse(JSON.parse(localStorage.getItem(key) ?? "null"));
    } catch {
      // Storage refused (a private window may) or a value not written
      // here: the defaults stand.
      return parse(null);
    }
  };
  let value = read();
  const listeners = new Set<() => void>();
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    // Another tab of the app changed them.
    const onStorage = (e: StorageEvent) => {
      if (e.key !== key) return;
      value = read();
      listener();
    };
    addEventListener("storage", onStorage);
    return () => {
      listeners.delete(listener);
      removeEventListener("storage", onStorage);
    };
  };
  const get = () => value;
  const replace = (next: T) => {
    value = next;
    try {
      localStorage.setItem(key, JSON.stringify(value));
    } catch {
      // Kept for this page only.
    }
    for (const listener of listeners) listener();
  };
  return {
    get,
    set: (change) => replace({ ...value, ...change }),
    replace,
    use: () => useSyncExternalStore(subscribe, get),
    subscribe,
  };
}
