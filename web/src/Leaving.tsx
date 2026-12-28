// What is said while an account that left this device isn't deleted from it yet,
// and once it is.

import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { client } from "./session";

/// What to tell the person of that; null where nothing is left.
export const useLeaving = () => useSyncExternalStore(client.whileLeaving.subscribe, client.whileLeaving.says);

/// Whether the page has to stay open for it.
export const useStays = () => useSyncExternalStore(client.whileLeaving.subscribe, client.whileLeaving.stay);

/// Has `then` run once the page may go, from when the second is called.
export function useOnceLeft(then: () => unknown): [boolean, () => void] {
  const [waits, setWaits] = useState(false);
  const stays = useStays();
  useEffect(() => {
    if (waits && !stays) void then();
  }, [waits, stays]);
  return [waits, () => setWaits(true)];
}

/// For a request that failed: has the page wait where only the deletion isn't
/// done yet.
export const onceLeft = (wait: () => void) => (error: unknown) => {
  if ((error as { code?: string }).code !== "UNDELETED") throw error;
  wait();
};

export function Leaving() {
  const says = useLeaving();
  const was = useRef(false);
  if (says) was.current = true;
  // There from the first, though empty: only what changes in it is read out.
  return (
    <p className={was.current ? "muted" : "visually-hidden"} role="status">
      {says ?? (was.current && "What was stored on this device is deleted now.")}
    </p>
  );
}
