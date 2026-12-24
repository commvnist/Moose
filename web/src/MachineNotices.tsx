// What is wrong with the machines Moose runs on, before it stops anyone from
// writing: the server's, told to its owner, and this computer's own disk.
// Also what a dropped connection undid.

import { useEffect, useState } from "react";
import type { Client } from "./client";
import { desktop } from "./desktop";
import { putAway, stillAway, toTell, type Trouble } from "./host";
import { localSettings } from "./localSettings";
import { sizeText } from "./log/opened";
import type { HostState } from "./protocol";

const list = (saved: unknown) => (Array.isArray(saved) ? saved.filter((id) => typeof id === "string") : []);
const settings = localSettings("moose.machine", (saved) => {
  const s = (saved ?? {}) as { away?: unknown; room?: unknown };
  return {
    /// What the owner put away of their server's.
    away: list(s.away),
    /// Warned of now, this disk is told of again with less room than this.
    room: typeof s.room === "number" ? s.room : null,
  };
});

/// What to tell the owner of `state`'s server, if anything.
export function useServerTrouble(state: HostState | undefined): Trouble | null {
  const { away } = settings.use();
  useEffect(() => {
    const still = state && stillAway(state, away);
    if (still && still !== away) settings.set({ away: still });
  }, [state, away]);
  return state ? toTell(state, away) : null;
}

export function ServerTrouble({ state, trouble }: { state: HostState; trouble: Trouble }) {
  return (
    <div className="banner waits" role="region" aria-label="Your server">
      <p role="status">{trouble.text.split("`").map((part, i) => (i % 2 ? <code key={i}>{part}</code> : part))}</p>
      <div className="row">
        <button type="button" onClick={() => settings.set({ away: putAway(state, settings.get().away, trouble) })}>
          OK
        </button>
      </div>
    </div>
  );
}

/// What wasn't made of the changes in the place shown, one at a time.
export function ChangeLost({ client, text, conversation }: { client: Client; text: string; conversation?: string }) {
  return (
    <div className="banner" role="region" aria-label="A change that wasn't made">
      <p role="alert">{text}</p>
      <div className="row">
        <button type="button" onClick={() => void client.request({ op: "changeLostRead", text, key: conversation })}>
          OK
        </button>
      </div>
    </div>
  );
}

/// With less room than this the disk is told of, and with this much more
/// again it counts as free.
const LOW_BYTES = 1_000_000_000;
const WELL_BYTES = 1_500_000_000;
const LOOK_MS = 10 * 60_000;

/// The room left on the disk of this computer, where that is little; only
/// the desktop app knows it.
export function useLowRoom(): number | null {
  const [free, setFree] = useState<number | null>(null);
  const { room } = settings.use();
  useEffect(() => {
    if (!desktop?.freeSpace) return;
    const look = async () => {
      const answer = await desktop!.freeSpace!().catch(() => null);
      if (!answer || !("bytes" in answer)) return;
      setFree(answer.bytes);
      if (answer.bytes >= WELL_BYTES && settings.get().room !== null) settings.set({ room: null });
    };
    void look();
    const timer = setInterval(() => void look(), LOOK_MS);
    return () => clearInterval(timer);
  }, []);
  return free !== null && free < (room ?? LOW_BYTES) ? free : null;
}

export function LowRoom({ free }: { free: number }) {
  return (
    <div className="banner waits" role="region" aria-label="This computer's disk">
      <p role="status">
        This computer's disk is almost full: {sizeText(free)} left. Once it's full, Moose can't send or receive anything here. Free up
        some space.
      </p>
      <div className="row">
        <button type="button" onClick={() => settings.set({ room: free / 2 })}>
          OK
        </button>
      </div>
    </div>
  );
}
