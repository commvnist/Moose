import { useEffect } from "react";
import { APP } from "./shared/name";

/// The tab's title: what is shown, with the unread count before it, so a
/// tab in the background says there is something new.
export function useTitle(shown: string | null, unread: number) {
  useEffect(() => {
    document.title = `${unread > 0 ? `(${unread}) ` : ""}${shown ? `${shown} – ` : ""}${APP}`;
  }, [shown, unread]);
}
