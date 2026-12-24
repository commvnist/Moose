// The page's way to the apps' own first page, where the person says which
// server to use: the Android app's (ServersBridge.java) or the desktop app's
// (desktop/src/preload.cjs). Absent on the website.

import { desktop } from "./desktop";

export interface AppServers {
  /// This page's server has an account of the person's here: the app lists it
  /// and opens it at start.
  signedIn(): void;
  /// Leaves this page for the first one, with `server`, an address or a link,
  /// filled in there. The person goes on from there, or doesn't.
  show(server: string): void;
}

export const appServers: AppServers | undefined = (globalThis as { mooseServers?: AppServers }).mooseServers ?? desktop?.servers;
