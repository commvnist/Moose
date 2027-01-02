// The page's way to the apps' own list of servers: the Android app's
// (ServersBridge.java) or the desktop app's (desktop/src/preload.cjs). Absent
// on the website, where a page knows of no other server. What an app tells
// of the other servers is shown here, and sent to no server.

import { platform } from "./platform";

/// Another server this device is signed in to. `name`: its community's, ""
/// where that isn't known; `news`: something waits there, as far as the app
/// knows without opening it.
export interface OtherServer {
  origin: string;
  name: string;
  news: boolean;
}

export interface AppServers {
  /// This page's server has an account of the person's here: the app lists it
  /// and opens it at start.
  signedIn(): void;
  /// Nobody is signed in at this page's server: the other servers' pages no
  /// longer show it.
  signedOut(): void;
  /// What this server's own community is called, for the other servers'
  /// pages; "" where there is none, or it is to be told to nobody.
  called(name: string): void;
  /// Tells `listener` the other servers, now and after each change, until the
  /// returned function is called.
  list(listener: (servers: OtherServer[]) => void): () => void;
  /// Leaves this page for another server's: `link` is an invite to it, or the
  /// bare address of one on the list. Anything else opens nothing.
  open(link: string): void;
  /// Leaves this page for the first one, with `server`, an address or a link,
  /// filled in there. The person goes on from there, or doesn't.
  show(server: string): void;
}

export const appServers: AppServers | undefined = platform.servers;
