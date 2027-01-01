// Says that the connection is away.

import { useEffect, useState } from "react";
import type { Screen } from "../shared/protocol";

/// How long a connection that was up may be lost before that is shown: one
/// made again within it isn't worth a line.
const DROP_SHOWN_MS = 3_000;

/// That the server isn't reached: at once while the app first reaches it,
/// and after `DROP_SHOWN_MS` once a connection it had is lost.
export function ConnectionBanner({ connection, shutOut }: { connection: Screen["connection"]; shutOut?: string }) {
  const [last, setLast] = useState(connection);
  const [held, setHeld] = useState(false);
  if (connection !== last) {
    setLast(connection);
    // Each loss gets the whole wait, whatever it goes through meanwhile;
    // being back ends it, so the next loss gets its own.
    if (last === "online") setHeld(true);
    else if (connection === "online") setHeld(false);
  }
  useEffect(() => {
    if (!held) return;
    const shown = setTimeout(() => setHeld(false), DROP_SHOWN_MS);
    return () => clearTimeout(shown);
  }, [held]);
  if (connection === "online" || held) return null;
  return (
    <div className={`link-state ${connection}${shutOut ? " stays" : ""}`} role="status">
      <p>{shutOut ?? (connection === "connecting" ? "Connecting…" : "You're offline. Messages go when you're back.")}</p>
    </div>
  );
}
