// What is wrong with the machines Moose runs on, before it stops anyone from
// writing: the server's, told to its owner, and this computer's own disk.
// Also what a dropped connection undid.

import { useEffect, useState } from "react";
import type { Client } from "./client";
import { desktop } from "./desktop";
import { putAway, stillAway, toTell } from "./host";
import { localSettings } from "./localSettings";
import { sizeText } from "./log/opened";
import { useNotice } from "./notices";
import type { HostState } from "./protocol";
import { openSettings } from "./Settings";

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

/// What this computer or, for its owner, the server is short of.
export function MachineNotices({ host }: { host: HostState | undefined }) {
  const { away } = settings.use();
  useEffect(() => {
    const still = host && stillAway(host, away);
    if (still && still !== away) settings.set({ away: still });
  }, [host, away]);
  const trouble = host ? toTell(host, away) : null;
  const free = useLowRoom();
  useNotice(
    host &&
      trouble && {
        id: "server-trouble",
        level: "ask",
        name: "Your server",
        text: trouble.text.split("`").map((part, i) => (i % 2 ? <code key={i}>{part}</code> : part)),
        actions: [
          { label: "OK", run: () => settings.set({ away: putAway(host, settings.get().away, trouble) }) },
          { label: "Look", run: () => openSettings("server") },
        ],
      },
  );
  useNotice(
    free !== null && {
      id: "low-room",
      // Nothing has stopped yet: a question about the account goes first.
      level: "ask",
      name: "This computer's disk",
      text: `This computer's disk is almost full: ${sizeText(free)} left. Once it's full, Moose can't send or receive anything here. Free up some space.`,
      actions: [{ label: "OK", run: () => settings.set({ room: free / 2 }) }],
    },
  );
  return null;
}

/// What wasn't made of the changes in the place shown, one at a time.
export function useChangeLost(client: Client, text: string | undefined, conversation?: string) {
  useNotice(
    !!text && {
      id: "change-lost",
      level: "act",
      name: "A change that wasn't made",
      text,
      actions: [{ label: "OK", run: () => client.request({ op: "changeLostRead", text, key: conversation }) }],
    },
  );
}

/// With less room than this the disk is told of, and with this much more
/// again it counts as free.
const LOW_BYTES = 1_000_000_000;
const WELL_BYTES = 1_500_000_000;
const LOOK_MS = 10 * 60_000;

/// The room left on the disk of this computer, where that is little; only
/// the desktop app knows it.
function useLowRoom(): number | null {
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
