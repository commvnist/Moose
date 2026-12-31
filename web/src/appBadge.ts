// The number on the app's icon: unread mentions in communities and unread
// messages of conversations. Set from the page, as the worker reports it:
// the desktop app gives its worker no way to set it.

import type { Client } from "./client";
import { desktop } from "./desktop";
import type { Screen } from "./shared/protocol";
import { isDnd } from "./shared/status";

/// Unread mentions on the server rail and unread messages of conversations,
/// but of muted ones; none at Do not disturb.
export function unreadCount(screen: Screen): number {
  if (isDnd(screen.status)) return 0;
  return (
    screen.servers.reduce((n, s) => n + s.mentions, 0) + (screen.home?.conversations.reduce((n, t) => n + (t.muted ? 0 : t.count), 0) ?? 0)
  );
}

/// Keeps the icon's number at `client`'s unread count: through the desktop
/// app's bridge, which also puts it in the tray, else the Badging API where
/// the platform has one (an installed web app). Returns the function that
/// stops it.
export function showUnreadOnIcon(client: Client): () => void {
  let shown = -1;
  return client.onScreen((screen) => {
    const count = unreadCount(screen);
    if (count === shown) return;
    shown = count;
    if (desktop) {
      void desktop.setBadge(count);
    } else if ("setAppBadge" in navigator) {
      // Refused where the app isn't installed, or badges are off: nothing to show then.
      void (count > 0 ? navigator.setAppBadge(count) : navigator.clearAppBadge()).catch(() => {});
    }
  });
}
