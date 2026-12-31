// What is wrong with the machines Moose runs on, before it stops anyone from
// writing: the server's, told to its owner, and this computer's own disk.
// Also what a dropped connection undid.

import { useEffect, useMemo, useRef, useState } from "react";
import type { Client } from "./client";
import { desktop } from "./desktop";
import { forgetLeft, useLeft, wordsLeft, type Left } from "./drafts";
import { putAway, stillAway, toTell } from "./shared/host";
import { localSettings } from "./localSettings";
import { sizeText } from "./log/opened";
import { mentionNames, mentionsShown, withMentions } from "./mentions";
import { useNotice } from "./notices";
import type { HostState, Screen } from "./shared/protocol";
import { client } from "./session";
import { openSettings } from "./settingsState";
import { unsentWords } from "./shared/unsentWords";
import { say } from "./ui/Notice";
import { MACHINE } from "./shared/storageNames";

const list = (saved: unknown) => (Array.isArray(saved) ? saved.filter((id) => typeof id === "string") : []);
const settings = localSettings(MACHINE, (saved) => {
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

/// So long has a channel or place been gone before that is said.
const GONE_MS = 5_000;

type Gone = Omit<Left, "kind"> & { kind: Left["kind"] | "unsent" };

/// What was being written in a channel or a place that is gone, one at a time,
/// with its words to copy: an edit, a draft, or a message that wasn't sent.
export function EditsWithout({ screen }: { screen: Screen }) {
  const drafts = useLeft();
  const left: Gone[] = [
    ...drafts,
    ...screen.pending.filter((p) => p.failed).map((p) => ({ key: p.key, kind: "unsent" as const, where: screen.host, channel: p.channel, here: true })),
  ];
  const community = screen.view?.community;
  // The places and channels that were here since the app was opened.
  const seen = useRef(new Set<string>());
  const at = ({ where, channel }: Gone) => {
    const server = screen.servers.find((s) => s.host === where);
    const place = !!server || !screen.home || screen.home.conversation?.key === where || screen.home.conversations.some((c) => c.key === where);
    return { server, place, channel: where === screen.host && !!community?.channels.some((c) => c.id === channel && c.canView) };
  };
  useEffect(() => {
    for (const e of left) {
      const { place, channel } = at(e);
      if (place && screen.home) seen.current.add(e.where);
      if (channel) seen.current.add(e.key);
    }
  });
  // One that is only late isn't gone: as the app starts or a community moves,
  // its servers and channels come one after another, and what this device
  // kept of them can be older than the edit. So only the server's word counts.
  const gone = (e: Gone) => {
    const { server, place, channel } = at(e);
    if (!place) return (e.here || seen.current.has(e.where)) && (screen.servers.find((s) => s.home)?.connection ?? "online") === "online";
    if (!server) return false;
    if (server.connection !== "online") return server.out === "banned";
    // One that waits for its key opens again, and "never" is said while the
    // community of somebody who was in it isn't read yet.
    if (server.out) return server.out !== "waiting" && server.out !== "never";
    // A channel is ready only once this device follows the community again.
    return server.confirmed && e.where === screen.host && !!community && !channel && (e.here || seen.current.has(e.key) || screen.ready.length > 0);
  };
  const saidIn = ({ kind, key }: Gone) => {
    if (kind !== "unsent") return wordsLeft(key);
    const row = screen.pending.find((p) => p.key === key);
    return row ? [row.title, unsentWords(row)].filter(Boolean).join("\n") : "";
  };
  const found = left.find((e) => gone(e) && saidIn(e));
  const [sure, setSure] = useState<string | null>(null);
  useEffect(() => {
    setSure(null);
    if (!found) return;
    const timer = window.setTimeout(() => setSure(found.key), GONE_MS);
    return () => clearTimeout(timer);
  }, [found?.key]);
  const one = found?.key === sure ? found : undefined;
  const words = useMemo(() => {
    if (!one) return "";
    const members = new Map((community?.members ?? []).map((m) => [m.id, m]));
    const roles = new Map((community?.roles ?? []).map((r) => [r.id, r]));
    const text = saidIn(one);
    return withMentions(text, mentionsShown(text, mentionNames(text, members, roles)));
  }, [one?.key, community]);
  useNotice(
    one && {
      id: "edit-left",
      level: "act",
      name: one.kind === "edit" ? "An edit that wasn't saved" : "A message that wasn't sent",
      text: (
        <>
          {one.kind === "edit"
            ? "The channel or conversation with the message you were editing isn't here any more, so your change wasn't saved. What you wrote:"
            : "The channel or conversation you were writing in isn't here any more, so your message wasn't sent. What you wrote:"}
          <textarea className="left-words" readOnly rows={2} dir="auto" value={words} aria-label="What you wrote" />
        </>
      ),
      actions: [
        {
          label: "Copy",
          run: async () => {
            try {
              await navigator.clipboard.writeText(words);
            } catch {
              throw new Error("The browser didn't allow copying. Select what you wrote and copy it.");
            }
            say("Copied.");
          },
        },
        { label: "OK", run: () => (one.kind === "unsent" ? client.request({ op: "discard", key: one.key }) : forgetLeft(one.key)) },
      ],
    },
  );
  return null;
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
    if (!desktop) return;
    const look = async () => {
      const answer = await desktop!.freeSpace().catch(() => null);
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
