import { useSyncExternalStore } from "react";

const today = () => new Date().toDateString();

/// Looked at once a minute, and as the app shows again: a timer set for
/// midnight would come late on a computer that slept.
function subscribe(changed: () => void) {
  const timer = setInterval(changed, 60_000);
  document.addEventListener("visibilitychange", changed);
  return () => {
    clearInterval(timer);
    document.removeEventListener("visibilitychange", changed);
  };
}

/// The day it is, for what says "Today": it is drawn again once that is over.
export const useToday = () => useSyncExternalStore(subscribe, today);
