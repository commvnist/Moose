import { useEffect } from "react";
import type { Screen } from "./protocol";

/// Unread messages outside what is shown, as the app's badge counts them
/// (worker.ts `push`): mentions in communities, and every message in
/// conversations.
export function unreadCount(screen: Screen): number {
  return (
    screen.servers.reduce((n, s) => n + s.mentions, 0) + (screen.home?.conversations.reduce((n, t) => n + t.count, 0) ?? 0)
  );
}

/// The tab's title: what is shown, with the unread count before it, so a
/// tab in the background says there is something new.
export function useTitle(shown: string | null, unread: number) {
  useEffect(() => {
    document.title = `${unread > 0 ? `(${unread}) ` : ""}${shown ? `${shown} – ` : ""}ComVOIP`;
  }, [shown, unread]);
}
